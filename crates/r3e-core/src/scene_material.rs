//! 场景材质资源引用体系（M1-S4-A）。
//!
//! 与 [`crate::SurfaceMaterial`] 的分工：
//!
//! - `SurfaceMaterial` 是**节点内联**的三个标量旋钮（metallic / roughness / emissive），
//!   语义是「这个物件表面怎么反光」，随物件一起写在 `objects[]` 里；
//! - `SceneMaterialDecl` 是**场景级材质表**的一行：名字 + 同样的三标量 + 五张贴图路径
//!   + uv 缩放。节点通过 `materialRef` 按名字引用它，一份材质可被多个节点复用。
//!
//! 为什么不复用网格的 `asset:path#mesh` 语法：`asset:` 指的是「资产文件里的网格/材质槽」，
//! 走资产导入通道、解析结果是运行期 `AssetId`；`materialRef` 指的是「本场景 `materials[]`
//! 里的一行」，纯文档层寻址、不需要导入。两套语义混在一个字符串里，改一次路径就会同时
//! 影响「资产重导」与「文档校验」两条链路，所以这里**独立命名空间**。
//!
//! 表语义与 [`crate::TerrainPatch`] / [`crate::LocalLight`] 完全同构：
//!
//! - `name` 是唯一主键，重复写同名 = 整体覆盖（顺序不变）；
//! - 上限 [`SCENE_MATERIAL_MAX`] **只拦新增、不拦覆盖**；
//! - 入参一律经 [`SceneMaterialDecl::sanitized`] 收敛，NaN / 越界 / 名字拼空格污染不了场景。

use serde::{Deserialize, Serialize};

use std::path::Path;

use crate::material::DEFAULT_ROUGHNESS;
use crate::{AssetId, Scene, SurfaceMaterial};

/// 材质表上限（只拦新增）。64 份材质足够覆盖一个关卡的表面种类，也让快照与哈希有界。
pub const SCENE_MATERIAL_MAX: usize = 64;

/// 材质名长度上限（字符数，按 `char` 边界截断，不切坏 UTF-8）。
pub const SCENE_MATERIAL_NAME_MAX_LEN: usize = 64;

/// 贴图路径长度上限（字符数）。超长路径按字符截断——这类路径几乎必然是拼错了。
pub const TEXTURE_PATH_MAX_LEN: usize = 260;

/// uv 缩放下限。`<= 0` 与 NaN 一律按「不缩放」（`1.0`）处理。
pub const UV_SCALE_MIN: f32 = 0.01;

/// uv 缩放上限。再大的平铺意味着贴图已经糊成一片噪点，直接夹住。
pub const UV_SCALE_MAX: f32 = 1024.0;

/// G2：uv 偏移上限（各轴）。超出一个平铺周期就没有意义，夹住避免采样跑飞。
pub const UV_OFFSET_MAX: f32 = 8.0;

/// G2：uv 旋转上限（弧度）。±π 已覆盖全部方向，再大只是绕圈。
pub const UV_ROTATION_MAX: f32 = std::f32::consts::PI;

/// normal A 视差强度上限。视差偏移 = 高度 × 强度 × 切线空间视线的 xy/z，
/// 超过这个上限图案会自己穿帮（采样跑出面片、边缘撕裂），直接夹住。
/// 0 = 关闭，缺省值；典型有效区间 [0.02, 0.15]。
pub const PARALLAX_STRENGTH_MAX: f32 = 0.25;

/// alpha 裁剪阈值上限（glTF `alphaMode=MASK` 的 `alphaCutoff` 口径）。
/// 0 = 不裁剪（缺省，旧画面逐像素一致）；>0 时片元 alpha 小于阈值即丢弃。
pub const ALPHA_CUTOFF_MAX: f32 = 1.0;

/// 造边 RIM 强度上限（P9）：0..1，作为自发光色的混合权重。
pub const RIM_INTENSITY_MAX: f32 = 1.0;
/// 造边 RIM 幂次范围（P9）：[0.5, 16]，越大边缘越窄。
pub const RIM_POWER_MIN: f32 = 0.5;
pub const RIM_POWER_MAX: f32 = 16.0;

/// 材质行的五个贴图槽名（顺序即文件里的书写顺序，也是校验 / 哈希的遍历顺序）。
pub const TEXTURE_SLOTS: [&str; 5] = [
    "albedo",
    "normal",
    "metallicRoughness",
    "occlusion",
    "emissiveMap",
];

fn default_uv_scale() -> [f32; 2] {
    [1.0, 1.0]
}

/// 场景材质表的一行：名字 + 三标量 + 五张贴图路径 + uv 缩放。
///
/// 标量口径与 [`SurfaceMaterial`] 严格一致（同一个 `sanitized` 实现），这样「内联材质」
/// PBR 扩展 uniform 的 6 个 vec4 打包结果。
pub type PbrExtrasPacked = (
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [f32; 4],
);

/// 与「引用材质」在数值语义上不会漂移：改一个地方，两条路径同时生效。
/// PBR 第二阶段：材质扩展参数（clearcoat / anisotropy / transmission / sheen）。
/// 全部缺省 0 = 关闭，老场景零迁移。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct PbrExtras {
    /// 清漆层强度 0..1。0 = 关闭。
    pub clearcoat: f32,
    /// 清漆层粗糙度 0..1。
    pub clearcoat_roughness: f32,
    /// 各向异性强度 0..1（0 = 各向同性 GGX）。
    pub anisotropy: f32,
    /// 透射强度 0..1（0 = 不透明）。
    pub transmission: f32,
    /// 折射率 IOR 1..2.5（缺省 1.5）。
    pub ior: f32,
    /// 布料绒感强度 0..1。
    pub sheen: f32,
    /// 绒感粗糙度 0..1。
    pub sheen_roughness: f32,
    /// 绒感色调强度 0..1。
    pub sheen_tint: f32,
    /// B 级：厚度（世界单位），用于双界面折射与 Beer-Lambert 吸收。0 = 自动（退化为 1）。
    pub thickness: f32,
    /// B 级：衰减颜色（线性 RGB），光在介质中每单位厚度的透射色。缺省白 = 不吸收。
    pub attenuation_color: [f32; 3],
    /// B 级：衰减距离（世界单位），0 = 无限（无吸收）。
    pub attenuation_distance: f32,
    /// B 级：色散强度 0..1，RGB 三通道 IOR 偏移量。
    pub dispersion: f32,
    /// 自发光强度倍率（KHR_materials_emissive_strength）。1 = 不变；缺省 0 表示未声明（按 1 处理）。
    pub emissive_strength: f32,
    /// 各向异性方向角（弧度，KHR_materials_anisotropy.anisotropyRotation）。0 = 原方向。
    pub anisotropy_rotation: f32,
    /// KHR_materials_specular：specularFactor（线性，缺省 1）。
    pub specular_factor: f32,
    /// KHR_materials_specular：specularColorFactor（线性 RGB，缺省白）。
    pub specular_color: [f32; 3],
    /// KHR_materials_iridescence：iridescenceFactor（0..1，缺省 0）。
    pub iridescence: f32,
    /// KHR_materials_iridescence：iridescenceIOR（1..2.5，缺省 1.3）。
    pub iridescence_ior: f32,
    /// KHR_materials_iridescence：薄膜**最大**厚度（nm，缺省 400）。
    /// 无厚度贴图时它就是实际厚度；有贴图时按 `mix(最小, 最大, tex.g)` 插值。
    pub iridescence_thickness: f32,
    /// KHR_materials_iridescence：薄膜**最小**厚度（nm，缺省 100）。
    /// 只在挂了 `iridescenceThicknessTexture` 时有意义。
    pub iridescence_thickness_min: f32,
}
impl Default for PbrExtras {
    fn default() -> Self {
        Self {
            clearcoat: 0.0,
            clearcoat_roughness: 0.0,
            anisotropy: 0.0,
            transmission: 0.0,
            ior: 1.5,
            sheen: 0.0,
            sheen_roughness: 0.0,
            sheen_tint: 0.0,
            thickness: 0.0,
            attenuation_color: [1.0, 1.0, 1.0],
            attenuation_distance: 0.0,
            dispersion: 0.0,
            emissive_strength: 1.0,
            anisotropy_rotation: 0.0,
            specular_factor: 1.0,
            specular_color: [1.0, 1.0, 1.0],
            iridescence: 0.0,
            iridescence_ior: 1.3,
            iridescence_thickness: 400.0,
            iridescence_thickness_min: 100.0,
        }
    }
}
impl PbrExtras {
    pub fn is_neutral(&self) -> bool {
        self.clearcoat <= 0.0
            && self.anisotropy <= 0.0
            && self.transmission <= 0.0
            && self.sheen <= 0.0
            && self.dispersion <= 0.0
            && self.emissive_strength <= 1.0
            && self.anisotropy_rotation.abs() <= 1e-6
            && self.specular_factor <= 1.0
            && self.iridescence <= 0.0
    }
    pub fn pack(&self) -> PbrExtrasPacked {
        let c = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { 0.0 };
        (
            [
                c(self.clearcoat, 0., 1.),
                c(self.clearcoat_roughness, 0., 1.),
                c(self.anisotropy, 0., 1.),
                c(self.transmission, 0., 1.),
            ],
            [
                c(self.ior, 1., 2.5),
                c(self.sheen, 0., 1.),
                c(self.sheen_roughness, 0., 1.),
                c(self.sheen_tint, 0., 1.),
            ],
            [
                c(self.thickness, 0., 1e4),
                c(self.attenuation_color[0], 0., 1.),
                c(self.attenuation_color[1], 0., 1.),
                c(self.attenuation_color[2], 0., 1.),
            ],
            [
                c(self.attenuation_distance, 0., 1e4),
                c(self.dispersion, 0., 1.),
                c(self.emissive_strength, 0., 100.),
                c(
                    self.anisotropy_rotation,
                    -std::f32::consts::TAU,
                    std::f32::consts::TAU,
                ),
            ],
            [
                c(self.specular_factor, 0., 1.),
                c(self.specular_color[0], 0., 1.),
                c(self.specular_color[1], 0., 1.),
                c(self.specular_color[2], 0., 1.),
            ],
            [
                c(self.iridescence, 0., 1.),
                c(self.iridescence_ior, 1., 2.5),
                c(self.iridescence_thickness, 0., 1e4),
                0.0,
            ],
            [c(self.iridescence_thickness_min, 0., 1e4), 0.0, 0.0, 0.0],
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct SceneMaterialDecl {
    /// 唯一主键，`materialRef` 按它寻址。重复写同名 = 整体覆盖。
    pub name: String,
    /// 金属度 0..1。
    pub metallic: f32,
    /// 粗糙度 [`crate::MIN_ROUGHNESS`]`..=1`。
    pub roughness: f32,
    /// 自发光（线性 RGB），逐通道夹到 `0..=`[`crate::MAX_EMISSIVE`]。
    pub emissive: [f32; 3],
    /// PBR 第二阶段：材质扩展参数（缺省全 0，零迁移）。
    #[serde(default, skip_serializing_if = "PbrExtras::is_neutral")]
    pub extras: PbrExtras,
    /// 反照率贴图路径（相对场景文件所在目录）。
    pub albedo: Option<String>,
    /// 法线贴图路径。
    pub normal: Option<String>,
    /// 金属度 / 粗糙度打包贴图路径（glTF 口径：G 通道粗糙度、B 通道金属度）。
    pub metallic_roughness: Option<String>,
    /// 环境光遮蔽贴图路径。
    pub occlusion: Option<String>,
    /// 自发光贴图路径。
    pub emissive_map: Option<String>,
    /// 自发光贴图是否用 alpha 通道做遮罩（乘进 RGB）。缺省 `false`。
    pub emissive_alpha_mask: bool,
    /// uv 缩放，逐轴夹到 [`UV_SCALE_MIN`]`..=`[`UV_SCALE_MAX`]。
    pub uv_scale: [f32; 2],
    /// G2：uv 偏移（各轴，夹到 ±[`UV_OFFSET_MAX`]）。缺省 `[0,0]` = 不平移。
    /// 与缩放/旋转一起作用于**全部贴图**，保证法线与底色不错位。
    pub uv_offset: [f32; 2],
    /// G2：绕 uv 中心 (0.5,0.5) 的旋转角（弧度，夹到 ±[`UV_ROTATION_MAX`]）。
    /// 缺省 `0` = 不旋转，老场景逐像素一致。
    pub uv_rotation: f32,
    /// normal A 视差强度：`0` = 关闭（缺省），`>0` 时取 normal 贴图 A 通道作高度，
    /// 按切线空间视线方向偏移 uv，影响全部贴图采样。夹到 `[0, PARALLAX_STRENGTH_MAX]`。
    /// 需要挂了 normal 贴图才有意义；强度值本身就是开关，不额外占保留位。
    pub parallax_strength: f32,
    /// alpha 裁剪阈值（glTF `alphaMode=MASK`）：`0` = 关闭（缺省），`>0` 时
    /// 片元 alpha 小于阈值即丢弃。alpha 取「顶点色 a × 染色 a × 底色贴图 a」，
    /// 关闭时贴图 a 完全不参与，旧画面逐像素一致。夹到 `[0, ALPHA_CUTOFF_MAX]`。
    /// 值本身就是开关，不额外占标志位；透传到 `MaterialUniform::alpha.x`。
    pub alpha_cutoff: f32,
    /// 造边 RIM 强度（P9）：0 = 关闭（缺省，旧画面逐像素一致），>0 时按
    /// 掠射角把边缘染成自发光色。透传到 `MaterialUniform::alpha.y`。
    pub rim_intensity: f32,
    /// 造边 RIM 收束幂次（P9）：越大边缘越窄。仅 intensity>0 时有意义。
    /// 透传到 `MaterialUniform::alpha.z`。
    pub rim_power: f32,
    /// 换边模式（P10）：0 = 关闭（缺省），1 = 溶解，2 = 消融灼烧边，3 = 卡通硬边。
    /// 透传到 `MaterialUniform::edge.x`。
    pub edge_mode: u32,
    /// 换边阈值 / 溶解进度（P10）：0..1。透传到 `MaterialUniform::edge.y`。
    pub edge_threshold: f32,
    /// 换边软度 / 灼烧带宽 / 卡通档数（P10）。透传到 `MaterialUniform::edge.z`。
    pub edge_softness: f32,
    /// 自动消融速度（P10 样例）：>0 时阈值按 scene.time × 本值自动推进，
    /// 缺省 0 = 静态阈值（旧行为）。透传到 `MaterialUniform::edge.w`。
    pub edge_speed: f32,
    /// 动态材质通道（MDEX D1）：12 个可动参数的时间动画声明。
    /// 缺省全 None = 完全静态，老场景逐像素一致。
    /// 注意：通道不进 `SceneMaterialKey`，动态变化不触发 bind group 重建。
    pub animations: crate::material_anim::MaterialAnimations,
}

impl Default for SceneMaterialDecl {
    fn default() -> Self {
        Self {
            name: String::new(),
            metallic: 0.0,
            roughness: DEFAULT_ROUGHNESS,
            emissive: [0.0, 0.0, 0.0],
            extras: PbrExtras::default(),
            albedo: None,
            normal: None,
            metallic_roughness: None,
            occlusion: None,
            emissive_map: None,
            emissive_alpha_mask: false,
            uv_scale: default_uv_scale(),
            uv_offset: [0.0, 0.0],
            uv_rotation: 0.0,
            parallax_strength: 0.0,
            alpha_cutoff: 0.0,
            rim_intensity: 0.0,
            rim_power: 3.0,
            edge_mode: 0,
            edge_threshold: 0.0,
            edge_softness: 0.05,
            edge_speed: 0.0,
            animations: crate::material_anim::MaterialAnimations::default(),
        }
    }
}

impl SceneMaterialDecl {
    /// 新建一份只有标量的材质（贴图全空、uv 不缩放）。
    pub fn from_params(name: impl Into<String>, params: SurfaceMaterial) -> Self {
        Self {
            name: name.into(),
            metallic: params.metallic,
            roughness: params.roughness,
            emissive: params.emissive,
            ..Self::default()
        }
    }

    /// 只取三标量（内联材质口径）。渲染层把它当 `SurfaceMaterial` 用。
    pub fn params(&self) -> SurfaceMaterial {
        SurfaceMaterial {
            metallic: self.metallic,
            roughness: self.roughness,
            emissive: self.emissive,
        }
    }

    /// 参数收敛：名字去空白并截断、三标量走 [`SurfaceMaterial::sanitized`]、
    /// 路径去空白（空串 = 不声明）并截断、uv 缩放夹到合法区间。
    ///
    /// 这是唯一收敛入口：场景文件、doc 命令、运行期解析三条路径都必须经过它。
    pub fn sanitized(self) -> Self {
        let params = self.params().sanitized();
        Self {
            name: truncate_chars(self.name.trim(), SCENE_MATERIAL_NAME_MAX_LEN),
            metallic: params.metallic,
            roughness: params.roughness,
            emissive: params.emissive,
            extras: self.extras,
            albedo: sanitize_path(self.albedo),
            normal: sanitize_path(self.normal),
            metallic_roughness: sanitize_path(self.metallic_roughness),
            occlusion: sanitize_path(self.occlusion),
            emissive_map: sanitize_path(self.emissive_map),
            emissive_alpha_mask: self.emissive_alpha_mask,
            uv_scale: [
                sanitize_uv_scale(self.uv_scale[0]),
                sanitize_uv_scale(self.uv_scale[1]),
            ],
            uv_offset: [
                sanitize_uv_offset(self.uv_offset[0]),
                sanitize_uv_offset(self.uv_offset[1]),
            ],
            uv_rotation: sanitize_uv_rotation(self.uv_rotation),
            parallax_strength: sanitize_parallax_strength(self.parallax_strength),
            alpha_cutoff: sanitize_alpha_cutoff(self.alpha_cutoff),
            rim_intensity: sanitize_rim_intensity(self.rim_intensity),
            rim_power: sanitize_rim_power(self.rim_power),
            edge_mode: self.edge_mode.min(4),
            edge_threshold: sanitize_rim_intensity(self.edge_threshold),
            edge_softness: if !self.edge_softness.is_finite() || self.edge_softness < 0.0 {
                0.05
            } else {
                self.edge_softness.min(1.0)
            },
            edge_speed: if !self.edge_speed.is_finite() || self.edge_speed < 0.0 {
                0.0
            } else {
                self.edge_speed.min(10.0)
            },
            animations: self.animations.sanitized(),
        }
    }

    /// 名字是否为空（收敛后）。空名材质不可被引用，等同无效。
    pub fn is_unnamed(&self) -> bool {
        self.name.is_empty()
    }

    /// 五个槽位里声明了路径的那些，按 [`TEXTURE_SLOTS`] 的顺序产出 `(槽名, 路径)`。
    ///
    /// 校验器判「文件是否存在」、哈希算指纹、运行期解析资产都用这一个迭代器，
    /// 保证「加了槽位就自动被三处消费」，不用分别改三份 matcher。
    pub fn textures(&self) -> impl Iterator<Item = (&'static str, &str)> {
        let slots = [
            (TEXTURE_SLOTS[0], self.albedo.as_deref()),
            (TEXTURE_SLOTS[1], self.normal.as_deref()),
            (TEXTURE_SLOTS[2], self.metallic_roughness.as_deref()),
            (TEXTURE_SLOTS[3], self.occlusion.as_deref()),
            (TEXTURE_SLOTS[4], self.emissive_map.as_deref()),
        ];
        slots
            .into_iter()
            .filter_map(|(slot, path)| path.map(|p| (slot, p)))
    }

    /// 声明了几张贴图。
    pub fn texture_count(&self) -> usize {
        self.textures().count()
    }

    /// 五个槽位的**裸路径**（按 [`TEXTURE_SLOTS`] 顺序，未声明的给 `None`）。
    ///
    /// 与 [`Self::textures`] 的区别：那个跳过未声明槽、给的是 `(&'static str, &str)`，
    /// 适合「校验存在性」；这个给固定 5 元组，适合「按槽位下标填渲染侧字段」。
    pub fn texture_paths(&self) -> [Option<&str>; 5] {
        [
            self.albedo.as_deref(),
            self.normal.as_deref(),
            self.metallic_roughness.as_deref(),
            self.occlusion.as_deref(),
            self.emissive_map.as_deref(),
        ]
    }

    /// 把一份场景材质解析成渲染层直吃的 [`crate::mesh::MaterialData`]。
    ///
    /// 贴图槽填的是 `(AssetId, 0)`：`AssetId` 由**解析后的绝对路径**散列得到，
    /// 与 `r3e_asset::import_texture` 给独立图片分配的 id 是同一个函数、同一串路径，
    /// 因此「文档层写路径」与「运行期导入像素」不需要共享任何映射表就能对上。
    ///
    /// `base_dir` 是场景文件所在目录（相对路径按它解析）。给 `None` 时相对路径原样
    /// 参与散列——这只在「路径本来就是绝对路径」时可靠，调用方应尽量传真实目录。
    pub fn to_material_data(&self, base_dir: Option<&Path>) -> crate::mesh::MaterialData {
        let ids = self.texture_asset_ids(base_dir);
        crate::mesh::MaterialData {
            name: self.name.clone(),
            pbr_extras: self.extras,
            ext_transmission_texture: None,
            ext_thickness_texture: None,
            ext_anisotropy_texture: None,
            ext_clearcoat_texture: None,
            ext_clearcoat_roughness_texture: None,
            ext_clearcoat_normal_texture: None,
            ext_specular_texture: None,
            ext_specular_color_texture: None,
            ext_sheen_color_texture: None,
            ext_sheen_roughness_texture: None,
            ext_iridescence_texture: None,
            ext_iridescence_thickness_texture: None,
            base_color: [1.0, 1.0, 1.0, 1.0],
            emissive_factor: [0.0, 0.0, 0.0],
            uv_rotation: self.uv_rotation,
            // 场景材质表的 uv 变换是材质级（`uv_scale` / `uv_offset` / `uv_rotation`），
            // 不表达逐贴图的 `KHR_texture_transform`，槽位表保持恒等。
            slot_uv: [crate::uv_transform::UvTransform::IDENTITY;
                crate::uv_transform::UV_SLOT_COUNT],
            metallic: self.metallic,
            roughness: self.roughness,
            base_color_texture: slot_handle(ids[0]),
            normal_texture: slot_handle(ids[1]),
            roughness_texture: slot_handle(ids[2]),
            // 场景材质表的第三个槽位本身就叫 metallicRoughness，按 glTF 语义
            // G=roughness、B=metallic；只在挂了该贴图时置位，无贴图保持旧行为。
            roughness_is_packed: ids[2].is_some(),
            occlusion_texture: slot_handle(ids[3]),
            // AO 合并：metallicRoughness 与 occlusion 声明了同一张图时，
            // shader 复用那次采样读 R 通道；路径不同则各走各的绑定。
            ao_is_packed: match (ids[2], ids[3]) {
                (Some(mr), Some(ao)) => mr == ao,
                _ => false,
            },
            emissive_texture: slot_handle(ids[4]),
            emissive_alpha_mask: self.emissive_alpha_mask,
            uv_scale: self.uv_scale,
            parallax_strength: self.parallax_strength,
            alpha_cutoff: self.alpha_cutoff,
            double_sided: false,
            // 场景材质表没有 alphaMode / unlit 概念，保持旧路径。
            alpha_blend: false,
            unlit: false,
        }
    }

    /// 五张贴图各自解析到的 `AssetId`（未声明的给 `None`）。
    ///
    /// 注意：这里**只算 id、不碰磁盘**——文件是否存在由校验器负责
    /// （`material.texture_missing`），渲染链路拿到的是「该去哪找」而不是「找到了没有」。
    pub fn texture_asset_ids(&self, base_dir: Option<&Path>) -> [Option<AssetId>; 5] {
        let paths = self.texture_paths();
        let mut out = [None; 5];
        for (slot, path) in out.iter_mut().zip(paths.iter()) {
            if let Some(rel) = path {
                *slot = Some(AssetId::from_path(&resolve_texture_path(base_dir, rel)));
            }
        }
        out
    }
}

/// 把声明里的贴图路径解析成「参与 `AssetId` 散列的绝对路径字符串」。
///
/// 三条规则，缺一条就会出现「文档说 A、运行期找 B」：
///
/// 1. **绝对路径原样用**（只把反斜杠统一成正斜杠，与 [`sanitize_path`] 同口径）；
/// 2. 相对路径拼到 `base_dir` 上；
/// 3. 没有 `base_dir` 时原样返回——调用方自己有责任保证路径可解析。
///
/// 这里不做 `canonicalize`：它要碰磁盘、还会把不存在的路径变成错误，
/// 而散列必须对「文件尚未创建」的场景也稳定可算。
pub fn resolve_texture_path(base_dir: Option<&Path>, rel: &str) -> String {
    let unified = rel.trim().replace('\\', "/");
    let path = Path::new(&unified);
    match (path.is_absolute(), base_dir) {
        (true, _) | (_, None) => unified,
        (false, Some(dir)) => {
            let joined = dir.join(&unified);
            joined.to_string_lossy().replace('\\', "/")
        }
    }
}

fn slot_handle(id: Option<AssetId>) -> Option<(AssetId, u32)> {
    // 独立图片资产里恒有且仅有一条贴图记录，下标固定 0（见 `r3e_asset::texture_import`）。
    id.map(|asset| (asset, 0))
}

/// 贴图路径收敛：去首尾空白，空串归一成 `None`，超长按字符截断；反斜杠统一成正斜杠。
///
/// 统一斜杠是为了让「`tex\a.png` 与 `tex/a.png`」在哈希与存在性判定里是同一个路径——
/// Windows 上两种写法都合法，不归一就会出现「改一个斜杠哈希变了但文件没变」。
fn sanitize_path(path: Option<String>) -> Option<String> {
    let raw = path?;
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_chars(&trimmed, TEXTURE_PATH_MAX_LEN))
}

/// uv 缩放收敛：非有限值 / 非正值回到 `1.0`（不缩放），超上限夹到 [`UV_SCALE_MAX`]。
fn sanitize_uv_scale(v: f32) -> f32 {
    if !v.is_finite() || v < UV_SCALE_MIN {
        return 1.0;
    }
    v.min(UV_SCALE_MAX)
}

/// G2 uv 偏移收敛：非有限回 0，夹到 ±[`UV_OFFSET_MAX`]。
fn sanitize_uv_offset(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    v.clamp(-UV_OFFSET_MAX, UV_OFFSET_MAX)
}

/// G2 uv 旋转收敛：非有限回 0，夹到 ±[`UV_ROTATION_MAX`]。
fn sanitize_uv_rotation(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    v.clamp(-UV_ROTATION_MAX, UV_ROTATION_MAX)
}

/// 视差强度收敛：非有限值 / 负值回到 `0.0`（关闭视差），超上限夹到 [`PARALLAX_STRENGTH_MAX`]。
/// 与 build_full 的第二道收敛同口径——即使绕过文档层直接构造，GPU 侧也不会收到 NaN 或爆炸值。
fn sanitize_parallax_strength(v: f32) -> f32 {
    if !v.is_finite() || v < 0.0 {
        return 0.0;
    }
    v.min(PARALLAX_STRENGTH_MAX)
}

/// alpha 裁剪阈值收敛：非有限值 / 负值回到 `0.0`（关闭裁剪），超上限夹到
/// [`ALPHA_CUTOFF_MAX`]。与打包层第二道收敛同口径。
fn sanitize_alpha_cutoff(v: f32) -> f32 {
    if !v.is_finite() || v < 0.0 {
        return 0.0;
    }
    v.min(ALPHA_CUTOFF_MAX)
}

/// RIM 强度收敛：非有限值 / 负值回到 `0.0`（关闭 RIM），超上限夹到
/// [`RIM_INTENSITY_MAX`]。与打包层第二道收敛同口径。
fn sanitize_rim_intensity(v: f32) -> f32 {
    if !v.is_finite() || v < 0.0 {
        return 0.0;
    }
    v.min(RIM_INTENSITY_MAX)
}

/// RIM 幂次收敛：非有限值回到 `RIM_POWER_MIN` 缺省，夹到 [MIN, MAX]。
fn sanitize_rim_power(v: f32) -> f32 {
    if !v.is_finite() {
        return RIM_POWER_MIN;
    }
    v.clamp(RIM_POWER_MIN, RIM_POWER_MAX)
}

/// 按 `char` 边界截断到 `max` 个字符（不切坏 UTF-8）。
fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect()
}

/// 材质引用收敛：去首尾空白，空串归一成 `None`，超长按字符截断。
///
/// `materialRef` 是纯名字寻址（不是路径），所以不做斜杠归一。
pub fn normalize_material_ref(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_chars(trimmed, SCENE_MATERIAL_NAME_MAX_LEN))
}

/// 场景层面的材质表操作：按 name 覆盖式写入（同名原地替换、顺序不变）。
///
/// 与 [`crate::terrain::upsert_patch`] 同一套语义：**上限只拦新增、不拦覆盖**。
/// 返回 `true` 表示写入生效（新建或覆盖），`false` 表示名字收敛后为空，或表已满且是新名字。
pub fn upsert_material(materials: &mut Vec<SceneMaterialDecl>, decl: SceneMaterialDecl) -> bool {
    let decl = decl.sanitized();
    if decl.name.is_empty() {
        return false;
    }
    if let Some(slot) = materials.iter_mut().find(|m| m.name == decl.name) {
        *slot = decl;
        return true;
    }
    if materials.len() >= SCENE_MATERIAL_MAX {
        return false;
    }
    materials.push(decl);
    true
}

/// 按 name 移除；返回是否真的删掉了。
pub fn remove_material(materials: &mut Vec<SceneMaterialDecl>, name: &str) -> bool {
    match materials.iter().position(|m| m.name == name) {
        Some(idx) => {
            materials.remove(idx);
            true
        }
        None => false,
    }
}

/// 按 name 查一份材质。
pub fn find_material<'a>(
    materials: &'a [SceneMaterialDecl],
    name: &str,
) -> Option<&'a SceneMaterialDecl> {
    materials.iter().find(|m| m.name == name)
}

/// 把加载来的材质表整体收敛：丢空名、同名后者覆盖前者、超上限截断。
pub fn normalize_all(materials: Vec<SceneMaterialDecl>) -> Vec<SceneMaterialDecl> {
    let mut out: Vec<SceneMaterialDecl> = Vec::new();
    for decl in materials {
        if decl.name.trim().is_empty() {
            continue;
        }
        let _ = upsert_material(&mut out, decl);
    }
    out
}

/// 场景侧的材质读写口：内联材质（`Node::material`）、场景材质表（`materials[]`）
/// 与节点引用（`materialRef`）三者的读写全部收在这里。
///
/// 为什么不在 `scene.rs` 里：那个文件已挂在体量门禁的债务白名单上（不得再长），
/// 而这些方法的主题恰好就是「材质」，与本文档同源，拆出来两边都更好读。
impl Scene {
    /// 读取物件当前生效的材质。
    ///
    /// 物件不存在返回 `None`；物件存在但没声明材质时返回缺省材质
    /// （与渲染侧「回退到网格资产材质 / 默认材质」的可见结果一致）。
    pub fn material_of(&self, name: &str) -> Option<SurfaceMaterial> {
        self.find(name)
            .map(|n| n.material.unwrap_or_default().sanitized())
    }

    /// 整体写入物件材质。写入前统一收敛（NaN / inf / 超界值不进场景）。
    ///
    /// 返回 `false` 表示物件不存在。
    pub fn set_material(&mut self, name: &str, material: SurfaceMaterial) -> bool {
        match self.find_mut(name) {
            Some(node) => {
                node.material = Some(material.sanitized());
                true
            }
            None => false,
        }
    }

    /// 只改 metallic / roughness，保留已有 emissive。
    pub fn set_material_params(&mut self, name: &str, metallic: f32, roughness: f32) -> bool {
        let mut material = self.material_of(name).unwrap_or_default();
        material.metallic = metallic;
        material.roughness = roughness;
        self.set_material(name, material)
    }

    /// 只改自发光（线性 RGB），保留 metallic / roughness。
    pub fn set_emissive(&mut self, name: &str, emissive: [f32; 3]) -> bool {
        let mut material = self.material_of(name).unwrap_or_default();
        material.emissive = emissive;
        self.set_material(name, material)
    }

    /// 撤销物件级材质覆盖，回退到网格资产 / 默认材质。返回 `false` 表示物件不存在。
    pub fn clear_material(&mut self, name: &str) -> bool {
        match self.find_mut(name) {
            Some(node) => {
                node.material = None;
                true
            }
            None => false,
        }
    }

    /// 设置物件的场景材质引用（M1-S4-A）。`None` 表示清除引用。
    ///
    /// 只做名字收敛与节点存在性判断，**不判材质是否在 `materials[]` 里**、也不判与内联
    /// 材质是否冲突：这两件事都是「文档层可见、可跨命令修正」的语义问题，交给校验器
    /// （`material.ref_missing` / `material.ref_conflict`）而不是写点。
    ///
    /// 返回值：`true` = 真的改动了；`false` = 物件不存在，或引用值未变。
    pub fn set_node_material_ref(&mut self, name: &str, material: Option<&str>) -> bool {
        let wanted = self::normalize_material_ref(material.map(|m| m.to_string()));
        match self.find_mut(name) {
            Some(node) if node.material_ref != wanted => {
                node.material_ref = wanted;
                true
            }
            _ => false,
        }
    }

    /// 清除物件的场景材质引用（回到「不引用」）。返回 `false` 表示物件不存在。
    pub fn clear_node_material_ref(&mut self, name: &str) -> bool {
        match self.find_mut(name) {
            Some(node) => {
                node.material_ref = None;
                true
            }
            None => false,
        }
    }

    /// 读物件的材质引用名字。物件不存在时返回 `None`（与「存在但没引用」同形，
    /// 需要区分时先用 [`Scene::node`] 判存在）。
    pub fn material_ref_of(&self, name: &str) -> Option<&str> {
        self.find(name)?.material_ref.as_deref()
    }

    /// 按名字取场景材质表的一行（M1-S4-A）。
    ///
    /// 表本身由 `upsert` 维护唯一性，但仍按「同名取第一条」实现：
    /// 手工编辑过的场景文件可能带重复行（校验器会报 `material.dup_name`），
    /// 这种情况下渲染不该 panic，取第一条即可。
    pub fn material_decl(&self, name: &str) -> Option<&SceneMaterialDecl> {
        self.materials.iter().find(|decl| decl.name == name)
    }

    /// 设置材质贴图的解析基准目录（M1-S4-A）。不进序列化，见字段注释。
    pub fn set_texture_base_dir(&mut self, dir: Option<std::path::PathBuf>) {
        self.texture_base_dir = dir;
    }

    /// 物件最终使用的场景材质（引用存在且表里能找到才返回）。
    ///
    /// 三种情况都返回 `None`：没引用、引用的名字在表里不存在（校验器会报
    /// `material.ref_missing`）、物件本身不存在。渲染层拿到 `None` 就走原路径。
    pub fn node_scene_material(&self, id: crate::NodeId) -> Option<&SceneMaterialDecl> {
        let node = self.get(id)?;
        self.material_decl(node.material_ref.as_deref()?)
    }
}

#[cfg(test)]
#[path = "scene_material_tests.rs"]
mod tests;
