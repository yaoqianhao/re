use std::collections::HashMap;
use std::sync::Arc;

use r3e_core::mesh::{MaterialData, MeshProvider};
use r3e_core::AssetId;

use crate::pbr::{MaterialUniform, PbrMapFlags};

use super::*;

#[path = "material_layout.rs"]
mod material_layout;
use material_layout::material_layout_entries;

/// G3：各向异性过滤 clamp。wgpu 30 的 `wgpu_types::Features::ANISOTROPIC_FILTERING`
/// 注释明确"all backends and all devices support"，实现允许忽略该值，
/// 所以直接取 4（画质/成本的保守折中），无需运行时探测。
const ANISOTROPY_CLAMP: u16 = 4;

/// 一个材质在 GPU 侧的状态。
pub(crate) struct GpuMaterial {
    pub(crate) bind_group: wgpu::BindGroup,
    /// 该材质使用的变体 key；NONE 表示走主 layout/pipeline（零迁移路径）。
    pub(crate) variant_key: crate::shader_variants::VariantKey,
    pub(crate) _uniform: wgpu::Buffer,
    /// D4：当前已写入 GPU 的通道表（offset 112 起的 192B）。
    /// ensure 命中时比对，变化则只写通道区，不重建 bind group。
    pub(crate) channels: [[f32; 4]; 12],
    /// D5：当前 GPU 的触发时刻表（offset 304 起的 48B）。
    pub(crate) triggers: [f32; 12],
    /// 当前 GPU 已写入的 uv 旋转（uniform offset 352 起 vec4 的 z 分量）。
    pub(crate) uv_rotation: f32,
    /// 双面材质：draw 时切到不写剔除的双面管线。
    pub(crate) double_sided: bool,
}

/// 材质缓存：材质键 → bind group；贴图按 `(资产, 贴图下标)` 单独缓存，避免重复上传。
///
/// 任何一步取不到数据（材质缺失 / 贴图解码失败 / 超出纹理尺寸限制）都不会 panic，
/// 而是回退到「默认白色 + 纯色」的兜底材质，保证画面继续跑。
pub(crate) struct MaterialCache {
    pub(crate) layout: wgpu::BindGroupLayout,
    pub(crate) sampler: wgpu::Sampler,
    /// 扩展 S4-A：平铺用的 Repeat 采样器。`sampler` 是 ClampToEdge（存量画面靠它
    /// 保证 uv 越界时不出现接缝），平铺场景必须要 Repeat，所以两者并存、按 uv_scale 分支。
    pub(crate) repeat_sampler: wgpu::Sampler,
    pub(crate) white: wgpu::TextureView,
    /// 未挂法线贴图时绑定的中性法线（0.5, 0.5, 1.0）。着色器按开关跳过采样，
    /// 这里只是让 bind group 永远填满 —— 万一开关与绑定不同步，中性法线也不会改外观。
    pub(crate) flat_normal: wgpu::TextureView,
    /// 扩展二十三：HDR 反射探针的立方体视图。没有探针时是 1×1 全黑兜底图；
    /// 换探针时整个材质缓存被清空重建，因此这里存的是「当前这一份」。
    pub(crate) env_cube: wgpu::TextureView,
    /// 兜底黑立方体（卸载探针时用它填回 binding 6）。
    pub(crate) fallback_env_cube: wgpu::TextureView,
    /// G4-P1：局部探针立方体数组视图（layer 0 = 全局探针，1..N = 局部）。
    pub(crate) env_cube_array: wgpu::TextureView,
    /// G4-P1：兜底 cube array（没有局部探针时填 binding 9）。
    pub(crate) fallback_env_cube_array: wgpu::TextureView,
    /// G4-P3：平面反射 RTT 视图（最多 4 张）。未启用时全指向 `white`，
    /// shader 里 planar_meta.x=0 保证不采样。
    pub(crate) planar_views: Vec<wgpu::TextureView>,
    pub(crate) materials: HashMap<MaterialKey, GpuMaterial>,
    /// 运行期 UV 旋转覆盖（KHR_texture_transform/rotation 动画）。
    /// 由 render_report 每帧从 Scene 同步；ensure 命中时写 uniform offset 352。
    pub(crate) uv_rot_overrides: HashMap<(AssetId, u32), f32>,
    /// 变体 material layout 缓存（只含该变体用到的 binding）。
    variant_layouts: HashMap<crate::shader_variants::VariantKey, wgpu::BindGroupLayout>,
    pub(crate) textures: HashMap<(AssetId, u32, TextureColorSpace), wgpu::TextureView>,
    pub(crate) max_texture_dim: u32,
}

impl MaterialCache {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let all_bindings: Vec<u32> = (0..=14).collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-material-bgl"),
            entries: &material_layout_entries(&all_bindings),
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-material-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            // G3：各向异性过滤，斜视角/远景更清晰。设备不支持时保持 None。
            anisotropy_clamp: ANISOTROPY_CLAMP,
            ..Default::default()
        });
        // 扩展 S4-A：与上面同参数，只有寻址方式换成 Repeat —— 平铺时 uv 会超出 0..1，
        // ClampToEdge 会把边缘像素拉成条带，Repeat 才是正确的平铺语义。
        let repeat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-material-repeat-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: ANISOTROPY_CLAMP,
            ..Default::default()
        });

        let white = create_white_texture(device);
        let flat_normal = create_flat_normal_texture(device, queue);
        let env_cube = create_black_cube_texture(device, queue);
        let fallback_env_cube = env_cube.clone();
        let env_cube_array = create_black_cube_array_texture(device, queue);
        let fallback_env_cube_array = env_cube_array.clone();
        let planar_views = vec![white.clone(); r3e_core::MAX_PLANAR_REFLECTIONS];

        let mut cache = Self {
            layout,
            sampler,
            repeat_sampler,
            white,
            flat_normal,
            env_cube,
            fallback_env_cube,
            env_cube_array,
            fallback_env_cube_array,
            planar_views,
            materials: HashMap::new(),
            uv_rot_overrides: HashMap::new(),
            variant_layouts: HashMap::new(),
            textures: HashMap::new(),
            max_texture_dim: 8192,
        };
        cache.max_texture_dim = device.limits().max_texture_dimension_2d;
        cache
    }

    /// 每帧同步动画 UV 旋转覆盖；空表时清空，避免残留上一帧值。
    pub(crate) fn sync_uv_rotations(&mut self, overrides: &HashMap<(AssetId, u32), f32>) {
        self.uv_rot_overrides.clear();
        for (k, v) in overrides {
            self.uv_rot_overrides.insert(*k, *v);
        }
    }

    pub(crate) fn get(&self, key: MaterialKey) -> Option<&GpuMaterial> {
        self.materials.get(&key)
    }

    /// 取变体 key 对应的 material layout（与建 bind group 时用的是同一个实例）。
    pub(crate) fn variant_layout(
        &self,
        key: crate::shader_variants::VariantKey,
    ) -> Option<&wgpu::BindGroupLayout> {
        self.variant_layouts.get(&key)
    }

    /// 当前缓存中所有非零变体 key（供 draw 前预热 pipeline）。
    pub(crate) fn active_variants(&self) -> Vec<crate::shader_variants::VariantKey> {
        let mut set = std::collections::HashSet::new();
        for g in self.materials.values() {
            if g.variant_key.needs_variant() {
                set.insert(g.variant_key);
            }
        }
        set.into_iter().collect()
    }

    /// 扩展二十三：换探针立方体。bind group 里的视图是写死的，所以换图必须
    /// 让所有材质重新建组 —— 探针只在场景加载时换一次，这个代价可以接受。
    pub(crate) fn set_env_cube(&mut self, view: wgpu::TextureView) {
        self.env_cube = view;
        self.materials.clear();
    }

    /// 扩展二十三：卸探针，回到兜底黑立方体。同样清空材质缓存。
    pub(crate) fn reset_env_cube(&mut self) {
        self.env_cube = self.fallback_env_cube.clone();
        self.materials.clear();
    }

    /// G4-P1：设置局部探针 cube array（layer 0 必须是全局探针副本）。
    /// 与 set_env_cube 同理，换图要清空材质缓存重建 bind group。
    pub(crate) fn set_env_cube_array(&mut self, view: wgpu::TextureView) {
        self.env_cube_array = view;
        self.materials.clear();
    }

    /// G4-P1：卸局部探针，回到兜底数组。
    pub(crate) fn reset_env_cube_array(&mut self) {
        self.env_cube_array = self.fallback_env_cube_array.clone();
        self.materials.clear();
    }

    /// G4-P3：设置平面反射 RTT 视图（不足 4 张用白图补齐）。
    /// 换图要清空材质缓存重建 bind group。
    pub(crate) fn set_planar_views(&mut self, views: Vec<wgpu::TextureView>) {
        let mut v = views;
        v.resize(r3e_core::MAX_PLANAR_REFLECTIONS, self.white.clone());
        self.planar_views = v;
        self.materials.clear();
    }

    /// G4-P3：卸平面反射，回到白图兜底。
    pub(crate) fn reset_planar_views(&mut self) {
        self.planar_views = vec![self.white.clone(); r3e_core::MAX_PLANAR_REFLECTIONS];
        self.materials.clear();
    }

    /// 确保材质已就绪；失败时退回默认材质（调用方永远能拿到一组 bind group）。
    pub(crate) fn ensure(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        library: Option<&Arc<dyn MeshProvider>>,
        key: MaterialKey,
    ) {
        // D4：key 命中时仍需检查 runtime 通道是否变化。channels 不参与 key 身份，
        // 所以覆盖变化会命中同一个缓存项——此时只写 offset 112 起的 192B 通道区，
        // 不重建 buffer / bind group。
        let new_channels = match key {
            MaterialKey::Scene(scene_key) => Some(scene_key.channels()),
            _ => None,
        };
        let new_triggers = match key {
            MaterialKey::Scene(scene_key) => Some(scene_key.triggers()),
            _ => None,
        };
        // UV 旋转动画覆盖：资产材质按 (asset,index) 查表；场景/默认材质不参与。
        let new_uv_rot = match key {
            MaterialKey::Asset { asset, index }
            | MaterialKey::AssetSurface { asset, index, .. } => {
                self.uv_rot_overrides.get(&(asset, index)).copied()
            }
            _ => None,
        };
        if let Some(existing) = self.materials.get_mut(&key) {
            if let Some(channels) = new_channels {
                if existing.channels != channels {
                    let mut bytes = Vec::with_capacity(192);
                    for c in channels {
                        bytes.extend_from_slice(&c[0].to_ne_bytes());
                        bytes.extend_from_slice(&c[1].to_ne_bytes());
                        bytes.extend_from_slice(&c[2].to_ne_bytes());
                        bytes.extend_from_slice(&c[3].to_ne_bytes());
                    }
                    queue.write_buffer(&existing._uniform, 112, &bytes);
                    existing.channels = channels;
                }
                if let Some(triggers) = new_triggers {
                    if existing.triggers != triggers {
                        let mut bytes = Vec::with_capacity(48);
                        for t in triggers {
                            bytes.extend_from_slice(&t.to_ne_bytes());
                        }
                        queue.write_buffer(&existing._uniform, 304, &bytes);
                        existing.triggers = triggers;
                    }
                }
            }
            if let Some(rot) = new_uv_rot {
                if (existing.uv_rotation - rot).abs() > 1e-6 {
                    queue.write_buffer(&existing._uniform, 360, &rot.to_ne_bytes());
                    existing.uv_rotation = rot;
                }
            }
            return;
        }

        let (asset_material, surface, scene_material) = key.split();
        // S4-A：场景材质是**完整材质**（标量 + 五张贴图 + uv），不参与资产材质继承，
        // 也不吃物件级覆盖 —— 它取代整份数据。其余键仍走原来的「资产 → 物件覆盖」链。
        let data = match scene_material {
            Some(material) => material.to_material_data(),
            None => {
                let base = match (asset_material, library) {
                    (Some((asset, index)), Some(library)) => {
                        library.material(asset, index).unwrap_or_else(|| {
                            log::warn!("资产 {} 缺少材质 {}，回退默认材质", asset, index);
                            MaterialData::default()
                        })
                    }
                    _ => MaterialData::default(),
                };
                // 物件级 PBR 覆盖只改 metallic / roughness，资产的颜色与贴图保持不变
                match surface {
                    Some(surface) => surface.overlay(&base),
                    None => base,
                }
            }
        };

        let (view, has_texture) = match (data.base_color_texture, library) {
            (Some((asset, index)), Some(library)) => {
                match self.texture_view(
                    device,
                    queue,
                    asset,
                    index,
                    library,
                    TextureColorSpace::Srgb,
                ) {
                    Some(view) => (view, true),
                    None => (self.white.clone(), false),
                }
            }
            _ => (self.white.clone(), false),
        };

        // 扩展二十一：三张数据贴图各自解析。开关只认「真的绑上了图」的那张 ——
        // 贴图超限/像素不全会让 texture_view 返回 None，此时开关必须是 0，
        // 否则着色器会去采样我们垫的中性图，材质行为就悄悄变了。
        let (normal_view, normal_map) = self.resolve_pbr_map(
            device,
            queue,
            data.normal_texture,
            library,
            TextureColorSpace::Normal,
            self.flat_normal.clone(),
        );
        let (roughness_view, roughness_map) = self.resolve_pbr_map(
            device,
            queue,
            data.roughness_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        let (occlusion_view, occlusion_map) = self.resolve_pbr_map(
            device,
            queue,
            data.occlusion_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        // S4-A：自发光贴图是颜色图（sRGB），与上面三张数据图的色彩空间不同。
        let (emissive_view, emissive_map) = self.resolve_pbr_map(
            device,
            queue,
            data.emissive_texture,
            library,
            TextureColorSpace::Srgb,
            self.white.clone(),
        );
        // KHR transmissionTexture：灰度数据图，未挂时绑白图、flag=0 不采样。
        let (ext_trans_view, ext_trans_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_transmission_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        let (ext_thick_view, ext_thick_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_thickness_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        let (ext_aniso_view, ext_aniso_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_anisotropy_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        let (ext_clear_view, ext_clear_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_clearcoat_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        // KHR_materials_specular / sheen / iridescence 的贴图（P1-B）。
        // 颜色类（specularColor / sheenColor）是 sRGB 颜色图，强度/粗糙度/厚度类是线性数据图。
        let (ext_spec_view, ext_spec_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_specular_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        let (ext_spec_col_view, ext_spec_col_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_specular_color_texture,
            library,
            TextureColorSpace::Srgb,
            self.white.clone(),
        );
        let (ext_sheen_col_view, ext_sheen_col_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_sheen_color_texture,
            library,
            TextureColorSpace::Srgb,
            self.white.clone(),
        );
        let (ext_sheen_r_view, ext_sheen_r_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_sheen_roughness_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        let (ext_irid_view, ext_irid_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_iridescence_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        let (ext_iridt_view, ext_iridt_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_iridescence_thickness_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        // clearcoat 的两张附加贴图：粗糙度是线性数据图（G 通道），法线是法线图。
        let (ext_cc_r_view, ext_cc_r_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_clearcoat_roughness_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        let (ext_cc_n_view, ext_cc_n_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_clearcoat_normal_texture,
            library,
            TextureColorSpace::Normal,
            self.flat_normal.clone(),
        );
        // KHR_materials_diffuse_transmission 的两张图：强度图取 A 通道（线性数据图），
        // 颜色图取 RGB（sRGB 颜色图，GPU 侧解码到线性）。
        let (ext_dt_view, ext_dt_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_diffuse_transmission_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        let (ext_dt_col_view, ext_dt_col_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_diffuse_transmission_color_texture,
            library,
            TextureColorSpace::Srgb,
            self.white.clone(),
        );
        // B2：`KHR_materials_retroreflection` 的强度图。`.r` 通道，线性数据图。
        let (ext_rr_view, ext_rr_flag) = self.resolve_pbr_map(
            device,
            queue,
            data.ext_retroreflection_texture,
            library,
            TextureColorSpace::Linear,
            self.white.clone(),
        );
        // 扩展贴图挂载标志：15 个槽位按 VariantKey 的 bit 序排列
        // （0..3 = transmission/thickness/anisotropy/clearcoat，
        //  4..7 = specular/specularColor/sheenColor/sheenRoughness，
        //  8..11 = iridescence/iridescenceThickness/clearcoatRoughness/clearcoatNormal，
        //  12..14 = diffuseTransmission/diffuseTransmissionColor/retroreflection）。
        // 着色器只认它来决定是否采样，所以「没图」必须写 0（否则会去采样我们垫的白图）。
        let f = |b: bool| if b { 1.0_f32 } else { 0.0 };
        let ext_flags: [f32; 15] = [
            f(ext_trans_flag),
            f(ext_thick_flag),
            f(ext_aniso_flag),
            f(ext_clear_flag),
            f(ext_spec_flag),
            f(ext_spec_col_flag),
            f(ext_sheen_col_flag),
            f(ext_sheen_r_flag),
            f(ext_irid_flag),
            f(ext_iridt_flag),
            f(ext_cc_r_flag),
            f(ext_cc_n_flag),
            f(ext_dt_flag),
            f(ext_dt_col_flag),
            f(ext_rr_flag),
        ];
        let ext_map_flags = [ext_flags[0], ext_flags[1], ext_flags[2], ext_flags[3]];
        let ext_map_flags2 = [ext_flags[4], ext_flags[5], ext_flags[6], ext_flags[7]];
        let ext_map_flags3 = [ext_flags[8], ext_flags[9], ext_flags[10], ext_flags[11]];
        // B3：`w` 借来存「逐槽 UV 集」位图（20 位，bit i = 第 i 槽用 TEXCOORD_1）。
        // 与 ext 贴图标志同属「这材质怎么采样」的元数据，借同一组 vec4 省 16 字节
        // （20 位整数在 f32 里精确可表示）。场景材质表（S4-A）只有一套 UV，逐贴图
        // texCoord 只可能来自资产导入，故此处不查 `scene_material`。
        let uv_set_mask = data.uv_set_mask;
        let ext_map_flags4 = [
            ext_flags[12],
            ext_flags[13],
            ext_flags[14],
            uv_set_mask as f32,
        ];
        // 变体 key：只有扩展贴图真的挂上才建变体；无扩展走主 layout（零迁移）。
        let variant_key = crate::shader_variants::VariantKey::new(
            ext_flags,
            crate::shader_variants::BaseMapFlags {
                normal: normal_map,
                roughness: roughness_map,
                occlusion: occlusion_map,
                emissive: emissive_map,
            },
            false, // planar 由场景级 RTT 决定，扩展贴图材质暂不与 planar 同时变体化
        );
        // B1：漫透射的 fs 算法位。判据是**因子 > 0**，与贴图槽位无关 ——
        // 因子可以一张图都不挂，那种材质同样要三段算法。
        // 取「场景材质覆盖 > 资产导入」的同一优先级，与下面 `extras` 的口径一致。
        let dt_fs = scene_material
            .map(|m| m.pbr_extras().7[0])
            .unwrap_or(data.pbr_extras.diffuse_transmission)
            > 0.0;
        let variant_key = variant_key.with_diffuse_transmission_fs(dt_fs);
        // B2：回反射的 fs 算法位，判据同样是「因子 > 0」，与贴图槽位无关。
        let rr_fs = scene_material
            .map(|m| m.pbr_extras().6[1])
            .unwrap_or(data.pbr_extras.retroreflection)
            > 0.0;
        let variant_key = variant_key.with_retroreflection_fs(rr_fs);
        // B3：任一贴图槽声明了 `texCoord: 1` 才需要第二套 UV 的变体。
        // 判据在位图上而不是「是否有 TEXCOORD_1 顶点属性」：选谁由材质决定，
        // 网格只负责把数据搬上来（没有就采到 0，那是资产自身的问题）。
        let variant_key = variant_key.with_texcoord1_fs(uv_set_mask != 0);
        let is_variant = variant_key.needs_variant();
        let maps = PbrMapFlags {
            normal: normal_map,
            roughness: roughness_map,
            occlusion: occlusion_map,
            emissive: emissive_map,
            // G1：合并图标志走 uniform 保留位，复用 roughness 绑定，不新增 bind group 槽位。
            metallic_packed: roughness_map && data.roughness_is_packed,
            // emissive A 遮罩：只在挂了自发光贴图时有意义，走 emissive.a 保留位。
            emissive_alpha_mask: emissive_map && data.emissive_alpha_mask,
            // AO 合并：两张图都挂了且指向同一张 ORM 图，走 uv_scale.z 保留位。
            ao_packed: roughness_map && occlusion_map && data.ao_is_packed,
        };

        // 自发光强度：场景材质 > 资产材质（glTF emissiveFactor）> 物件级覆盖。
        // 资产 emissiveFactor 缺省 [0;3]，旧资产逐像素一致。
        let emissive = match scene_material {
            Some(material) => material.emissive(),
            None if data.emissive_factor != [0.0; 3] => data.emissive_factor,
            None => surface.map(|s| s.emissive()).unwrap_or([0.0; 3]),
        };
        // 造边 RIM（P9）：场景材质专属，缺省 0 / 3 = 关闭且旧画面逐像素一致。
        let (rim_intensity, rim_power) = scene_material.map(|m| m.rim()).unwrap_or((0.0, 3.0));
        // 换边（P10）：场景材质专属，缺省 (0,0,0.05,0) = 关闭且旧画面逐像素一致。
        let (edge_mode, edge_threshold, edge_softness, edge_speed) = scene_material
            .map(|m| m.edge())
            .unwrap_or((0, 0.0, 0.05, 0.0));
        // MDEX 通道（D2）：随 scene key 携带但不参与身份。
        let mut channels = scene_material
            .map(|m| m.channels())
            .unwrap_or([[0.0; 4]; 12]);
        // emissive 通道是 mul 语义（base=1）：资产材质没有 scene key，若留全零
        // 则 shader 的 dyn_emissive=0，把整个 emissive 乘没（D2 引入的回归）。
        if channels[0] == [0.0; 4] {
            channels[0][0] = 1.0;
        }
        let triggers = scene_material
            .map(|m| m.triggers())
            .unwrap_or([f32::MIN; 12]);
        // G2：场景材质声明的 uv 变换；非场景材质走恒等（0,0,0）。
        let (uv_offset, uv_rotation) = scene_material
            .map(|m| m.uv_transform())
            .unwrap_or(([0.0, 0.0], 0.0));
        let uniform = MaterialUniform::build_full(
            data.base_color,
            data.metallic,
            data.roughness,
            emissive,
            has_texture,
            maps,
            data.uv_scale,
            // normal A 视差强度：只在挂了 normal 贴图时有意义，走 params.w 原保留位。
            if maps.normal {
                data.parallax_strength
            } else {
                0.0
            },
            // alphaTest 阈值：0 时 shader 完全不读底色贴图 alpha，旧画面逐像素一致。
            data.alpha_cutoff,
            // 造边 RIM（P9）：0 时 shader 一段都不执行，旧画面逐像素一致。
            rim_intensity,
            rim_power,
            edge_mode,
            edge_threshold,
            edge_softness,
            edge_speed,
            channels,
            triggers,
            uv_offset,
            uv_rotation,
        );
        // G4-P3：材质反射掩码写入 uv_transform.w 保留位（bit 模式按 f32 位携带）。
        // 非场景材质（Default / Asset / Surface）mask=0 → 不参与名过滤。
        let mut uniform = uniform;
        // KHR_texture_transform：逐贴图槽位的 offset/scale/rotation。
        // 全恒等时 `with_slot_uv` 写回挂载标志 0，着色器直通、旧资产逐位一致。
        uniform = uniform.with_slot_uv(&data.slot_uv);
        uniform.uv_transform[3] = scene_material.map(|m| m.reflect_mask()).unwrap_or(0) as f32;
        // 双面标志写 alpha.w 保留位（0 = 单面，1 = 双面）：shader 据此翻转背面法线。
        uniform.alpha[3] = if data.double_sided { 1.0 } else { 0.0 };
        // 扩展贴图挂载标志：资产材质从 MaterialData 解析，场景材质暂无扩展贴图 → 全 0。
        uniform.ext_map_flags = ext_map_flags;
        uniform.ext_map_flags2 = ext_map_flags2;
        uniform.ext_map_flags3 = ext_map_flags3;
        uniform.ext_map_flags4 = ext_map_flags4;
        // PBR-5~8：扩展参数优先取场景材质 key（场景 JSON 的 materials[].extras），
        // 否则回退到资产导入得到的 MaterialData.pbr_extras（glTF KHR_materials_*）。
        // 两条路径都缺省中性，旧资产逐字节一致。
        let extras = if let Some(m) = scene_material {
            m.pbr_extras()
        } else {
            data.pbr_extras.pack()
        };

        uniform.pbr_extras = extras.0;
        uniform.pbr_extras2 = extras.1;
        uniform.pbr_extras3 = extras.2;
        uniform.pbr_extras4 = extras.3;
        uniform.pbr_extras5 = extras.4;
        uniform.pbr_extras6 = extras.5;
        // 薄膜厚度下界（mix 的第一端）。缺省 100nm，只有厚度图存在时才参与。
        uniform.pbr_extras7 = extras.6;
        // 漫透射：x = factor，yzw = 颜色因子（第 8 组）。缺省 [0,1,1,1] 零迁移。
        uniform.diffuse_transmission = extras.7;
        // 阶段 P0：KHR_materials_unlit。占用 `pbr_extras6.w`（该 vec4 原来只用到
        // x/y/z 三个分量，w 是保留位）。shader 据此跳过全部光照直接吐 albedo。
        uniform.pbr_extras6[3] = if data.unlit { 1.0 } else { extras.5[3] };
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-material-ubo"),
            size: std::mem::size_of::<MaterialUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&uniform));

        // 有扩展贴图时用变体 layout（只含该变体 binding），否则用主 layout。
        let (active_layout, active_bindings): (&wgpu::BindGroupLayout, Vec<u32>) = if is_variant {
            let layout = self.variant_layouts.entry(variant_key).or_insert_with(|| {
                let entries = material_layout_entries(&crate::shader_variants::material_bindings(
                    variant_key,
                ));
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some(&format!(
                        "r3e-variant-material-bgl-{:017b}",
                        variant_key.bits()
                    )),
                    entries: &entries,
                })
            });
            (
                layout,
                crate::shader_variants::material_bindings(variant_key),
            )
        } else {
            (&self.layout, (0..=14).collect())
        };
        // 每个纹理一行：用 `tex_entry` / `sampler_binding` 而不是逐条展开
        // `BindGroupEntry { .. }` —— 28 个槽位展开写要一百多行（本文件贴着 800 行门禁）。
        // binding 号必须与 `MaterialUniform` 的字段顺序、`material_layout` 的上限一致。
        let all_entries = [
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            tex_entry(1, &view),
            sampler_binding(2, &self.sampler),
            tex_entry(3, &normal_view),
            tex_entry(4, &roughness_view),
            tex_entry(5, &occlusion_view),
            tex_entry(6, &self.env_cube),
            tex_entry(7, &emissive_view),
            sampler_binding(8, &self.repeat_sampler),
            tex_entry(9, &self.env_cube_array),
            tex_entry(10, &self.planar_views[0]),
            tex_entry(11, &self.planar_views[1]),
            tex_entry(12, &self.planar_views[2]),
            tex_entry(13, &self.planar_views[3]),
            tex_entry(14, &ext_trans_view),
            tex_entry(15, &ext_thick_view),
            tex_entry(16, &ext_aniso_view),
            tex_entry(17, &ext_clear_view),
            tex_entry(18, &ext_spec_view),
            tex_entry(19, &ext_spec_col_view),
            tex_entry(20, &ext_sheen_col_view),
            tex_entry(21, &ext_sheen_r_view),
            tex_entry(22, &ext_irid_view),
            tex_entry(23, &ext_iridt_view),
            tex_entry(24, &ext_cc_r_view),
            tex_entry(25, &ext_cc_n_view),
            tex_entry(26, &ext_dt_view),
            tex_entry(27, &ext_dt_col_view),
            tex_entry(28, &ext_rr_view),
        ];
        // 只保留该变体 layout 声明的 binding（无扩展时 active_bindings=0..=14，
        // 15/16/17 被过滤掉，行为与改造前完全一致）。
        let entries: Vec<wgpu::BindGroupEntry> = all_entries
            .into_iter()
            .filter(|e| active_bindings.contains(&e.binding))
            .collect();
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-material-bg"),
            layout: active_layout,
            entries: &entries,
        });

        self.materials.insert(
            key,
            GpuMaterial {
                bind_group,
                variant_key,
                uv_rotation: uniform.uv_transform[2],
                _uniform: buffer,
                channels: new_channels.unwrap_or([[0.0; 4]; 12]),
                triggers: new_triggers.unwrap_or([f32::MIN; 12]),
                double_sided: data.double_sided,
            },
        );
    }

    pub(crate) fn texture_view(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        asset: AssetId,
        index: u32,
        library: &Arc<dyn MeshProvider>,
        space: TextureColorSpace,
    ) -> Option<wgpu::TextureView> {
        if let Some(view) = self.textures.get(&(asset, index, space)) {
            return Some(view.clone());
        }
        let image = library.texture(asset, index)?;
        let view = upload_texture(device, queue, &image, self.max_texture_dim, space)?;
        log::info!(
            "贴图已上传 GPU: asset {} tex {} — {}x{} ({:?})",
            asset,
            index,
            image.width,
            image.height,
            space
        );
        self.textures.insert((asset, index, space), view.clone());
        Some(view)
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
}

/// 一条纹理 binding。仅为了把 bind group 的构造压成一行一条。
fn tex_entry(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

/// 一条 sampler binding。
fn sampler_binding(binding: u32, sampler: &wgpu::Sampler) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Sampler(sampler),
    }
}
