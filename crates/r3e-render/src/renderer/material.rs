use std::collections::HashMap;
use std::sync::Arc;

use r3e_core::mesh::{MaterialData, MeshProvider};
use r3e_core::AssetId;

use crate::pbr::{MaterialUniform, PbrMapFlags};

use super::*;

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
    /// 变体 material layout 缓存（只含该变体用到的 binding）。
    variant_layouts: HashMap<crate::shader_variants::VariantKey, wgpu::BindGroupLayout>,
    pub(crate) textures: HashMap<(AssetId, u32, TextureColorSpace), wgpu::TextureView>,
    pub(crate) max_texture_dim: u32,
}

/// material group1 的 layout entries 单一真源。
/// 主 layout 传全部 binding；变体 layout 传 material_bindings(key) 的子集。
/// 每个变体只声明实际用到的纹理，满足 wgpu 的 16 sampled texture 上限。
pub(crate) fn material_layout_entries(bindings: &[u32]) -> Vec<wgpu::BindGroupLayoutEntry> {
    let all: [wgpu::BindGroupLayoutEntry; 15] = [
        wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        },
        // 扩展二十一：法线 / 粗糙度 / AO 三张数据贴图，复用 binding(2) 的采样器
        wgpu::BindGroupLayoutEntry {
            binding: 3,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 4,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 5,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        // 扩展二十三：HDR 反射探针立方体贴图。`Rgba16Float` + 线性过滤，
        // 因此必须是 `Float { filterable: true }`；没有探针时绑 1×1 全黑兜底图，
        // 绑定组永远填满，着色器靠 `env_probe.x` 决定要不要采样。
        wgpu::BindGroupLayoutEntry {
            binding: 6,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::Cube,
                multisampled: false,
            },
            count: None,
        },
        // 扩展 S4-A：自发光贴图（sRGB 颜色图，复用 binding(2) 的采样器）。
        wgpu::BindGroupLayoutEntry {
            binding: 7,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        // 扩展 S4-A：平铺采样器（Repeat）。base color 与数据贴图的正片叠底
        // 都靠它，uv_scale = 1 时着色器不用这个 binding，存量画面不动。
        wgpu::BindGroupLayoutEntry {
            binding: 8,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        },
        // G4-P1：局部探针 cube array。`Rgba16Float` 线性过滤，与 binding 6 同格式。
        wgpu::BindGroupLayoutEntry {
            binding: 9,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::CubeArray,
                multisampled: false,
            },
            count: None,
        },
        // G4-P3：4 张平面反射 RTT（D2, Rgba16Float 线性过滤）。
        wgpu::BindGroupLayoutEntry {
            binding: 10,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 11,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 12,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 13,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        // 扩展贴图（KHR_materials_*）：transmission / thickness / anisotropy / clearcoat。
        wgpu::BindGroupLayoutEntry {
            binding: 14,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
    ];
    all.into_iter()
        .filter(|e| bindings.contains(&e.binding))
        .collect()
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
            variant_layouts: HashMap::new(),
            textures: HashMap::new(),
            max_texture_dim: 8192,
        };
        cache.max_texture_dim = device.limits().max_texture_dimension_2d;
        cache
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
        let ext_map_flags = [
            if ext_trans_flag { 1.0 } else { 0.0 },
            if ext_thick_flag { 1.0 } else { 0.0 },
            if ext_aniso_flag { 1.0 } else { 0.0 },
            if ext_clear_flag { 1.0 } else { 0.0 },
        ];
        // 变体 key：只有扩展贴图真的挂上才建变体；无扩展走主 layout（零迁移）。
        let variant_key = crate::shader_variants::VariantKey::new(
            ext_map_flags,
            crate::shader_variants::BaseMapFlags {
                normal: normal_map,
                roughness: roughness_map,
                occlusion: occlusion_map,
                emissive: emissive_map,
            },
            false, // planar 由场景级 RTT 决定，扩展贴图材质暂不与 planar 同时变体化
        );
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

        // 自发光强度：场景材质自带一份，物件级覆盖只对旧路径生效
        let emissive = match scene_material {
            Some(material) => material.emissive(),
            None => surface.map(|s| s.emissive()).unwrap_or([0.0; 3]),
        };
        // 造边 RIM（P9）：场景材质专属，缺省 0 / 3 = 关闭且旧画面逐像素一致。
        let (rim_intensity, rim_power) = scene_material.map(|m| m.rim()).unwrap_or((0.0, 3.0));
        // 换边（P10）：场景材质专属，缺省 (0,0,0.05,0) = 关闭且旧画面逐像素一致。
        let (edge_mode, edge_threshold, edge_softness, edge_speed) = scene_material
            .map(|m| m.edge())
            .unwrap_or((0, 0.0, 0.05, 0.0));
        // MDEX 通道（D2）：随 scene key 携带但不参与身份；无场景材质时全零。
        let channels = scene_material
            .map(|m| m.channels())
            .unwrap_or([[0.0; 4]; 12]);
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
        uniform.uv_transform[3] = scene_material.map(|m| m.reflect_mask()).unwrap_or(0) as f32;
        // 扩展贴图挂载标志：资产材质从 MaterialData 解析，场景材质暂无扩展贴图 → 全 0。
        uniform.ext_map_flags = ext_map_flags;
        // PBR-5~8：扩展参数优先取场景材质 key（场景 JSON 的 materials[].extras），
        // 否则回退到资产导入得到的 MaterialData.pbr_extras（glTF KHR_materials_*）。
        // 两条路径都缺省中性，旧资产逐字节一致。
        let extras = if let Some(m) = scene_material {
            let (a, b, c, d) = m.pbr_extras();
            (a, b, c, d)
        } else {
            let e = &data.pbr_extras;
            (e.pack().0, e.pack().1, e.pack().2, e.pack().3)
        };
        uniform.pbr_extras = extras.0;
        uniform.pbr_extras2 = extras.1;
        uniform.pbr_extras3 = extras.2;
        uniform.pbr_extras4 = extras.3;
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
                        "r3e-variant-material-bgl-{:09b}",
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
        let all_entries = [
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&roughness_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&occlusion_view),
            },
            // 扩展二十三：探针立方体。没有探针时是兜底黑图，不影响画面。
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&self.env_cube),
            },
            // 扩展 S4-A：自发光贴图 + 平铺采样器
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&emissive_view),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::Sampler(&self.repeat_sampler),
            },
            // G4-P1：局部探针 cube array。
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(&self.env_cube_array),
            },
            // G4-P3：4 张平面反射 RTT。
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(&self.planar_views[0]),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(&self.planar_views[1]),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::TextureView(&self.planar_views[2]),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: wgpu::BindingResource::TextureView(&self.planar_views[3]),
            },
            wgpu::BindGroupEntry {
                binding: 14,
                resource: wgpu::BindingResource::TextureView(&ext_trans_view),
            },
            wgpu::BindGroupEntry {
                binding: 15,
                resource: wgpu::BindingResource::TextureView(&ext_thick_view),
            },
            wgpu::BindGroupEntry {
                binding: 16,
                resource: wgpu::BindingResource::TextureView(&ext_aniso_view),
            },
            wgpu::BindGroupEntry {
                binding: 17,
                resource: wgpu::BindingResource::TextureView(&ext_clear_view),
            },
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
                _uniform: buffer,
                channels: new_channels.unwrap_or([[0.0; 4]; 12]),
                triggers: new_triggers.unwrap_or([f32::MIN; 12]),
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
