//! 与图形 API 无关的 CPU 侧网格数据。
//!
//! 这一层只描述「顶点长什么样」与「索引怎么排」，既不用 wgpu 类型，
//! 也不认识任何模型文件格式，供渲染层与资产层（`r3e-asset`）共同复用。

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};

use crate::{aabb::Aabb, morph::MorphSet, splat::SplatCloud, AssetId, MeshRef};

/// 缺省切线：`+X` 方向、手性 +1（表示「尚未按 UV 计算过切线」）。
pub const DEFAULT_TANGENT: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// 统一顶点格式：位置 + 法线 + 第一套 UV + 蒙皮（P4）+ 切线（扩展二十一）。
///
/// 使用 `#[repr(C)]` + `Pod` 是为了让渲染层能直接把切片当作字节上传，
/// 但类型本身不依赖任何 wgpu API。
///
/// 蒙皮字段在 P4 加入：`joints` 是关节槽位下标（对应 `SkinInstance::joint_matrices`），
/// `weights` 是对应权重。**非蒙皮顶点两者全为 0**，着色器据此走「不做蒙皮」分支，
/// 因此同一份顶点布局能同时服务内置网格与蒙皮资产网格。
///
/// `tangent` 在扩展二十一加入（`xyz` = 切线，`w` = 手性 ±1），供法线贴图构造 TBN。
/// 缺省值是 `(1, 0, 0, 1)`，即「未计算切线」；真正需要的网格由
/// [`MeshData::recompute_tangents`] 从位置与 UV 现算（见 `crate::tangent`）。
///
/// B3 加入两段（`STRIDE` 72 → 96）：
///
/// * `color` —— glTF `COLOR_0`。缺省 **白** `(1,1,1,1)`，乘法恒等，
///   所以没有 COLOR_0 的资产上传的是「不改变任何像素」的值；
/// * `uv1` —— glTF `TEXCOORD_1`。缺省 `(0,0)`。哪张贴图用哪套 UV 由
///   材质的 `uv_set_mask` 逐槽决定（见 `MaterialData::uv_set_mask`）。
///
/// 这两段**不进主着色器的输入声明**：主 `VsIn` 里没有 `@location(12/13)`，
/// naga 会把顶点布局里多出来的属性当作「管线没用到」直接忽略，
/// 因此不含这两项的资产代码与字节流都保持原样（零迁移由构造保证）。
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// 每顶点最多 4 个关节下标（P4）。
    pub joints: [u16; 4],
    /// 每顶点最多 4 个权重，和为 1；非蒙皮顶点为 0（P4）。
    pub weights: [f32; 4],
    /// 切线空间基：`xyz` = 切线方向，`w` = 手性（`bitangent = cross(N, T) * w`）。
    pub tangent: [f32; 4],
    /// 顶点色（B3）：glTF `COLOR_0`，线性、RGBA。缺省白（乘法恒等）。
    pub color: [f32; 4],
    /// 第二套 UV（B3）：glTF `TEXCOORD_1`。缺省 0。
    pub uv1: [f32; 2],
}

/// 缺省顶点色：白，且 alpha=1 —— 作为乘子时数学上恒等。
pub const DEFAULT_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

impl Default for Vertex {
    fn default() -> Self {
        Self::new([0.0; 3], [0.0; 3], [0.0; 2])
    }
}

impl Vertex {
    /// 默认切线的顶点（切线待 [`MeshData::recompute_tangents`] 补齐）。
    pub const fn new(position: [f32; 3], normal: [f32; 3], uv: [f32; 2]) -> Self {
        Self {
            position,
            normal,
            uv,
            joints: [0; 4],
            weights: [0.0; 4],
            tangent: DEFAULT_TANGENT,
            color: DEFAULT_COLOR,
            uv1: [0.0; 2],
        }
    }

    /// 带蒙皮权重的顶点（P4）。
    pub const fn skinned(
        position: [f32; 3],
        normal: [f32; 3],
        uv: [f32; 2],
        joints: [u16; 4],
        weights: [f32; 4],
    ) -> Self {
        Self {
            position,
            normal,
            uv,
            joints,
            weights,
            tangent: DEFAULT_TANGENT,
            color: DEFAULT_COLOR,
            uv1: [0.0; 2],
        }
    }

    /// 显式给出切线的顶点。
    pub const fn with_tangent(mut self, tangent: [f32; 4]) -> Self {
        self.tangent = tangent;
        self
    }

    /// 带上顶点色（B3：glTF `COLOR_0`）。
    pub const fn with_color(mut self, color: [f32; 4]) -> Self {
        self.color = color;
        self
    }

    /// 带上第二套 UV（B3：glTF `TEXCOORD_1`）。
    pub const fn with_uv1(mut self, uv1: [f32; 2]) -> Self {
        self.uv1 = uv1;
        self
    }

    /// 顶点色是否是「白」—— 白即乘法恒等，可以整条顶点色路径省掉。
    pub fn color_is_white(&self) -> bool {
        self.color == DEFAULT_COLOR
    }

    /// 切线（`Vec3`）；手性见 [`Vertex::tangent_handedness`]。
    pub fn tangent(&self) -> Vec3 {
        Vec3::new(self.tangent[0], self.tangent[1], self.tangent[2])
    }

    /// 切线手性 ±1；非有限值按 +1 处理。
    pub fn tangent_handedness(&self) -> f32 {
        if self.tangent[3] < 0.0 {
            -1.0
        } else {
            1.0
        }
    }

    /// 是否带蒙皮权重。
    pub fn is_skinned(&self) -> bool {
        self.weights.iter().any(|w| *w > 0.0)
    }

    pub fn position(&self) -> Vec3 {
        Vec3::from(self.position)
    }

    pub fn normal(&self) -> Vec3 {
        Vec3::from(self.normal)
    }

    pub fn uv(&self) -> Vec2 {
        Vec2::from(self.uv)
    }
}

/// CPU 侧三角网格：顶点数组 + 32 位索引。
#[derive(Debug, Clone, Default)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// glTF primitive mode（0=POINTS,1=LINES,2=LINE_LOOP,3=LINE_STRIP,
    /// 4=TRIANGLES,5=TRIANGLE_STRIP,6=TRIANGLE_FAN）。渲染层据此选 topology。
    /// 缺省 4（三角形），既有构造路径零迁移。
    pub primitive_mode: u8,
    /// 扩展三十六：顶点形变形状（表情 / 口型）。空表示该网格没有 morph 能力。
    ///
    /// 与 `vertices` 共享顶点下标空间，长度必须等于 `vertices.len()` ——
    /// 渲染层上传前会按这个数校验，不通过就当没有形状（见 [`MorphSet::validate_against`]）。
    pub morph: MorphSet,
    /// C-5：该网格的 **`NORMAL` 属性是否真的来自资产**。
    ///
    /// 缺 `NORMAL` 时导入端会现算一组法线（`air::normalize::recalc_normals`），
    /// 那是为了让三角网格看起来正常；但参考渲染器对「非三角图元 + 无法线」
    /// 另有一条规则：**跳过全部光照，只输出 baseColor + emissive**。
    /// 所以必须区分「资产给了法线」与「我们自己补的法线」。
    ///
    /// 缺省 `true`（既有构造路径都带法线），零迁移。
    pub has_explicit_normals: bool,
}

impl MeshData {
    pub fn new(vertices: Vec<Vertex>, indices: Vec<u32>) -> Self {
        Self {
            vertices,
            indices,
            primitive_mode: 4,
            morph: MorphSet::default(),
            has_explicit_normals: true,
        }
    }

    /// 挂上一组形变形状（链式）。
    pub fn with_morph(mut self, morph: MorphSet) -> Self {
        self.morph = morph;
        self
    }

    /// 是否带形变形状。
    pub fn has_morph(&self) -> bool {
        !self.morph.is_empty()
    }

    /// 由「位置 / 法线 / UV（可选）」三组平行数组拼装顶点。
    ///
    /// 数组长度不一致时按最短的长度截断，避免越界；UV 缺省填 0。
    pub fn from_arrays(
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        uvs: Option<&[[f32; 2]]>,
        indices: Vec<u32>,
    ) -> Self {
        let count = positions.len().min(normals.len());
        let mut vertices = Vec::with_capacity(count);
        for (i, (pos, nrm)) in positions.iter().zip(normals.iter()).enumerate() {
            let uv = uvs.and_then(|u| u.get(i).copied()).unwrap_or([0.0, 0.0]);
            vertices.push(Vertex::new(*pos, *nrm, uv));
        }
        Self {
            vertices,
            indices,
            primitive_mode: 4,
            morph: MorphSet::default(),
            has_explicit_normals: true,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty() || self.indices.is_empty()
    }

    /// 由「位置 / 法线 / UV / 蒙皮权重」平行数组拼装顶点（P4）。
    ///
    /// `joints` / `weights` 为 `None` 时蒙皮字段填 0，等价于非蒙皮网格；
    /// 位置数组长度决定顶点数，其余数组短了按缺省值补齐。
    pub fn from_arrays_skinned(
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        uvs: Option<&[[f32; 2]]>,
        joints: Option<&[[u16; 4]]>,
        weights: Option<&[[f32; 4]]>,
        indices: Vec<u32>,
    ) -> Self {
        let count = positions.len();
        let mut vertices = Vec::with_capacity(count);
        for (i, pos) in positions.iter().enumerate() {
            let uv = uvs.and_then(|u| u.get(i).copied()).unwrap_or([0.0, 0.0]);
            let j = joints.and_then(|j| j.get(i).copied()).unwrap_or([0; 4]);
            let w = weights.and_then(|w| w.get(i).copied()).unwrap_or([0.0; 4]);
            let normal = normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
            vertices.push(Vertex::skinned(*pos, normal, uv, j, w));
        }
        Self {
            vertices,
            indices,
            primitive_mode: 4,
            morph: MorphSet::default(),
            has_explicit_normals: true,
        }
    }

    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    /// 网格里是否有**非白**的顶点色（B3）。
    ///
    /// 判据刻意用「数据里存在非白」而不是「资产声明了 `COLOR_0`」：
    /// 全白的顶点色乘上去逐位恒等，走主 pipeline 与走顶点色变体出图完全一样，
    /// 少建一个变体是白赚的。反过来「声明了但没有一处非白」也永远不会渲错。
    pub fn has_vertex_color(&self) -> bool {
        self.vertices.iter().any(|v| !v.color_is_white())
    }

    /// C-5：参考渲染器「非三角 + 无法线 → 跳过光照」那条规则的命中条件。
    ///
    /// 判据与 Khronos `pbr.frag` 一致：`primitive.mode < 4`（POINTS / LINES /
    /// LINE_LOOP / LINE_STRIP）**且**该 primitive 没有 `NORMAL` 属性。
    /// 三角网格永远不命中 —— 即便它也缺法线（那种情况两边都算法线、都走光照）。
    pub fn needs_unlit_fallback(&self) -> bool {
        self.primitive_mode < 4 && !self.has_explicit_normals
    }

    /// 从位置与 UV 现算每顶点切线并写回（扩展二十一）。
    ///
    /// 法线贴图需要 TBN，而 FBX 没有切线、glTF 的 `TANGENT` 也是可选属性，
    /// 因此统一在此补算，算法见 [`crate::tangent::compute_tangents`]。
    /// 空网格或索引为空时不动顶点（切线保持 [`DEFAULT_TANGENT`]）。
    pub fn recompute_tangents(&mut self) {
        crate::tangent::recompute_tangents(self);
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// 顶点位置（几何空间）的轴对齐包围盒。空网格返回全 0。
    pub fn aabb(&self) -> (Vec3, Vec3) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &self.vertices {
            let p = v.position();
            min = min.min(p);
            max = max.max(p);
        }
        if !min.is_finite() || !max.is_finite() {
            return (Vec3::ZERO, Vec3::ZERO);
        }
        (min, max)
    }

    /// 同 [`MeshData::aabb`]，但返回 [`Aabb`] 类型，便于做变换与视锥测试。
    pub fn aabb_box(&self) -> Aabb {
        let (min, max) = self.aabb();
        Aabb::new(min, max)
    }
}

/// 网格数据来源：渲染层只依赖该抽象，不认识具体资产存储与文件 IO。
///
/// `r3e-asset::AssetLibrary` 在资产层实现它，`r3e-app` 负责把实现注入渲染层，
/// 这样 `r3e-render` 的依赖图里不会出现 `ufbx`。
///
/// P2 起这一层除了顶点数据，还对外提供「材质分区」与「材质 / 贴图」——
/// 渲染层据此决定每个绘制段的 bind group，但仍不需要知道数据来自 FBX 还是别的格式。
pub trait MeshProvider {
    fn mesh_data(&self, key: MeshRef) -> Option<MeshData>;

    /// 网格的局部包围盒（几何空间），用于视锥剔除与物理碰撞体推导。
    ///
    /// `None` 表示「本提供者不提供包围盒」，调用方应退回未剔除路径（fail-open），
    /// 而不是把物件当空盒剔掉。资产层的实现直接读导入时已算好的 AABB，零拷贝。
    fn mesh_aabb(&self, _key: MeshRef) -> Option<Aabb> {
        None
    }

    /// 节点世界矩阵三条轴的缩放模长（`KHR_materials_volume` 的 `modelScale`）。
    ///
    /// 参考 `punctual.glsl::getVolumeTransmissionRay`：
    /// `modelScale = vec3(length(M[0].xyz), length(M[1].xyz), length(M[2].xyz))`，
    /// 体积射线 = `normalize(refract(...)) * thickness * modelScale`（逐分量），
    /// Beer-Lambert 指数用 `length(该射线) / attenuationDistance`。
    ///
    /// 资产层顶点已把世界变换烘进 `positions`，但 `MeshAsset::node_local_matrix`
    /// 保留了它，正好是这里要的 `M`。非资产提供者返回 `[1,1,1]` —— 恒等
    /// 缩放下着色器走原路径，逐像素零迁移。
    fn mesh_model_scale(&self, _key: MeshRef) -> [f32; 3] {
        [1.0, 1.0, 1.0]
    }

    /// 网格的材质分区（按索引区间切分）。返回空表示「整网格一段、用默认材质」。
    fn mesh_parts(&self, _key: MeshRef) -> Vec<MeshPartData> {
        Vec::new()
    }

    /// 取某个资产内第 `index` 个材质。
    fn material(&self, _asset: AssetId, _index: u32) -> Option<MaterialData> {
        None
    }

    /// 取某个资产内第 `index` 张贴图（已解码为 RGBA8）。
    fn texture(&self, _asset: AssetId, _index: u32) -> Option<TextureImage> {
        None
    }

    /// 取同一张贴图的**块压缩**形态（B-1：KTX2 的 BC7 直传）。
    ///
    /// `None` 表示「本提供者不支持直传」，调用方退回 [`MeshProvider::texture`] 的
    /// RGBA8 路径。默认实现恒 `None`，因此 FBX / AIR / 程序化 / UI / 测试替身
    /// 一行都不用改 —— 零迁移由构造保证，不靠运行期比对。
    ///
    /// 只有**真能给出该格式**时才允许返回 `Some`（KTX2 容器 + `basisu` 支持该目标）；
    /// 「设备支不支持」是渲染侧的判断，资产层不掺和。
    fn texture_blocks(
        &self,
        _asset: AssetId,
        _index: u32,
        _format: crate::texture_blocks::BlockFormat,
    ) -> Option<crate::texture_blocks::BlockImage> {
        None
    }

    /// 该网格所属资产在**导入期**被丢弃的 morph 数量（方案 §4.6）。
    ///
    /// 口径 = 形状被截 + primitive 被补 + 权重通道被丢（`MorphImportStats::dropped()`）。
    /// 渲染层只把它聚合成 `RenderStats::morph_dropped` 供探针行打印，**不参与绘制**
    /// —— 运行期的表满 / 实例表满另有字段，两者不得相加。
    ///
    /// 默认返回 0：FBX / AIR / 程序化 / 测试替身一行都不用改（那些路径没有可丢的
    /// 形状计数）。资产层按 `(资产, 网格)` 查导入期那份计数。
    fn mesh_morph_dropped(&self, _key: MeshRef) -> u32 {
        0
    }

    /// 这个网格自带的 3D 高斯点云（`KHR_gaussian_splatting`，B8）。
    ///
    /// 返回**切片**而不是 `Vec`：渲染层每个可见节点每帧都要问一次，
    /// 返回 `Vec` 会让「没有 splat 的资产」在热路径上白分配一个空 `Vec`。
    /// 默认实现返回 `&[]`，因此 FBX / 程序化 / 物理侧的提供者一行都不用改。
    ///
    /// 命中判据是「资产 + 资产内 mesh 下标」，不是资产整体：一个资产里可能只有
    /// 某个 mesh 的某个 primitive 带这个扩展。
    fn mesh_splats(&self, _key: MeshRef) -> &[SplatCloud] {
        &[]
    }
}

/// 贴图与它的 mip 链：搬到了 `texture_image`，路径在这里保持不变。
pub use crate::texture_image::{MipLevel, TextureImage};

/// 材质数据：渲染层只认这份描述。
///
/// 贴图字段都是 `(资产, 该资产贴图表下标)`，渲染层通过 `MeshProvider::texture`
/// 取到已解码的 [`TextureImage`] 再上传 —— 这一层与渲染层都不做文件 IO。
/// **全部缺省为 `None`**，此时渲染走纯标量参数（与扩展十一的行为完全一致）。
#[derive(Debug, Clone)]
pub struct MaterialData {
    pub name: String,
    /// glTF `KHR_materials_*` 扩展参数（缺省中性，旧资产零迁移）。
    pub pbr_extras: crate::scene_material::PbrExtras,
    /// 扩展贴图槽（transmission / thickness / anisotropy / clearcoat /
    /// specular / sheen / iridescence）。
    /// `(AssetId, textureIndex)`，缺省 None 保持旧资产逐像素一致。
    pub ext_transmission_texture: Option<(AssetId, u32)>,
    pub ext_thickness_texture: Option<(AssetId, u32)>,
    pub ext_anisotropy_texture: Option<(AssetId, u32)>,
    pub ext_clearcoat_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_specular.specularTexture`：A 通道乘 `specularFactor`。
    pub ext_specular_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_specular.specularColorTexture`：RGB 乘 `specularColorFactor`。
    pub ext_specular_color_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_sheen.sheenColorTexture`：RGB 乘 `sheenColorFactor`。
    pub ext_sheen_color_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_sheen.sheenRoughnessTexture`：A 通道乘 `sheenRoughnessFactor`。
    pub ext_sheen_roughness_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_iridescence.iridescenceTexture`：R=强度、G=厚度。
    pub ext_iridescence_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_iridescence.iridescenceThicknessTexture`：G 通道乘最大厚度。
    pub ext_iridescence_thickness_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_clearcoat.clearcoatRoughnessTexture`：G 通道乘清漆粗糙度。
    pub ext_clearcoat_roughness_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_clearcoat.clearcoatNormalTexture`：切线空间法线，只扰动清漆层。
    pub ext_clearcoat_normal_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_diffuse_transmission.diffuseTransmissionTexture`：
    /// **A 通道**乘 `diffuseTransmissionFactor`（规范与参考实现均取 alpha，
    /// 不是常见的 .r —— `material_info.glsl:366`）。
    pub ext_diffuse_transmission_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_diffuse_transmission.diffuseTransmissionColorTexture`：
    /// RGB 乘 `diffuseTransmissionColorFactor`（sRGB 颜色图）。
    pub ext_diffuse_transmission_color_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_retroreflection` 的 `retroreflectionTexture`（B2）。
    pub ext_retroreflection_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_scatter.scatterStrengthTexture`（B4）：**A 通道**乘
    /// `scatterStrengthFactor`（与漫透射强度图同通道，见 `material_info.glsl`）。
    pub ext_scatter_strength_texture: Option<(AssetId, u32)>,
    /// `KHR_materials_scatter.multiscatterColorTexture`（B4）：RGB 乘
    /// `multiscatterColorFactor`（sRGB 颜色图）。
    pub ext_multiscatter_color_texture: Option<(AssetId, u32)>,
    /// 线性 base color（与贴图相乘的染色因子）。
    pub base_color: [f32; 4],
    /// 线性自发光强度（glTF emissiveFactor）；与 emissive_texture 相乘。
    /// 缺省 [0;3] 保证旧资产零迁移。
    pub emissive_factor: [f32; 3],
    /// glTF KHR_texture_transform rotation（弧度）。缺省 0 零迁移。
    ///
    /// 这是**材质级**的单值（历史字段，供 UV 旋转动画覆盖用）；
    /// 逐贴图槽位的完整变换见 [`MaterialData::slot_uv`]。
    pub uv_rotation: f32,
    /// 逐贴图槽位的 UV 变换（glTF `KHR_texture_transform` 的 offset/scale/rotation）。
    ///
    /// 下标见 [`crate::uv_transform`] 的 `UV_SLOT_*`，必须与着色器
    /// `UV_SLOT_*` 常量一一对应。全部缺省恒等 → 着色器走直通分支，
    /// 旧资产采样坐标逐位不变（零迁移）。
    pub slot_uv: [crate::uv_transform::UvTransform; crate::uv_transform::UV_SLOT_COUNT],
    /// B3：逐槽「用第几套 UV」的位图，bit `i` = 第 `i` 个 `UV_SLOT_*` 用 `TEXCOORD_1`。
    ///
    /// glTF 的 `texCoord` 是**逐贴图**属性（同一个材质的 baseColor 可能用 uv0、
    /// emissive 用 uv1），所以只能存位图，不能整材质一刀切。20 个槽正好装进
    /// 一个 f32 的整数位域（`< 2^24`，f32 精确表示），落在 `ext_map_flags4.w`。
    ///
    /// 为 0 表示全部用 `TEXCOORD_0` —— 也就是「没有这个功能」的旧资产。
    pub uv_set_mask: u32,
    /// glTF 逐贴图槽位的环绕模式（`samplers[].wrapS/wrapT`），编码见
    /// [`crate::texture_wrap`]。下标与 `slot_uv` 同为 `UV_SLOT_*`。
    ///
    /// 全 `WRAP_UNDECLARED`（= 旧资产与未写采样器的 glTF）时渲染层沿用历史采样器，
    /// 逐像素一致；只有**显式声明且与历史采样器不同**的槽位才切到逐槽采样路径。
    pub wrap_modes: crate::texture_wrap::WrapSlots,
    /// glTF 逐贴图槽位的过滤模式（`samplers[].magFilter/minFilter`），编码见
    /// [`crate::texture_filter`]。下标与 `slot_uv` 同为 `UV_SLOT_*`。
    ///
    /// 全 `FILTER_UNDECLARED`（= 旧资产 / 非 glTF 路径 / 没写 filter 的采样器）时
    /// 渲染层沿用历史采样器（`Linear` + `LinearMipmapLinear`），逐像素一致。
    pub filter_modes: crate::texture_filter::FilterSlots,
    pub metallic: f32,
    pub roughness: f32,
    /// base color 贴图：`(资产, 该资产贴图表下标)`。
    pub base_color_texture: Option<(AssetId, u32)>,
    /// 切线空间法线贴图（线性数据，需 TBN 采样，见 `crate::tangent`）。
    pub normal_texture: Option<(AssetId, u32)>,
    /// glTF `normalTexture.scale`：切线 XY 的缩放乘数，规范缺省 **1.0**。
    ///
    /// 着色器按 `normalize(vec3(n.xy * scale, n.z))` 使用。缺省 1.0 时
    /// 乘法是精确恒等（IEEE 乘 1.0 不改位），旧资产逐像素一致。
    /// 缺省会由 [`MaterialData::default`] 给 1.0 —— 那是**手写**的 `Default`，
    /// 不是 derive，因此不会掉进 `f32` 的 0.0 陷阱（0.0 会把法线抹平）。
    pub normal_scale: f32,
    /// 粗糙度贴图（线性数据，取 G 通道；也承接 glTF 的 `metallicRoughness` 图）。
    pub roughness_texture: Option<(AssetId, u32)>,
    /// `roughness_texture` 是否是 glTF 合并图（G = roughness，B = metallic）。
    ///
    /// `false` 表示独立粗糙度图，shader 只取 G；缺省 `false` 保证旧资产逐像素一致。
    pub roughness_is_packed: bool,
    /// 环境光遮蔽贴图（线性数据，取 R 通道）。
    pub occlusion_texture: Option<(AssetId, u32)>,
    /// AO 是否与 `roughness_texture` 共用同一张 ORM 图（R=AO、G=roughness、B=metallic）。
    ///
    /// 为 true 时 shader 复用粗糙度那次采样的 `.r`，不再对 b5 采样第二次；
    /// 只有 `occlusion_texture` 与 `roughness_texture` 指向同一张图时才有意义。
    /// 缺省 `false` 走独立 AO 图路径，旧资产逐像素一致。
    /// 标志透传到 `MaterialUniform::uv_scale.z`。
    pub ao_is_packed: bool,
    /// glTF `occlusionTexture.strength`：AO 的混合强度，规范缺省 **1.0**。
    ///
    /// 语义是 `mix(1.0, tex.r, strength)`；**`0.0` 合法且有意义**（完全不遮蔽），
    /// 所以这里不能拿 0 当「未声明」的哨兵，缺省值由手写的 `Default` 给 1.0。
    /// 合并 ORM 分支与独立 AO 图分支**都要**乘它——`strength` 是材质属性，
    /// 与「AO 存在哪张贴图」无关。
    pub occlusion_strength: f32,
    /// 自发光贴图（sRGB 颜色图，与 `emissive` 标量相乘；M1-S4-A 起 RIS 场景材质可声明）。
    pub emissive_texture: Option<(AssetId, u32)>,
    /// 自发光贴图是否用 alpha 通道做遮罩（乘进 RGB）。
    ///
    /// 只在 `emissive_texture` 挂载时有意义。alpha 走 `Rgba8UnormSrgb` 的线性 A 通道
    /// （sRGB 转换只作用于 RGB），因此遮罩值不会被 gamma 扭曲。缺省 `false` 保证
    /// 旧资产忽略 A、逐像素一致。标志透传到 `MaterialUniform::emissive.a`（原保留位）。
    pub emissive_alpha_mask: bool,
    /// uv 缩放（xy 有效，zw 保留）。`[1.0, 1.0]` = 不平铺。
    ///
    /// 为什么放在材质而不是网格：同一张网格换一批材质就想换平铺密度，
    /// 把它烘进顶点 UV 就必须重导资产；放在材质 uniform 里则零成本。
    pub uv_scale: [f32; 2],
    /// normal 贴图的 A 通道当高度做视差偏移的强度：`0` = 关闭（缺省）。
    ///
    /// 只在 `normal_texture` 挂载时有意义。强度值直接透传到 `MaterialUniform::params.w`
    /// （原保留位），`0` 时 shader 一次都不做视差采样、逐像素与关闭前一致。
    pub parallax_strength: f32,
    /// alpha 裁剪阈值（glTF `alphaMode=MASK`）：`0` = 关闭（缺省）。
    ///
    /// `>0` 时 shader 取「顶点色 a × 染色 a × 底色贴图 a」，低于阈值直接 discard；
    /// 关闭时底色贴图的 alpha 完全不参与，逐像素与旧版一致。透传到
    /// `MaterialUniform::alpha.x`（96B uniform 的第六个 vec4）。
    pub alpha_cutoff: f32,
    /// 双面材质：关闭背面剔除，背面法线在着色器翻转。缺省 false 零迁移。
    pub double_sided: bool,
    /// glTF `alphaMode = BLEND`：材质声明走混合，与 `base_color.a` 无关。
    ///
    /// 半透明**分段**要看它：BLEND 材质的透明度常常只来自贴图 alpha，
    /// 因子恒为 1，只按因子判会把它留在不透明段（写深度且不混合）。
    pub alpha_blend: bool,
    /// glTF `KHR_materials_unlit`：跳过光照直接输出 albedo。缺省 false 零迁移。
    pub unlit: bool,
    /// H0 毛发契约：显式声明该材质走独立前向毛发管线；`None` = 普通 PBR。
    pub hair: Option<crate::hair::HairProfile>,
}

impl Default for MaterialData {
    fn default() -> Self {
        Self {
            name: String::new(),
            pbr_extras: crate::scene_material::PbrExtras::default(),
            ext_transmission_texture: None,
            ext_thickness_texture: None,
            ext_anisotropy_texture: None,
            ext_clearcoat_texture: None,
            ext_specular_texture: None,
            ext_specular_color_texture: None,
            ext_sheen_color_texture: None,
            ext_sheen_roughness_texture: None,
            ext_iridescence_texture: None,
            ext_iridescence_thickness_texture: None,
            ext_clearcoat_roughness_texture: None,
            ext_clearcoat_normal_texture: None,
            ext_diffuse_transmission_texture: None,
            ext_diffuse_transmission_color_texture: None,
            ext_retroreflection_texture: None,
            ext_scatter_strength_texture: None,
            ext_multiscatter_color_texture: None,
            base_color: [1.0, 1.0, 1.0, 1.0],
            emissive_factor: [0.0, 0.0, 0.0],
            uv_rotation: 0.0,
            slot_uv: [crate::uv_transform::UvTransform::IDENTITY;
                crate::uv_transform::UV_SLOT_COUNT],
            uv_set_mask: 0,
            wrap_modes: [crate::texture_wrap::WRAP_UNDECLARED; crate::uv_transform::UV_SLOT_COUNT],
            filter_modes: [crate::texture_filter::FILTER_UNDECLARED;
                crate::uv_transform::UV_SLOT_COUNT],
            metallic: 0.0,
            roughness: 0.6,
            base_color_texture: None,
            normal_texture: None,
            // 手写 Default 的意义就在这两行：`f32` 的 0.0 会把法线抹平、
            // 把 AO 关掉，而规范的缺省是 **1.0**。
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            roughness_texture: None,
            roughness_is_packed: false,
            occlusion_texture: None,
            ao_is_packed: false,
            emissive_texture: None,
            emissive_alpha_mask: false,
            uv_scale: [1.0, 1.0],
            parallax_strength: 0.0,
            alpha_cutoff: 0.0,
            double_sided: false,
            alpha_blend: false,
            unlit: false,
            hair: None,
        }
    }
}

impl MaterialData {
    /// 是否带任何一张 PBR 数据贴图（法线 / 粗糙度 / AO）。
    pub fn has_pbr_maps(&self) -> bool {
        self.normal_texture.is_some()
            || self.roughness_texture.is_some()
            || self.occlusion_texture.is_some()
    }

    /// 数据贴图张数，用于导入统计与文档口径。
    pub fn pbr_map_count(&self) -> usize {
        [
            self.normal_texture,
            self.roughness_texture,
            self.occlusion_texture,
        ]
        .iter()
        .filter(|slot| slot.is_some())
        .count()
    }
}

/// 网格内的一个材质分区：索引区间 + 使用的材质。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MeshPartData {
    /// 起始索引（索引缓冲内下标，非三角形号）。
    pub first_index: u32,
    pub index_count: u32,
    /// `None` 表示该段使用默认材质（无贴图、白色）。
    pub material: Option<(AssetId, u32)>,
    /// `KHR_materials_variants`：该段在**每个变体**下的材质（空 = 该资产没有变体）。
    ///
    /// `None` 表示该变体没有覆盖这个分段 → 回落到 `material`。与 `material` 用同一个
    /// `(资产, 下标)` 口径，渲染层不必知道变体名，只需一个「当前变体序号」。
    pub variants: Vec<Option<(AssetId, u32)>>,
}

/// G3：贴图降采样域。不同数据必须在不同域里平均，否则法线会失去单位长度、
/// sRGB 颜色会偏暗。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MipColorSpace {
    /// 颜色图：先 sRGB→线性，平均后转回 sRGB。
    Srgb,
    /// 粗糙度 / AO 等线性数据：直接算术平均。
    Linear,
    /// 切线空间法线图：RGB 按向量平均后归一化，A 单独平均。
    Normal,
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// G3：生成完整 mip 链，第 0 级是原图，末级为 1×1（或某轴先到 1）。
/// 纯 CPU、无 GPU 依赖，便于单测锁层数与中性法线稳定性。
///
/// 输入非法（尺寸 0 / 数据不足）时返回空链，调用方应回退到单 mip 上传。
pub fn generate_mip_levels(image: &TextureImage, space: MipColorSpace) -> Vec<TextureImage> {
    if !image.is_valid() {
        return Vec::new();
    }
    let mut levels = vec![image.clone()];
    let mut current = image.clone();
    while current.width > 1 || current.height > 1 {
        let w = (current.width / 2).max(1);
        let h = (current.height / 2).max(1);
        let mut out = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                // 2×2 盒式滤波；奇数尺寸时边缘像素重复一次（clamp-to-edge）。
                let mut sums = [0.0f32; 4];
                for dy in 0..2 {
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(current.width - 1);
                        let sy = (y * 2 + dy).min(current.height - 1);
                        let i = (sy * current.width + sx) as usize * 4;
                        for c in 0..4 {
                            let raw = current.rgba[i + c] as f32 / 255.0;
                            sums[c] += match space {
                                MipColorSpace::Srgb if c < 3 => srgb_to_linear(raw),
                                _ => raw,
                            };
                        }
                    }
                }
                for c in 0..4 {
                    let avg = sums[c] / 4.0;
                    let value = match space {
                        MipColorSpace::Srgb if c < 3 => linear_to_srgb(avg),
                        MipColorSpace::Normal if c < 3 => avg,
                        _ => avg,
                    };
                    out[(y * w + x) as usize * 4 + c] =
                        (value.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
                // 法线图：归一化 RGB 向量，保持单位长度。
                if space == MipColorSpace::Normal {
                    let i = (y * w + x) as usize * 4;
                    let nx = out[i] as f32 / 255.0 * 2.0 - 1.0;
                    let ny = out[i + 1] as f32 / 255.0 * 2.0 - 1.0;
                    let nz = out[i + 2] as f32 / 255.0 * 2.0 - 1.0;
                    let len = (nx * nx + ny * ny + nz * nz).sqrt();
                    if len > 1e-6 {
                        for (c, n) in [nx, ny, nz].iter().enumerate() {
                            out[i + c] =
                                (((*n / len) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                        }
                    }
                }
            }
        }
        current = TextureImage::new(w, h, out);
        levels.push(current.clone());
    }
    levels
}

#[cfg(test)]
mod mip_tests {
    use super::*;

    #[test]
    fn g3_mip_chain_levels_and_sizes() {
        // 4×2 图 → 2×1 → 1×1，共 3 级；1×1 停止，不再产生重复级。
        let img = TextureImage::new(4, 2, vec![128; 4 * 2 * 4]);
        let levels = generate_mip_levels(&img, MipColorSpace::Linear);
        assert_eq!(levels.len(), 3);
        assert_eq!((levels[0].width, levels[0].height), (4, 2));
        assert_eq!((levels[1].width, levels[1].height), (2, 1));
        assert_eq!((levels[2].width, levels[2].height), (1, 1));
        assert!(levels.iter().all(|l| l.is_valid()));

        // 非法图回空链，让调用方回退单 mip。
        assert!(
            generate_mip_levels(&TextureImage::new(0, 0, vec![]), MipColorSpace::Linear).is_empty()
        );
    }

    #[test]
    fn g3_normal_mip_stays_unit_length() {
        // 中性法线 (128,128,255) 各 mip 级都必须稳定，不能因平均变成 (127,127,180) 之类的短向量。
        let img = TextureImage::new(2, 2, {
            let mut v = Vec::new();
            for _ in 0..4 {
                v.extend_from_slice(&[128, 128, 255, 255]);
            }
            v
        });
        let levels = generate_mip_levels(&img, MipColorSpace::Normal);
        assert_eq!(levels.len(), 2);
        for level in &levels {
            let p: Vec<f32> = level.rgba[..3]
                .iter()
                .map(|v| *v as f32 / 255.0 * 2.0 - 1.0)
                .collect();
            let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            assert!((len - 1.0).abs() < 0.02, "mip 法线必须保持单位长度: {len}");
        }
    }
}
