//! `nh-body`：体型控制（根外部缩放 + 顶点形态键，两条通道）。
//!
//! ## P0 硬原则：体型不写骨骼局部 TRS
//!
//! 任何写进骨骼 `translation` / `rotation` / `scale` 的体型量，都会被动作包里同分量的
//! 轨道在播放瞬间**覆写**（UE 惯例：动画 track 直接覆写目标分量），结果是「静止好看、
//! 一动就回原样」；非均匀 `scale` 还会被子树旋转放大成剪切。这两条都不可接受，因此：
//!
//! | 参数组 | 通道 | 实现 |
//! |---|---|---|
//! | 身高（1） | 根外部缩放 | `BodyRootScale`：pivot 取脚底中点，脚底位移恒 0 |
//! | 长度（7） | morph | 顶点位移直接改骨长观感，**接地锚定**（脚底 y 不动） |
//! | 横向 / 体量（11） | morph | `nh_body_*` 形态键，按身高带 + 骨盆径向生成 delta |
//! | 比例（4） | morph | 头身比（含头部闸门）、手/脚长、肩斜（`clavicle` 旋转改用顶点位移） |
//!
//! 由此得到三条可验证性质：
//! 1. **任意体型组合下，骨骼局部 TRS 字节级不变** → 动画与体型天然正交，零回归；
//! 2. 身高只是运行时外部缩放，资产内不钉死身高，换身高不改资产；
//! 3. 四个骨骼型算法（`GlobalLength` / `Segments` / `LeafScale` / `Rotate`）降级为
//!    **检测到即报错**（[`solve_body_checked`]），绝不静默执行。
//!
//! 命名空间与本模块外的两套既有通道**完全隔离**：
//! - 捏脸静态形态键：`shape_*`（[`nh_face::SHAPE_KEYS`]）；
//! - ARKit 52 表情通道：`[browDownLeft, jawOpen, ...]`。
//!
//! 体型形态键统一 `nh_body_` 前缀，冲突检测见 [`BodyCatalog::namespace_conflicts`]。

pub mod catalog;
pub mod field;
pub mod garment;
pub mod landing;
pub mod solve;

pub use catalog::{
    BodyCatalog, BodyChannel, BodyGroup, BodyParam, BodyRule, BODY_MORPH_PREFIX, BODY_SCHEMA,
    GLOBAL_LENGTH_ANCHORS, REFERENCE_HEIGHT,
};
pub use field::{
    bake_body_shape_keys, bake_body_shape_keys_on, bake_body_shape_keys_with, body_frame,
    region_of, AnatomyAnchor, AnatomyAnchors, AnatomyFacing, AnatomySpec, BodyFieldBake,
    BodyFieldOptions, BodyFrame, BodyMorphStat, BodyRegion, BodyShape,
};
pub use garment::{
    bake_garment_shape_keys, bake_garment_shape_keys_with, reshape_garment, reshape_garment_masked,
    shrinkwrap_options, CullReason, GarmentBake, GarmentFieldOptions, ReshapeOptions,
    ReshapeOutcome, GARMENT_OFFSET_MORPH, GARMENT_RESHAPE_MORPH, GARMENT_SNAP_MORPH,
};
pub use landing::{
    effective_value, land_body_shape, land_body_shape_targets, BodyBoneLanding, LandedParam,
    LENGTH_AMPLITUDE, LENGTH_CHANNELS, ROTATION_AMPLITUDE_DEG, ROTATION_CHANNELS,
};
pub use solve::{
    body_capsule, check_shear, measured_height, resolve_anim_conflicts, resolve_morph_conflicts,
    rest_foot_y, rest_height, solve_body, solve_body_checked, solve_body_with, AnimPolicy,
    BodyCapsule, BodyNote, BodyOutput, BodyRecipe, BodyRootScale, ParamResult, RootMotionPolicy,
    SolveOptions,
};
