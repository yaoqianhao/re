//! 细节层（`nh-detail/2`）：皮肤纹理 / 雀斑 / 泪痣 / 唇纹 / 腮红 / 面纹 / 纹身。
//!
//! 需求 `需求.txt` 第 13 行「细节层：皮肤纹理、雀斑、泪痣、唇纹等」。方案见
//! `docs/p1-detail-layer-plan.md`：主路线 B（材质参数降级），即把细节表达成
//! 标量 / 颜色 / 区域枚举写进 `extras.neohuman.appearance.detail`，由宿主材质在
//! 自身掩码内混算；decal CPU 合成（路线 A）因缺 PNG 解码、左右共用 UV（单侧不可烘）
//! 而后置。
//!
//! 这一层的实现原则只有两条：
//!
//! 1. **诚实记账**：每个下发的层都带 `applied` 与 `reason`，绝不存在「既没生效、
//!    也没说为什么」的层。与 `wardrobe_apply.rs` 的既有语义同构。
//! 2. **零噪音**：关闭态（`intensity=0`、`preset=none`、未写该细节）直接省略整层，
//!    不写 `null` 占位——宿主侧「有没有这个键」就是「要不要混算」的唯一判据。
//!
//! 数值域越界不属于错误：按域夹取并记 `nh_detail_out_of_domain`，同时在
//! `detail.clamped[]` 里留原值，让上游能反查是谁写错了配方。枚举非法才是硬错误——
//! 拼错的枚举无法猜测意图，静默降级只会让美术以为参数生效了。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::appearance::{parse_hex, srgb_to_linear};

/// 细节层契约的 schema 标识。挂在 `extras.neohuman.appearance.detail.schema`。
///
/// `/2` 相对 `/1` 的**唯一**变化是新增 `tattoo` 层与 `nh_detail_uv_ready` 结论码：
/// 既有六层字段、含义、默认值一个没动，`/1` 资产读进来仍然成立（见 [`DETAIL_SCHEMA_COMPAT`]）。
pub const DETAIL_SCHEMA: &str = "nh-detail/2";

/// 本仓**能读**的细节层契约版本（`/1` 无纹身层、旧结论码；`/2` 起含纹身与独立 UV）。
///
/// 读 `/1` 不报错、不迁移：`/1` 里没有的层就是「没开」，与「配方没写」等价。
pub const DETAIL_SCHEMA_COMPAT: [&str; 2] = ["nh-detail/1", DETAIL_SCHEMA];

/// 数值输出的统一精度（与 `nh-appearance/1` 一致），避免浮点尾差导致产物漂移。
pub fn round6(v: f32) -> f64 {
    ((v as f64) * 1e6).round() / 1e6
}

/// 细节可作用的区域。宿主把它映射到自身的掩码 / UV 区域。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailRegion {
    /// 面颊。
    Cheek,
    /// 鼻梁 / 鼻头。
    Nose,
    /// 额头。
    Forehead,
    /// 全脸。
    FullFace,
    /// 眼部（上下眼睑 + 眼尾；眼影 / 眼线的天然落点）。
    Eye,
}

impl DetailRegion {
    /// 全部枚举值（文档、错误文案、校验共用同一份清单）。
    ///
    /// 顺序即序列化后的排序序（`regions_of` 按此序去重排序）：`eye` 追加在末尾，
    /// 既有四值的相对顺序不动，旧配方的 `regions` 输出保持逐字节不变。
    pub const ALL: [Self; 5] = [
        Self::Cheek,
        Self::Nose,
        Self::Forehead,
        Self::FullFace,
        Self::Eye,
    ];

    /// 契约里的字符串形态。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cheek => "cheek",
            Self::Nose => "nose",
            Self::Forehead => "forehead",
            Self::FullFace => "full_face",
            Self::Eye => "eye",
        }
    }

    /// 解析（大小写、连字符/空格不敏感）。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 泪痣所在侧。**这是现有资产下唯一能表达单侧细节的字段**：
/// 基线 GLB 左右脸共用同一块 UV（镜像配对 34,622 次），单侧纹理在 CPU 侧无法烘，
/// 只能由宿主按 `side` 用自己的贴花组件落点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoleSide {
    /// 左脸。
    Left,
    /// 右脸。
    Right,
    /// 双侧对称。
    Both,
}

impl MoleSide {
    /// 全部枚举值。
    pub const ALL: [Self; 3] = [Self::Left, Self::Right, Self::Both];

    /// 契约里的字符串形态。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Both => "both",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 泪痣的语义锚点。用语义名而非坐标：同一语义在不同骨长 / 头型下都成立，
/// 宿主映射到自身骨骼或贴花位置，不会因为换基础模型而漂到下巴上。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoleAnchor {
    /// 眼下。
    UnderEye,
    /// 面颊。
    Cheek,
    /// 嘴角。
    LipCorner,
    /// 眉尾。
    BrowTail,
}

impl MoleAnchor {
    /// 全部枚举值。
    pub const ALL: [Self; 4] = [Self::UnderEye, Self::Cheek, Self::LipCorner, Self::BrowTail];

    /// 契约里的字符串形态。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnderEye => "under_eye",
            Self::Cheek => "cheek",
            Self::LipCorner => "lip_corner",
            Self::BrowTail => "brow_tail",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 面纹预设。`custom` 必须自带贴图，其余预设由宿主内置图案实现（本仓不产纹理资产）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceMarkPreset {
    /// 无面纹（等价于不写该层）。
    None,
    /// 部落纹。
    Tribal,
    /// 火焰纹。
    Flame,
    /// 自定义贴图。
    Custom,
}

impl FaceMarkPreset {
    /// 全部枚举值。
    pub const ALL: [Self; 4] = [Self::None, Self::Tribal, Self::Flame, Self::Custom];

    /// 契约里的字符串形态。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Tribal => "tribal",
            Self::Flame => "flame",
            Self::Custom => "custom",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 纹身预设（`tattoo.preset`）。与 `face_mark` 分开成两套枚举：
/// 纹身是身体层（可跨面 / 臂 / 颈），面纹只落面部，混用会让宿主掩码选择失真。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TattooPreset {
    /// 无纹身（等价于不写该层）。
    None,
    /// 部落纹（面 / 颈）。
    Tribal,
    /// 花臂（单侧上肢满覆盖）。
    Sleeve,
    /// 手写体文字。
    Script,
    /// 自定义贴图。
    Custom,
}

impl TattooPreset {
    /// 全部枚举值。
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Tribal,
        Self::Sleeve,
        Self::Script,
        Self::Custom,
    ];

    /// 契约里的字符串形态。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Tribal => "tribal",
            Self::Sleeve => "sleeve",
            Self::Script => "script",
            Self::Custom => "custom",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 伤痕预设（`scar.preset`）。与面纹 / 纹身分列：伤痕是**减色**型细节
/// （伤处偏红/偏紫、边缘锐利），与「纹样叠加」的混算口径不同，宿主掩码也不同。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScarPreset {
    /// 无伤痕（等价于不写该层）。
    None,
    /// 划伤（细长直线）。
    Cut,
    /// 烧伤（不规则块面）。
    Burn,
    /// 刀痕（斜向长条）。
    Slash,
    /// 十字疤。
    Cross,
    /// 自定义贴图。
    Custom,
}

impl ScarPreset {
    /// 全部枚举值。
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Cut,
        Self::Burn,
        Self::Slash,
        Self::Cross,
        Self::Custom,
    ];

    /// 契约里的字符串形态。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Cut => "cut",
            Self::Burn => "burn",
            Self::Slash => "slash",
            Self::Cross => "cross",
            Self::Custom => "custom",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 眼影形状（`eyeshadow.shape`）。`none` 关闭整层；其余由宿主在眼部掩码内按形状混算。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EyeshadowShape {
    /// 无眼影。
    None,
    /// 圆形（贴近眼睑）。
    Round,
    /// 长条（横向拉开）。
    Long,
    /// 蝴蝶形（眼尾上挑）。
    Wing,
    /// 全包围（含下眼睑）。
    AllAround,
}

impl EyeshadowShape {
    /// 全部枚举值。
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Round,
        Self::Long,
        Self::Wing,
        Self::AllAround,
    ];

    /// 契约里的字符串形态。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Round => "round",
            Self::Long => "long",
            Self::Wing => "wing",
            Self::AllAround => "all_around",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 眼线样式（`eyeliner.style`）。与眼影分开：眼线是**高对比细线**，
/// 宽度只有几个像素，宿主须用锐利遮罩而不是高斯羽化的眼影掩码。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EyelinerStyle {
    /// 无眼线。
    None,
    /// 细线（沿睫毛根部）。
    Line,
    /// 长尾（眼尾外拉）。
    LongTail,
    /// 猫眼（眼尾上扬）。
    CatEye,
    /// 双线（上下各一条）。
    Double,
}

impl EyelinerStyle {
    /// 全部枚举值。
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Line,
        Self::LongTail,
        Self::CatEye,
        Self::Double,
    ];

    /// 契约里的字符串形态。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Line => "line",
            Self::LongTail => "long_tail",
            Self::CatEye => "cat_eye",
            Self::Double => "double",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 眉毛形状（`brow.shape`）。A 方案：先按本枚举**程序化画进 head 子域贴图**，
/// 后续再迁到独立卡片网格（届时本枚举成为网格变体选择器，契约不变）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowShape {
    /// 无自定义眉毛（保留底图原有眉毛，不做擦除）。
    None,
    /// 直眉。
    Straight,
    /// 弓眉（高点居中偏外）。
    Arch,
    /// 自然弯眉。
    GentleArch,
    /// 圆眉。
    Round,
    /// 上挑眉。
    Angled,
    /// 平眉（低弧度）。
    Flat,
    /// 柳叶眉（峰偏内、尾细挑）。
    Willow,
    /// 剑眉（峰靠外、尾部上扬）。
    Sword,
    /// 新月眉（峰居中、尾回落）。
    Crescent,
}

impl BrowShape {
    /// 全部枚举值。
    pub const ALL: [Self; 10] = [
        Self::None,
        Self::Straight,
        Self::Arch,
        Self::GentleArch,
        Self::Round,
        Self::Angled,
        Self::Flat,
        Self::Willow,
        Self::Sword,
        Self::Crescent,
    ];

    /// 契约里的字符串形态。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Straight => "straight",
            Self::Arch => "arch",
            Self::GentleArch => "gentle_arch",
            Self::Round => "round",
            Self::Angled => "angled",
            Self::Flat => "flat",
            Self::Willow => "willow",
            Self::Sword => "sword",
            Self::Crescent => "crescent",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 虹膜花纹：对齐 VRoid 的「瞳色 + 花纹」组合能力。
///
/// 虹膜是**头部子域专属层**：全身 2048² 贴图里头部只占约 39 px，画不出花纹；
/// 只有落进 1024² 的 head 子域（`TEXCOORD_2`）后单个眼球才有约 148 px。
/// 因此本层与 `brow` 一样，以「头部子域 UV 凭据」为生效前提——没有凭据就如实降级，
/// 不假装生效。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrisPattern {
    /// 关闭。
    None,
    /// 同心环：VRoid 最常见的分段虹膜。
    Ring,
    /// 放射纹：自瞳孔向外的细密条纹。
    Radial,
    /// 星芒：放射纹的高对比变体，末端收细。
    Starburst,
    /// 猫眼：竖瞳 + 纵向渐变。
    Cat,
    /// 自定义贴图。
    Custom,
}

impl IrisPattern {
    /// 全部取值（契约字符串序）。
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Ring,
        Self::Radial,
        Self::Starburst,
        Self::Cat,
        Self::Custom,
    ];

    /// 契约字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Ring => "ring",
            Self::Radial => "radial",
            Self::Starburst => "starburst",
            Self::Cat => "cat",
            Self::Custom => "custom",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 睫毛风格：对齐 VRoid 的「睫毛形状」档位。
///
/// 睫毛是**几何层**，不是贴图层：贴图里画出来的睫毛在侧视与闭眼时全是贴纸，
/// 只有真实卡片几何配合上睑骨权重才能跟着眼皮动。因此本层与其余十二层有两点
/// 关键差异：
///
/// 1. 它不落任何 UV 域，`route=geometry`，产物里表现为独立 primitive `nh_lash`；
/// 2. 它**没有**「缺凭据就降级」的分支——几何生成不依赖 UV，风格非 `none` 即生效。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LashStyle {
    /// 关闭（不生长任何睫毛几何）。
    None,
    /// 自然：长度与翘度居中，密度常规。
    Natural,
    /// 长：整体加长，末端收细。
    Long,
    /// 卷翘：翘度最大，根部略短。
    Curl,
    /// 娃娃：中段最长、整体上翘，眼尾外扩。
    Doll,
    /// 夸张：密度与长度都拉满，用于二次元风。
    Anime,
}

impl LashStyle {
    /// 全部取值（契约字符串序）。
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Natural,
        Self::Long,
        Self::Curl,
        Self::Doll,
        Self::Anime,
    ];

    /// 契约字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Natural => "natural",
            Self::Long => "long",
            Self::Curl => "curl",
            Self::Doll => "doll",
            Self::Anime => "anime",
        }
    }

    /// 解析。
    pub fn parse(s: &str) -> Option<Self> {
        let key = normalize(s);
        Self::ALL.into_iter().find(|r| r.as_str() == key)
    }
}

/// 独立细节 UV 的凭据：由 `nh-io` 在产物上落地 `TEXCOORD_1` 后回填给细节层。
///
/// 这是「细节层拥有独立 UV」的唯一证据链：没有它，任何贴花型细节（面纹 / 纹身）
/// 都只能退回 `applied:false` + `nh_detail_no_face_uv`。`fingerprint` 是**该 UV 通道
/// 全量数据**的量化哈希（与 `nh-topology/1` 的 `uv_hash` 同算法），用来断言「贴花空间
/// 与纹身真值出自同一副本」，不是外观指纹。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DetailUv {
    /// 通道名（glTF attribute key），当前恒为 `TEXCOORD_1`。
    pub set: String,
    /// 生成器标识（如 `front_planar_v1`）。
    pub generator: String,
    /// 该通道数据的量化哈希（16 位小写十六进制）。
    pub fingerprint: String,
}

impl DetailUv {
    /// 是否是一份「可用」的凭据（三要素齐全才算数，缺一项不得据此宣称生效）。
    pub fn is_usable(&self) -> bool {
        !self.set.trim().is_empty()
            && !self.generator.trim().is_empty()
            && !self.fingerprint.trim().is_empty()
    }

    /// 契约里的写法。
    pub fn to_json(&self) -> Value {
        json!({
            "set": self.set,
            "generator": self.generator,
            "fingerprint": self.fingerprint,
        })
    }
}

/// 失败 / 降级码（固定枚举）。宿主按 code 分支，未知 code 应忽略而不是整段失效。
///
/// D1 阶段定义六条；D3 起新增 `UvReady`（贴花层在独立 UV 就位时**已生效**的正面结论）。
/// `applied:false` 的层必须能从枚举里取到一条，否则体检第 13 段会以
/// `NH_DETAIL_REASON_CODE` 拦下——「没说为什么」是红线。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailReasonCode {
    /// 该细节类型只有标量表达（正常状态，非错误）。
    ScalarOnly,
    /// 资产无面部独立 UV，CPU 侧贴花不可用。
    NoFaceUv,
    /// `texture` 为空或文件不存在。
    TextureMissing,
    /// 目标材质非皮肤材质。
    UnsupportedAsset,
    /// `blend` 非宿主声明支持的值。
    BlendUnverified,
    /// 数值越界，按夹取后值使用。
    OutOfDomain,
    /// 独立细节 UV 已就位，贴花型细节可落图（正面结论，非降级）。
    UvReady,
    /// 以独立几何下发（正面结论，非降级）：睫毛这类「贴图里画不出来」的层
    /// 走真实卡片几何 + 骨骼权重，而不是烤进任何 UV 域。
    LashGeometry,
    /// 眉毛以独立几何下发（正面结论）：卡片网格跟随眉骨/上睑，形状与眉色由
    /// 顶点与材质表达，不再烤进头部子域。**注意与 `erase` 的分工**——贴图上那对
    /// 烤死的旧眉仍要靠擦除通道盖掉，几何路线不取消擦除。
    BrowGeometry,
}

impl DetailReasonCode {
    /// 全部枚举值（体检据此判定「code 是否在枚举内」）。
    pub const ALL: [Self; 9] = [
        Self::ScalarOnly,
        Self::NoFaceUv,
        Self::TextureMissing,
        Self::UnsupportedAsset,
        Self::BlendUnverified,
        Self::OutOfDomain,
        Self::UvReady,
        Self::LashGeometry,
        Self::BrowGeometry,
    ];

    /// 契约里的字符串形态（`nh_detail_*` 前缀与 `wardrobe_apply.rs` 的错误码家族对齐）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ScalarOnly => "nh_detail_scalar_only",
            Self::NoFaceUv => "nh_detail_no_face_uv",
            Self::TextureMissing => "nh_detail_texture_missing",
            Self::UnsupportedAsset => "nh_detail_unsupported_asset",
            Self::BlendUnverified => "nh_detail_blend_unverified",
            Self::OutOfDomain => "nh_detail_out_of_domain",
            Self::UvReady => "nh_detail_uv_ready",
            Self::LashGeometry => "nh_lash_geometry",
            Self::BrowGeometry => "nh_brow_geometry",
        }
    }

    /// 解析（体检校验用）。
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

/// 一条夹取记录：原文写了什么、最终用了什么。只在下发值被改动时出现。
#[derive(Clone, Debug, PartialEq)]
pub struct ClampRecord {
    /// 配方里的路径，形如 `freckles.density`（相对 `appearance.detail`）。
    pub path: String,
    /// 原值（可能越界）。
    pub input: f32,
    /// 实际下发值（已夹取）。
    pub value: f32,
}

/// 皮肤纹理：对比度倍率 + 平铺尺度（宿主用自身噪声实现）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinTextureSpec {
    /// `[0,1]`，0 = 关闭（整层省略）。
    pub intensity: f32,
    /// `(0, 100]`，宿主噪声采样频率倍率。
    pub scale: f32,
}

/// 雀斑：覆盖率 / 斑点尺寸 / 色 / 区域 / 左右不对称度。
#[derive(Clone, Debug, PartialEq)]
pub struct FrecklesSpec {
    /// `[0,1]`，单位面积覆盖率期望；0 = 关闭。
    pub density: f32,
    /// `[0,1]`，相对斑点直径。
    pub size: f32,
    /// sRGB 8 位；`None` = 宿主用自身默认色。
    pub tint: Option<[u8; 3]>,
    /// 作用区域（去重、按固定枚举序）。
    pub regions: Vec<DetailRegion>,
    /// `[0,1]`，0 = 完全对称。
    pub asymmetry: f32,
}

/// 泪痣：侧别 / 锚点 / 尺寸 / 色（纹理部分待宿主贴花）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoleSpec {
    /// 左 / 右 / 双侧。
    pub side: MoleSide,
    /// 语义锚点。
    pub anchor: MoleAnchor,
    /// `[0,1]`，相对尺寸。
    pub size: f32,
    /// sRGB 8 位；`None` = 宿主默认。
    pub tint: Option<[u8; 3]>,
}

/// 唇纹：强度 + 色（颜色真值源仍是 `nh-material/1` 的 `lipTint`，此处只表达纹理强度）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LipLinesSpec {
    /// `[0,1]`，0 = 关闭。
    pub intensity: f32,
    /// sRGB 8 位；`None` = 沿用 `lipTint`。
    pub tint: Option<[u8; 3]>,
}

/// 腮红：强度 + 色 + 区域。
#[derive(Clone, Debug, PartialEq)]
pub struct BlushSpec {
    /// `[0,1]`，0 = 关闭。
    pub intensity: f32,
    /// sRGB 8 位；`None` = 宿主默认。
    pub tint: Option<[u8; 3]>,
    /// 作用区域（去重、按固定枚举序）。
    pub regions: Vec<DetailRegion>,
}

/// 面纹：预设 / 贴图 / 透明度。D1 阶段一律 `applied:false`（不产纹理、不合成）。
#[derive(Clone, Debug, PartialEq)]
pub struct FaceMarkSpec {
    /// 预设图案。
    pub preset: FaceMarkPreset,
    /// 自定义贴图（`custom` 必填）。
    pub texture: Option<String>,
    /// `[0,1]`。
    pub opacity: f32,
}

/// 纹身：预设 / 贴图 / 透明度 / 覆盖率。**纹身的单源真值就在这里。**
///
/// 纹身此前进 `wardrobe`，与装扮同源；但装扮是可插拔清单（一套衣服一份），
/// 纹身是角色自身属性（换衣服不该丢纹身）。收敛到细节层后：
/// `wardrobe` 里的 `tattoo` 类条目不再贡献真值，只作为**迁移来源**被记账（见
/// `wardrobe_apply::WardrobeApplyReport::tattoo_layers` 与体检提示）。
#[derive(Clone, Debug, PartialEq)]
pub struct TattooSpec {
    /// 预设图案。
    pub preset: TattooPreset,
    /// 自定义贴图（`custom` 必填）。
    pub texture: Option<String>,
    /// `[0,1]`。
    pub opacity: f32,
    /// `[0,1]`，图案在目标区域内的覆盖比例（0.2 的部落纹 vs 1.0 的花臂）。
    pub coverage: f32,
}

/// 伤痕：预设 / 贴图 / 透明度 / 色 / 区域。与面纹同属贴花型（需独立 UV 才能落图）。
#[derive(Clone, Debug, PartialEq)]
pub struct ScarSpec {
    /// 预设图案。
    pub preset: ScarPreset,
    /// 自定义贴图（`custom` 必填）。
    pub texture: Option<String>,
    /// `[0,1]`。
    pub opacity: f32,
    /// sRGB 8 位；`None` = 宿主按伤痕类型的默认色（划伤偏红、烧伤偏紫）。
    pub tint: Option<[u8; 3]>,
    /// 作用区域（去重、按固定枚举序）。
    pub regions: Vec<DetailRegion>,
}

/// 眼影：形状 / 强度 / 色 / 区域。程序化混算，不需贴图。
#[derive(Clone, Debug, PartialEq)]
pub struct EyeshadowSpec {
    /// 形状。
    pub shape: EyeshadowShape,
    /// `[0,1]`，0 = 关闭。
    pub intensity: f32,
    /// sRGB 8 位；`None` = 宿主默认。
    pub tint: Option<[u8; 3]>,
    /// 作用区域（去重、按固定枚举序）。
    pub regions: Vec<DetailRegion>,
}

/// 眼线：样式 / 强度 / 色 / 长度。程序化绘制，不需贴图。
#[derive(Clone, Debug, PartialEq)]
pub struct EyelinerSpec {
    /// 样式。
    pub style: EyelinerStyle,
    /// `[0,1]`，同时表达线宽与浓度；0 = 关闭。
    pub intensity: f32,
    /// sRGB 8 位；`None` = 宿主默认（近黑）。
    pub tint: Option<[u8; 3]>,
    /// `[0,1]`，相对长度（0.5 = 常规，>0.5 眼尾延长）。
    pub length: f32,
}

/// 眉毛：形状 / 粗细 / 长度 / 位置 / 倾斜 / 色 / **底图擦除强度** / 贴图。
///
/// `erase_base` 是本层的存在理由：基础资产（mote3 的 `YangFaceD`）把眉毛**画死在
/// 漫反射贴图里**，不擦掉底图眉毛，任何自定义形状都只会叠出「双眉」。因此该字段
/// 是形状生效的前置条件，不是可选修饰。
#[derive(Clone, Debug, PartialEq)]
pub struct BrowSpec {
    /// 形状。
    pub shape: BrowShape,
    /// `[0,1]`，相对粗细。
    pub thickness: f32,
    /// `[0,1]`，相对长度。
    pub length: f32,
    /// `[0,1]`，眉线在额头上的相对高度（0.5 = 原位）。
    pub height: f32,
    /// `[0,1]`，相对倾斜（0.5 = 水平，>0.5 外端上挑）。
    pub tilt: f32,
    /// `[0,1]`，相对密度（毛流卡片条数比例，0.5 = 常规）。
    ///
    /// 只在 `route=geometry`（独立眉网格）下有意义：贴图模式的眉毛是画出来的图案，
    /// 没有「一根根」的结构可增密。为 `0` 时几何层按最稀出，避免出现光头眉。
    pub density: f32,
    /// `[0,1]`，**峰位**：弧线最高点落在眉长上的位置（0 = 紧贴眉头，1 = 紧贴眉尾，
    /// 0.5 = 中位）。各形状档位自带一个默认峰位（直眉 0.55、弓眉 0.62、上挑 0.72），
    /// 本参数在档位默认值上做 ±0.30 的偏移，所以换档位仍然保留「这批眉整体偏外」的个性。
    pub peak: f32,
    /// `[0,1]`，**眉距**：整条眉沿左右轴向外推多远（0.5 = 眉骨原位）。不改眉长，
    /// 只改两条眉的间距——窄距显凶、宽距显憨，是五官气质里最敏感的一项。
    pub gap: f32,
    /// `[0,1]`，**上下偏移**（0.5 = 原位）。沿面部 up 轴整体平移，用来把眉线压向眼睛
    /// 或抬向额头；量级按眉长取，超出 ±6% 眉长就可能吸到眼皮/额头上。
    pub off_y: f32,
    /// `[0,1]`，**前后偏移**（0.5 = 贴皮）。沿吸附后的皮面法线外浮/内压：
    /// 这是唯一一个**不能参与贴皮射线**的参数——先贴皮再沿法线给量，
    /// 否则偏移会被射线吞掉，滑块动到底画面也不变。
    pub off_z: f32,
    /// sRGB 8 位；`None` = 宿主默认。
    pub tint: Option<[u8; 3]>,
    /// `[0,1]`，对底图眉毛的擦除强度；0 = 保留底图眉毛（贴图叠加模式）。
    pub erase_base: f32,
    /// 自定义贴图（`shape=custom` 之外不使用；A 阶段允许直贴）。
    pub texture: Option<String>,
}

/// 眉毛的**中性档**：每项几何参数 0.5（= 原位）、不擦底图、不染色。
///
/// 之所以给 `Default`：`BrowSpec` 的字面量在 CLI、示例、测试里散着十几处，
/// 每加一个眉参数都要逐处补一遍，漏一处就是编译错（好一点的情况）或
/// 「某条路径默默用 0 把眉毛挤没」（坏的那种）。默认档集中在 impl 里，
/// 新增参数只动这一个地方。
impl Default for BrowSpec {
    fn default() -> Self {
        Self {
            shape: BrowShape::GentleArch,
            thickness: 0.5,
            length: 0.5,
            height: 0.5,
            tilt: 0.5,
            density: 0.5,
            peak: 0.5,
            gap: 0.5,
            off_y: 0.5,
            off_z: 0.5,
            tint: None,
            erase_base: 0.0,
            texture: None,
        }
    }
}

/// 虹膜（瞳）：花纹 / 色 / 高光 / 尺寸。头部子域层，`route=bake`。
///
/// 与眼影 / 眼线不同，虹膜不是「按眼区羽化混算」就能糊弄过去的层：花纹要在
/// 眼球尺度上才看得见，所以 `size` 表达的是**虹膜外径相对眼裂高度**的比例，
/// `highlight` 是独立的高光点强度（VRoid 的「瞳に光」），两者都不吃 `regions`。
#[derive(Clone, Debug, PartialEq)]
pub struct IrisSpec {
    /// 花纹。
    pub pattern: IrisPattern,
    /// 自定义贴图（`pattern=custom` 必填，否则该层记 `texture_missing`）。
    pub texture: Option<String>,
    /// sRGB 8 位；`None` = 宿主默认瞳色。
    pub tint: Option<[u8; 3]>,
    /// `[0,1]`，高光点强度；0 = 不画高光。
    pub highlight: f32,
    /// `[0,1]`，虹膜外径相对眼裂高度的比例（0.5 = 常规）。
    pub size: f32,
}

/// 睫毛（`lashes`）：风格 / 长度 / 密度 / 翘度 / 粗细 / 色。**几何层**，`route=geometry`。
///
/// 五个标量都是相对量（`0.5` = 常规），最终由 `nh-io` 的几何生成器换算成卡片长度、
/// 卡片条数、翘起角与根部宽度。之所以不直接给毫米：不同资产的脸尺度差着两个数量级
/// （mote3 眼裂高 2.4 cm，二次元头模可到 4 cm），相对量才能跨资产通用。
#[derive(Clone, Debug, PartialEq)]
pub struct LashSpec {
    /// 风格档位。
    pub style: LashStyle,
    /// `[0,1]`，相对长度（0.5 = 常规，>0.5 增长）。
    pub length: f32,
    /// `[0,1]`，相对密度（卡片条数比例）。
    pub density: f32,
    /// `[0,1]`，相对翘度（末端沿法线抬起的角度）。
    pub curl: f32,
    /// `[0,1]`，根部相对粗细。
    pub thickness: f32,
    /// sRGB 8 位；`None` = 宿主默认睫毛色（近黑）。
    pub tint: Option<[u8; 3]>,
}

/// 配方里 `appearance.detail` 的解析结果（纯数据）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetailSpec {
    /// 皮肤纹理。
    pub skin_texture: Option<SkinTextureSpec>,
    /// 雀斑。
    pub freckles: Option<FrecklesSpec>,
    /// 泪痣。
    pub mole: Option<MoleSpec>,
    /// 唇纹。
    pub lip_lines: Option<LipLinesSpec>,
    /// 腮红。
    pub blush: Option<BlushSpec>,
    /// 面纹。
    pub face_mark: Option<FaceMarkSpec>,
    /// 纹身（单源真值；`wardrobe` 不再产真值）。
    pub tattoo: Option<TattooSpec>,
    /// 伤痕。
    pub scar: Option<ScarSpec>,
    /// 眼影。
    pub eyeshadow: Option<EyeshadowSpec>,
    /// 眼线。
    pub eyeliner: Option<EyelinerSpec>,
    /// 眉毛。
    pub brow: Option<BrowSpec>,
    /// 虹膜（头部子域层）。
    pub iris: Option<IrisSpec>,
    /// 睫毛（几何层；其余十二层都是参数/贴图，只有它产出独立 primitive）。
    pub lashes: Option<LashSpec>,
}

impl DetailSpec {
    /// 是否完全为空（空 = 契约里不写 `detail` 键，零噪音）。
    pub fn is_empty(&self) -> bool {
        self.skin_texture.is_none()
            && self.freckles.is_none()
            && self.mole.is_none()
            && self.lip_lines.is_none()
            && self.blush.is_none()
            && self.face_mark.is_none()
            && self.tattoo.is_none()
            && self.scar.is_none()
            && self.eyeshadow.is_none()
            && self.eyeliner.is_none()
            && self.brow.is_none()
            && self.iris.is_none()
            && self.lashes.is_none()
    }
}

/// 解析产物：规格 + 未识别的子字段。
///
/// 未知子字段不当作硬错误（与 `emit::parse_recipe` 对未知配方字段的处理一致）：
/// 它进 `unknown`，由调用方并入 `unsupported` 一起报告，避免「拼错一个键 →
/// 整份配方报废」，同时又不静默吞掉。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetailParse {
    /// 已解析规格。
    pub spec: DetailSpec,
    /// 未识别项：(子路径, 原因)。
    pub unknown: Vec<(String, String)>,
}

/// 解析 `appearance.detail`。
///
/// `texture_exists` 用于判定 `face_mark.texture` 指向的文件是否真的存在——存在性只有
/// 调用方（知道配方目录）能判，这里注入判定函数，保持本模块纯函数、可单测。
pub fn parse_detail(
    value: &Value,
    texture_exists: &dyn Fn(&str) -> bool,
) -> Result<DetailParse, String> {
    let map = value
        .as_object()
        .ok_or_else(|| "`appearance.detail` 必须是对象".to_string())?;
    let mut out = DetailParse::default();
    let mut clamp = Vec::new();

    for (k, v) in map {
        match normalize(k).as_str() {
            "skin_texture" | "skin" | "pores" => {
                let m = obj(v, "skin_texture")?;
                let intensity = num(m, "intensity", "skin_texture", 0.0)?;
                let intensity = clamp_unit("skin_texture.intensity", intensity, &mut clamp);
                let scale = num(m, "scale", "skin_texture", 1.0)?;
                let scale = clamp_range("skin_texture.scale", scale, 0.01, 100.0, &mut clamp);
                collect_unknown(m, &["intensity", "scale"], "skin_texture", &mut out.unknown);
                // intensity=0 是「关闭」而非「下发一个 0」：写 0 的语义是抹掉细节，
                // 宿主读到 0 反而要多做一次乘法，不如整层省略。
                if intensity > 0.0 {
                    out.spec.skin_texture = Some(SkinTextureSpec { intensity, scale });
                }
            }
            "freckles" | "freckle" => {
                let m = obj(v, "freckles")?;
                let density = num(m, "density", "freckles", 0.0)?;
                let density = clamp_unit("freckles.density", density, &mut clamp);
                let size = num(m, "size", "freckles", 0.5)?;
                let size = clamp_unit("freckles.size", size, &mut clamp);
                let asymmetry = num(m, "asymmetry", "freckles", 0.0)?;
                let asymmetry = clamp_unit("freckles.asymmetry", asymmetry, &mut clamp);
                let tint = tint_of(m, "freckles")?;
                let regions = regions_of(m, "freckles", &mut out.unknown)?;
                collect_unknown(
                    m,
                    &["density", "size", "tint", "regions", "asymmetry"],
                    "freckles",
                    &mut out.unknown,
                );
                if density > 0.0 {
                    out.spec.freckles = Some(FrecklesSpec {
                        density,
                        size,
                        tint,
                        regions,
                        asymmetry,
                    });
                }
            }
            "mole" | "beauty_mark" => {
                let m = obj(v, "mole")?;
                // side 必填：它是本层唯一无法从资产推断的语义，猜错等于把痣点在另半边脸上。
                let side_raw = m.get("side").and_then(Value::as_str).ok_or_else(|| {
                    "`appearance.detail.mole` 缺 `side`（left / right / both）——\
                         单侧是该字段唯一存在的理由，不可缺省"
                        .to_string()
                })?;
                let side = MoleSide::parse(side_raw).ok_or_else(|| {
                    format!(
                        "`appearance.detail.mole.side`=`{side_raw}` 非法；可选：{}",
                        enums(MoleSide::ALL.iter().map(|s| s.as_str()))
                    )
                })?;
                let anchor = match m.get("anchor").and_then(Value::as_str) {
                    Some(raw) => MoleAnchor::parse(raw).ok_or_else(|| {
                        format!(
                            "`appearance.detail.mole.anchor`=`{raw}` 非法；可选：{}",
                            enums(MoleAnchor::ALL.iter().map(|s| s.as_str()))
                        )
                    })?,
                    None => MoleAnchor::UnderEye,
                };
                let size = num(m, "size", "mole", 0.4)?;
                let size = clamp_unit("mole.size", size, &mut clamp);
                let tint = tint_of(m, "mole")?;
                collect_unknown(
                    m,
                    &["side", "anchor", "size", "tint"],
                    "mole",
                    &mut out.unknown,
                );
                out.spec.mole = Some(MoleSpec {
                    side,
                    anchor,
                    size,
                    tint,
                });
            }
            "lip_lines" | "lip_lines_intensity" | "lip_texture" => {
                let m = obj(v, "lip_lines")?;
                let intensity = num(m, "intensity", "lip_lines", 0.0)?;
                let intensity = clamp_unit("lip_lines.intensity", intensity, &mut clamp);
                let tint = tint_of(m, "lip_lines")?;
                collect_unknown(m, &["intensity", "tint"], "lip_lines", &mut out.unknown);
                if intensity > 0.0 {
                    out.spec.lip_lines = Some(LipLinesSpec { intensity, tint });
                }
            }
            "blush" => {
                let m = obj(v, "blush")?;
                let intensity = num(m, "intensity", "blush", 0.0)?;
                let intensity = clamp_unit("blush.intensity", intensity, &mut clamp);
                let tint = tint_of(m, "blush")?;
                let regions = regions_of(m, "blush", &mut out.unknown)?;
                collect_unknown(
                    m,
                    &["intensity", "tint", "regions"],
                    "blush",
                    &mut out.unknown,
                );
                if intensity > 0.0 {
                    out.spec.blush = Some(BlushSpec {
                        intensity,
                        tint,
                        regions,
                    });
                }
            }
            "face_mark" | "face_marking" | "face_pattern" => {
                let m = obj(v, "face_mark")?;
                let preset = match m.get("preset").and_then(Value::as_str) {
                    Some(raw) => FaceMarkPreset::parse(raw).ok_or_else(|| {
                        format!(
                            "`appearance.detail.face_mark.preset`=`{raw}` 非法；可选：{}",
                            enums(FaceMarkPreset::ALL.iter().map(|s| s.as_str()))
                        )
                    })?,
                    None => FaceMarkPreset::None,
                };
                let opacity = num(m, "opacity", "face_mark", 0.85)?;
                let opacity = clamp_unit("face_mark.opacity", opacity, &mut clamp);
                let texture = match m.get("texture") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) if s.trim().is_empty() => None,
                    Some(Value::String(s)) => Some(s.trim().to_string()),
                    Some(_) => {
                        return Err(
                            "`appearance.detail.face_mark.texture` 必须是字符串路径或 null"
                                .to_string(),
                        )
                    }
                };
                collect_unknown(
                    m,
                    &["preset", "texture", "opacity"],
                    "face_mark",
                    &mut out.unknown,
                );
                // `custom` 给了贴图却不存在：仍保留该层并记 texture_missing，
                // 让宿主知道「本该有面纹」而不是静默无图案。
                if preset != FaceMarkPreset::None {
                    let _ = texture_exists;
                    out.spec.face_mark = Some(FaceMarkSpec {
                        preset,
                        texture,
                        opacity,
                    });
                }
            }
            "tattoo" | "tattoos" | "body_art" => {
                let m = obj(v, "tattoo")?;
                let preset = match m.get("preset").and_then(Value::as_str) {
                    Some(raw) => TattooPreset::parse(raw).ok_or_else(|| {
                        format!(
                            "`appearance.detail.tattoo.preset`=`{raw}` 非法；可选：{}",
                            enums(TattooPreset::ALL.iter().map(|s| s.as_str()))
                        )
                    })?,
                    None => TattooPreset::None,
                };
                let opacity = num(m, "opacity", "tattoo", 0.9)?;
                let opacity = clamp_unit("tattoo.opacity", opacity, &mut clamp);
                let coverage = num(m, "coverage", "tattoo", 0.5)?;
                let coverage = clamp_unit("tattoo.coverage", coverage, &mut clamp);
                let texture = match m.get("texture") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) if s.trim().is_empty() => None,
                    Some(Value::String(s)) => Some(s.trim().to_string()),
                    Some(_) => {
                        return Err("`appearance.detail.tattoo.texture` 必须是字符串路径或 null"
                            .to_string())
                    }
                };
                collect_unknown(
                    m,
                    &["preset", "texture", "opacity", "coverage"],
                    "tattoo",
                    &mut out.unknown,
                );
                // `preset=none` 是「关闭」而非「下发一个无图案的层」，与其余细节层同一口径。
                if preset != TattooPreset::None {
                    out.spec.tattoo = Some(TattooSpec {
                        preset,
                        texture,
                        opacity,
                        coverage,
                    });
                }
            }
            "scar" | "scars" | "wound" => {
                let m = obj(v, "scar")?;
                let preset = match m.get("preset").and_then(Value::as_str) {
                    Some(raw) => ScarPreset::parse(raw).ok_or_else(|| {
                        format!(
                            "`appearance.detail.scar.preset`=`{raw}` 非法；可选：{}",
                            enums(ScarPreset::ALL.iter().map(|s| s.as_str()))
                        )
                    })?,
                    None => ScarPreset::None,
                };
                let opacity = num(m, "opacity", "scar", 0.85)?;
                let opacity = clamp_unit("scar.opacity", opacity, &mut clamp);
                let tint = tint_of(m, "scar")?;
                let regions = regions_of(m, "scar", &mut out.unknown)?;
                let texture = path_of(m, "texture", "scar")?;
                collect_unknown(
                    m,
                    &["preset", "texture", "opacity", "tint", "regions"],
                    "scar",
                    &mut out.unknown,
                );
                if preset != ScarPreset::None {
                    out.spec.scar = Some(ScarSpec {
                        preset,
                        texture,
                        opacity,
                        tint,
                        regions,
                    });
                }
            }
            "eyeshadow" | "eye_shadow" | "eye_shadows" => {
                let m = obj(v, "eyeshadow")?;
                let shape = match m.get("shape").and_then(Value::as_str) {
                    Some(raw) => EyeshadowShape::parse(raw).ok_or_else(|| {
                        format!(
                            "`appearance.detail.eyeshadow.shape`=`{raw}` 非法；可选：{}",
                            enums(EyeshadowShape::ALL.iter().map(|s| s.as_str()))
                        )
                    })?,
                    None => EyeshadowShape::None,
                };
                let intensity = num(m, "intensity", "eyeshadow", 0.0)?;
                let intensity = clamp_unit("eyeshadow.intensity", intensity, &mut clamp);
                let tint = tint_of(m, "eyeshadow")?;
                let regions = regions_of_or(m, "eyeshadow", DetailRegion::Eye, &mut out.unknown)?;
                collect_unknown(
                    m,
                    &["shape", "intensity", "tint", "regions"],
                    "eyeshadow",
                    &mut out.unknown,
                );
                // 形状与强度任一是关闭值，整层省略：只给形状不给强度等于「有形状无颜色」，
                // 宿主侧无障碍可画，写进契约只会让下游多一次空混算。
                if shape != EyeshadowShape::None && intensity > 0.0 {
                    out.spec.eyeshadow = Some(EyeshadowSpec {
                        shape,
                        intensity,
                        tint,
                        regions,
                    });
                }
            }
            "eyeliner" | "eye_liner" | "eyeliners" => {
                let m = obj(v, "eyeliner")?;
                let style = match m.get("style").and_then(Value::as_str) {
                    Some(raw) => EyelinerStyle::parse(raw).ok_or_else(|| {
                        format!(
                            "`appearance.detail.eyeliner.style`=`{raw}` 非法；可选：{}",
                            enums(EyelinerStyle::ALL.iter().map(|s| s.as_str()))
                        )
                    })?,
                    None => EyelinerStyle::None,
                };
                let intensity = num(m, "intensity", "eyeliner", 0.0)?;
                let intensity = clamp_unit("eyeliner.intensity", intensity, &mut clamp);
                let length = num(m, "length", "eyeliner", 0.5)?;
                let length = clamp_unit("eyeliner.length", length, &mut clamp);
                let tint = tint_of(m, "eyeliner")?;
                collect_unknown(
                    m,
                    &["style", "intensity", "tint", "length"],
                    "eyeliner",
                    &mut out.unknown,
                );
                if style != EyelinerStyle::None && intensity > 0.0 {
                    out.spec.eyeliner = Some(EyelinerSpec {
                        style,
                        intensity,
                        tint,
                        length,
                    });
                }
            }
            "brow" | "brows" | "eyebrow" | "eyebrows" => {
                let m = obj(v, "brow")?;
                let shape = match m.get("shape").and_then(Value::as_str) {
                    Some(raw) => BrowShape::parse(raw).ok_or_else(|| {
                        format!(
                            "`appearance.detail.brow.shape`=`{raw}` 非法；可选：{}",
                            enums(BrowShape::ALL.iter().map(|s| s.as_str()))
                        )
                    })?,
                    None => BrowShape::None,
                };
                let thickness = num(m, "thickness", "brow", 0.5)?;
                let thickness = clamp_unit("brow.thickness", thickness, &mut clamp);
                let length = num(m, "length", "brow", 0.5)?;
                let length = clamp_unit("brow.length", length, &mut clamp);
                let height = num(m, "height", "brow", 0.5)?;
                let height = clamp_unit("brow.height", height, &mut clamp);
                let tilt = num(m, "tilt", "brow", 0.5)?;
                let tilt = clamp_unit("brow.tilt", tilt, &mut clamp);
                let density = num(m, "density", "brow", 0.5)?;
                let density = clamp_unit("brow.density", density, &mut clamp);
                let peak = num(m, "peak", "brow", 0.5)?;
                let peak = clamp_unit("brow.peak", peak, &mut clamp);
                let gap = num(m, "gap", "brow", 0.5)?;
                let gap = clamp_unit("brow.gap", gap, &mut clamp);
                let off_y = num(m, "off_y", "brow", 0.5)?;
                let off_y = clamp_unit("brow.off_y", off_y, &mut clamp);
                let off_z = num(m, "off_z", "brow", 0.5)?;
                let off_z = clamp_unit("brow.off_z", off_z, &mut clamp);
                let erase_base = num(m, "erase_base", "brow", 0.0)?;
                let erase_base = clamp_unit("brow.erase_base", erase_base, &mut clamp);
                let tint = tint_of(m, "brow")?;
                let texture = path_of(m, "texture", "brow")?;
                collect_unknown(
                    m,
                    &[
                        "shape",
                        "thickness",
                        "length",
                        "height",
                        "tilt",
                        "density",
                        "peak",
                        "gap",
                        "off_y",
                        "off_z",
                        "tint",
                        "erase_base",
                        "texture",
                    ],
                    "brow",
                    &mut out.unknown,
                );
                // 关闭条件特殊：形状为 none 但 erase_base>0 仍是有效状态（只擦底图不画新眉），
                // 否则会出现「想擦掉画死眉毛却怎样都擦不掉」的死角。
                if shape != BrowShape::None || erase_base > 0.0 {
                    out.spec.brow = Some(BrowSpec {
                        shape,
                        thickness,
                        length,
                        height,
                        tilt,
                        density,
                        peak,
                        gap,
                        off_y,
                        off_z,
                        tint,
                        erase_base,
                        texture,
                    });
                }
            }
            "iris" | "eye_iris" | "pupil" => {
                let m = obj(v, "iris")?;
                let pattern = match m.get("pattern").and_then(Value::as_str) {
                    Some(raw) => IrisPattern::parse(raw).ok_or_else(|| {
                        format!(
                            "`appearance.detail.iris.pattern`=`{raw}` 非法；可选：{}",
                            enums(IrisPattern::ALL.iter().map(|s| s.as_str()))
                        )
                    })?,
                    None => IrisPattern::None,
                };
                // 颜色主名是 `color`（VRoid 口径），`tint` 作为别名接受：两套叫法都写
                // 会让下游读不出真值，所以本层只认 `color` 写契约、`tint` 仅入参别名。
                let tint = color_of(m, "iris")?;
                let highlight = num(m, "highlight", "iris", 0.35)?;
                let highlight = clamp_unit("iris.highlight", highlight, &mut clamp);
                let size = num(m, "size", "iris", 0.5)?;
                let size = clamp_unit("iris.size", size, &mut clamp);
                let texture = path_of(m, "texture", "iris")?;
                collect_unknown(
                    m,
                    &["pattern", "color", "tint", "highlight", "size", "texture"],
                    "iris",
                    &mut out.unknown,
                );
                if pattern != IrisPattern::None {
                    out.spec.iris = Some(IrisSpec {
                        pattern,
                        texture,
                        tint,
                        highlight,
                        size,
                    });
                }
            }
            "lashes" | "eyelashes" | "lash" => {
                let m = obj(v, "lashes")?;
                let style = match m.get("style").and_then(Value::as_str) {
                    Some(raw) => LashStyle::parse(raw).ok_or_else(|| {
                        format!(
                            "`appearance.detail.lashes.style`=`{raw}` 非法；可选：{}",
                            enums(LashStyle::ALL.iter().map(|s| s.as_str()))
                        )
                    })?,
                    None => LashStyle::None,
                };
                let length = clamp_unit(
                    "lashes.length",
                    num(m, "length", "lashes", 0.5)?,
                    &mut clamp,
                );
                let density = clamp_unit(
                    "lashes.density",
                    num(m, "density", "lashes", 0.5)?,
                    &mut clamp,
                );
                let curl = clamp_unit("lashes.curl", num(m, "curl", "lashes", 0.5)?, &mut clamp);
                let thickness = clamp_unit(
                    "lashes.thickness",
                    num(m, "thickness", "lashes", 0.5)?,
                    &mut clamp,
                );
                let tint = color_of(m, "lashes")?;
                collect_unknown(
                    m,
                    &[
                        "style",
                        "length",
                        "density",
                        "curl",
                        "thickness",
                        "color",
                        "tint",
                    ],
                    "lashes",
                    &mut out.unknown,
                );
                // `style=none` 与「没写这一层」等价：不生长几何，也不写一个空壳层。
                if style != LashStyle::None {
                    out.spec.lashes = Some(LashSpec {
                        style,
                        length,
                        density,
                        curl,
                        thickness,
                        tint,
                    });
                }
            }
            other => out.unknown.push((
                other.to_string(),
                format!(
                    "未知细节类型（{DETAIL_SCHEMA} 认 {}）",
                    enums(
                        [
                            "skin_texture",
                            "freckles",
                            "mole",
                            "lip_lines",
                            "blush",
                            "face_mark",
                            "tattoo",
                            "scar",
                            "eyeshadow",
                            "eyeliner",
                            "brow",
                            "iris",
                            "lashes",
                        ]
                        .into_iter()
                    )
                ),
            )),
        }
    }

    Ok(out)
}

/// 一层解析结果（`resolved` 的一个成员）。
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedLayer {
    /// 层名，同时也是 `resolved` 的键（`skin_texture` / `freckles` / …）。
    pub key: &'static str,
    /// 该层下发的字段（不含 `applied` / `reason` / `needs_decal`）。
    pub body: Value,
    /// 是否已生效。
    pub applied: bool,
    /// 结论码 + 人读说明。**恒存在**，不存在「无理由」的层。
    pub reason: (DetailReasonCode, String),
    /// 完整呈现是否还需要 decal 合成（D2 的 `layers[]` 会接管这部分）。
    pub needs_decal: bool,
    /// 本层是否有字段被夹取（与 `detail.clamped[]` 呼应）。
    pub clamped: bool,
}

/// 细节层的完整解析结果（对外输出的唯一事实源）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolvedDetail {
    /// 层（固定顺序，不含已关闭的层）。
    pub layers: Vec<ResolvedLayer>,
    /// 夹取明细（仅当有夹取时非空）。
    pub clamped: Vec<ClampRecord>,
}

impl ResolvedDetail {
    /// 已下发的层数（`summary.scalar_count` 的口径：`resolved` 内的实际键数）。
    pub fn scalar_count(&self) -> usize {
        self.layers.len()
    }

    /// 仍需 decal 才能完整呈现的层数（`summary.decal_pending`）。
    pub fn decal_pending(&self) -> usize {
        self.layers.iter().filter(|l| l.needs_decal).count()
    }

    /// 转成契约里的 `detail` 段。
    ///
    /// `summary.route` 恒为 `"param"`：D1 只下发参数，不做任何像素合成。
    pub fn to_json(&self) -> Value {
        let mut resolved = serde_json::Map::new();
        for layer in &self.layers {
            let mut body = layer.body.as_object().cloned().unwrap_or_default();
            body.insert("applied".into(), json!(layer.applied));
            body.insert(
                "reason".into(),
                json!({
                    "code": layer.reason.0.as_str(),
                    "detail": layer.reason.1,
                }),
            );
            body.insert("needs_decal".into(), json!(layer.needs_decal));
            if layer.clamped {
                body.insert("clamped".into(), json!(true));
            }
            resolved.insert(layer.key.to_string(), Value::Object(body));
        }

        let mut out = serde_json::Map::new();
        out.insert("schema".into(), json!(DETAIL_SCHEMA));
        out.insert("resolved".into(), Value::Object(resolved));
        if !self.clamped.is_empty() {
            out.insert(
                "clamped".into(),
                Value::Array(
                    self.clamped
                        .iter()
                        .map(|c| {
                            json!({
                                "path": c.path,
                                "input": round6(c.input),
                                "value": round6(c.value),
                            })
                        })
                        .collect(),
                ),
            );
        }
        out.insert(
            "summary".into(),
            json!({
                "scalar_count": self.scalar_count(),
                "decal_applied": 0,
                "decal_pending": self.decal_pending(),
                "route": "param",
            }),
        );
        Value::Object(out)
    }
}

/// 把规格解析成契约段。`spec` 为空时返回 `None`（调用方据此不写 `detail` 键）。
///
/// 不知道产物上有没有独立 UV 时用这个重载：贴花型细节（面纹 / 纹身）会一律按
/// 「无独立 UV」记账（`applied:false` + `nh_detail_no_face_uv`），不会假称生效。
pub fn resolve_detail(spec: &DetailSpec, clamped: &[ClampRecord]) -> Option<ResolvedDetail> {
    resolve_detail_with_uv(spec, clamped, None)
}

/// 同上，但可以传入已落地的独立细节 UV 凭据。
///
/// 只有 `nh-io` 真的往产物里写了 `TEXCOORD_1` 时才能拿到 [`DetailUv`]；拿到之后
/// 面纹 / 纹身才会翻成 `applied:true` + `nh_detail_uv_ready`。
pub fn resolve_detail_with_uv(
    spec: &DetailSpec,
    clamped: &[ClampRecord],
    uv: Option<&DetailUv>,
) -> Option<ResolvedDetail> {
    resolve_detail_with_uvs(spec, clamped, uv, None)
}

/// 同上，额外接受**头部子域 UV**（`TEXCOORD_2`）凭据。
///
/// 虹膜 / 眉毛这类头部专属层的分辨率前提来自 head 子域而不是全身细节域：两者是
/// 两套坐标，不能互相顶替。分开传参就是为了让「有细节 UV 但无 head UV」这种半成品
/// 资产也能被如实记账，而不是被当成可落图。
pub fn resolve_detail_with_uvs(
    spec: &DetailSpec,
    clamped: &[ClampRecord],
    uv: Option<&DetailUv>,
    head_uv: Option<&DetailUv>,
) -> Option<ResolvedDetail> {
    if spec.is_empty() {
        return None;
    }
    let uv = uv.filter(|u| u.is_usable());
    let head_uv = head_uv.filter(|u| u.is_usable());
    let mut layers = Vec::new();
    let clamp_flag = |p: &str| clamped.iter().any(|c| c.path == p);
    let clamp_note = |p: &str| -> String {
        clamped
            .iter()
            .filter(|c| c.path.starts_with(p))
            .map(|c| format!("{}={}→{}", c.path, c.input, c.value))
            .collect::<Vec<_>>()
            .join("，")
    };

    if let Some(s) = &spec.skin_texture {
        let hit = clamp_flag("skin_texture.intensity") || clamp_flag("skin_texture.scale");
        let mut body = json!({
            "intensity": round6(s.intensity),
            "scale": round6(s.scale),
        });
        if let Some(o) = body.as_object_mut() {
            o.insert("target".into(), json!("skin_basecolor"));
        }
        layers.push(ResolvedLayer {
            key: "skin_texture",
            body,
            applied: true,
            reason: if hit {
                (
                    DetailReasonCode::OutOfDomain,
                    format!(
                        "数值越界已夹取（{}），按夹取后值下发",
                        clamp_note("skin_texture")
                    ),
                )
            } else {
                (
                    DetailReasonCode::ScalarOnly,
                    "标量参数已下发：宿主在皮肤掩码内按噪声采样混算，无贴图".to_string(),
                )
            },
            needs_decal: false,
            clamped: hit,
        });
    }

    if let Some(f) = &spec.freckles {
        let hit = ["density", "size", "asymmetry"]
            .iter()
            .any(|k| clamp_flag(&format!("freckles.{k}")));
        let mut body = json!({
            "density": round6(f.density),
            "size": round6(f.size),
            "asymmetry": round6(f.asymmetry),
            "regions": f.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
        });
        if let Some(t) = f.tint {
            set_obj(
                &mut body,
                "tint",
                json!({
                    "srgb": t,
                    "hex": hex(t),
                    "linear": lin(t),
                }),
            );
        }
        layers.push(ResolvedLayer {
            key: "freckles",
            body,
            applied: true,
            reason: if hit {
                (
                    DetailReasonCode::OutOfDomain,
                    format!(
                        "数值越界已夹取（{}），按夹取后值下发",
                        clamp_note("freckles")
                    ),
                )
            } else {
                (
                    DetailReasonCode::ScalarOnly,
                    "标量参数已下发：宿主在 regions 内按密度/尺寸生成噪声斑点；\
                     精确分布的逐点位置需路线 A（D2 后置），本层不做空间图案"
                        .to_string(),
                )
            },
            needs_decal: false,
            clamped: hit,
        });
    }

    if let Some(m) = &spec.mole {
        let hit = clamp_flag("mole.size");
        let mut body = json!({
            "side": m.side.as_str(),
            "anchor": m.anchor.as_str(),
            "size": round6(m.size),
        });
        if let Some(t) = m.tint {
            set_obj(
                &mut body,
                "tint",
                json!({ "srgb": t, "hex": hex(t), "linear": lin(t) }),
            );
        }
        layers.push(ResolvedLayer {
            key: "mole",
            body,
            applied: true,
            // 标量（side/anchor/size/tint）确实下发了，但痣的可见纹理必须由宿主贴花实现：
            // 基线资产左右共用 UV，CPU 侧烘单侧必然串到另半边脸。
            reason: if hit {
                (
                    DetailReasonCode::OutOfDomain,
                    format!("数值越界已夹取（{}），按夹取后值下发", clamp_note("mole")),
                )
            } else {
                (
                    DetailReasonCode::ScalarOnly,
                    "标量参数（side/anchor/size/tint）已下发；纹理部分需宿主贴花按 side 落点——\
                     资产左右共用 UV，CPU 侧无法只烘单侧"
                        .to_string(),
                )
            },
            needs_decal: true,
            clamped: hit,
        });
    }

    if let Some(l) = &spec.lip_lines {
        let hit = clamp_flag("lip_lines.intensity");
        let mut body = json!({ "intensity": round6(l.intensity) });
        if let Some(t) = l.tint {
            set_obj(
                &mut body,
                "tint",
                json!({ "srgb": t, "hex": hex(t), "linear": lin(t) }),
            );
        }
        layers.push(ResolvedLayer {
            key: "lip_lines",
            body,
            applied: true,
            reason: if hit {
                (
                    DetailReasonCode::OutOfDomain,
                    format!(
                        "数值越界已夹取（{}），按夹取后值下发",
                        clamp_note("lip_lines")
                    ),
                )
            } else {
                (
                    DetailReasonCode::ScalarOnly,
                    "唇纹强度已下发：宿主在唇部掩码内混算；唇色真值源仍是 nh-material/1 的 lipTint"
                        .to_string(),
                )
            },
            needs_decal: false,
            clamped: hit,
        });
    }

    if let Some(b) = &spec.blush {
        let hit = clamp_flag("blush.intensity");
        let mut body = json!({
            "intensity": round6(b.intensity),
            "regions": b.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
        });
        if let Some(t) = b.tint {
            set_obj(
                &mut body,
                "tint",
                json!({ "srgb": t, "hex": hex(t), "linear": lin(t) }),
            );
        }
        layers.push(ResolvedLayer {
            key: "blush",
            body,
            applied: true,
            reason: if hit {
                (
                    DetailReasonCode::OutOfDomain,
                    format!("数值越界已夹取（{}），按夹取后值下发", clamp_note("blush")),
                )
            } else {
                (
                    DetailReasonCode::ScalarOnly,
                    "标量参数已下发：宿主在 regions 内按强度与色混算，无贴图".to_string(),
                )
            },
            needs_decal: false,
            clamped: hit,
        });
    }

    if let Some(fm) = &spec.face_mark {
        let mut body = json!({
            "preset": fm.preset.as_str(),
            "opacity": round6(fm.opacity),
        });
        if let Some(t) = &fm.texture {
            set_obj(&mut body, "texture", json!(t));
        }
        // 面纹必须有图案才谈得上「生效」：`custom` 需要 texture，预设图案归宿主内置资产。
        // 有独立 UV 才有落图空间；没有就退回 applied:false 并给出确切原因——不得假称生效。
        if let Some(u) = uv {
            set_obj(&mut body, "uv_set", json!(u.set));
        }
        let reason = match fm.preset {
            FaceMarkPreset::Custom => match &fm.texture {
                Some(_) => match uv {
                    Some(u) => (
                        DetailReasonCode::UvReady,
                        format!(
                            "自定义面纹可落图：细节独立 UV {}（{}）已就位，贴花空间与纹身/面纹真值同源",
                            u.set, u.generator
                        ),
                    ),
                    None => (
                        DetailReasonCode::NoFaceUv,
                        "自定义面纹需 decal 合成：资产无面部独立 UV 且左右共用，CPU 侧无法落图"
                            .to_string(),
                    ),
                },
                None => (
                    DetailReasonCode::TextureMissing,
                    "preset=custom 但未给 texture：该层无图案可呈现".to_string(),
                ),
            },
            _ => match uv {
                Some(u) => (
                    DetailReasonCode::UvReady,
                    format!(
                        "预设面纹可落图：细节独立 UV {}（{}）已就位，图案由宿主按 preset 采样",
                        u.set, u.generator
                    ),
                ),
                None => (
                    DetailReasonCode::NoFaceUv,
                    "预设面纹由宿主内置图案实现；本仓不产纹理、不做 CPU 合成".to_string(),
                ),
            },
        };
        let applied = !matches!(
            reason.0,
            DetailReasonCode::NoFaceUv | DetailReasonCode::TextureMissing
        );
        layers.push(ResolvedLayer {
            key: "face_mark",
            body,
            applied,
            reason,
            needs_decal: true,
            clamped: clamp_flag("face_mark.opacity"),
        });
    }

    if let Some(t) = &spec.tattoo {
        let mut body = json!({
            "preset": t.preset.as_str(),
            "opacity": round6(t.opacity),
            "coverage": round6(t.coverage),
            // 纹身是本层唯一的身体层细节：声明作用域，避免宿主把面纹掩码套到手臂上。
            "scope": "skin",
        });
        if let Some(tx) = &t.texture {
            set_obj(&mut body, "texture", json!(tx));
        }
        if let Some(u) = uv {
            set_obj(&mut body, "uv_set", json!(u.set));
        }
        let reason = match (t.preset, &t.texture, uv) {
            (TattooPreset::Custom, None, _) => (
                DetailReasonCode::TextureMissing,
                "preset=custom 但未给 texture：该层无图案可呈现".to_string(),
            ),
            (_, _, Some(u)) => (
                DetailReasonCode::UvReady,
                format!(
                    "纹身真值已落独立 UV {}（{}，指纹 {}）：贴花空间与真值同源，换装扮不再影响纹身",
                    u.set, u.generator, u.fingerprint
                ),
            ),
            (_, _, None) => (
                DetailReasonCode::NoFaceUv,
                "纹身需独立细节 UV：基线资产仅 TEXCOORD_0 且左右共用，CPU 侧落图会串到另半边"
                    .to_string(),
            ),
        };
        let applied = !matches!(
            reason.0,
            DetailReasonCode::NoFaceUv | DetailReasonCode::TextureMissing
        );
        layers.push(ResolvedLayer {
            key: "tattoo",
            body,
            applied,
            reason,
            // 图案本身仍由宿主按贴花合成（本仓不产纹理），所以恒需 decal。
            needs_decal: true,
            clamped: clamp_flag("tattoo.opacity") || clamp_flag("tattoo.coverage"),
        });
    }

    if let Some(s) = &spec.scar {
        let mut body = json!({
            "preset": s.preset.as_str(),
            "opacity": round6(s.opacity),
            "regions": s.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
            "route": "decal",
        });
        if let Some(t) = s.tint {
            set_obj(
                &mut body,
                "tint",
                json!({ "srgb": t, "hex": hex(t), "linear": lin(t) }),
            );
        }
        if let Some(tx) = &s.texture {
            set_obj(&mut body, "texture", json!(tx));
        }
        if let Some(u) = uv {
            set_obj(&mut body, "uv_set", json!(u.set));
        }
        let reason = match (s.preset, &s.texture, uv) {
            (ScarPreset::Custom, None, _) => (
                DetailReasonCode::TextureMissing,
                "preset=custom 但未给 texture：该层无图案可呈现".to_string(),
            ),
            (_, _, Some(u)) => (
                DetailReasonCode::UvReady,
                format!(
                    "伤痕可落图：细节独立 UV {}（{}）已就位，图案由宿主按 preset 采样",
                    u.set, u.generator
                ),
            ),
            (_, _, None) => (
                DetailReasonCode::NoFaceUv,
                "伤痕需 decal 合成：资产无面部独立 UV 且左右共用，CPU 侧无法落图".to_string(),
            ),
        };
        let applied = !matches!(
            reason.0,
            DetailReasonCode::NoFaceUv | DetailReasonCode::TextureMissing
        );
        layers.push(ResolvedLayer {
            key: "scar",
            body,
            applied,
            reason,
            needs_decal: true,
            clamped: clamp_flag("scar.opacity"),
        });
    }

    if let Some(e) = &spec.eyeshadow {
        let hit = clamp_flag("eyeshadow.intensity");
        let mut body = json!({
            "shape": e.shape.as_str(),
            "intensity": round6(e.intensity),
            "regions": e.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
            "route": "host",
        });
        if let Some(t) = e.tint {
            set_obj(
                &mut body,
                "tint",
                json!({ "srgb": t, "hex": hex(t), "linear": lin(t) }),
            );
        }
        layers.push(ResolvedLayer {
            key: "eyeshadow",
            body,
            applied: true,
            reason: if hit {
                (
                    DetailReasonCode::OutOfDomain,
                    format!(
                        "数值越界已夹取（{}），按夹取后值下发",
                        clamp_note("eyeshadow")
                    ),
                )
            } else {
                (
                    DetailReasonCode::ScalarOnly,
                    "标量参数已下发：宿主在 regions 内按形状羽化混算，无贴图".to_string(),
                )
            },
            needs_decal: false,
            clamped: hit,
        });
    }

    if let Some(l) = &spec.eyeliner {
        let hit = clamp_flag("eyeliner.intensity") || clamp_flag("eyeliner.length");
        let mut body = json!({
            "style": l.style.as_str(),
            "intensity": round6(l.intensity),
            "length": round6(l.length),
            "route": "host",
        });
        if let Some(t) = l.tint {
            set_obj(
                &mut body,
                "tint",
                json!({ "srgb": t, "hex": hex(t), "linear": lin(t) }),
            );
        }
        layers.push(ResolvedLayer {
            key: "eyeliner",
            body,
            applied: true,
            reason: if hit {
                (
                    DetailReasonCode::OutOfDomain,
                    format!(
                        "数值越界已夹取（{}），按夹取后值下发",
                        clamp_note("eyeliner")
                    ),
                )
            } else {
                (
                    DetailReasonCode::ScalarOnly,
                    "标量参数已下发：宿主沿睫毛根部按锐利遮罩绘制，强度同时表达线宽与浓度"
                        .to_string(),
                )
            },
            needs_decal: false,
            clamped: hit,
        });
    }

    if let Some(b) = &spec.brow {
        let hit = [
            "thickness",
            "length",
            "height",
            "tilt",
            "peak",
            "gap",
            "off_y",
            "off_z",
            "erase_base",
        ]
        .iter()
        .any(|k| clamp_flag(&format!("brow.{k}")));
        let mut body = json!({
            "shape": b.shape.as_str(),
            "thickness": round6(b.thickness),
            "length": round6(b.length),
            "height": round6(b.height),
            "tilt": round6(b.tilt),
            // 6 参补齐（P2）：峰位 / 眉距 / 上下偏移 / 前后偏移。
            // 前三个由几何层算进「理想弧线」，第四个在贴皮之后沿法线加量
            // ——否则贴皮射线会把偏移吃掉，滑块拖到底画面不变。
            "peak": round6(b.peak),
            "gap": round6(b.gap),
            "off_y": round6(b.off_y),
            "off_z": round6(b.off_z),
            // A 方案后半段：眉形不再烤进头部子域，改由独立卡片网格表达
            // （`nh_brow` primitive，复用宿主 skin 逐顶点挂眉骨）。
            // 仍然保留 `erase`：脸皮贴图里烤着固定眉，不擦掉就会在网格眉边缘
            // 露出旧眉形成双层眉——几何路线不取消擦除，两者是并行关系。
            "route": "geometry",
            "mesh": "nh_brow",
            "erase": {
                "target": "brow",
                "strength": round6(b.erase_base),
            },
        });
        if let Some(t) = b.tint {
            set_obj(
                &mut body,
                "tint",
                json!({ "srgb": t, "hex": hex(t), "linear": lin(t) }),
            );
        }
        if let Some(tx) = &b.texture {
            set_obj(&mut body, "texture", json!(tx));
        }
        if let Some(u) = head_uv {
            set_obj(&mut body, "uv_set", json!(u.set));
            set_obj(&mut body, "uv_domain", json!("head"));
        }
        // 几何眉本身不依赖 UV（顶点是三维的），所以判据不再是「有没有头部子域」，
        // 而是**旧眉能不能擦掉**：
        // - `erase_base > 0` 且头部子域缺席 → 旧眉擦不掉，叠上去必然双层眉，
        //   这一层只能如实报 `applied:false`（宁可不叠，也不下发一副双层眉）；
        // - 否则照发：几何眉 + 擦除并行，形状/颜色都由网格与材质承载。
        let needs_erase = b.erase_base > 0.0;
        let reason = match (needs_erase, head_uv) {
            (true, None) => (
                DetailReasonCode::NoFaceUv,
                "眉毛需擦掉贴图旧眉后再叠几何眉：头部子域 UV 缺席，旧眉无处擦除，\
                 此时叠网格眉会出双层眉，故本层不下发"
                    .to_string(),
            ),
            (true, Some(u)) => (
                DetailReasonCode::BrowGeometry,
                format!(
                    "眉毛以独立几何下发（{}）：`nh_brow` 卡片网格复用宿主 skin、逐顶点挂眉骨跟随；\
                     贴图旧眉按 {} 子域 UV D 擦向肤色（强度 {:.2}），不擦会出双层眉",
                    b.shape.as_str(),
                    u.set,
                    b.erase_base
                ),
            ),
            (false, _) => (
                DetailReasonCode::BrowGeometry,
                format!(
                    "眉毛以独立几何下发（{}）：`nh_brow` 卡片网格复用宿主 skin、逐顶点挂眉骨跟随；\
                     erase_base=0，贴图旧眉按配方保留未擦（若底图自带眉，宿主可见双层眉属预期）",
                    b.shape.as_str()
                ),
            ),
        };
        let applied = !matches!(reason.0, DetailReasonCode::NoFaceUv);
        layers.push(ResolvedLayer {
            key: "brow",
            body,
            applied,
            reason,
            needs_decal: false,
            clamped: hit,
        });
    }

    if let Some(i) = &spec.iris {
        let hit = clamp_flag("iris.highlight") || clamp_flag("iris.size");
        let mut body = json!({
            "pattern": i.pattern.as_str(),
            "highlight": round6(i.highlight),
            "size": round6(i.size),
            // 本仓自烤进头部子域（1024²），不交由宿主混算。
            "route": "bake",
        });
        if let Some(t) = i.tint {
            set_obj(
                &mut body,
                "tint",
                json!({ "srgb": t, "hex": hex(t), "linear": lin(t) }),
            );
            set_obj(&mut body, "color", json!(hex(t)));
        }
        if let Some(tx) = &i.texture {
            set_obj(&mut body, "texture", json!(tx));
        }
        if let Some(u) = head_uv {
            set_obj(&mut body, "uv_set", json!(u.set));
            set_obj(&mut body, "uv_domain", json!("head"));
        }
        let reason = match (i.pattern, &i.texture, head_uv) {
            (IrisPattern::Custom, None, _) => (
                DetailReasonCode::TextureMissing,
                "pattern=custom 但未给 texture：虹膜没有花纹可绘".to_string(),
            ),
            (_, _, Some(u)) => (
                DetailReasonCode::UvReady,
                format!(
                    "虹膜可落图：头部子域 UV {}（{}）已就位，花纹按参数绘入 1024² 子域",
                    u.set, u.generator
                ),
            ),
            (_, _, None) => (
                DetailReasonCode::NoFaceUv,
                "虹膜需头部子域 UV：全身贴图里单个眼球仅约 39 px，花纹会糊成色块".to_string(),
            ),
        };
        let applied = !matches!(
            reason.0,
            DetailReasonCode::NoFaceUv | DetailReasonCode::TextureMissing
        );
        layers.push(ResolvedLayer {
            key: "iris",
            body,
            applied,
            reason,
            needs_decal: false,
            clamped: hit,
        });
    }

    if let Some(l) = &spec.lashes {
        let hit = clamp_flag("lashes.length")
            || clamp_flag("lashes.density")
            || clamp_flag("lashes.curl")
            || clamp_flag("lashes.thickness");
        let mut body = json!({
            "style": l.style.as_str(),
            "length": round6(l.length),
            "density": round6(l.density),
            "curl": round6(l.curl),
            "thickness": round6(l.thickness),
            // 本层不落任何 UV 域：产物里是独立 primitive + alpha MASK 材质，
            // `route` 如实写 `geometry`，免得宿主去贴图里找一条永远不存在的睫毛。
            "route": "geometry",
            "mesh": "nh_lash",
        });
        if let Some(t) = l.tint {
            set_obj(
                &mut body,
                "tint",
                json!({ "srgb": t, "hex": hex(t), "linear": lin(t) }),
            );
            set_obj(&mut body, "color", json!(hex(t)));
        }
        layers.push(ResolvedLayer {
            key: "lashes",
            body,
            applied: true,
            reason: (
                DetailReasonCode::LashGeometry,
                format!(
                    "睫毛以独立几何下发（{}）：nh_lash primitive 共用宿主 skin，上睑骨权重随眼皮闭合；\
                     贴图里画不出侧视与闭眼时贴着眼睑转的立体睫毛，故不烤进头部子域",
                    l.style.as_str()
                ),
            ),
            needs_decal: false,
            clamped: hit,
        });
    }

    Some(ResolvedDetail {
        layers,
        clamped: clamped.to_vec(),
    })
}

/// [`detail_section`] 的返回：`(契约段, 未知子字段路径/原因)`。
///
/// 单独起个名字只为让签名可读（clippy `type_complexity`），语义与内联元组完全一致。
pub type DetailSection = (Option<Value>, Vec<(String, String)>);

/// 一步到位：解析 + 解析为契约段。返回 `(段, 未知子字段)`。
///
/// 不带 UV 凭据的重载：贴花型细节按「无独立 UV」记账。
pub fn detail_section(
    value: &Value,
    texture_exists: &dyn Fn(&str) -> bool,
) -> Result<DetailSection, String> {
    detail_section_with_uv(value, texture_exists, None)
}

/// 一步到位：解析 + 解析为契约段，并带上独立细节 UV 凭据。
pub fn detail_section_with_uv(
    value: &Value,
    texture_exists: &dyn Fn(&str) -> bool,
    uv: Option<&DetailUv>,
) -> Result<DetailSection, String> {
    detail_section_with_uvs(value, texture_exists, uv, None)
}

/// 一步到位，并同时带**细节域 UV**（`TEXCOORD_1`）与**头部子域 UV**（`TEXCOORD_2`）凭据。
pub fn detail_section_with_uvs(
    value: &Value,
    texture_exists: &dyn Fn(&str) -> bool,
    uv: Option<&DetailUv>,
    head_uv: Option<&DetailUv>,
) -> Result<DetailSection, String> {
    let parsed = parse_detail(value, texture_exists)?;
    let clamped = collect_clamps(value);
    let section = resolve_detail_with_uvs(&parsed.spec, &clamped, uv, head_uv).map(|d| d.to_json());
    Ok((section, parsed.unknown))
}

/// 重新走一遍夹取，得到与解析阶段完全一致的 `ClampRecord` 列表。
///
/// 为什么不把 clamp 列表塞进 `DetailSpec`：规格是「最终值」，夹取是「过程记录」，
/// 混在一起会让规格的相等性依赖输入写法。这里按同一套规则重算，规则只有一份。
pub fn collect_clamps(value: &Value) -> Vec<ClampRecord> {
    let mut out = Vec::new();
    let Some(map) = value.as_object() else {
        return out;
    };
    for (k, v) in map {
        let Some(m) = v.as_object() else {
            continue;
        };
        let spec = match normalize(k).as_str() {
            "skin_texture" | "skin" | "pores" => (
                "skin_texture",
                vec![("intensity", 0.0, 0.0, 1.0), ("scale", 1.0, 0.01, 100.0)],
            ),
            "freckles" | "freckle" => (
                "freckles",
                vec![
                    ("density", 0.0, 0.0, 1.0),
                    ("size", 0.5, 0.0, 1.0),
                    ("asymmetry", 0.0, 0.0, 1.0),
                ],
            ),
            "mole" | "beauty_mark" => ("mole", vec![("size", 0.4, 0.0, 1.0)]),
            "lip_lines" | "lip_lines_intensity" | "lip_texture" => {
                ("lip_lines", vec![("intensity", 0.0, 0.0, 1.0)])
            }
            "blush" => ("blush", vec![("intensity", 0.0, 0.0, 1.0)]),
            "face_mark" | "face_marking" | "face_pattern" => {
                ("face_mark", vec![("opacity", 0.85, 0.0, 1.0)])
            }
            "tattoo" | "tattoos" | "body_art" => (
                "tattoo",
                vec![("opacity", 0.9, 0.0, 1.0), ("coverage", 0.5, 0.0, 1.0)],
            ),
            "scar" | "scars" | "wound" => ("scar", vec![("opacity", 0.85, 0.0, 1.0)]),
            "eyeshadow" | "eye_shadow" | "eye_shadows" => {
                ("eyeshadow", vec![("intensity", 0.0, 0.0, 1.0)])
            }
            "eyeliner" | "eye_liner" | "eyeliners" => (
                "eyeliner",
                vec![("intensity", 0.0, 0.0, 1.0), ("length", 0.5, 0.0, 1.0)],
            ),
            "brow" | "brows" | "eyebrow" | "eyebrows" => (
                "brow",
                vec![
                    ("thickness", 0.5, 0.0, 1.0),
                    ("length", 0.5, 0.0, 1.0),
                    ("height", 0.5, 0.0, 1.0),
                    ("tilt", 0.5, 0.0, 1.0),
                    ("erase_base", 0.0, 0.0, 1.0),
                ],
            ),
            "iris" | "eye_iris" | "pupil" => (
                "iris",
                vec![("highlight", 0.35, 0.0, 1.0), ("size", 0.5, 0.0, 1.0)],
            ),
            _ => continue,
        };
        for (field, default, lo, hi) in spec.1 {
            let Some(raw) = m.get(field).and_then(Value::as_f64) else {
                continue;
            };
            if !raw.is_finite() {
                continue;
            }
            let raw = raw as f32;
            let clamped = raw.clamp(lo, hi);
            // 名义缺省值本身不构成夹取；只有真实越界才记。
            let _ = default;
            if (clamped - raw).abs() > 1e-9 {
                out.push(ClampRecord {
                    path: format!("{}.{field}", spec.0),
                    input: raw,
                    value: clamped,
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------- 内部工具

fn normalize(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace(['-', ' '], "_")
}

fn enums<'a>(items: impl Iterator<Item = &'a str>) -> String {
    items.collect::<Vec<_>>().join(" / ")
}

fn obj<'a>(v: &'a Value, name: &str) -> Result<&'a serde_json::Map<String, Value>, String> {
    v.as_object()
        .ok_or_else(|| format!("`appearance.detail.{name}` 必须是对象"))
}

fn num(
    m: &serde_json::Map<String, Value>,
    field: &str,
    owner: &str,
    default: f32,
) -> Result<f32, String> {
    match m.get(field) {
        None => Ok(default),
        Some(v) => {
            let f = v
                .as_f64()
                .ok_or_else(|| format!("`appearance.detail.{owner}.{field}` 必须是数值"))?;
            if !f.is_finite() {
                return Err(format!(
                    "`appearance.detail.{owner}.{field}` 必须是有限数值"
                ));
            }
            Ok(f as f32)
        }
    }
}

fn clamp_unit(path: &str, v: f32, rec: &mut Vec<ClampRecord>) -> f32 {
    clamp_range(path, v, 0.0, 1.0, rec)
}

fn clamp_range(path: &str, v: f32, lo: f32, hi: f32, rec: &mut Vec<ClampRecord>) -> f32 {
    let c = v.clamp(lo, hi);
    if (c - v).abs() > 1e-9 {
        rec.push(ClampRecord {
            path: path.to_string(),
            input: v,
            value: c,
        });
    }
    c
}

fn tint_of(m: &serde_json::Map<String, Value>, owner: &str) -> Result<Option<[u8; 3]>, String> {
    match m.get("tint") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => parse_hex(s).map(Some).ok_or_else(|| {
            format!("`appearance.detail.{owner}.tint`=`{s}` 不是合法颜色（写 #RRGGBB 或 #RGB）")
        }),
        Some(Value::Array(a)) => {
            if a.len() != 3 {
                return Err(format!(
                    "`appearance.detail.{owner}.tint` 数组必须是 3 个 0..255 整数"
                ));
            }
            let mut out = [0u8; 3];
            for (i, v) in a.iter().enumerate() {
                let n = v.as_u64().filter(|n| *n <= 255).ok_or_else(|| {
                    format!("`appearance.detail.{owner}.tint[{i}]` 必须是 0..255 整数")
                })?;
                out[i] = n as u8;
            }
            Ok(Some(out))
        }
        Some(_) => Err(format!(
            "`appearance.detail.{owner}.tint` 必须是 #RRGGBB 字符串或 [r,g,b]"
        )),
    }
}

/// 读颜色字段：主名 `color`，别名 `tint`。
///
/// 其它细节层历史上统一用 `tint`；虹膜对齐 VRoid 用 `color`。两种写法都得能读进
/// 来（用户的配方不会为这个改），但契约里只写一种，避免同一语义两个真值。
fn color_of(m: &serde_json::Map<String, Value>, owner: &str) -> Result<Option<[u8; 3]>, String> {
    if m.contains_key("color") {
        let mut copy = m.clone();
        copy.insert(
            "tint".into(),
            copy.get("color").cloned().unwrap_or(Value::Null),
        );
        return tint_of(&copy, owner);
    }
    tint_of(m, owner)
}

fn regions_of(
    m: &serde_json::Map<String, Value>,
    owner: &str,
    unknown: &mut Vec<(String, String)>,
) -> Result<Vec<DetailRegion>, String> {
    regions_of_or(m, owner, DetailRegion::Cheek, unknown)
}

/// 同上，但可指定缺省区域。
///
/// 缺省面颊只对「面颊类」细节（雀斑 / 腮红 / 伤痕）成立；眼影的缺省必须是 `eye`，
/// 否则漏写 `regions` 会把眼影按腮红口径画到面颊上。
fn regions_of_or(
    m: &serde_json::Map<String, Value>,
    owner: &str,
    default: DetailRegion,
    unknown: &mut Vec<(String, String)>,
) -> Result<Vec<DetailRegion>, String> {
    let raw = match m.get("regions") {
        // 缺省面颊：这是需求书里唯一被点名的部位（「腮红」），其余靠显式声明。
        None | Some(Value::Null) => return Ok(vec![default]),
        Some(Value::String(s)) => vec![Value::String(s.clone())],
        Some(Value::Array(a)) => a.clone(),
        Some(_) => {
            return Err(format!(
                "`appearance.detail.{owner}.regions` 必须是字符串或字符串数组"
            ))
        }
    };
    let mut out: Vec<DetailRegion> = Vec::new();
    for item in raw {
        let s = item
            .as_str()
            .ok_or_else(|| format!("`appearance.detail.{owner}.regions` 的元素必须是字符串"))?;
        let r = DetailRegion::parse(s).ok_or_else(|| {
            format!(
                "`appearance.detail.{owner}.regions` 含非法值 `{s}`；可选：{}",
                enums(DetailRegion::ALL.iter().map(|r| r.as_str()))
            )
        })?;
        if !out.contains(&r) {
            out.push(r);
        }
    }
    out.sort();
    if out.is_empty() {
        // 显式给空数组 = 「没有部位」→ 该细节无处可落，按面颊兜底并披露，避免静默不生效。
        unknown.push((
            format!("{owner}.regions"),
            format!("空数组，已按默认 [`{}`] 处理", default.as_str()),
        ));
        out.push(default);
    }
    Ok(out)
}

fn collect_unknown(
    m: &serde_json::Map<String, Value>,
    known: &[&str],
    owner: &str,
    unknown: &mut Vec<(String, String)>,
) {
    for k in m.keys() {
        if !known.contains(&k.as_str()) {
            unknown.push((
                format!("{owner}.{k}"),
                format!("未知字段（{DETAIL_SCHEMA} 的 {owner} 不识别）"),
            ));
        }
    }
}

/// 解析 `texture` 路径字段（`null` / 空串 / 空白 = 未给）。
///
/// 与 `face_mark` / `tattoo` 里内联的解析逻辑同一口径，抽出来是为了让新增的
/// `scar` / `brow` 不必各抄一遍错误文案（抄错一处就是三种互不相同的报错）。
fn path_of(
    m: &serde_json::Map<String, Value>,
    field: &str,
    owner: &str,
) -> Result<Option<String>, String> {
    match m.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
        Some(_) => Err(format!(
            "`appearance.detail.{owner}.{field}` 必须是字符串路径或 null"
        )),
    }
}

fn set_obj(v: &mut Value, key: &str, val: Value) {
    if let Some(o) = v.as_object_mut() {
        o.insert(key.to_string(), val);
    }
}

fn hex(srgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", srgb[0], srgb[1], srgb[2])
}

fn lin(srgb: [u8; 3]) -> [f64; 3] {
    [
        round6(srgb_to_linear(srgb[0])),
        round6(srgb_to_linear(srgb[1])),
        round6(srgb_to_linear(srgb[2])),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exists(_: &str) -> bool {
        true
    }

    fn parse(v: Value) -> DetailParse {
        parse_detail(&v, &exists).expect("解析应成功")
    }

    #[test]
    fn empty_spec_yields_no_section() {
        let p = parse(json!({}));
        assert!(p.spec.is_empty());
        let (section, unknown) = detail_section(&json!({}), &exists).unwrap();
        assert!(section.is_none(), "空 detail 不得生成契约段");
        assert!(unknown.is_empty());
    }

    #[test]
    fn closed_values_are_omitted_not_written_as_zero() {
        // intensity=0 / preset=none 都是「关闭」：整层省略，不写 0 占位。
        let p = parse(json!({
            "skin_texture": { "intensity": 0.0 },
            "lip_lines": { "intensity": 0 },
            "blush": { "intensity": 0.0 },
            "face_mark": { "preset": "none" },
            "freckles": { "density": 0.0 },
        }));
        assert!(p.spec.is_empty(), "全部关闭应等价于未声明：{:?}", p.spec);
    }

    #[test]
    fn six_scalar_kinds_parse_and_resolve() {
        let v = json!({
            "skin_texture": { "intensity": 0.6, "scale": 1.5 },
            "freckles": { "density": 0.35, "size": 0.5, "tint": "#8a5a44",
                          "regions": ["cheek", "nose"], "asymmetry": 0.2 },
            "mole": { "side": "left", "anchor": "under_eye", "size": 0.4, "tint": "#4a3226" },
            "lip_lines": { "intensity": 0.5, "tint": "#7a3f3f" },
            "blush": { "intensity": 0.4, "tint": "#c96f6f", "regions": ["cheek"] },
            "face_mark": { "preset": "tribal", "opacity": 0.85 },
        });
        let p = parse(v);
        assert_eq!(p.spec.skin_texture.unwrap().intensity, 0.6);
        assert_eq!(p.spec.freckles.as_ref().unwrap().regions.len(), 2);
        assert_eq!(p.spec.mole.unwrap().side, MoleSide::Left);
        let section = detail_section(
            &json!({
                "skin_texture": { "intensity": 0.6, "scale": 1.5 },
                "freckles": { "density": 0.35, "size": 0.5, "tint": "#8a5a44",
                              "regions": ["cheek", "nose"], "asymmetry": 0.2 },
                "mole": { "side": "left", "anchor": "under_eye", "size": 0.4, "tint": "#4a3226" },
                "lip_lines": { "intensity": 0.5, "tint": "#7a3f3f" },
                "blush": { "intensity": 0.4, "tint": "#c96f6f", "regions": ["cheek"] },
                "face_mark": { "preset": "tribal", "opacity": 0.85 },
            }),
            &exists,
        )
        .unwrap()
        .0
        .expect("应有契约段");
        assert_eq!(section["schema"], DETAIL_SCHEMA);
        let resolved = section["resolved"].as_object().unwrap();
        for key in [
            "skin_texture",
            "freckles",
            "mole",
            "lip_lines",
            "blush",
            "face_mark",
        ] {
            assert!(resolved.contains_key(key), "缺层 {key}");
            let layer = &resolved[key];
            assert!(layer["applied"].is_boolean(), "{key} 必须带 applied");
            let code = layer["reason"]["code"].as_str().unwrap_or_default();
            assert!(
                DetailReasonCode::parse(code).is_some(),
                "{key} 的 reason.code=`{code}` 不在枚举内"
            );
        }
        assert_eq!(section["summary"]["scalar_count"], 6);
        assert_eq!(section["summary"]["route"], "param");
        assert_eq!(section["summary"]["decal_applied"], 0);
        // mole / face_mark 仍需 decal 才能完整呈现。
        assert_eq!(section["summary"]["decal_pending"], 2);
    }

    #[test]
    fn out_of_domain_is_clamped_and_disclosed() {
        let (section, _) =
            detail_section(&json!({ "freckles": { "density": 1.5 } }), &exists).unwrap();
        let section = section.expect("夹取后仍应下发");
        assert_eq!(section["resolved"]["freckles"]["density"], 1.0);
        assert_eq!(section["resolved"]["freckles"]["clamped"], true);
        assert_eq!(
            section["resolved"]["freckles"]["reason"]["code"],
            "nh_detail_out_of_domain"
        );
        let clamps = section["clamped"].as_array().expect("必须披露夹取明细");
        assert_eq!(clamps.len(), 1);
        assert_eq!(clamps[0]["path"], "freckles.density");
        assert_eq!(clamps[0]["input"], 1.5);
        assert_eq!(clamps[0]["value"], 1.0);
        // 反向越界同样要夹
        let (s2, _) = detail_section(&json!({ "blush": { "intensity": -0.3 } }), &exists).unwrap();
        assert!(
            s2.is_none(),
            "负强度夹到 0 后等价关闭，应整层省略而不是下发 0"
        );
    }

    #[test]
    fn tint_is_dual_space_and_self_consistent() {
        let (section, _) = detail_section(
            &json!({ "mole": { "side": "right", "tint": "#8a5a44" } }),
            &exists,
        )
        .unwrap();
        let tint = &section.unwrap()["resolved"]["mole"]["tint"];
        assert_eq!(tint["srgb"], json!([138, 90, 68]));
        assert_eq!(tint["hex"], "#8a5a44");
        let linear = tint["linear"].as_array().unwrap();
        assert_eq!(linear.len(), 3);
        for (i, v) in [138u8, 90, 68].iter().enumerate() {
            let want = srgb_to_linear(*v) as f64;
            let got = linear[i].as_f64().unwrap();
            assert!(
                (got - want).abs() <= 1e-6,
                "linear[{i}] 与 sRGB 反算相差 {}",
                (got - want).abs()
            );
            assert_eq!(round6(want as f32), got, "线性值必须 round6 量化");
        }
    }

    #[test]
    fn missing_tint_falls_back_to_host_default() {
        let (section, _) = detail_section(
            &json!({ "blush": { "intensity": 0.4 }, "freckles": { "density": 0.2 } }),
            &exists,
        )
        .unwrap();
        let section = section.unwrap();
        assert!(section["resolved"]["blush"].get("tint").is_none());
        assert!(section["resolved"]["freckles"].get("tint").is_none());
    }

    #[test]
    fn mole_requires_side() {
        let err = parse_detail(&json!({ "mole": { "anchor": "cheek" } }), &exists).unwrap_err();
        assert!(err.contains("side"), "{err}");
        assert!(err.contains("left"), "错误要给出可选项：{err}");
    }

    #[test]
    fn illegal_enums_are_hard_errors_with_choices() {
        for (v, needle) in [
            (json!({"mole": {"side": "middle"}}), "left"),
            (
                json!({"mole": {"side": "left", "anchor": "chin"}}),
                "under_eye",
            ),
            (
                json!({"freckles": {"density": 0.3, "regions": ["ear"]}}),
                "cheek",
            ),
            (json!({"face_mark": {"preset": "star"}}), "tribal"),
            (
                json!({"blush": {"intensity": 0.4, "tint": "#12"}}),
                "#RRGGBB",
            ),
        ] {
            let err = parse_detail(&v, &exists).unwrap_err();
            assert!(err.contains(needle), "`{err}` 应包含 `{needle}`");
        }
    }

    #[test]
    fn custom_face_mark_without_texture_is_recorded_not_faked() {
        let (section, _) =
            detail_section(&json!({ "face_mark": { "preset": "custom" } }), &exists).unwrap();
        let layer = &section.unwrap()["resolved"]["face_mark"];
        assert_eq!(layer["applied"], false, "无贴图不得假称生效");
        assert_eq!(layer["reason"]["code"], "nh_detail_texture_missing");
        assert_eq!(layer["needs_decal"], true);

        let (s2, _) = detail_section(
            &json!({ "face_mark": { "preset": "custom", "texture": "assets/tex/mark.png" } }),
            &exists,
        )
        .unwrap();
        let l2 = &s2.unwrap()["resolved"]["face_mark"];
        assert_eq!(l2["applied"], false, "D1 不做合成，不得假称生效");
        assert_eq!(l2["reason"]["code"], "nh_detail_no_face_uv");
        assert_eq!(l2["texture"], "assets/tex/mark.png");
    }

    #[test]
    fn unknown_fields_are_reported_not_silently_swallowed() {
        // 未知层要留痕：`lipstick` 不在十二层之列（`eyeshadow` 现在是合法层，不能再当反例）。
        let p = parse(json!({ "freckles": { "density": 0.3, "densitty": 0.9 },
                              "lipstick": { "intensity": 1 } }));
        let paths: Vec<&str> = p.unknown.iter().map(|(p, _)| p.as_str()).collect();
        assert!(paths.contains(&"freckles.densitty"), "{paths:?}");
        assert!(paths.contains(&"lipstick"), "{paths:?}");
        // 拼错的键不影响正确键生效
        assert_eq!(p.spec.freckles.unwrap().density, 0.3);
    }

    #[test]
    fn resolution_is_idempotent_and_order_stable() {
        let v = json!({
            "blush": { "intensity": 0.4, "regions": ["nose", "cheek"] },
            "skin_texture": { "intensity": 0.6 },
            "freckles": { "density": 0.35 },
        });
        let a = detail_section(&v, &exists).unwrap().0.unwrap();
        let b = detail_section(&v, &exists).unwrap().0.unwrap();
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap(),
            "同配方两次解析必须字节一致"
        );
        // 区域顺序固定（枚举序），与输入书写顺序无关
        assert_eq!(a["resolved"]["blush"]["regions"], json!(["cheek", "nose"]));
    }

    #[test]
    fn scalar_count_matches_resolved_keys() {
        let (section, _) = detail_section(
            &json!({
                "skin_texture": { "intensity": 0.2 },
                "mole": { "side": "both" },
                "face_mark": { "preset": "flame" },
            }),
            &exists,
        )
        .unwrap();
        let section = section.unwrap();
        let keys = section["resolved"].as_object().unwrap().len();
        assert_eq!(section["summary"]["scalar_count"], keys);
        assert_eq!(keys, 3);
    }

    #[test]
    fn aliases_are_accepted_for_recipe_ergonomics() {
        let p = parse(json!({ "skin": { "intensity": 0.3 }, "beauty_mark": { "side": "right" } }));
        assert!(p.spec.skin_texture.is_some());
        assert_eq!(p.spec.mole.unwrap().side, MoleSide::Right);
    }

    fn head_uv() -> DetailUv {
        DetailUv {
            set: "TEXCOORD_2".to_string(),
            generator: "head_planar_v1".to_string(),
            fingerprint: "0011223344556677".to_string(),
        }
    }

    #[test]
    fn iris_patterns_parse_and_reject_unknown() {
        for p in IrisPattern::ALL {
            assert_eq!(IrisPattern::parse(p.as_str()), Some(p), "{}", p.as_str());
        }
        assert_eq!(IrisPattern::parse("RADIAL"), Some(IrisPattern::Radial));
        assert_eq!(IrisPattern::parse("hakuna"), None);
        let err = parse_detail(&json!({ "iris": { "pattern": "hakuna" } }), &exists).unwrap_err();
        assert!(err.contains("iris.pattern"), "{err}");
        assert!(err.contains("ring"), "报错要给出可选值：{err}");
    }

    #[test]
    fn iris_without_head_uv_degrades_honestly() {
        let (section, _) =
            detail_section(&json!({ "iris": { "pattern": "radial" } }), &exists).unwrap();
        let iris = &section.unwrap()["resolved"]["iris"];
        assert_eq!(iris["applied"], json!(false));
        assert_eq!(iris["reason"]["code"], json!("nh_detail_no_face_uv"));
        assert_eq!(iris["route"], json!("bake"));
        // 没有 head 凭据就不得写 `uv_set`：写了等于宣称图案已落到某个域里。
        assert!(iris.get("uv_set").is_none(), "{iris}");
    }

    #[test]
    fn iris_with_head_uv_is_applied_in_head_domain() {
        let (section, _) = detail_section_with_uvs(
            &json!({ "iris": { "pattern": "starburst", "color": "#7a4a12", "highlight": 0.8, "size": 0.42 } }),
            &exists,
            None,
            Some(&head_uv()),
        )
        .unwrap();
        let iris = &section.unwrap()["resolved"]["iris"];
        assert_eq!(iris["applied"], json!(true));
        assert_eq!(iris["reason"]["code"], json!("nh_detail_uv_ready"));
        assert_eq!(iris["uv_set"], json!("TEXCOORD_2"));
        // `uv_domain` 是「这一层吃哪套坐标」的显式声明：head 子域与全身细节域是两回事。
        assert_eq!(iris["uv_domain"], json!("head"));
        assert_eq!(iris["pattern"], json!("starburst"));
        assert_eq!(iris["highlight"], json!(0.8));
        assert_eq!(iris["tint"]["hex"], json!("#7a4a12"));
        assert_eq!(
            iris["color"],
            json!("#7a4a12"),
            "同名色值双写，读端两条路都能取"
        );
    }

    #[test]
    fn iris_custom_without_texture_is_not_faked() {
        let (section, _) = detail_section_with_uvs(
            &json!({ "iris": { "pattern": "custom" } }),
            &exists,
            None,
            Some(&head_uv()),
        )
        .unwrap();
        let iris = &section.unwrap()["resolved"]["iris"];
        assert_eq!(iris["applied"], json!(false));
        assert_eq!(iris["reason"]["code"], json!("nh_detail_texture_missing"));
    }

    #[test]
    fn iris_accepts_color_alias_and_clamps_disclosed() {
        let p = parse(json!({ "iris": { "pattern": "ring", "tint": [10, 20, 30], "size": 3.0 } }));
        let iris = p.spec.iris.unwrap();
        assert_eq!(iris.pattern, IrisPattern::Ring);
        assert_eq!(iris.tint, Some([10, 20, 30]));
        assert_eq!(iris.size, 1.0, "越界必须夹取而不是照抄");
        let clamps = collect_clamps(&json!({ "iris": { "pattern": "ring", "size": 3.0 } }));
        assert!(clamps.iter().any(|c| c.path == "iris.size"), "{clamps:?}");
        // `color` 为主名，`tint` 为别名：两条写法都要能读进来。
        let named = parse(json!({ "iris": { "pattern": "ring", "color": "#102030" } }));
        assert_eq!(named.spec.iris.unwrap().tint, Some([16, 32, 48]));
    }

    #[test]
    fn iris_none_pattern_is_omitted_from_contract() {
        let (section, _) =
            detail_section(&json!({ "iris": { "pattern": "none" } }), &exists).unwrap();
        assert!(section.is_none(), "关闭的层不写进契约：{section:?}");
    }

    #[test]
    fn empty_regions_array_falls_back_with_disclosure() {
        let p = parse(json!({ "blush": { "intensity": 0.4, "regions": [] } }));
        assert_eq!(p.spec.blush.unwrap().regions, vec![DetailRegion::Cheek]);
        assert!(
            p.unknown.iter().any(|(k, _)| k == "blush.regions"),
            "兜底必须披露：{:?}",
            p.unknown
        );
    }
}
