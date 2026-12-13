//! glTF 逐贴图采样器的**环绕模式**（`samplers[].wrapS` / `wrapT`）。
//!
//! glTF 里采样器挂在 `textureInfo.sampler → samplers[i]` 上，是**逐贴图槽位**的属性：
//! 同一个材质的 baseColor 可以 `CLAMP_TO_EDGE`、AO 却是 `REPEAT`
//! （`ChronographWatch` 的表带材质正是如此）。所以这里与 [`crate::uv_transform`]
//! 的 `UV_SLOT_*` 一样按槽位存，不能整材质一刀切。
//!
//! 编码：每个槽位一个 `u8`。
//! - `0` = **未声明**（贴图没有 `sampler`，或不是 glTF 路径）；
//! - `1..=9` = `1 + 3·S + T`，其中 `S` / `T` 是 [`WrapAxis`] 的判别值。
//!
//! 为什么「未声明」要单独占一个值，而不是直接取规范缺省（`REPEAT`）：
//! 渲染层对未声明的槽位沿用各自的历史采样器（基础五图 `Repeat`、扩展图
//! `ClampToEdge`），这是「默认像素零迁移」的来源；而**显式声明** `REPEAT`
//! 的扩展贴图必须按声明走 `Repeat`。两者若合成同一个值，就没法只在
//! 「资产确实写了 wrap」时才切换渲染路径。

/// 未声明环绕模式的槽位值。
pub const WRAP_UNDECLARED: u8 = 0;

/// 单个轴的环绕模式（判别值参与 [`wrap_id`] 的编码，不要随意调换顺序）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapAxis {
    /// `10497 REPEAT`（glTF 规范缺省）。
    Repeat = 0,
    /// `33071 CLAMP_TO_EDGE`。
    ClampToEdge = 1,
    /// `33648 MIRRORED_REPEAT`。
    MirroredRepeat = 2,
}

impl WrapAxis {
    /// glTF 枚举值 → 轴模式。未知值返回 `None`，由调用方按「未声明」处理。
    pub fn from_gltf(value: u32) -> Option<Self> {
        match value {
            10497 => Some(Self::Repeat),
            33071 => Some(Self::ClampToEdge),
            33648 => Some(Self::MirroredRepeat),
            _ => None,
        }
    }
}

/// 两个轴的模式打包成槽位值（`1..=9`）。
pub fn wrap_id(s: WrapAxis, t: WrapAxis) -> u8 {
    1 + 3 * s as u8 + t as u8
}

/// 槽位值拆回两个轴；`0`（未声明）或越界值返回 `None`。
pub fn wrap_split(id: u8) -> Option<(WrapAxis, WrapAxis)> {
    if !(1..=9).contains(&id) {
        return None;
    }
    let axis = |v: u8| match v {
        0 => WrapAxis::Repeat,
        1 => WrapAxis::ClampToEdge,
        _ => WrapAxis::MirroredRepeat,
    };
    let id = id - 1;
    Some((axis(id / 3), axis(id % 3)))
}

/// 逐槽位环绕模式表，下标即 `UV_SLOT_*`。全 `WRAP_UNDECLARED` = 旧资产零迁移。
pub type WrapSlots = [u8; crate::uv_transform::UV_SLOT_COUNT];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_ids_round_trip_and_fill_one_to_nine() {
        let all = [
            WrapAxis::Repeat,
            WrapAxis::ClampToEdge,
            WrapAxis::MirroredRepeat,
        ];
        let mut seen = std::collections::HashSet::new();
        for s in all {
            for t in all {
                let id = wrap_id(s, t);
                assert!((1..=9).contains(&id));
                assert_eq!(wrap_split(id), Some((s, t)));
                seen.insert(id);
            }
        }
        assert_eq!(seen.len(), 9, "九种组合必须各占一个值");
        assert_eq!(wrap_split(WRAP_UNDECLARED), None);
        assert_eq!(wrap_split(10), None);
    }

    #[test]
    fn gltf_enum_mapping_rejects_unknown() {
        assert_eq!(WrapAxis::from_gltf(10497), Some(WrapAxis::Repeat));
        assert_eq!(WrapAxis::from_gltf(33071), Some(WrapAxis::ClampToEdge));
        assert_eq!(WrapAxis::from_gltf(33648), Some(WrapAxis::MirroredRepeat));
        assert_eq!(
            WrapAxis::from_gltf(33069),
            None,
            "CLAMP_TO_BORDER 不是合法 glTF 值"
        );
    }
}
