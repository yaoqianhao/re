//! 扩展贴图槽位的解析：17 个槽位 → 17 个 `TextureView` + 17 个挂载标志。
//!
//! 从 `material.rs` 拆出。原来那里是 17 段「调 resolve_pbr_map、拿 view 与 flag」
//! 的重复形状（约 120 行），每加一个扩展就要抄一遍，而那个文件贴着 800 行门禁。
//! 现在改成一张表 + 一个循环：表里每行说明「哪个槽位、什么色彩空间、缺省占位图」，
//! 顺序必须与 `shader_variants::EXT_SLOTS` / `MaterialUniform::ext_map_flags{,5}`
//! 的分量顺序一致。

use super::*;

use r3e_core::mesh::MaterialData;

/// 扩展贴图槽数（= `EXT_SLOTS` 长度 = `ext_map_flags` 家族的分量总数）。
pub(crate) const EXT_MAP_SLOTS: usize = 17;

/// 表里的一行：贴图槽、色彩空间、缺省占位图是否用中性法线（否则纯白）。
///
/// 单独立个名字是为了让 `[ExtSlotRow; 17]` 的声明读起来是一张表，
/// 而不是一层套一层的元组类型（clippy 的 `type_complexity` 也是这个意思）。
type ExtSlotRow = (Option<(AssetId, u32)>, TextureColorSpace, bool);

/// 解析结果：与 [`EXT_MAP_SLOTS`] 同序的视图与挂载标志。
pub(crate) struct ExtMaps {
    pub(crate) views: Vec<wgpu::TextureView>,
    /// 0/1：着色器只认它决定是否采样。没图时必须是 0，否则会去采样垫的白图。
    pub(crate) flags: [f32; EXT_MAP_SLOTS],
}

/// 毛发专用图解析结果（缺省时是白图视图，着色器里采样值为 1 = 恒等）。
pub(crate) struct HairMapViews {
    pub(crate) depth: wgpu::TextureView,
    pub(crate) root: wgpu::TextureView,
    pub(crate) id: wgpu::TextureView,
}

impl MaterialCache {
    /// 解析毛发三张专用图（Depth / Root / ID）。
    pub(crate) fn resolve_hair_maps(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &MaterialData,
        library: Option<&Arc<dyn MeshProvider>>,
    ) -> HairMapViews {
        let white = self.white.clone();
        let (depth, _) = self.resolve_pbr_map(
            device,
            queue,
            data.hair_depth_texture,
            library,
            TextureColorSpace::Linear,
            white.clone(),
        );
        let (root, _) = self.resolve_pbr_map(
            device,
            queue,
            data.hair_root_texture,
            library,
            TextureColorSpace::Linear,
            white.clone(),
        );
        let (id, _) = self.resolve_pbr_map(
            device,
            queue,
            data.hair_id_texture,
            library,
            TextureColorSpace::Linear,
            white,
        );
        HairMapViews { depth, root, id }
    }

    /// 解析一张 PBR 数据贴图：成功返回 (视图, true)，否则返回 (兜底视图, false)。
    ///
    /// 兜底视图的作用只是把 bind group 填满 —— 开关为 false 时着色器根本不采样，
    /// 所以「没图」不等于「画面变了」。
    pub(crate) fn resolve_pbr_map(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: Option<(AssetId, u32)>,
        library: Option<&Arc<dyn MeshProvider>>,
        space: TextureColorSpace,
        placeholder: wgpu::TextureView,
    ) -> (wgpu::TextureView, bool) {
        let (Some((asset, index)), Some(library)) = (slot, library) else {
            return (placeholder, false);
        };
        match self.texture_view(device, queue, asset, index, library, space) {
            Some(view) => (view, true),
            None => (placeholder, false),
        }
    }

    /// 逐个槽位解析扩展贴图。
    ///
    /// 色彩空间与占位图是逐槽位的属性，不是全局开关：
    /// - 强度/粗糙度/厚度这类**数据图**走 `Linear`（未挂时垫纯白 = 乘性恒等）；
    /// - 颜色图走 `Srgb`（GPU 侧解码到线性）；
    /// - 法线图走 `Normal` 且垫 `flat_normal`（0.5,0.5,1 解码后是 +Z）。
    pub(crate) fn resolve_ext_maps(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &MaterialData,
        library: Option<&Arc<dyn MeshProvider>>,
    ) -> ExtMaps {
        let table: [ExtSlotRow; EXT_MAP_SLOTS] = [
            // 0 transmission（灰度数据）、1 thickness（.g）、2 anisotropy（RG 方向 / B 强度）
            (
                data.ext_transmission_texture,
                TextureColorSpace::Linear,
                false,
            ),
            (data.ext_thickness_texture, TextureColorSpace::Linear, false),
            (
                data.ext_anisotropy_texture,
                TextureColorSpace::Linear,
                false,
            ),
            // 3 clearcoat 强度、4 specular 强度（.a）、5 specular 颜色（RGB，sRGB）
            (data.ext_clearcoat_texture, TextureColorSpace::Linear, false),
            (data.ext_specular_texture, TextureColorSpace::Linear, false),
            (
                data.ext_specular_color_texture,
                TextureColorSpace::Srgb,
                false,
            ),
            // 6 sheen 颜色（RGB，sRGB）、7 sheen 粗糙度（.a）
            (data.ext_sheen_color_texture, TextureColorSpace::Srgb, false),
            (
                data.ext_sheen_roughness_texture,
                TextureColorSpace::Linear,
                false,
            ),
            // 8 iridescence（.r 强度 / .g 厚度）、9 iridescence 厚度（.g）
            (
                data.ext_iridescence_texture,
                TextureColorSpace::Linear,
                false,
            ),
            (
                data.ext_iridescence_thickness_texture,
                TextureColorSpace::Linear,
                false,
            ),
            // 10 clearcoat 粗糙度（.g）、11 clearcoat 法线（切线空间，占位用中性法线）
            (
                data.ext_clearcoat_roughness_texture,
                TextureColorSpace::Linear,
                false,
            ),
            (
                data.ext_clearcoat_normal_texture,
                TextureColorSpace::Normal,
                true,
            ),
            // 12 diffuseTransmission（.a）、13 diffuseTransmission 颜色（RGB，sRGB）
            (
                data.ext_diffuse_transmission_texture,
                TextureColorSpace::Linear,
                false,
            ),
            (
                data.ext_diffuse_transmission_color_texture,
                TextureColorSpace::Srgb,
                false,
            ),
            // 14 retroreflection（.r）
            (
                data.ext_retroreflection_texture,
                TextureColorSpace::Linear,
                false,
            ),
            // 15 scatter 强度（.a）、16 multiscatter 颜色（RGB，sRGB）—— B4
            (
                data.ext_scatter_strength_texture,
                TextureColorSpace::Linear,
                false,
            ),
            (
                data.ext_multiscatter_color_texture,
                TextureColorSpace::Srgb,
                false,
            ),
        ];
        let mut views = Vec::with_capacity(EXT_MAP_SLOTS);
        let mut flags = [0.0_f32; EXT_MAP_SLOTS];
        for (i, (slot, space, wants_flat_normal)) in table.into_iter().enumerate() {
            let placeholder = if wants_flat_normal {
                self.flat_normal.clone()
            } else {
                self.white.clone()
            };
            let (view, mounted) =
                self.resolve_pbr_map(device, queue, slot, library, space, placeholder);
            views.push(view);
            flags[i] = if mounted { 1.0 } else { 0.0 };
        }
        ExtMaps { views, flags }
    }
}
