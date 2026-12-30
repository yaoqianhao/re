//! 资产数据结构定义（从 lib.rs 拆出，pub use 保持路径）。

use super::*;

#[derive(Debug, Clone, Default)]
pub struct TextureInfo {
    /// 在 `AssetEntry::textures` 扁平表中的下标（材质引用贴图时用它）。
    pub index: u32,
    /// 源文件贴图元素 id（FBX 来自 ufbx，glTF 走 URI/内嵌块），用于跨材质去重。
    pub element_id: u32,
    /// FBX 材质槽名，例如 `DiffuseColor` / `BaseColor` / `NormalMap`。
    pub slot: String,
    /// 材质内声明的原始文件名。
    pub filename: String,
    /// 相对 FBX 的路径（ufbx 解析结果）。
    pub relative_filename: String,
    /// 解析后的绝对路径。
    pub absolute_filename: String,
    /// 是否内嵌在 FBX 二进制里。
    pub embedded: bool,
    /// 内嵌数据字节数（外部文件为 0）。
    pub content_bytes: usize,
    /// ufbx 是否认为该贴图有可用文件。
    pub has_file: bool,
    /// 该贴图使用的 UV 集名称。
    pub uv_set: String,
    /// 解码后的 RGBA8 像素；解码失败或文件缺失时为 `None`（渲染层回退到纯色）。
    pub image: Option<Arc<TextureImage>>,
    /// KTX2 容器的**原始字节**（B-1：块压缩直传的源）。
    ///
    /// 只有「来源真的是 KTX2」才填：PNG / JPG / TGA / FBX 内嵌 / AIR 一律 `None`，
    /// 因此这些路径的显存与上传行为逐字节不变（零迁移由构造保证）。
    ///
    /// 保留字节的代价是常驻内存（样例 60 张合计 45 MB，比它们解出的 RGBA8
    /// 小一个量级），换来的是「设备支持 BC7 时不必先把图解成 RGBA8 再上传」。
    pub ktx2: Option<Arc<[u8]>>,
}

/// 材质元数据。
#[derive(Debug, Clone, Default)]
pub struct MaterialInfo {
    /// 资产内材质序号（= ufbx 场景材质表下标）。
    pub index: u32,
    pub name: String,
    /// 线性 base color。
    pub base_color: [f32; 4],
    /// 线性自发光强度（glTF emissiveFactor）。零迁移：旧资产默认全 0。
    pub emissive_factor: [f32; 3],
    /// 自发光贴图在 `AssetEntry::textures` 中的下标（glTF emissiveTexture）。
    pub emissive_texture: Option<u32>,
    /// glTF KHR_texture_transform rotation（弧度）。零迁移：旧资产 0。
    ///
    /// 材质级单值（历史字段，供 UV 旋转动画覆盖用）；逐槽位完整变换见 `slot_uv`。
    pub uv_rotation: f32,
    /// 逐贴图槽位的 UV 变换（glTF `KHR_texture_transform` 的 offset/scale/rotation）。
    ///
    /// 下标见 `r3e_core::uv_transform` 的 `UV_SLOT_*`；全部缺省恒等 → 零迁移。
    pub slot_uv: [r3e_core::UvTransform; r3e_core::UV_SLOT_COUNT],
    /// B3：逐贴图槽「用第几套 UV」的位图（bit i = `UV_SLOT_i` 用 `TEXCOORD_1`）。
    /// glTF 的 `texCoord` 是逐贴图属性，所以是位图而不是一个标量。
    pub uv_set_mask: u32,
    /// glTF 逐贴图槽位的环绕模式（`samplers[].wrapS/wrapT`），下标同 `slot_uv`。
    /// 编码见 `r3e_core::texture_wrap`；非 glTF 路径与未写采样器的槽位恒为
    /// `WRAP_UNDECLARED`（零迁移）。
    pub wrap_modes: r3e_core::texture_wrap::WrapSlots,
    /// glTF 逐贴图槽位的过滤模式（`samplers[].magFilter/minFilter`），下标同 `slot_uv`。
    /// 编码见 `r3e_core::texture_filter`；未写采样器 / 采样器没写 filter 时恒为
    /// `FILTER_UNDECLARED`（零迁移）。
    pub filter_modes: r3e_core::texture_filter::FilterSlots,
    pub metallic: f32,
    pub roughness: f32,
    pub textures: Vec<TextureInfo>,
    /// 当作 base color 使用的贴图在 `AssetEntry::textures` 中的下标。
    pub base_color_texture: Option<u32>,
    /// 切线空间法线贴图下标（扩展二十一；线性数据，渲染层按非 sRGB 上传）。
    pub normal_texture: Option<u32>,
    /// glTF `normalTexture.scale`：切线 XY 的缩放（规范缺省 1.0）。
    ///
    /// `None` = 未声明（非 glTF 路径恒 `None`），装配时归一成 1.0 ——
    /// 着色器乘 1.0 与原实现逐位相同，旧资产零迁移。
    /// 用 `Option` 而不是 `0.0` 哨兵：`scale = 0` 在规范里合法（法线全平），
    /// 哨兵会把它和「没写」混成一个值。
    pub normal_scale: Option<f32>,
    /// glTF `occlusionTexture.strength`：AO 的混合强度（规范缺省 1.0）。
    ///
    /// 语义是 `mix(1.0, tex.r, strength)` —— **`0.0` 是合法且有意义的值**
    /// （「完全不遮蔽」），CarConcept 的 6 个材质就写 0。所以这里同样用
    /// `Option`：`None` 才是「没写」，`Some(0.0)` 必须一路传到着色器。
    pub occlusion_strength: Option<f32>,
    /// 粗糙度贴图下标（扩展二十一）：独立粗糙度图取 G 通道；
    /// glTF 的 `metallicRoughness` 合并图也落到这里（粗糙度在 G、金属度在 B）。
    pub roughness_texture: Option<u32>,
    /// `roughness_texture` 是否为 glTF 合并图（G=roughness、B=metallic）。
    pub roughness_is_packed: bool,
    /// 环境光遮蔽贴图下标（扩展二十一；线性数据，取 R 通道）。
    pub occlusion_texture: Option<u32>,
    /// AO 是否与 `roughness_texture` 共用同一张 ORM 图（两者下标相等时置位）。
    pub ao_is_packed: bool,
    /// glTF `alphaMode=MASK` 的裁剪阈值；`0` = 关闭（缺省）。
    /// FBX / AIR 无此语义，恒 `0` 保证旧资产逐像素一致。
    pub alpha_cutoff: f32,
    /// glTF `doubleSided` / FBX `double sided`：双面材质不剔除背面。缺省 false 零迁移。
    pub double_sided: bool,
    /// glTF `alphaMode = BLEND`：材质自身声明要走混合，**不管 `base_color.a` 是多少**。
    ///
    /// 判定为什么不能只看 `base_color.a`：大量 BLEND 材质的透明度来自贴图 alpha，
    /// 染色因子恒为 1。只按因子分流会让它们留在不透明段（写深度、不混合），
    /// 表现为「硬边、看不到背后」。缺省 false 保证旧资产逐像素一致。
    pub alpha_blend: bool,
    /// glTF `KHR_materials_unlit`：跳过全部光照，直接输出 albedo。
    pub unlit: bool,
    /// H0 毛发契约：显式标记的材质走独立毛发管线；`None` 保持普通 PBR。
    pub hair: Option<r3e_core::hair::HairProfile>,
    /// glTF `KHR_materials_*` 扩展解析出的 PBR 参数（缺省中性，旧资产零迁移）。
    pub pbr_extras: r3e_core::scene_material::PbrExtras,
    /// 扩展贴图槽：transmission / thickness / anisotropy / clearcoat /
    /// specular / sheen / iridescence。
    /// 值是 `AssetEntry::textures` 下标；缺省 None 保持旧资产逐像素一致。
    pub ext_transmission_texture: Option<u32>,
    pub ext_thickness_texture: Option<u32>,
    pub ext_anisotropy_texture: Option<u32>,
    pub ext_clearcoat_texture: Option<u32>,
    /// `KHR_materials_specular.specularTexture`（A = 强度因子）。
    pub ext_specular_texture: Option<u32>,
    /// `KHR_materials_specular.specularColorTexture`（RGB = F0 颜色因子）。
    pub ext_specular_color_texture: Option<u32>,
    /// `KHR_materials_sheen.sheenColorTexture`（RGB）。
    pub ext_sheen_color_texture: Option<u32>,
    /// `KHR_materials_sheen.sheenRoughnessTexture`（A）。
    pub ext_sheen_roughness_texture: Option<u32>,
    /// `KHR_materials_iridescence.iridescenceTexture`（R=强度、G=厚度）。
    pub ext_iridescence_texture: Option<u32>,
    /// `KHR_materials_iridescence.iridescenceThicknessTexture`（G）。
    pub ext_iridescence_thickness_texture: Option<u32>,
    /// `KHR_materials_clearcoat.clearcoatRoughnessTexture`（G 通道）。
    pub ext_clearcoat_roughness_texture: Option<u32>,
    /// `KHR_materials_clearcoat.clearcoatNormalTexture`。
    pub ext_clearcoat_normal_texture: Option<u32>,
    /// `KHR_materials_diffuse_transmission.diffuseTransmissionTexture`（**A 通道**）。
    pub ext_diffuse_transmission_texture: Option<u32>,
    /// `KHR_materials_diffuse_transmission.diffuseTransmissionColorTexture`（RGB）。
    pub ext_diffuse_transmission_color_texture: Option<u32>,
    /// `KHR_materials_retroreflection` 的 `retroreflectionTexture` 下标（B2）。
    pub ext_retroreflection_texture: Option<u32>,
    /// `KHR_materials_scatter.scatterStrengthTexture`（**A 通道**，B4）。
    pub ext_scatter_strength_texture: Option<u32>,
    /// `KHR_materials_scatter.multiscatterColorTexture`（RGB，sRGB，B4）。
    pub ext_multiscatter_color_texture: Option<u32>,
}

/// 网格内的一个材质分区（连续三角形段）。
#[derive(Debug, Clone, Default)]
pub struct MaterialPart {
    /// 指向 `AssetEntry::materials` 的下标；`None` 表示 ufbx 未给出材质。
    pub material_index: Option<u32>,
    pub material_name: String,
    /// 该分区首个三角形在 `MeshAsset::indices` 中的序号（三角形为单位）。
    pub triangle_offset: u32,
    pub triangle_count: u32,
    /// `KHR_materials_variants`：该分段在**每个变体**下的材质下标（长度 = 变体数）。
    ///
    /// 空数组 = 该资产没有材质变体（绝大多数资产）；`None` = 该变体没有覆盖这个分段，
    /// 渲染时用 `material_index` 的默认材质。空数组与全 `None` 是两件事，别混用。
    pub variant_materials: Vec<Option<u32>>,
}

/// 资产内的单个网格（世界空间）。
#[derive(Debug, Clone)]
pub struct MeshAsset {
    /// 网格名（FBX 取 ufbx 元素名，glTF 取 `mesh.name`）。
    pub name: String,
    /// 网格所属节点在资产内的路径，例如 `RootNode/Arm/Hand`。
    pub node_path: String,
    /// 顶点位置，**已应用 `geometry_to_world`**。
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// UV，已按源格式换算到引擎坐标系（原点左上、u 向右、v 向下）。
    ///
    /// glTF 本身即此约定，原样保留；FBX 的 UV 原点在左下，导入时做 `v' = 1 - v`。
    pub uvs: Vec<[f32; 2]>,
    /// 第二套 UV（B3）：glTF `TEXCOORD_1`。空 = 资产没有这一项。
    ///
    /// 保持「与 `positions` 等长」的空数组而不是 `Option<Vec<_>>`：消费方
    /// （`to_mesh_data` / AIR 导出）只关心「有没有」，长度一致由导入侧保证。
    pub uvs1: Vec<[f32; 2]>,
    /// 顶点色（B3）：glTF `COLOR_0`，线性 RGBA。空 = 资产没有这一项。
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    /// glTF primitive mode（见 MeshData::primitive_mode）；非 glTF 来源恒为 4。
    pub primitive_mode: u8,
    /// C-5：`NORMAL` 是否真的来自资产（见 `MeshData::has_explicit_normals`）。
    /// 缺省 `true`；只有 glTF 导入端在「primitive 没声明 NORMAL」时才置 `false`。
    pub has_explicit_normals: bool,
    /// EXT_mesh_gpu_instancing 的实例 TRS（位置 / 旋转四元数 / 缩放）。
    /// 空 = 单实例（原有行为）；非空 = 每个元素生成一个物件。
    pub instance_trs: Vec<([f32; 3], [f32; 4], [f32; 3])>,
    pub material_parts: Vec<MaterialPart>,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    /// `node.geometry_to_world` 的 4x4 列主序拷贝（元数据）。
    pub node_local_matrix: [[f32; 4]; 4],
    pub source_path: String,
    /// 每顶点关节槽位（P4）：与 `positions` 等长；全 0 表示该网格不参与蒙皮。
    pub joints: Vec<[u16; 4]>,
    /// 每顶点关节权重（P4）：与 `positions` 等长，已归一化。
    pub weights: Vec<[f32; 4]>,
    /// 该网格所用骨骼表在 `AssetEntry::skins` 中的下标（P4）；`None` 为静态网格。
    pub skin: Option<u32>,
    /// 形变目标（扩展三十六）：glTF `mesh.primitives[].targets` 导入的形状增量。
    ///
    /// 增量的**基**就是本网格的 `positions` / `normals`（已换轴、已切线重算），
    /// 所以这里存的是「相对已变换基」的差值，消费方不需要再做换轴。
    /// FBX 与 AIR 两条路径暂不产出（`MorphSet::is_empty()`），补齐后此处无需改签名。
    pub morph: MorphSet,
    /// 形变权的**默认值**（glTF `node.weights ?? mesh.weights`）。
    ///
    /// 为什么必须带出来：规范规定「节点没写 `weights` 时用 `mesh.weights`」，
    /// 而 `MorphPrimitivesTest` 这类资产把 `weights = [0.5]` 写在 mesh 上。
    /// 丢掉它意味着默认渲染的是**未形变的基形**（该资产的基形是 y=0 的平面，
    /// 相机恰好也在同一平面，几何在画面里等于消失），参考渲染器则按 0.5 抬起顶点。
    /// 缺省为空 = 全 0 权重（既有行为逐字节不变）。长度可小于 `morph.len()`，
    /// 消费方按 `target_count` 截断、缺位补 0。
    pub morph_weights: Vec<f32>,
    /// 形变取景盒（方案 §4.2.7）：按默认权重 `morph_weights` 做一次 CPU 形变后
    /// 求出的 AABB；没有形状时 `None`。
    ///
    /// 与 `aabb_min` / `aabb_max`（静止几何）分开存：取景必须含默认权重形变后的
    /// 范围，否则 `SimpleMorph`（默认 0.5）这类资产会被裁边。渲染侧剔除**不**用它
    /// （继续走静止盒 + 逐形状动态外扩，避免与静态盒双重放大）。
    ///
    /// 目前只有 glTF 导入产出；FBX 不导入 blend shape，AIR 侧留待后续批次。
    pub morph_frame_aabb: Option<([f32; 3], [f32; 3])>,
    /// 源文件侧的原始统计，便于和导入后的 AIR 交叉验证（与格式无关）。
    pub source_vertex_count: usize,
    pub source_face_count: usize,
    pub source_triangle_count: usize,
}

impl MeshAsset {
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// UV 是否有效（至少一个非零 UV）。
    pub fn uv_valid(&self) -> bool {
        self.uvs
            .iter()
            .any(|uv| uv[0].abs() > 1e-6 || uv[1].abs() > 1e-6)
    }

    /// UV 取值范围，便于确认是否真的按 `v' = 1 - v` 翻转过。
    pub fn uv_bounds(&self) -> ([f32; 2], [f32; 2]) {
        let mut min = [f32::INFINITY, f32::INFINITY];
        let mut max = [f32::NEG_INFINITY, f32::NEG_INFINITY];
        for uv in &self.uvs {
            min[0] = min[0].min(uv[0]);
            min[1] = min[1].min(uv[1]);
            max[0] = max[0].max(uv[0]);
            max[1] = max[1].max(uv[1]);
        }
        if !min[0].is_finite() {
            return ([0.0, 0.0], [0.0, 0.0]);
        }
        (min, max)
    }

    pub fn size(&self) -> [f32; 3] {
        [
            self.aabb_max[0] - self.aabb_min[0],
            self.aabb_max[1] - self.aabb_min[1],
            self.aabb_max[2] - self.aabb_min[2],
        ]
    }

    /// 转成渲染层可直接上传的 CPU 网格（蒙皮网格会自动带上 joint/weight）。
    ///
    /// 切线在这里统一补算（扩展二十一）：FBX 没有切线通道、glTF 的 `TANGENT`
    /// 是可选属性，法线贴图必须有 TBN 才能把切线空间法线映射回世界空间，
    /// 所以不管源文件来自哪个格式，出口都保证切线已按 UV 算好。
    pub fn to_mesh_data(&self) -> MeshData {
        let mut mesh = if self.joints.len() == self.positions.len() && !self.joints.is_empty() {
            MeshData::from_arrays_skinned(
                &self.positions,
                &self.normals,
                Some(&self.uvs),
                Some(&self.joints),
                Some(&self.weights),
                self.indices.clone(),
            )
        } else {
            MeshData::from_arrays(
                &self.positions,
                &self.normals,
                Some(&self.uvs),
                self.indices.clone(),
            )
        };
        mesh.primitive_mode = self.primitive_mode;
        mesh.has_explicit_normals = self.has_explicit_normals;
        mesh.recompute_tangents();
        // B3：顶点色与第二套 UV 直接盖到顶点上。两条 `from_arrays*` 出口不认这两项
        // （它们的签名与所有调用方都保持原样），所以在这里补写 —— 只有真正带
        // `COLOR_0` / `TEXCOORD_1` 的网格会命中，其余顶点的字段仍是缺省的恒等值。
        if !self.colors.is_empty() || !self.uvs1.is_empty() {
            for (i, v) in mesh.vertices.iter_mut().enumerate() {
                if let Some(c) = self.colors.get(i) {
                    v.color = *c;
                }
                if let Some(u1) = self.uvs1.get(i) {
                    v.uv1 = *u1;
                }
            }
        }
        // 形变目标（扩展三十六）：增量本就基于已换轴的基，直接整体搬运。
        // 空集时不写，保持 `MeshData::morph` 的默认值不变（旧路径逐字节一致）。
        if !self.morph.is_empty() {
            mesh.morph = self.morph.clone();
        }
        mesh
    }

    /// 是否为蒙皮网格。
    pub fn is_skinned(&self) -> bool {
        self.skin.is_some() && self.joints.len() == self.positions.len()
    }
}

/// 资产内的一个节点（P3 起）。
///
/// 与 FBX 节点树一一对应，`index` 就是动画轨道里的 `node_index`。`path` 是
/// `Root/Arm/Hand` 形式的层级路径，用于日志与脚本按名字定位。
#[derive(Debug, Clone, Default)]
pub struct NodeAsset {
    pub index: u32,
    pub name: String,
    pub path: String,
    pub parent: Option<u32>,
    /// 绑定姿态的局部变换（节点未被动画驱动时的值）。
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    /// 该节点自身挂的网格在 `AssetEntry::meshes` 里的下标。
    pub mesh: Option<u32>,
    /// 节点的**有效可见性**：`KHR_node_visibility` 的 `visible` 与本节点所有祖先
    /// 的可见性取与。
    ///
    /// 规范要求「节点不可见 ⇒ 其后代也不可见」，所以这里存的是**已经沿父链算过**
    /// 的结果，而不是本节点自己的声明 —— 消费方（装配网格 / 装灯）不必再爬一遍
    /// 父链，也就不会出现「某个出口忘了继承」这种半实现。
    /// 缺省 `true`：没有该扩展的资产与原行为逐字节相同。
    pub visible: bool,
}

/// glTF `cameras[]` 的投影参数。
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CameraKind {
    /// 透视相机。`yfov_deg` 已从弧度换算成角度；`aspect: None` 表示「跟随视口」。
    Perspective {
        yfov_deg: f32,
        aspect: Option<f32>,
        znear: f32,
        zfar: Option<f32>,
    },
    /// 正交相机。引擎的 `Camera` 只有透视投影，这一档目前只导数据、不参与渲染。
    Orthographic {
        xmag: f32,
        ymag: f32,
        znear: f32,
        zfar: f32,
    },
}

/// 资产里的一个相机 = 一个挂了 `camera` 的节点。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraAsset {
    pub name: String,
    /// 相机所在节点在 `AssetEntry::nodes` 里的下标。
    pub node_index: u32,
    pub kind: CameraKind,
    /// 世界坐标（已换到引擎坐标系）。
    pub position: [f32; 3],
    /// 朝向（单位向量，沿 glTF 相机本地 -Z 经节点世界变换后的方向）。
    pub direction: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
}

/// 资产内的一盏灯（P1-C：`KHR_lights_punctual`）。
///
/// **一盏灯 = 一个挂了灯的节点**，不是扩展根部的 `lights[]` 条目：同一个灯定义可以被
/// 多个节点引用（`LightVisibility` 就是把一盏灯挂到三个节点上），按节点展开才是场景里
/// 真正存在的灯数。
///
/// 位置与朝向**已经过世界变换**（glTF 与引擎坐标系同向，与顶点走同一入口），因此
/// 「灯照着哪个面」与网格完全对得上。`direction` 是**光的传播方向**
/// （glTF 规定沿节点本地 -Z 射出），与 `LocalLight::dir` 同义。
#[derive(Debug, Clone)]
pub struct LightAsset {
    /// 节点名（缺少时退回灯名，再缺少时 `light{下标}`），用于场景里的灯 key。
    pub name: String,
    pub kind: LightAssetKind,
    /// 线性 RGB 颜色（glTF `color`，缺省白）。
    pub color: [f32; 3],
    /// 光强原值，**单位随类型**：方向光是 lux，点光/聚光是 candela。
    ///
    /// 不做任何换算就带出来：引擎侧的方向光是「辐照度乘数」、局部光是「沿 1/d² 衰减的
    /// 发光强度」，两者与 lux / candela 在同一个式子下同值（见 `docs/未完成/glTF未接入
    /// 能力清单.md` 的 P1-C 段），所以 1:1 就是物理正确的映射。
    pub intensity: f32,
    /// 距离截断。`None` = glTF 的「无截断」，运行时按引擎的最大 range 兜底。
    /// 方向光恒为 `None`（glTF 规定方向光不受距离衰减）。
    pub range: Option<f32>,
    /// 聚光内角（度）。方向光 / 点光为 0。
    pub inner_deg: f32,
    /// 聚光外角（度）。方向光 / 点光为 0。
    pub outer_deg: f32,
    /// 世界坐标下的光源位置（方向光也有，虽然不参与着色——便于调试与可视化）。
    pub position: [f32; 3],
    /// 世界坐标下的传播方向（单位向量）。
    pub direction: [f32; 3],
    /// 灯所在节点在 `AssetEntry::nodes` 里的下标。
    pub node_index: u32,
    /// 这盏灯在 **`KHR_lights_punctual.lights[]`** 里的下标。
    ///
    /// 与 `node_index` 是两个坐标系：`KHR_animation_pointer` 指向的是灯**定义**
    /// （`/extensions/KHR_lights_punctual/lights/N/intensity`），而场景里的灯是按节点
    /// 展开的。强度动画靠这个字段把「定义」映射回「所有引用它的节点」。
    pub light_index: u32,
}

/// `KHR_lights_punctual` 的三种灯型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightAssetKind {
    /// 方向光：无限远、不衰减（lux）。
    Directional,
    /// 点光：全向、按 1/d² 衰减（candela）。
    Point,
    /// 聚光：点光 + 方向锥（candela）。
    Spot,
}

impl LightAssetKind {
    /// 规范名（日志 / 测试用的小写串）。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Directional => "directional",
            Self::Point => "point",
            Self::Spot => "spot",
        }
    }
}

/// AIR v2：发束 / 裙摆 / 衣摆软链。
#[derive(Debug, Clone, Default)]
pub struct SoftChain {
    pub wearable: String,
    pub group: u32,
    pub segments: u32,
    pub bones: Vec<u32>,
    pub stiffness: f32,
    pub damping: f32,
    pub gravity: f32,
    pub collider_groups: Vec<u32>,
}

/// AIR v2：物理碰撞胶囊 / 球。
#[derive(Debug, Clone, Default)]
pub struct PhysicsCollider {
    pub bone: u32,
    pub shape: String,
    pub radius: f32,
    pub tail: [f32; 3],
    pub group: String,
}

/// AIR v2：换装分组（材质名前缀的结构化投影）。
#[derive(Debug, Clone, Default)]
pub struct GarmentGroup {
    pub name: String,
    pub materials: Vec<u32>,
    pub default_worn: bool,
    pub category: String,
}

/// AIR v2：生成器 / 口径 / 溯源。
#[derive(Debug, Clone, Default)]
pub struct AssetMeta {
    pub generator: String,
    pub source_hash: Option<String>,
    pub morph_calibration: Option<String>,
    pub notes: Vec<String>,
}

// splat 的三个类型（`SplatCloud` / `SplatColorSpace` / `SPLAT_SH_TOTAL`）住在
// `r3e_core::splat`：渲染层只许依赖 core，而 `SplatCloud` 要跟着
// `MeshProvider::mesh_splats` 一起被渲染侧读到。这里只做**同名再导出**，
// 资产层的既有路径（`r3e_asset::SplatCloud`）与判据都不用改。
pub use r3e_core::splat::{SplatCloud, SplatColorSpace, SPLAT_SH_TOTAL};

/// glTF 交互 / 物理扩展的导入结果（`KHR_interactivity` / `KHR_physics_rigid_bodies` /
/// `KHR_implicit_shapes` / `KHR_node_hoverability` / `KHR_node_selectability` /
/// `KHR_accessor_float64` / `KHR_gaussian_splatting`）。
///
/// 为什么统一挂在一个字段下而不是散在 `AssetEntry` 里：这七项都是**可选扩展**，
/// 绝大多数资产一个都没有；集中成 `Default` 的结构体，FBX / AIR 路径一行就能
/// 交白卷，也不会让 `AssetEntry` 的字段表继续膨胀。
#[derive(Debug, Clone, Default)]
pub struct AssetExtensions {
    /// `KHR_implicit_shapes` 的形状表（`shapes[]`，2.1 顶层数组优先）。
    pub shapes: Vec<super::gltf_shapes::ShapeDef>,
    /// `KHR_physics_rigid_bodies` 的物理数据；`None` = 资产没有物理。
    pub physics: Option<super::gltf_physics::PhysicsScene>,
    /// 每个节点的 hoverable / selectable 声明（含父链继承解析）。
    pub interaction: super::gltf_interaction::InteractionFlags,
    /// `KHR_interactivity` 的行为图（坏图不入列，原因进 `graph_warnings`）。
    pub graphs: Vec<r3e_core::interactivity::Graph>,
    /// 被丢弃的行为图 / 形状 / 物理条目的原因。
    pub graph_warnings: Vec<String>,
    /// `KHR_accessor_float64` 的 accessor 个数。
    pub float64_accessors: usize,
    /// 窄化到 f32 时丢过精度的分量个数（0 = 无损）。
    pub float64_lossy_components: usize,
    /// float64 数据里出现过的最大绝对值（>1e7 说明资产在做地理坐标）。
    pub float64_max_abs: f64,
    /// `KHR_gaussian_splatting` 的 splat 团（空 = 资产没有 splat）。
    ///
    /// 默认空是**零迁移的构造性保证**：没有任何资产带这个扩展，所以渲染侧
    /// 永远不会进入 splat 分支，其余 410 个产物的像素一个不变。
    pub splats: Vec<SplatCloud>,
    /// 默认 glTF 场景实际引用的预滤波环境光。
    pub ibl: Option<std::sync::Arc<r3e_core::envmap::AssetIbl>>,
    /// `KHR_xmp_json_ld`（旧名 `KHR_xmp`）的元数据包表。空 = 资产没有 XMP。
    ///
    /// 与渲染完全无关：只进 `--dump-asset` 与资产信息展示，一个像素都不影响。
    pub xmp_packets: Vec<super::gltf_xmp::XmpPacket>,
    /// 元素 → 包的引用（`nodes/3` → packet 0 这类）。空 = 没有引用声明。
    pub xmp_refs: Vec<super::gltf_xmp::XmpRef>,
    /// AIR `notifies[]` 的镜像（空 = 动作包不含通知）。
    pub anim_notifies: Vec<AnimNotifyClip>,
    /// AIR `motions[]` 的镜像（空 = 动作包不含位移曲线元数据）。
    pub anim_motions: Vec<AnimMotionClip>,
}

impl AssetExtensions {
    /// 有没有任何扩展数据。
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
            && self.physics.is_none()
            && self.interaction.is_empty()
            && self.graphs.is_empty()
            && self.splats.is_empty()
            && self.anim_notifies.is_empty()
            && self.anim_motions.is_empty()
            && self.ibl.is_none()
            && self.xmp_packets.is_empty()
            && self.xmp_refs.is_empty()
            && self.float64_accessors == 0
    }
}

impl crate::AssetLibrary {
    /// 可变访问资产条目（组件级贴图装载 / 卸载）。
    ///
    /// 仅当资产库已被渲染器释放独占引用后可用；若仍有共享引用则退化为
    /// `Arc::make_mut` 深拷贝条目，保证调用方拿到的修改一定生效。
    pub fn entry_mut(&mut self, id: crate::AssetId) -> Option<&mut AssetEntry> {
        self.entries.get_mut(&id).map(std::sync::Arc::make_mut)
    }
}

/// 一个资产文件（FBX）的导入结果。
#[derive(Debug, Clone)]
pub struct AssetEntry {
    pub id: AssetId,
    pub source_path: String,
    pub meshes: Vec<MeshAsset>,
    pub materials: Vec<MaterialInfo>,
    /// 去重后的贴图表：同一 ufbx 贴图元素只出现一次，`MaterialInfo::textures[].index` 指到这里。
    pub textures: Vec<TextureInfo>,
    /// 节点树（P3 起）：层级、绑定姿态与网格挂载点。
    pub nodes: Vec<NodeAsset>,
    /// 场景灯（P1-C：`KHR_lights_punctual`）。空表示资产没有灯，装配时不会碰场景光照。
    pub lights: Vec<LightAsset>,
    /// `KHR_materials_variants` 的变体名表（顺序即变体下标）。空表示资产没有变体。
    ///
    /// 每个 `MaterialPart::variant_materials` 的长度都等于这张表的长度；名字在资产级
    /// 只有一份，分段只存下标，避免同一份名字在几十个分段里重复几十份。
    pub material_variants: Vec<String>,
    /// 核心规范的 `cameras`（B6）。空表示资产没有相机。
    ///
    /// 只导数据、**不自动接管**渲染相机：相机节点没有几何，自动套用会改掉所有带相机的
    /// 资产的构图（16 个模型 / 32 个变体的像素基线）。启用由 `Scene::apply_asset_camera`
    /// 显式发起。
    pub cameras: Vec<CameraAsset>,
    /// 烘焙后的动画片段（P3 起）；为空表示该资产没有可播放的节点动画。
    pub animations: Vec<AnimClip>,
    /// KHR_animation_pointer 材质颜色轨道（baseColorFactor 关键帧）。
    /// 与节点动画分开，按材质下标寻址；为空表示资产无颜色动画。
    pub color_animations: Vec<r3e_core::ColorTrack>,
    /// KHR_animation_pointer → KHR_texture_transform 的**逐贴图** UV 动画轨道。
    /// 一条轨道只作用于一个 `UV_SLOT_*`；三条通道（offset / rotation / scale）已合并。
    pub uv_animations: Vec<r3e_core::UvTrack>,
    /// `KHR_animation_pointer` → `KHR_node_visibility/visible` 的节点可见性轨道。
    /// 一条轨道驱动一个节点（`node_index` = glTF 节点下标）；布尔值、STEP 语义。
    pub visibility_animations: Vec<r3e_core::VisibilityTrack>,
    /// `KHR_animation_pointer` → `KHR_lights_punctual/lights/N/intensity` 的灯强度轨道。
    /// 一条轨道驱动**一个灯定义**（`light_index`，不是节点下标）：所有引用该定义的
    /// 节点上的灯一起变。为空表示资产没有强度动画。
    pub intensity_animations: Vec<r3e_core::intensity_anim::IntensityTrack>,
    /// `KHR_animation_pointer` → `cameras/N/<prop>` 的相机投影参数轨道（C-8）。
    /// 一条轨道驱动**一个相机定义**的一个投影标量（`camera_index` = `cameras[]`
    /// 定义下标）。为空表示资产没有相机动画。
    pub camera_animations: Vec<r3e_core::camera_anim::CameraTrack>,
    /// AIR v2：morph 权重动画（与节点 TRS 分开）。
    pub morph_animations: Vec<r3e_core::MorphClip>,
    /// 导入期 morph 计数（方案 §4.6 的唯一出口：被截的形状 / 被补的 primitive /
    /// 被丢的通道）。非 morph 资产恒为全 0，`dropped() == 0`。
    ///
    /// 只进 `--dump-asset`、唯一一条告警与运行期探针行的 `dropped=`，
    /// **不参与任何绘制决策** —— 它只让「静默降级」变得可见。
    pub morph_stats: crate::gltf_morph_stats::MorphImportStats,
    /// AIR v2：软链（发束 / 裙摆 / 衣摆）。
    pub soft_chains: Vec<SoftChain>,
    /// AIR v2：物理碰撞体。
    pub colliders: Vec<PhysicsCollider>,
    /// AIR v2：换装分组。
    pub garment_groups: Vec<GarmentGroup>,
    /// AIR v2：生成器 / 口径 / 溯源。
    pub meta: Option<AssetMeta>,
    /// 骨骼表（P4 起）：`MeshAsset::skin` 指向这里，关节记录 FBX 节点下标与逆绑定矩阵。
    pub skins: Vec<SkinData>,
    /// glTF 交互 / 物理扩展（默认全空，FBX / AIR 路径不填）。
    pub extensions: AssetExtensions,
}

impl AssetEntry {
    pub fn mesh(&self, index: u32) -> Option<&MeshAsset> {
        self.meshes.get(index as usize)
    }

    /// 按名字找动画片段（大小写不敏感）。
    pub fn animation(&self, name: &str) -> Option<&AnimClip> {
        self.animations
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
    }

    /// 默认片段：第一个非空动画。
    pub fn default_animation(&self) -> Option<&AnimClip> {
        self.animations.first()
    }

    pub fn triangle_total(&self) -> usize {
        self.meshes.iter().map(|m| m.triangle_count()).sum()
    }

    pub fn vertex_total(&self) -> usize {
        self.meshes.iter().map(|m| m.vertex_count()).sum()
    }

    /// 按骨骼表下标取蒙皮描述（P4）。
    pub fn skin(&self, index: u32) -> Option<&SkinData> {
        self.skins.get(index as usize)
    }

    /// 蒙皮统计：`(蒙皮网格数, 关节总数)`。
    pub fn skin_stats(&self) -> (usize, usize) {
        (
            self.meshes.iter().filter(|m| m.is_skinned()).count(),
            self.skins.iter().map(|s| s.joint_count()).sum(),
        )
    }

    /// 静止姿态下（未动画）**蒙皮后**的全部顶点并集 AABB `[min, max]`。
    ///
    /// 为什么需要它：`MeshAsset::aabb_min/max` 是网格局部几何（烘焙前/不含关节变换），
    /// 蒙皮资产在绑定姿态下顶点落在 `B_rest · IBM · v`（glTF 规范：蒙皮顶点位于骨架
    /// 空间），可能和局部 AABB 相差一个数量级（RecursiveSkeletons 局部 `[-5..5]` 而蒙皮
    /// 后 `[-30..30]×[0..125]`；ScatterAnemone 因 Z-up 烘焙而整体上移）。预览取景若沿用
    /// 局部 AABB 会被放大裁切，所以取景用这个并集。
    ///
    /// 计算口径与运行时一致：网格顶点 `v`（`MeshAsset::positions`，已应用
    /// `geometry_to_world`）→ `Σ w_i · (W_rest(joints_i) · IBM_i) · v`；没有 IBM 时退回
    /// `W_rest(joints_i) · W_rest(joints_i)⁻¹ · v = v`（引擎旧「静止姿态求逆」口径）。
    /// 权重之和为 0 的顶点按原样 `v` 计入。`nodes` 为空（无节点树）时返回 `None`。
    pub fn static_skinned_aabb(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let mut any = false;
        let mut include = |p: [f32; 3]| {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
            any = true;
        };
        // 节点静止世界矩阵：沿父链乘局部 TRS（与运行时 `Node::world` 一致，无根平移）。
        let node_world: Vec<Mat4> = (0..self.nodes.len())
            .map(|k| {
                let mut m = node_local_trs(&self.nodes[k]);
                let mut parent = self.nodes[k].parent;
                let mut depth = 0;
                while let Some(p) = parent {
                    if p as usize >= self.nodes.len() || depth > 256 {
                        break;
                    }
                    m = node_local_trs(&self.nodes[p as usize]) * m;
                    parent = self.nodes[p as usize].parent;
                    depth += 1;
                }
                m
            })
            .collect();
        for mesh in &self.meshes {
            if !mesh.is_skinned() {
                continue;
            }
            let skin = mesh.skin.and_then(|i| self.skins.get(i as usize));
            let Some(skin) = skin else {
                for p in &mesh.positions {
                    include(*p);
                }
                continue;
            };
            // 每个关节槽位的蒙皮矩阵 M_i = W_rest(joint_i) · IBM_i。
            let mats: Vec<Mat4> = skin
                .joints
                .iter()
                .map(|j| {
                    let w = node_world
                        .get(j.node_index as usize)
                        .copied()
                        .unwrap_or(Mat4::IDENTITY);
                    match j.inverse_bind {
                        Some(ibm) => w * ibm,
                        None => Mat4::IDENTITY,
                    }
                })
                .collect();
            for (vi, v) in mesh.positions.iter().enumerate() {
                let p = Vec3::from_array(*v);
                let weights = mesh.weights.get(vi).copied().unwrap_or([0.0; 4]);
                let joints = mesh.joints.get(vi).copied().unwrap_or([0; 4]);
                let mut acc = Vec3::ZERO;
                let mut wsum = 0.0_f32;
                for k in 0..4 {
                    let w = weights[k];
                    if w <= 0.0 {
                        continue;
                    }
                    let ji = joints[k] as usize;
                    if let Some(m) = mats.get(ji) {
                        acc += m.transform_point3(p) * w;
                        wsum += w;
                    }
                }
                let out = if wsum > 0.0 {
                    (acc / wsum).to_array()
                } else {
                    *v
                };
                include(out);
            }
        }
        any.then_some((min, max))
    }
}

fn node_local_trs(n: &NodeAsset) -> Mat4 {
    let q = Quat::from_array(n.rotation);
    let q = if q.length_squared() > 1e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    };
    Mat4::from_scale_rotation_translation(
        Vec3::from_array(n.scale),
        q,
        Vec3::from_array(n.position),
    )
}
