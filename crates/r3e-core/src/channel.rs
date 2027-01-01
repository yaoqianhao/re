//! 频道模型（C20）：场景节点用字符串列表表达所属频道，运行期/端口编译为
//! [`ChannelMask`] 位集。
//!
//! 规则来自契约 v3 §6：
//! * 默认频道 `"default"` 固定占用 bit 0；
//! * `"*"` 是特殊值，不是普通位，编译为 [`ChannelMask::ALL`]（全频道共享）；
//! * 其余命名频道按名字字典序稳定分配 bit 1..=63，场景最多 64 个命名频道；
//! * 同频道判定 = 两个掩码交集非空。

use std::collections::HashMap;
use std::fmt;

/// 单个场景最多允许的命名频道数（含 `"default"`）。
pub const MAX_CHANNELS: usize = 64;
/// 单个频道名的最大字符数。
pub const CHANNEL_NAME_MAX_LEN: usize = 32;
/// 缺省频道名（占用 bit 0）。
pub const DEFAULT_CHANNEL_NAME: &str = "default";
/// 全频道特殊名（编译为 [`ChannelMask::ALL`]）。
pub const ALL_CHANNEL_NAME: &str = "*";

/// 频道名 / 频道表非法原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelError {
    /// 频道名为空、含空白 / 控制字符或超长。
    InvalidName,
    /// 频道数量超过 [`MAX_CHANNELS`]。
    TooManyChannels,
}

impl ChannelError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::InvalidName => "频道名非法（不能为空、不能含空白/控制字符，且不超过 32 个字符）",
            Self::TooManyChannels => "命名频道数量超过上限 64",
        }
    }
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for ChannelError {}

/// 频道名是否是合法的**普通**频道名（不含 `"*"` 特殊值）。
pub fn is_valid_channel_name(name: &str) -> bool {
    if name.is_empty() || name == ALL_CHANNEL_NAME {
        return false;
    }
    if name.trim() != name {
        return false;
    }
    if name.chars().count() > CHANNEL_NAME_MAX_LEN {
        return false;
    }
    !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// 规范化频道列表：去首尾空白、丢空串、去重（保序）；出现 `"*"` 时整体归一为 `["*"]`。
///
/// 不做数量截断：超限由场景校验报错，避免静默丢频道。空结果由调用方决定回退
/// `["default"]`（节点缺省语义）。
pub fn normalize_channels<I, S>(raw: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        let name = item.as_ref().trim();
        if name.is_empty() {
            continue;
        }
        if name == ALL_CHANNEL_NAME {
            return vec![ALL_CHANNEL_NAME.to_string()];
        }
        if out.iter().any(|n| n == name) {
            continue;
        }
        out.push(name.to_string());
    }
    out
}

/// 节点频道列表是否就是缺省值 `["default"]`（用于「缺省不序列化 / 不进哈希」）。
pub fn is_default_channels(channels: &[String]) -> bool {
    channels.len() == 1 && channels[0] == DEFAULT_CHANNEL_NAME
}

/// 缺省频道列表（serde default 用）：`["default"]`。
pub fn default_channels() -> Vec<String> {
    vec![DEFAULT_CHANNEL_NAME.to_string()]
}

/// 规范化的节点频道：空列表回退 `["default"]`。
pub fn resolve_node_channels(raw: Option<&[String]>) -> Vec<String> {
    match raw {
        None => vec![DEFAULT_CHANNEL_NAME.to_string()],
        Some(list) => {
            let normalized = normalize_channels(list.iter().map(|s| s.as_str()));
            if normalized.is_empty() {
                vec![DEFAULT_CHANNEL_NAME.to_string()]
            } else {
                normalized
            }
        }
    }
}

/// 频道掩码：u64 位集。`ALL` 表示全频道共享（`"*"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChannelMask(pub u64);

impl ChannelMask {
    /// 只含 `"default"`（bit 0）。
    pub const DEFAULT: Self = Self(1);
    /// 全频道共享（`"*"`）。
    pub const ALL: Self = Self(u64::MAX);

    /// 两个频道集合是否有交集（「同频道」判定）。
    pub const fn contains_any(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 按频道名编译掩码（与注册表同一 bit 空间）。
    ///
    /// 出现 `"*"` 时直接返回 [`ChannelMask::ALL`]；未知频道名不占位（结果可能为空集，
    /// 即不与任何对象同频道，符合「未知频道 = 空交集」语义）；非法名与超量返回错误。
    pub fn from_names(names: &[String], registry: &ChannelRegistry) -> Result<Self, ChannelError> {
        registry.mask_for_names(names)
    }
}

impl Default for ChannelMask {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// 频道注册表：把命名频道稳定映射到 `ChannelMask` 位。
///
/// `"default"` 固定 bit 0；其余按名字字典序占用 bit 1..；`"*"` 不占位。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelRegistry {
    names: Vec<String>,
    index: HashMap<String, u32>,
}

impl Default for ChannelRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ChannelRegistry {
    /// 只含 `"default"` 的最小注册表。
    pub fn new() -> Self {
        let mut index = HashMap::new();
        index.insert(DEFAULT_CHANNEL_NAME.to_string(), 0);
        Self {
            names: vec![DEFAULT_CHANNEL_NAME.to_string()],
            index,
        }
    }

    /// 从频道名集合构建注册表（严格版：非法名 / 超过 64 个返回错误）。
    pub fn from_names<'a, I>(names: I) -> Result<Self, ChannelError>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut others: Vec<String> = Vec::new();
        for raw in names {
            let name = raw.trim();
            if name.is_empty() || name == DEFAULT_CHANNEL_NAME || name == ALL_CHANNEL_NAME {
                continue;
            }
            if !is_valid_channel_name(name) {
                return Err(ChannelError::InvalidName);
            }
            if !others.iter().any(|n| n == name) {
                others.push(name.to_string());
            }
        }
        others.sort();
        if others.len() + 1 > MAX_CHANNELS {
            return Err(ChannelError::TooManyChannels);
        }
        let mut all = Vec::with_capacity(others.len() + 1);
        all.push(DEFAULT_CHANNEL_NAME.to_string());
        all.extend(others);
        let mut index = HashMap::new();
        for (i, name) in all.iter().enumerate() {
            index.insert(name.clone(), i as u32);
        }
        Ok(Self { names: all, index })
    }

    /// 从场景收集频道名构建注册表（宽松版：非法名丢弃、超 64 截断，供装配使用）。
    ///
    /// 同时收集节点、方向光与局部光的 `channels`，保证渲染/物理/角色共用同一 bit 空间。
    pub fn from_scene(scene: &crate::Scene) -> Self {
        let mut others: Vec<String> = Vec::new();
        let mut push = |raw: &str| {
            let name = raw.trim();
            if name.is_empty()
                || name == DEFAULT_CHANNEL_NAME
                || name == ALL_CHANNEL_NAME
                || !is_valid_channel_name(name)
            {
                return;
            }
            if !others.iter().any(|n| n == name) {
                others.push(name.to_string());
            }
        };
        for node in scene.iter() {
            for raw in &node.channels {
                push(raw);
            }
        }
        for raw in &scene.light.channels {
            push(raw);
        }
        for light in &scene.lights {
            for raw in &light.channels {
                push(raw);
            }
        }
        for fluid in &scene.fluids {
            for raw in &fluid.channels {
                push(raw);
            }
        }
        drop(push);
        others.sort();
        others.truncate(MAX_CHANNELS - 1);
        let mut all = Vec::with_capacity(others.len() + 1);
        all.push(DEFAULT_CHANNEL_NAME.to_string());
        all.extend(others);
        let mut index = HashMap::new();
        for (i, name) in all.iter().enumerate() {
            index.insert(name.clone(), i as u32);
        }
        Self { names: all, index }
    }

    /// 注册表内频道名（`names()[0]` 恒为 `"default"`）。
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    /// 频道名对应的 bit 下标（未注册返回 `None`）。
    pub fn bit_of(&self, name: &str) -> Option<u32> {
        self.index.get(name).copied()
    }

    /// 把频道名列表编译为掩码。
    ///
    /// 校验规则：非法名 / 超过 64 个唯一名 → 错误；`"*"` → `ALL`；
    /// 未注册的合法名不占位（空交集）。
    pub fn mask_for_names(&self, names: &[String]) -> Result<ChannelMask, ChannelError> {
        let mut mask = 0u64;
        let mut unique: Vec<&str> = Vec::new();
        for raw in names {
            let name = raw.trim();
            if name.is_empty() {
                continue;
            }
            if name == ALL_CHANNEL_NAME {
                return Ok(ChannelMask::ALL);
            }
            if !is_valid_channel_name(name) {
                return Err(ChannelError::InvalidName);
            }
            if !unique.contains(&name) {
                if unique.len() >= MAX_CHANNELS {
                    return Err(ChannelError::TooManyChannels);
                }
                unique.push(name);
            }
            if let Some(bit) = self.index.get(name) {
                mask |= 1u64 << *bit;
            }
        }
        Ok(ChannelMask(mask))
    }

    /// 单个频道的掩码（`"*"` → ALL，未注册 → 空集）。
    pub fn mask_of(&self, name: &str) -> ChannelMask {
        let name = name.trim();
        if name == ALL_CHANNEL_NAME {
            return ChannelMask::ALL;
        }
        match self.index.get(name) {
            Some(bit) => ChannelMask(1u64 << *bit),
            None => ChannelMask(0),
        }
    }
}

/// 宽松编译频道列表为掩码（渲染收集专用）：非法名 / 未注册名不占位，空列表回退
/// 缺省频道，`"*"` 直接返回 [`ChannelMask::ALL`]。
pub fn channel_mask_lenient(channels: &[String], registry: &ChannelRegistry) -> ChannelMask {
    let mut mask = 0u64;
    let mut any = false;
    for raw in channels {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        any = true;
        if name == ALL_CHANNEL_NAME {
            return ChannelMask::ALL;
        }
        if let Some(bit) = registry.bit_of(name) {
            mask |= 1u64 << bit;
        }
    }
    if any {
        ChannelMask(mask)
    } else {
        ChannelMask::DEFAULT
    }
}

/// 频道列表是否与某视角的 `view_channels` 有交集（不含 `visible` 节点开关）。
pub fn channels_visible(
    channels: &[String],
    view_channels: ChannelMask,
    registry: &ChannelRegistry,
) -> bool {
    channel_mask_lenient(channels, registry).contains_any(view_channels)
}

/// 光学可见性统一判定（契约 §6.6）：`node.visible && node.channels ∩ view_channels ≠ ∅`。
pub fn channel_visible(
    node: &crate::Node,
    view_channels: ChannelMask,
    registry: &ChannelRegistry,
) -> bool {
    node.visible && channels_visible(&node.channels, view_channels, registry)
}

impl crate::Scene {
    /// 按当前场景内容构建频道注册表（节点 + 灯光），供渲染/运行时编译频道掩码。
    pub fn channel_registry(&self) -> ChannelRegistry {
        ChannelRegistry::from_scene(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_mask_and_registry() {
        let reg = ChannelRegistry::new();
        assert_eq!(reg.len(), 1);
        assert_eq!(reg.bit_of("default"), Some(0));
        assert_eq!(reg.mask_of("default"), ChannelMask::DEFAULT);
        assert!(ChannelMask::DEFAULT.contains_any(ChannelMask::DEFAULT));
        assert!(ChannelMask::ALL.contains_any(ChannelMask::DEFAULT));
        assert!(!ChannelMask(0).contains_any(ChannelMask::DEFAULT));
    }

    #[test]
    fn registry_assigns_bits_sorted_after_default() {
        let reg = ChannelRegistry::from_names(["red", "blue", "*", "default", "green"]).unwrap();
        assert_eq!(reg.names(), &["default", "blue", "green", "red"]);
        assert_eq!(reg.bit_of("default"), Some(0));
        assert_eq!(reg.bit_of("blue"), Some(1));
        assert_eq!(reg.bit_of("green"), Some(2));
        assert_eq!(reg.bit_of("red"), Some(3));
        let m = ChannelMask::from_names(&["red".into(), "blue".into()], &reg).unwrap();
        assert_eq!(m, ChannelMask((1 << 1) | (1 << 3)));
        assert!(!m.contains_any(ChannelMask::DEFAULT));
    }

    #[test]
    fn star_normalizes_to_all() {
        assert_eq!(normalize_channels(["red", "*", "blue"]), vec!["*"]);
        let reg = ChannelRegistry::from_names(["red"]).unwrap();
        assert_eq!(
            ChannelMask::from_names(&["*".into()], &reg).unwrap(),
            ChannelMask::ALL
        );
    }

    #[test]
    fn unknown_channel_is_empty_intersection() {
        let reg = ChannelRegistry::from_names(["red"]).unwrap();
        let m = ChannelMask::from_names(&["nope".into()], &reg).unwrap();
        assert!(m.is_empty());
        assert!(!m.contains_any(ChannelMask::DEFAULT));
    }

    #[test]
    fn invalid_and_too_many_channels_rejected() {
        assert_eq!(
            ChannelRegistry::from_names(["has space"]),
            Err(ChannelError::InvalidName)
        );
        let many: Vec<String> = (0..64).map(|i| format!("c{i}")).collect();
        assert_eq!(
            ChannelRegistry::from_names(many.iter().map(|s| s.as_str())),
            Err(ChannelError::TooManyChannels)
        );
        let ok: Vec<String> = (0..63).map(|i| format!("c{i}")).collect();
        assert!(
            ChannelRegistry::from_names(ok.iter().map(|s| s.as_str())).is_ok(),
            "default + 63 = 64"
        );
    }

    #[test]
    fn node_channels_normalize_and_resolve() {
        assert_eq!(resolve_node_channels(None), vec!["default"]);
        assert_eq!(resolve_node_channels(Some(&[])), vec!["default"]);
        assert_eq!(
            normalize_channels([" red ", "red", "", "blue"]),
            vec!["red", "blue"]
        );
        assert!(is_default_channels(&["default".to_string()]));
        assert!(!is_default_channels(&["red".to_string()]));
    }

    #[test]
    fn visible_requires_visible_flag_and_channel_intersection() {
        let reg = ChannelRegistry::from_names(["red", "blue"]).unwrap();
        let mut node = crate::Node::new(1, "n");
        node.channels = vec!["red".to_string()];
        let red = reg.mask_of("red");
        let blue = reg.mask_of("blue");
        let all = ChannelMask::ALL;
        assert!(channel_visible(&node, red, &reg));
        assert!(!channel_visible(&node, blue, &reg));
        assert!(channel_visible(&node, all, &reg));
        node.channels = vec![ALL_CHANNEL_NAME.to_string()];
        assert!(channel_visible(&node, red, &reg));
        assert!(channel_visible(&node, blue, &reg));
        node.visible = false;
        assert!(!channel_visible(&node, all, &reg));
        node.visible = true;
        node.channels = vec!["unknown".to_string()];
        assert!(!channel_visible(&node, all, &reg));
    }

    #[test]
    fn registry_from_scene_includes_lights() {
        let mut scene = crate::Scene::new();
        scene.light.channels = vec!["sun".to_string()];
        let mut lamp = crate::LocalLight::point("lamp", [0.0; 3], [1.0; 3], 1.0);
        lamp.channels = vec!["lamp".to_string()];
        scene.lights.push(lamp);
        let reg = scene.channel_registry();
        assert!(reg.contains("sun"));
        assert!(reg.contains("lamp"));
        assert!(reg.contains("default"));
    }
}
