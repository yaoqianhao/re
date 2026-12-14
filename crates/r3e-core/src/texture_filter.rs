//! glTF 逐贴图采样器的**过滤模式**（`samplers[].magFilter` / `minFilter`）。
//!
//! 与 [`crate::texture_wrap`] 同形状：挂在 `textureInfo.sampler → samplers[i]` 上，
//! 是逐贴图属性；这里按 `UV_SLOT_*` 槽位记，一个槽位一个 `u8`。
//!
//! 编码：
//! - `0` = **未声明**（贴图没有 `sampler`，或 sampler 没写这两个字段，或不是 glTF 路径）；
//! - `1..=12` = `1 + 6·mag + min`，其中 `mag` / `min` 是 [`MagFilter`] / [`MinFilter`]
//!   的判别值。
//!
//! 为什么「未声明」要单独占一个值：规范缺省是 `LINEAR` + `LINEAR_MIPMAP_LINEAR`，
//! 本仓历史采样器恰好就是这组参数，但**「没写」与「写了缺省」必须分开** ——
//! 只有资产确实声明了 filter，渲染层才允许切换采样器对象（`lod_max_clamp` 等），
//! 否则「旧资产逐像素一致」就成了靠跑一遍碰运气。

/// 未声明过滤模式的槽位值。
pub const FILTER_UNDECLARED: u8 = 0;

/// 规范缺省（也是本仓历史采样器参数）：`LINEAR` + `LINEAR_MIPMAP_LINEAR`。
pub const FILTER_DEFAULT: u8 =
    1 + 6 * MagFilter::Linear as u8 + MinFilter::LinearMipmapLinear as u8;

/// 放大过滤（`magFilter`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MagFilter {
    /// `9728 NEAREST`。
    Nearest = 0,
    /// `9729 LINEAR`（规范缺省）。
    Linear = 1,
}

/// 缩小过滤（`minFilter`）。判别值参与 [`filter_id`] 的编码，不要随意调换顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MinFilter {
    /// `9728 NEAREST`。
    Nearest = 0,
    /// `9729 LINEAR`。
    Linear = 1,
    /// `9984 NEAREST_MIPMAP_NEAREST`。
    NearestMipmapNearest = 2,
    /// `9985 LINEAR_MIPMAP_NEAREST`。
    LinearMipmapNearest = 3,
    /// `9986 NEAREST_MIPMAP_LINEAR`。
    NearestMipmapLinear = 4,
    /// `9987 LINEAR_MIPMAP_LINEAR`（规范缺省）。
    LinearMipmapLinear = 5,
}

impl MagFilter {
    /// glTF 枚举值 → 过滤方式。未知值返回 `None`，由调用方按「未声明」处理。
    pub fn from_gltf(value: u32) -> Option<Self> {
        match value {
            9728 => Some(Self::Nearest),
            9729 => Some(Self::Linear),
            _ => None,
        }
    }
}

impl MinFilter {
    /// glTF 枚举值 → 过滤方式。未知值返回 `None`，由调用方按「未声明」处理。
    pub fn from_gltf(value: u32) -> Option<Self> {
        match value {
            9728 => Some(Self::Nearest),
            9729 => Some(Self::Linear),
            9984 => Some(Self::NearestMipmapNearest),
            9985 => Some(Self::LinearMipmapNearest),
            9986 => Some(Self::NearestMipmapLinear),
            9987 => Some(Self::LinearMipmapLinear),
            _ => None,
        }
    }

    /// 该模式是否跨 mip 层采样。
    ///
    /// 这是 `lod_max_clamp` 的唯一判据：`false` 时必须把 LOD 钉在 0，
    /// 否则采样器仍然会采到 mip 级（`mipmap_filter` 只决定层间怎么插值，
    /// 不决定要不要跨层）。
    pub fn uses_mipmaps(self) -> bool {
        matches!(
            self,
            Self::NearestMipmapNearest
                | Self::LinearMipmapNearest
                | Self::NearestMipmapLinear
                | Self::LinearMipmapLinear
        )
    }

    /// 同一层内的纹素插值是否是最近邻（`min_filter = Nearest`）。
    pub fn nearest_within(self) -> bool {
        matches!(
            self,
            Self::Nearest | Self::NearestMipmapNearest | Self::NearestMipmapLinear
        )
    }

    /// 层间插值是否是最近邻（`mipmap_filter = Nearest`）。
    pub fn nearest_between_mips(self) -> bool {
        !matches!(self, Self::NearestMipmapLinear | Self::LinearMipmapLinear)
    }
}

/// 两个轴的模式打包成槽位值（`1..=12`）。
pub fn filter_id(mag: MagFilter, min: MinFilter) -> u8 {
    1 + 6 * mag as u8 + min as u8
}

/// 槽位值拆回 `(mag, min)`；`0`（未声明）或越界值返回 `None`。
pub fn filter_split(id: u8) -> Option<(MagFilter, MinFilter)> {
    if !(1..=12).contains(&id) {
        return None;
    }
    let id = id - 1;
    let mag = if id / 6 == 0 {
        MagFilter::Nearest
    } else {
        MagFilter::Linear
    };
    let min = match id % 6 {
        0 => MinFilter::Nearest,
        1 => MinFilter::Linear,
        2 => MinFilter::NearestMipmapNearest,
        3 => MinFilter::LinearMipmapNearest,
        4 => MinFilter::NearestMipmapLinear,
        _ => MinFilter::LinearMipmapLinear,
    };
    Some((mag, min))
}

/// 逐槽位过滤模式表，下标即 `UV_SLOT_*`。全 `FILTER_UNDECLARED` = 旧资产零迁移。
pub type FilterSlots = [u8; crate::uv_transform::UV_SLOT_COUNT];

#[cfg(test)]
mod tests {
    use super::*;

    /// 12 种组合各占一个值，且都能拆回去；`0` 与越界值不装任何组合。
    #[test]
    fn filter_ids_round_trip_and_fill_one_to_twelve() {
        let mags = [MagFilter::Nearest, MagFilter::Linear];
        let mins = [
            MinFilter::Nearest,
            MinFilter::Linear,
            MinFilter::NearestMipmapNearest,
            MinFilter::LinearMipmapNearest,
            MinFilter::NearestMipmapLinear,
            MinFilter::LinearMipmapLinear,
        ];
        let mut seen = std::collections::HashSet::new();
        for m in mags {
            for n in mins {
                let id = filter_id(m, n);
                assert!((1..=12).contains(&id), "编码越界：{id}");
                assert_eq!(filter_split(id), Some((m, n)));
                seen.insert(id);
            }
        }
        assert_eq!(seen.len(), 12, "十二种组合必须各占一个值");
        assert_eq!(filter_split(FILTER_UNDECLARED), None);
        assert_eq!(filter_split(13), None);
        assert_eq!(FILTER_DEFAULT, 12, "缺省是 Linear + LinearMipmapLinear");
    }

    /// glTF 枚举映射只认规范列出的值，未知值一律 `None`（由调用方按未声明处理）。
    #[test]
    fn gltf_enum_mapping_rejects_unknown() {
        assert_eq!(MagFilter::from_gltf(9728), Some(MagFilter::Nearest));
        assert_eq!(MagFilter::from_gltf(9729), Some(MagFilter::Linear));
        assert_eq!(MagFilter::from_gltf(9987), None, "min 的枚举不能当 mag 用");

        assert_eq!(MinFilter::from_gltf(9728), Some(MinFilter::Nearest));
        assert_eq!(MinFilter::from_gltf(9729), Some(MinFilter::Linear));
        assert_eq!(
            MinFilter::from_gltf(9984),
            Some(MinFilter::NearestMipmapNearest)
        );
        assert_eq!(
            MinFilter::from_gltf(9985),
            Some(MinFilter::LinearMipmapNearest)
        );
        assert_eq!(
            MinFilter::from_gltf(9986),
            Some(MinFilter::NearestMipmapLinear)
        );
        assert_eq!(
            MinFilter::from_gltf(9987),
            Some(MinFilter::LinearMipmapLinear)
        );
        assert_eq!(MinFilter::from_gltf(9988), None);
        assert_eq!(
            MinFilter::from_gltf(10497),
            None,
            "wrap 的枚举不能当 filter 用"
        );
    }

    /// mip 与「层内/层间是否最近邻」三个派生量：只有 `*_MIPMAP_*` 才跨层。
    #[test]
    fn min_filter_mip_and_nearest_semantics() {
        let table = [
            (MinFilter::Nearest, false, true, true),
            (MinFilter::Linear, false, false, true),
            (MinFilter::NearestMipmapNearest, true, true, true),
            (MinFilter::LinearMipmapNearest, true, false, true),
            (MinFilter::NearestMipmapLinear, true, true, false),
            (MinFilter::LinearMipmapLinear, true, false, false),
        ];
        for (min, mips, near_within, near_between) in table {
            assert_eq!(min.uses_mipmaps(), mips, "{min:?} 的跨层语义");
            assert_eq!(min.nearest_within(), near_within, "{min:?} 的层内语义");
            assert_eq!(
                min.nearest_between_mips(),
                near_between,
                "{min:?} 的层间语义"
            );
        }
    }
}
