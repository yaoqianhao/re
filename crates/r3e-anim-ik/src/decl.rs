//! 场景侧声明（`assets[].anim.ik`）：腿链、脚底微调与声明级开关。

use serde::{Deserialize, Serialize};

/// 脚掌厚度的兜底值（米）：从绑定姿态推导不出时用它。
///
/// `0.135` 取自 `foot_probe` 对两足资产 `TwinSword_Idle.FBX` 的实测；四足资产
/// （Akita 0.017–0.023 m）不靠本常量，靠蒙皮绑定实测。
pub const DEFAULT_IK_GROUND_OFFSET: f32 = 0.135;

/// `ground_offset` 的缺省值（米）：脚底贴地之外不再额外抬高。
///
/// 与 [`DEFAULT_IK_GROUND_OFFSET`] 分工明确：那个是「脚掌有多厚」（几何事实，由资产
/// 决定），这个是「声明方还想在脚底之外再抬 / 压多少」（微调量，由人决定）。
pub const DEFAULT_IK_EXTRA_OFFSET: f32 = 0.0;

/// 脚掌厚度的合理解上限（米）。
pub const IK_SOLE_THICKNESS_MAX: f32 = 0.5;

/// `weight` 的缺省值：全量应用（1.0）。
pub const DEFAULT_IK_WEIGHT: f32 = 1.0;

/// 场景侧声明的两骨骼 IK（`assets[].anim.ik`）。
///
/// 字段顺序即落盘顺序：缺省值都不输出键，故既有场景重存后逐字节不变。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct IkDecl {
    /// 声明级总开关（场景 JSON `anim.ik.enabled`）：缺省 `true`；写 `false` 时腿链保留
    /// 但整条声明不参与解算（脚本可用 `anim_ik_set_enabled` 或在运行期重新声明打开）。
    #[serde(default = "default_enabled", skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// 腿链声明，**保声明序**（同一条腿重复声明按出现顺序各解一次）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chains: Vec<IkChainDecl>,
}

impl Default for IkDecl {
    fn default() -> Self {
        Self {
            enabled: true,
            chains: Vec::new(),
        }
    }
}

impl IkDecl {
    /// 声明一组腿链（缺省启用）。
    pub fn new(chains: Vec<IkChainDecl>) -> Self {
        Self {
            enabled: true,
            chains,
        }
    }

    /// 改声明级开关（链式，测试与装配用）。
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// 没有任何链 = 未启用（等价于没写 `ik` 键）。
    pub fn is_empty(&self) -> bool {
        self.chains.is_empty()
    }

    /// 按序取第 `index` 条链。
    pub fn chain(&self, index: usize) -> Option<&IkChainDecl> {
        self.chains.get(index)
    }
}

fn default_enabled() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

/// 一条腿链：大腿（髋）→ 小腿（膝）→ 脚踝（脚）。
///
/// 三个字段都是**节点路径**（大小写不敏感）：绑定发生在导入期，路径是资产的原始视图；
/// 解析不到时退回场景节点名。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct IkChainDecl {
    /// 大腿根（髋）节点路径。
    pub hip: String,
    /// 膝盖节点路径。
    pub knee: String,
    /// 脚踝节点路径——它的世界 `x` / `z` 就是目标点的水平位置，`y` 被替换成脚底贴地的高度。
    pub foot: String,
    /// 脚底之外再额外抬高 / 压低的量（米），缺省 0；可负，用于抵消脚掌厚度的兜底值。
    #[serde(
        default = "default_ground_offset",
        skip_serializing_if = "is_default_ground_offset"
    )]
    pub ground_offset: f32,
    /// 权重（0 到 1），缺省 1（全量应用）。取 0 时姿态逐位不变，可用于斜坡过渡。
    #[serde(default = "default_weight", skip_serializing_if = "is_default_weight")]
    pub weight: f32,
}

fn default_ground_offset() -> f32 {
    DEFAULT_IK_EXTRA_OFFSET
}

fn is_default_ground_offset(v: &f32) -> bool {
    (*v - DEFAULT_IK_EXTRA_OFFSET).abs() < 1e-6
}

/// 由绑定姿态求脚掌厚度：脚踝世界 `y` 减脚底（脚踝子孙里的最低点）世界 `y`。
///
/// 返回 `None` 的三种情况由调用方退回 [`DEFAULT_IK_GROUND_OFFSET`]：输入非有限、
/// 厚度 ≤ 0（脚底不低于脚踝：名字标错）、厚度 > [`IK_SOLE_THICKNESS_MAX`]（坏数据）。
pub fn sole_thickness(ankle_y: f32, sole_y: f32) -> Option<f32> {
    if !ankle_y.is_finite() || !sole_y.is_finite() {
        return None;
    }
    let t = ankle_y - sole_y;
    (t > 0.0 && t <= IK_SOLE_THICKNESS_MAX).then_some(t)
}

fn default_weight() -> f32 {
    DEFAULT_IK_WEIGHT
}

fn is_default_weight(v: &f32) -> bool {
    (*v - DEFAULT_IK_WEIGHT).abs() < 1e-6
}

impl Default for IkChainDecl {
    fn default() -> Self {
        Self {
            hip: String::new(),
            knee: String::new(),
            foot: String::new(),
            ground_offset: DEFAULT_IK_EXTRA_OFFSET,
            weight: DEFAULT_IK_WEIGHT,
        }
    }
}

impl IkChainDecl {
    /// 声明一条腿链（缺省无偏移、全权重）。
    pub fn new(hip: impl Into<String>, knee: impl Into<String>, foot: impl Into<String>) -> Self {
        Self {
            hip: hip.into(),
            knee: knee.into(),
            foot: foot.into(),
            ..Self::default()
        }
    }

    /// 改地面偏移（链式，测试与脚本用）。
    pub fn with_offset(mut self, ground_offset: f32) -> Self {
        self.ground_offset = ground_offset;
        self
    }

    /// 改权重（链式）。
    pub fn with_weight(mut self, weight: f32) -> Self {
        self.weight = weight;
        self
    }

    /// 实际用于混合的权重（先把 NaN 压成 0，再夹到 `0..=1`）。
    pub fn effective_weight(&self) -> f32 {
        if self.weight.is_finite() {
            self.weight.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}
