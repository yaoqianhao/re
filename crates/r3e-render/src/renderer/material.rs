use std::collections::HashMap;
use std::sync::Arc;

use r3e_core::mesh::{MaterialData, MeshProvider};
use r3e_core::AssetId;

use crate::pbr::{MaterialUniform, PbrMapFlags};

use super::*;

#[path = "material_layout.rs"]
pub(crate) mod material_layout;
use material_layout::material_layout_entries;

#[path = "material_ext_maps.rs"]
mod material_ext_maps;

/// B5：逐贴图环绕模式（glTF `wrapS/wrapT`）的装配。
#[path = "material_wrap.rs"]
pub(crate) mod material_wrap;
use material_wrap::WrapState;

/// G3：各向异性过滤 clamp。wgpu 31 的 `wgpu_types::Features::ANISOTROPIC_FILTERING`
/// 注释明确"all backends and all devices support"，实现允许忽略该值。
///
/// 取 16 对齐参考 glTF-Sample-Renderer（`webgl.js` 直接设
/// `anisotropy = MAX_TEXTURE_MAX_ANISOTROPY_EXT`，RTX 4070 上为 16）：
/// GlassBrokenWindow 的 1024 贴图映射到 ~220 屏幕 px，暗裂纹仅 5~10 texel 宽，
/// 各向异性不足时 mip 采样会把细裂纹抹淡成亮青（实测 aniso=4 裂纹几乎消失）。
const ANISOTROPY_CLAMP: u16 = 16;

/// `MaterialUniform::tex_uv` 的字节偏移（B4 起 624，22 个槽）。
///
/// 每槽占 2 个 `vec4`（32 字节）：`(offset.xy, rotation, 启用)` + `(scale.xy, _, _)`。
/// 逐槽 UV 动画靠热写这 32 字节生效 —— **不重建 buffer、不涨 uniform**，
/// 这也是 B5 后半不扩张布局的原因。
///
/// **不写死数字**：2026-12-13 在 `flags5` 与 `tex_uv` 之间插了 `surface_scale`
/// 一个 vec4，硬编码的 `592` 会让 UV 动画整体往后错 16 字节、写进别的字段，
/// 而画面只会"莫名其妙不动"，毫无线索。改用 `offset_of!` 让布局与热写点同源。
const TEX_UV_OFFSET: u64 = std::mem::offset_of!(MaterialUniform, tex_uv) as u64;

/// 单个贴图槽在 `tex_uv` 里占的字节数（两个 `vec4`）。
const TEX_UV_SLOT_BYTES: u64 = 32;

/// 一个被动画化过的槽的静态内容：`(槽位, head, tail)`。
type UvSlotStatic = (u8, [f32; 4], [f32; 4]);

/// 一个材质在 GPU 侧的状态。
pub(crate) struct GpuMaterial {
    pub(crate) bind_group: wgpu::BindGroup,
    /// H1：毛发管线专用 bind group（独立布局，uniform + baseColor / normal / specular）。
    pub(crate) hair_bind_group: wgpu::BindGroup,
    pub(crate) hair: bool,
    /// 该材质使用的变体 key；NONE 表示走主 layout/pipeline（零迁移路径）。
    pub(crate) variant_key: crate::shader_variants::VariantKey,
    pub(crate) _uniform: wgpu::Buffer,
    /// D4：当前已写入 GPU 的通道表（offset 112 起的 192B）。
    /// ensure 命中时比对，变化则只写通道区，不重建 bind group。
    pub(crate) channels: [[f32; 4]; 12],
    /// D5：当前 GPU 的触发时刻表（offset 304 起的 48B）。
    pub(crate) triggers: [f32; 12],
    /// 当前 GPU 已写入的逐槽 UV 动画（每条 = 槽位 + 该时刻的完整变换）。
    /// 命中缓存时与 Scene 给的覆盖比对，变化才按槽热写 `tex_uv`（每槽 32 字节）。
    pub(crate) uv_anim: Vec<(u8, r3e_core::UvKey)>,
    /// 被动画化过的槽在**静态材质**里的原始 `tex_uv`（head, tail）。
    ///
    /// 只存这些槽、不复制整块 704 字节——动画退场（实例被删 / 轨道消失）时要把
    /// 槽写回静态值，否则画面会永远停在最后一帧的偏移上。槽集合由资产决定，
    /// 建材质时按当时的覆盖列表播种一次即是全集。
    pub(crate) uv_static: Vec<UvSlotStatic>,
    /// 双面材质：draw 时切到不写剔除的双面管线。
    pub(crate) double_sided: bool,
    pub(crate) part_class: super::hair_support::PartClass,
    /// KHR_materials_unlit：composite 读掩码后据此跳过 tone map（对齐参考 `toneMapFlag=1`）。
    pub(crate) unlit: bool,
    /// B5：逐贴图环绕模式的模式号 uniform（binding 31）。只在该变体下存在，
    /// 存在这里是为了让 buffer 活得和 bind group 一样久。
    pub(crate) _wrap_buffer: Option<wgpu::Buffer>,
}

/// 材质缓存：材质键 → bind group；贴图按 `(资产, 贴图下标)` 单独缓存，避免重复上传。
///
/// 任何一步取不到数据（材质缺失 / 贴图解码失败 / 超出纹理尺寸限制）都不会 panic，
/// 而是回退到「默认白色 + 纯色」的兜底材质，保证画面继续跑。
pub(crate) struct MaterialCache {
    pub(crate) layout: wgpu::BindGroupLayout,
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
    /// G4-P3：平面反射 RTT 视图。**一张 `texture_2d_array`**（层 = 各反射），
    /// 未启用时是 1×1 白色数组兜底，`planar_meta.x = 0` 保证不采样。
    ///
    /// 为什么合并成数组而不是 4 个独立 binding：`max_sampled_textures_per_shader_stage`
    /// 按 layout 的 texture binding 数计，4 张独立 RTT 吃掉 4 个常驻名额
    /// （实测所有场景只用到 1–2 张）。合成一张数组只占 1 个名额，腾出的 3 个
    /// 给 IBL 的 BRDF LUT 与 Lambertian 立方体。
    pub(crate) planar_array: wgpu::TextureView,
    /// 同上，但**永不被替换**：`reset_planar_views` 靠它回到兜底，
    /// 否则会把自己（已经指向真 RTT 的那份）再赋值一遍，卸载等于没卸。
    pub(crate) planar_placeholder: wgpu::TextureView,
    /// IBL：四通道 LUT（`Rgba16Float`，u = NdotV、v = roughness）。
    /// `.rg` = GGX split-sum、`.b` = Charlie BRDF、`.a` = sheen E。
    /// 没有探针时是全零中性兜底 —— 着色器只在 `env_probe.x > 0` 时采样，
    /// 且 `.a = 0` 让 albedoSheenScaling 退化为 1，正常路径不受影响。
    pub(crate) brdf_lut: wgpu::TextureView,
    /// sheen 的 Charlie 预滤波环境立方体（binding 39，mip 链）。
    /// 没有探针时是 1×1 全黑立方体兜底。
    pub(crate) sheen_env_cube: wgpu::TextureView,
    pub(crate) sheen_env_placeholder: wgpu::TextureView,
    /// IBL：Lambertian 漫反射立方体。没有探针时是 1×1 全黑兜底。
    pub(crate) lambertian_cube: wgpu::TextureView,
    /// 同上两者的永不被替换的兜底句柄（`reset_ibl_luts` 靠它回退）。
    pub(crate) brdf_lut_placeholder: wgpu::TextureView,
    pub(crate) lambertian_placeholder: wgpu::TextureView,
    /// 环境 / IBL 专用采样器（binding 13）：ClampToEdge + Linear + LinearMipmapLinear，
    /// lod_max_clamp 不限 —— 与材质过滤类（binding 2）彻底解耦。
    /// 对齐参考 `SpecularCubeMapSampler`（resource_loader.js）。
    pub(crate) env_sampler: wgpu::Sampler,
    pub(crate) materials: HashMap<MaterialKey, GpuMaterial>,
    /// 运行期逐槽 UV 动画覆盖（KHR_animation_pointer → KHR_texture_transform）。
    /// 由 render_report 每帧从 Scene 同步；ensure 命中时按槽热写 `tex_uv`。
    pub(crate) uv_overrides: HashMap<(AssetId, u32), Vec<(u8, r3e_core::UvKey)>>,
    /// 变体 material layout 缓存（只含该变体用到的 binding）。
    variant_layouts: HashMap<crate::shader_variants::VariantKey, wgpu::BindGroupLayout>,
    /// B5：逐贴图环绕模式（变体判定 + 模式号 uniform + 七个补充采样器）。
    pub(crate) wrap: WrapState,
    pub(crate) textures: HashMap<(AssetId, u32, TextureColorSpace), wgpu::TextureView>,
    pub(crate) max_texture_dim: u32,
    /// 设备实测 limits（只用来推导采样预算，避免每次 `ensure` 都去问设备）。
    pub(crate) device_limits: wgpu::Limits,
}

impl MaterialCache {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let all_bindings = material_layout::main_material_bindings();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-material-bgl"),
            entries: &material_layout_entries(&all_bindings),
        });
        let white = create_white_texture(device, queue);
        let flat_normal = create_flat_normal_texture(device, queue);
        let env_cube = create_black_cube_texture(device, queue);
        let fallback_env_cube = env_cube.clone();
        let env_cube_array = create_black_cube_array_texture(device, queue);
        let fallback_env_cube_array = env_cube_array.clone();
        let planar_array =
            create_white_array_texture(device, queue, r3e_core::MAX_PLANAR_REFLECTIONS as u32);
        let planar_placeholder = planar_array.clone();
        // IBL 两张查找表的兜底：LUT 是 1×1 的 (0,0)（等价于「无环境贡献」，
        // 但只有在 env_probe.x=0 的路径上才会被看到），Lambertian 是 1×1 全黑立方体。
        let brdf_lut = create_solid_rgba16_texture(device, queue, [0.0; 4]);
        let sheen_env_cube = create_black_cube_texture(device, queue);
        let lambertian_cube = create_black_cube_texture(device, queue);
        let brdf_lut_placeholder = brdf_lut.clone();
        let sheen_env_placeholder = sheen_env_cube.clone();
        let lambertian_placeholder = lambertian_cube.clone();
        let env_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-env-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            lod_min_clamp: 0.0,
            lod_max_clamp: f32::MAX,
            anisotropy_clamp: 1,
            compare: None,
            border_color: None,
        });
        let mut cache = Self {
            layout,
            // 材质采样器（binding 2 / 8）由 `WrapState` 按过滤类持有：历史类在
            // `WrapState::new` 里预建，参数与改造前逐字段相同（零迁移）。
            wrap: WrapState::new(device),
            white,
            flat_normal,
            env_cube,
            fallback_env_cube,
            env_cube_array,
            fallback_env_cube_array,
            planar_array,
            planar_placeholder,
            brdf_lut,
            sheen_env_cube,
            sheen_env_placeholder,
            lambertian_cube,
            brdf_lut_placeholder,
            lambertian_placeholder,
            env_sampler,
            materials: HashMap::new(),
            uv_overrides: HashMap::new(),
            variant_layouts: HashMap::new(),
            textures: HashMap::new(),
            max_texture_dim: 8192,
            device_limits: wgpu::Limits::default(),
        };
        cache.max_texture_dim = device.limits().max_texture_dimension_2d;
        cache.device_limits = device.limits();
        cache
    }

    /// 每帧同步动画 UV 旋转覆盖；空表时清空，避免残留上一帧值。
    pub(crate) fn sync_uv_overrides(
        &mut self,
        overrides: &HashMap<(AssetId, u32), Vec<(u8, r3e_core::UvKey)>>,
    ) {
        self.uv_overrides = overrides.clone();
    }

    /// 把一条 UV 动画覆盖写进材质的 `tex_uv` 区。
    ///
    /// 每槽 2 个 `vec4`（32 字节）：`(offset.xy, rotation, 启用)` + `(scale.xy, _, _)`。
    /// **直接替换**静态值而不是叠加 —— 被动画化的是 `KHR_texture_transform` 的属性本身
    /// （见 `KHR_animation_pointer` 的 pointer 语义），叠加会把样例里本来就有的静态
    /// 旋转算两遍。第 4 个分量强制 1：动画一旦动到某槽，这个槽就必须参与 `slot_uv`。
    ///
    /// 没被这次覆盖到的已动画槽要写回 `static_uv`（创建时抓的静态值）。缺了这一步，
    /// 轨道消失后槽会冻在最后一帧的偏移上 —— 比不接动画还难查（画面「停住了」）。
    fn write_uv_anim(
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        static_uv: &[UvSlotStatic],
        next: &[(u8, r3e_core::UvKey)],
    ) {
        for (slot, key) in next {
            Self::write_uv_slot(
                queue,
                buffer,
                *slot,
                [key.offset[0], key.offset[1], key.rotation, 1.0],
                [key.scale[0], key.scale[1], 0.0, 0.0],
            );
        }
        for (slot, head, tail) in static_uv {
            if !next.iter().any(|(s, _)| s == slot) {
                Self::write_uv_slot(queue, buffer, *slot, *head, *tail);
            }
        }
    }

    /// 热写一个槽的 32 字节。
    fn write_uv_slot(
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        slot: u8,
        head: [f32; 4],
        tail: [f32; 4],
    ) {
        let mut bytes = [0u8; TEX_UV_SLOT_BYTES as usize];
        for (i, v) in head.iter().chain(tail.iter()).enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_ne_bytes());
        }
        queue.write_buffer(
            buffer,
            TEX_UV_OFFSET + slot as u64 * TEX_UV_SLOT_BYTES,
            &bytes,
        );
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

    /// G4-P3：设置平面反射 RTT 的数组视图（层 0..N 对应各反射）。
    /// 换图要清空材质缓存重建 bind group。
    pub(crate) fn set_planar_array(&mut self, view: wgpu::TextureView) {
        self.planar_array = view;
        self.materials.clear();
    }

    /// G4-P3：卸平面反射，回到白色数组兜底。
    pub(crate) fn reset_planar_views(&mut self) {
        self.planar_array = self.planar_placeholder.clone();
        self.materials.clear();
    }

    /// IBL：设置四通道 LUT 与 Lambertian 立方体（换探针时一起换）。
    ///
    /// 两者都常驻 binding（11 / 12），所以必须**同时**重建全部材质 bind group，
    /// 否则主 pass 会拿着旧视图采样新环境。
    pub(crate) fn set_ibl_luts(
        &mut self,
        brdf_lut: wgpu::TextureView,
        lambertian_cube: wgpu::TextureView,
    ) {
        self.brdf_lut = brdf_lut;
        self.lambertian_cube = lambertian_cube;
        self.materials.clear();
    }

    /// IBL：卸载查找表，回到中性兜底（无探针时走解析 SH / Karis 路径）。
    pub(crate) fn reset_ibl_luts(&mut self) {
        self.brdf_lut = self.brdf_lut_placeholder.clone();
        self.lambertian_cube = self.lambertian_placeholder.clone();
        self.materials.clear();
    }

    /// sheen：换探针时替换 Charlie 预滤波环境立方体（binding 39）。
    pub(crate) fn set_sheen_env(&mut self, view: wgpu::TextureView) {
        self.sheen_env_cube = view;
        self.materials.clear();
    }

    pub(crate) fn reset_sheen_env(&mut self) {
        self.sheen_env_cube = self.sheen_env_placeholder.clone();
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
        // 逐槽 UV 动画覆盖：资产材质按 (asset,index) 查表；场景/默认材质不参与。
        // 资产材质**恒返回 Some**（没覆盖时是空表）：空表才是「把槽写回静态值」的信号，
        // 返回 None 会让退场后的槽冻在最后一帧。
        let new_uv_anim = match key {
            MaterialKey::Asset { asset, index }
            | MaterialKey::AssetSurface { asset, index, .. }
            | MaterialKey::AssetScaled { asset, index, .. }
            | MaterialKey::AssetSurfaceScaled { asset, index, .. } => Some(
                self.uv_overrides
                    .get(&(asset, index))
                    .cloned()
                    .unwrap_or_default(),
            ),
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
            if let Some(anim) = new_uv_anim {
                if existing.uv_anim != anim {
                    Self::write_uv_anim(queue, &existing._uniform, &existing.uv_static, &anim);
                    existing.uv_anim = anim;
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
        let hair_maps = self.resolve_hair_maps(device, queue, &data, library);
        // S4-A：自发光贴图是颜色图（sRGB），与上面三张数据图的色彩空间不同。
        let (emissive_view, emissive_map) = self.resolve_pbr_map(
            device,
            queue,
            data.emissive_texture,
            library,
            TextureColorSpace::Srgb,
            self.white.clone(),
        );
        // 扩展贴图的 17 个槽位在子模块里按表解析（顺序 = `EXT_SLOTS`），
        // 这里只拿结果：`ext_maps.views[i]` 对应 binding `14 + i`。
        let ext_maps = self.resolve_ext_maps(device, queue, &data, library);
        let ext_flags = ext_maps.flags;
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
        // B4：第五组只有两个真标志（散射强度 / 散射颜色），zw 保留。
        let ext_map_flags5 = [ext_flags[15], ext_flags[16], 0.0, 0.0];
        // 变体 key：只有扩展贴图真的挂上才建变体；无扩展走主 layout（零迁移）。
        // 预算按**设备实际能力**推导（VK/DX12 上远大于 12），设备只给基线时退回 12。
        let variant_key = crate::shader_variants::VariantKey::new_with_budget(
            ext_flags,
            crate::shader_variants::BaseMapFlags {
                normal: normal_map,
                roughness: roughness_map,
                occlusion: occlusion_map,
                emissive: emissive_map,
            },
            false, // planar 由场景级 RTT 决定，扩展贴图材质暂不与 planar 同时变体化
            crate::shader_variants::budget_for_device(&self.device_limits),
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
        // B4：散射的 fs 算法位，判据是 `scatterStrengthFactor > 0`（与贴图无关）。
        let sc_fs = scene_material
            .map(|m| m.pbr_extras().6[2])
            .unwrap_or(data.pbr_extras.scatter_strength)
            > 0.0;
        let variant_key = variant_key.with_scatter_fs(sc_fs);
        // B5：任一已挂图的槽位显式声明了非历史的 wrapS/wrapT 才走逐槽采样变体。
        self.wrap.prepare(
            device,
            queue,
            &data,
            [
                has_texture,
                normal_map,
                roughness_map,
                occlusion_map,
                emissive_map,
            ],
            ext_flags,
        );
        let variant_key = variant_key.with_wrap_fs(self.wrap.needs_variant);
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
        let parallax = if maps.normal {
            data.parallax_strength
        } else {
            0.0
        };
        // MDEX 通道：场景材质带 12 槽基值与波形；资产/物件/默认材质按 data 静态值填充，
        // 避免 channels[1/2/3/10]=0 把 glTF 的 metallic / roughness / alphaCutoff / parallax 全清零。
        let mut channels = scene_material.map(|m| m.channels()).unwrap_or_else(|| {
            crate::pbr_pack::static_channels(
                data.metallic,
                data.roughness,
                data.alpha_cutoff,
                parallax,
            )
        });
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
            parallax,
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
        // glTF `alphaMode = BLEND` 写 ext_map_flags5.z 保留位（0 = 不透明 / MASK，
        // 1 = 混合）。参考渲染器 `material_info.glsl:218-227` 的 `getBaseColor()`
        // **无条件** `baseColor *= texture(u_BaseColorSampler, ...)`，alpha 因此恒
        // 乘上贴图 A；r3e 过去只在 `alpha_cutoff > 0`（MASK）时乘，BLEND 材质的
        // 透明度整个丢掉（TransmissionOrderTest 顶行 α 符号消失、方块变实心）。
        uniform.ext_map_flags4 = ext_map_flags4;
        // 扩展贴图挂载标志：资产材质从 MaterialData 解析，场景材质暂无扩展贴图 → 全 0。
        uniform.ext_map_flags = ext_map_flags;
        uniform.ext_map_flags2 = ext_map_flags2;
        uniform.ext_map_flags3 = ext_map_flags3;
        uniform.ext_map_flags5 = [
            ext_map_flags5[0],
            ext_map_flags5[1],
            if data.alpha_blend { 1.0 } else { 0.0 },
            ext_map_flags5[3],
        ];
        // glTF 的两个标量包装器属性（此前被静默忽略）：`normalTexture.scale` 与
        // `occlusionTexture.strength`。`occlusion_strength` 的 0.0 必须原样传下去
        // （= 完全不遮蔽），不能当「未声明」归一掉 —— 见 `with_surface_scale`。
        uniform = uniform
            .with_surface_scale(maps, data.normal_scale, data.occlusion_strength)
            .with_clearcoat_normal_scale(
                data.ext_clearcoat_normal_texture.is_some(),
                data.pbr_extras.clearcoat_normal_scale,
            )
            .with_hair(data.hair);
        // PBR-5~8：扩展参数优先取场景材质 key（场景 JSON 的 materials[].extras），
        // 否则回退到资产导入得到的 MaterialData.pbr_extras（glTF KHR_materials_*）。
        // 两条路径都缺省中性，旧资产逐字节一致。
        let extras = if let Some(m) = scene_material {
            m.pbr_extras()
        } else {
            data.pbr_extras.pack()
        };
        // `KHR_materials_volume`：节点世界矩阵三条轴的缩放模长。
        // 参考 `punctual.glsl::getVolumeTransmissionRay` 的 `modelScale` ——
        // 顶点已把该矩阵烘进 `positions`，所以只能从 `MeshProvider::mesh_model_scale`
        // 经 `MaterialKey` 带到 uniform。恒等缩放时下面三行写 1.0，shader 走原路径。
        let ms = key.model_scale();
        uniform.model_scale = [ms[0], ms[1], ms[2], 0.0];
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
        // 散射颜色（第 9 组）。强度与各向异性在 `pbr_extras7.z` / `.w` 里。
        uniform.scatter_color = extras.8;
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
            (&self.layout, material_layout::main_material_bindings())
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
            sampler_binding(2, self.wrap.clamp_sampler()),
            tex_entry(3, &normal_view),
            tex_entry(4, &roughness_view),
            tex_entry(5, &occlusion_view),
            tex_entry(6, &self.env_cube),
            tex_entry(7, &emissive_view),
            sampler_binding(8, self.wrap.repeat_sampler()),
            tex_entry(9, &self.env_cube_array),
            tex_entry(10, &self.planar_array),
            tex_entry(11, &self.brdf_lut),
            tex_entry(12, &self.lambertian_cube),
            sampler_binding(13, &self.env_sampler),
            tex_entry(
                crate::shader_variants::SHEEN_ENV_BINDING,
                &self.sheen_env_cube,
            ),
        ];
        // 扩展贴图 14 起逐个补（顺序 = `EXT_SLOTS`，与 `ext_maps.views` 同序）。
        let mut all_entries: Vec<wgpu::BindGroupEntry> = all_entries.to_vec();
        for (i, view) in ext_maps.views.iter().enumerate() {
            all_entries.push(tex_entry(14 + i as u32, view));
        }
        // B5：环绕模式变体的 uniform 与七个补充采样器（非变体时为空）。
        let wrap_entries = self.wrap.entries();
        all_entries.extend(wrap_entries);
        // 只保留该变体 layout 声明的 binding（无扩展时 active_bindings=0..=14，
        // 15 及以上被过滤掉，行为与改造前完全一致）。
        let entries: Vec<wgpu::BindGroupEntry> = all_entries
            .into_iter()
            .filter(|e| active_bindings.contains(&e.binding))
            .collect();
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-material-bg"),
            layout: active_layout,
            entries: &entries,
        });
        let hair_bind_group = super::hair_support::material_bind_group(
            device,
            &buffer,
            super::hair_support::HairMaps {
                base_color: &view,
                normal: &normal_view,
                specular: &ext_maps.views[4],
                depth: &hair_maps.depth,
                root: &hair_maps.root,
                id: &hair_maps.id,
            },
            self.wrap.clamp_sampler(),
        );
        // 建材质时把「这一份材质哪些槽会被动画」的静态值抓下来（见 `uv_static` 字段）。
        let uv_static: Vec<UvSlotStatic> = new_uv_anim
            .as_ref()
            .map(|anim| {
                anim.iter()
                    .map(|(slot, _)| {
                        let i = 2 * *slot as usize;
                        (*slot, uniform.tex_uv[i], uniform.tex_uv[i + 1])
                    })
                    .collect()
            })
            .unwrap_or_default();
        let part_class = super::hair_support::part_class_of(&data, scene_material);
        self.materials.insert(
            key,
            GpuMaterial {
                bind_group,
                hair_bind_group,
                hair: data.hair.is_some(),
                variant_key,
                uv_anim: Vec::new(),
                uv_static,
                _uniform: buffer,
                channels,
                triggers: new_triggers.unwrap_or([f32::MIN; 12]),
                double_sided: data.double_sided,
                part_class,
                unlit: data.unlit,
                _wrap_buffer: self.wrap.buffer.take(),
            },
        );
        // 首次建材质时也写一次：否则动画槽要等下一帧 ensure 命中才生效，
        // 首帧会闪一下静态值。
        if let Some(anim) = new_uv_anim {
            if let Some(existing) = self.materials.get_mut(&key) {
                Self::write_uv_anim(queue, &existing._uniform, &existing.uv_static, &anim);
                existing.uv_anim = anim;
            }
        }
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
        // B-1：块压缩直传优先，任何一环不成立就退回 RGBA8（`compressed` 里判定）。
        // 缓存键不变：同一张图在同一色彩域下只上传一次，走哪条路由设备特性决定，
        // 一个 `Renderer` 生命周期内不会变。
        let view = compressed::material_texture_view(
            device,
            queue,
            asset,
            index,
            library,
            self.max_texture_dim,
            space,
        )?;
        self.textures.insert((asset, index, space), view.clone());
        Some(view)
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
