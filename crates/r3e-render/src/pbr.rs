//! PBR 直接光照的渲染侧数据准备：材质 uniform 布局 + 物件级材质键。
//!
//! 与 `r3e_core::material` 的分工：
//!
//! * `r3e-core` 负责 BGDF 数学与参数收敛（纯 CPU、可单测、不依赖 wgpu）；
//! * 本模块负责把收敛后的材质打包成 GPU uniform，并给出「物件级材质覆盖」
//!   的可哈希键 —— 同一个网格用不同 metallic / roughness 的物件必须能分成
//!   不同的绘制批次，否则后画的物体会覆盖前面物件的材质参数。
//!
//! 这里的函数都是纯函数，不碰 wgpu 句柄，可直接单测。

use std::path::Path;

use bytemuck::{Pod, Zeroable};
use r3e_core::mesh::MaterialData;
use r3e_core::{AssetId, SceneMaterialDecl, SurfaceMaterial};

/// 材质 uniform：base color + PBR 标量 + 自发光 + 贴图开关 + uv 缩放 + alpha 裁剪
/// + 换边 + 12 通道动态表 + 12 槽触发时刻。368 字节，16 字节对齐。
///
/// 布局必须与 `shader.wgsl` 的 `Material` 结构逐字段一致：
///
/// ```text
/// struct Material {
///     base_color: vec4<f32>,   // offset 0
///     params:     vec4<f32>,   // offset 16  x = metallic, y = roughness, z = has_tex, w = normal A 视差强度
///     emissive:   vec4<f32>,   // offset 32  rgb = 自发光（线性 HDR），a = emissive A 遮罩开关
///     params2:    vec4<f32>,   // offset 48  x/y/z = 法线/粗糙度/AO 贴图开关，w = 自发光贴图开关
///     uv_scale:   vec4<f32>,   // offset 64  x/y = uv 平铺，z = AO 合并标志，w = 合并图 metallic 标志
///     alpha:      vec4<f32>,   // offset 80  x = alpha 裁剪阈值, y/z = RIM, w 保留
///     edge:       vec4<f32>,   // offset 96  x = 换边模式, y = 阈值, z = 软度, w 保留
///     channels:   array<vec4<f32>, 12>, // offset 112  MDEX 动态通道，不进 key
///     triggers:   array<vec4<f32>, 3>,  // offset 304  D5 一次性触发时刻（12 f32）
///     uv_transform: vec4<f32>,         // offset 352  G2 uv 变换（offset.xy + rotation）
/// };
/// ```
///
/// 通道表不进 `SceneMaterialKey`：动态值变化不触发 bind group 重建。
/// D1 阶段通道恒为全零（零迁移）；D2+ 才把 `MaterialAnimations` 打包进来。
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable, PartialEq)]
pub struct MaterialUniform {
    pub base_color: [f32; 4],
    /// x = metallic，y = roughness，z = 是否有贴图（0/1），
    /// w = normal A 视差强度（原保留位；0 = 关闭，>0 = 高度×强度的 uv 偏移）。
    pub params: [f32; 4],
    /// rgb = 自发光（线性 HDR），a = 自发光 A 遮罩开关（0/1，缺省 0 走旧路径）。
    pub emissive: [f32; 4],
    /// 扩展二十一：x/y/z = 法线 / 粗糙度 / AO 贴图开关（0/1），w 保留（扩展二十一）。
    pub params2: [f32; 4],
    /// 扩展 S4-A：x/y = uv 缩放（平铺）。
    /// z = AO 是否与粗糙度共用 ORM 图（读 R 通道，省 b5 采样）；
    /// w = roughness 贴图是否为 glTF `metallicRoughness` 合并图（B 通道有 metallic）。
    ///
    /// 为什么单开一个 vec4 而不是塞进 `params.w`：uv 缩放是两个分量，
    /// 拆进现有的保留位会让「哪一位是什么」变得难读，也让 `params2.w` 被占用
    /// （那位留给自发光贴图开关）。加上后续 vec4 仍是 16 字节对齐，没有额外成本。
    pub uv_scale: [f32; 4],
    /// alpha 裁剪：x = 阈值（0 = 关闭，旧行为），y/z = RIM 强度/幂次（P9），w 保留。
    /// 第六个 vec4 由 alphaTest 启用；增加的是 uniform 长度，不占 bind group 槽位。
    pub alpha: [f32; 4],
    /// 换边（P10）：x = 模式（0 关闭 / 1 溶解 / 2 消融 / 3 卡通硬边），
    /// y = 阈值，z = 软度 / 灼烧带宽 / 卡通档数，w 保留。
    /// 第七个 vec4；与第六个同口径，只增加 uniform 长度，不占 bind group 槽位。
    pub edge: [f32; 4],
    /// MDEX 动态通道表（D1）：12 个 `(base, amp, speed, phase)`。
    /// 槽位顺序见 `r3e_core::MaterialAnimations`。不进 `SceneMaterialKey`，
    /// D1 阶段恒为全零（零迁移），D2+ 由 `pack_channels` 填充。
    pub channels: [[f32; 4]; 12],
    /// D5：12 槽一次性触发时刻（3 个 vec4 对齐）。`f32::MIN` = 未触发。
    pub triggers: [[f32; 4]; 3],
    /// G2：uv 变换 vec4 —— x/y = offset，z = rotation（弧度），w 保留。
    pub uv_transform: [f32; 4],
    /// PBR-5~8：x=clearcoat, y=clearcoatRough, z=anisotropy, w=transmission。
    pub pbr_extras: [f32; 4],
    /// PBR-5~8：x=ior, y=sheen, z=sheenRough, w=sheenTint。
    pub pbr_extras2: [f32; 4],
    /// B 级：x=thickness, y/z/w=attenuationColor。
    pub pbr_extras3: [f32; 4],
    /// B 级：x=attenuationDistance, y=dispersion, zw 保留。
    pub pbr_extras4: [f32; 4],
    /// 扩展贴图挂载标志：xyzw = transmission / thickness / anisotropy / clearcoat。
    pub ext_map_flags: [f32; 4],
}

/// 把场景材质的动画声明打包成 12 个通道（D1；D2+ 接线时用）。
///
/// 通道缺省全部 `(base=0, amp=0, speed=0, phase=0)`：
/// `amp=0 && speed=0` 时 shader 的 `mdex_channel` 直接返回 base，零迁移。
pub fn pack_channels(animations: &r3e_core::MaterialAnimations) -> [[f32; 4]; 12] {
    let a = animations;
    let mut out = [[0.0_f32; 4]; 12];
    let slots: [Option<r3e_core::ChannelDecl>; 12] = [
        a.emissive,
        a.metallic,
        a.roughness,
        a.alpha,
        a.rim,
        a.rim_power,
        a.dissolve,
        a.dissolve_softness,
        a.uv_u,
        a.uv_v,
        a.parallax,
        a.tint_hue,
    ];
    // D1：base 暂为 0（D2 接线时改为对应静态参数值），通道关闭时恒等于 0。
    for (dst, decl) in out.iter_mut().zip(slots) {
        if let Some(d) = decl {
            *dst = d.pack(0.0);
        }
    }
    out
}

/// D2 接线版：把动画声明打包成 12 通道，base 取自各槽对应的静态参数值。
///
/// 通道关闭（amp=0 && speed=0）时 `mdex_channel` 直接返回 base —— 与未接通道
/// 的旧画面逐像素一致，这是 D2 的零迁移保证。
pub fn pack_channels_with_base(
    animations: &r3e_core::MaterialAnimations,
    decl: &r3e_core::SceneMaterialDecl,
) -> [[f32; 4]; 12] {
    let a = animations;
    // D6：base 表由 core 提供，编辑器曲线预览取同一张表，避免两处口径分叉。
    let bases = r3e_core::channel_bases(decl);
    let decls: [Option<r3e_core::ChannelDecl>; 12] = [
        a.emissive,
        a.metallic,
        a.roughness,
        a.alpha,
        a.rim,
        a.rim_power,
        a.dissolve,
        a.dissolve_softness,
        a.uv_u,
        a.uv_v,
        a.parallax,
        a.tint_hue,
    ];
    let mut out = [[0.0_f32; 4]; 12];
    for (i, (dst, decl_opt)) in out.iter_mut().zip(decls).enumerate() {
        *dst = match decl_opt {
            Some(d) => d.pack(bases[i]),
            None => [bases[i], 0.0, 0.0, 0.0],
        };
    }
    out
}

/// 一张材质挂了哪些 PBR 数据贴图（扩展二十一）。
///
/// 与 `params2` 的三个分量一一对应；渲染层用它决定要绑定哪些 GPU 纹理，
/// 也用它算出与 `has_*` 位一致的 uniform 值，避免两处各算一遍走样。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PbrMapFlags {
    pub normal: bool,
    pub roughness: bool,
    pub occlusion: bool,
    /// 自发光贴图（S4-A）：`emissive` 标量当强度、贴图当颜色，两者相乘。
    pub emissive: bool,
    /// roughness 贴图是 glTF 合并图：G=roughness、B=metallic（G1）。
    /// 只在 `roughness` 为真时有意义，标志写入 `MaterialUniform::uv_scale.w`。
    pub metallic_packed: bool,
    /// 自发光贴图是否用 alpha 做遮罩：只在 `emissive` 为真时有意义，
    /// 标志写入 `MaterialUniform::emissive.a`（原保留位，固定 0 → 天然零迁移）。
    pub emissive_alpha_mask: bool,
    /// AO 是否与粗糙度共用同一张 ORM 图：只在 `occlusion` 与 `roughness` 同时为真时
    /// 有意义，标志写入 `MaterialUniform::uv_scale.z`（保留位）。
    /// shader 复用粗糙度那次采样读 R 通道，省掉 b5 的第二次采样。
    pub ao_packed: bool,
}

impl PbrMapFlags {
    /// 由资产材质读出一张材质挂了哪些数据贴图。
    pub fn from_material(material: &MaterialData) -> Self {
        Self {
            normal: material.normal_texture.is_some(),
            roughness: material.roughness_texture.is_some(),
            occlusion: material.occlusion_texture.is_some(),
            emissive: material.emissive_texture.is_some(),
            metallic_packed: material.roughness_texture.is_some() && material.roughness_is_packed,
            emissive_alpha_mask: material.emissive_texture.is_some() && material.emissive_alpha_mask,
            ao_packed: material.occlusion_texture.is_some()
                && material.roughness_texture.is_some()
                && material.ao_is_packed,
        }
    }

    /// 挂了任意一张数据贴图。
    pub fn any(self) -> bool {
        self.normal
            || self.roughness
            || self.occlusion
            || self.emissive
            || self.metallic_packed
            || self.emissive_alpha_mask
            || self.ao_packed
    }

    /// 合并图 metallic 标志（写入 `uv_scale.w`；不占 bind group 槽位）。
    pub fn metallic_flag(self) -> f32 {
        if self.metallic_packed {
            1.0
        } else {
            0.0
        }
    }

    /// 自发光 alpha 遮罩标志（写入 `emissive.a`；不占 bind group 槽位）。
    pub fn emissive_alpha_flag(self) -> f32 {
        if self.emissive_alpha_mask {
            1.0
        } else {
            0.0
        }
    }

    /// AO 合并标志（写入 `uv_scale.z`；不占 bind group 槽位）。
    pub fn ao_flag(self) -> f32 {
        if self.ao_packed {
            1.0
        } else {
            0.0
        }
    }

    /// 打包成 `params2`（缺省位补 0，保持与着色器 vec4 对位）。
    ///
    /// w = 自发光贴图开关：着色器只在它为 1 时采样 `t_emissive_map`，
    /// 否则把 `emissive` 标量当纯强度用（与 S4-A 之前的画面逐像素一致）。
    pub fn pack(self) -> [f32; 4] {
        let bit = |on: bool| if on { 1.0 } else { 0.0 };
        [
            bit(self.normal),
            bit(self.roughness),
            bit(self.occlusion),
            bit(self.emissive),
        ]
    }
}

impl Default for MaterialUniform {
    fn default() -> Self {
        Self::build([1.0, 1.0, 1.0, 1.0], 0.0, 0.6, [0.0; 3], false)
    }
}

impl MaterialUniform {
    /// 按收敛规则打包一份材质 uniform。
    ///
    /// `metallic` / `roughness` / `emissive` 统一过 [`SurfaceMaterial::sanitized`]：
    /// NaN 退回缺省、超界夹到合法区间，因此 GPU 侧拿到的一定是有限值
    /// （着色器仍会再夹一次粗糙度下限，用于防除零，属于第二道防线）。
    pub fn build(
        base_color: [f32; 4],
        metallic: f32,
        roughness: f32,
        emissive: [f32; 3],
        has_texture: bool,
    ) -> Self {
        Self::build_with_maps(
            base_color,
            metallic,
            roughness,
            emissive,
            has_texture,
            PbrMapFlags::default(),
        )
    }

    /// 同上，额外声明挂了哪些 PBR 数据贴图（扩展二十一）。
    ///
    /// 不带贴图时 `params2` 全 0，着色器走纯标量分支，行为与扩展十一完全一致。
    pub fn build_with_maps(
        base_color: [f32; 4],
        metallic: f32,
        roughness: f32,
        emissive: [f32; 3],
        has_texture: bool,
        maps: PbrMapFlags,
    ) -> Self {
        Self::build_full(
            base_color,
            metallic,
            roughness,
            emissive,
            has_texture,
            maps,
            [1.0, 1.0],
            0.0,
            0.0,
            0.0,
            3.0,
            0,
            0.0,
            0.05,
            0.0,
            [[0.0; 4]; 12],
            [f32::MIN; 12],
            [0.0, 0.0], 0.0,
        )
    }

    /// 完整版：额外带 uv 缩放（S4-A 的场景材质可以平铺贴图）。
    ///
    /// 缩放值在这里再收敛一次（非有限 / 非正值回 1.0、超上限夹紧），
    /// 与 `r3e_core::scene_material` 的 `sanitize_uv_scale` 同一口径——
    /// 即便调用方绕过文档层直接构造 `MaterialData`，GPU 侧也不会收到 0 或 NaN。
    /// 视差强度同样收敛到 `[0, PARALLAX_STRENGTH_MAX]`，与文档层同口径。
    pub fn build_full(
        base_color: [f32; 4],
        metallic: f32,
        roughness: f32,
        emissive: [f32; 3],
        has_texture: bool,
        maps: PbrMapFlags,
        uv_scale: [f32; 2],
        parallax_strength: f32,
        alpha_cutoff: f32,
        rim_intensity: f32,
        rim_power: f32,
        edge_mode: u32,
        edge_threshold: f32,
        edge_softness: f32,
        edge_speed: f32,
        channels: [[f32; 4]; 12],
        triggers: [f32; 12],
        uv_offset: [f32; 2],
        uv_rotation: f32,
    ) -> Self {
        let surface = SurfaceMaterial {
            metallic,
            roughness,
            emissive,
        }
        .sanitized();
        let uv = |v: f32| {
            if !v.is_finite() || v < r3e_core::UV_SCALE_MIN {
                1.0
            } else {
                v.min(r3e_core::UV_SCALE_MAX)
            }
        };
        // 第二道视差收敛：与 scene_material::sanitize_parallax_strength 同口径。
        let parallax = if !parallax_strength.is_finite() || parallax_strength < 0.0 {
            0.0
        } else {
            parallax_strength.min(r3e_core::PARALLAX_STRENGTH_MAX)
        };
        // 第二道 alpha 收敛：与 scene_material::sanitize_alpha_cutoff 同口径。
        let cutoff = if !alpha_cutoff.is_finite() || alpha_cutoff < 0.0 {
            0.0
        } else {
            alpha_cutoff.min(r3e_core::ALPHA_CUTOFF_MAX)
        };
        Self {
            base_color,
            params: [
                surface.metallic,
                surface.roughness,
                if has_texture { 1.0 } else { 0.0 },
                // 原保留位：normal A 视差强度（0 = 关闭，旧行为逐像素一致）。
                parallax,
            ],
            emissive: [
                surface.emissive[0],
                surface.emissive[1],
                surface.emissive[2],
                // 原保留位：emissive A 遮罩开关（0 = 忽略贴图 alpha，旧行为）。
                maps.emissive_alpha_flag(),
            ],
            params2: maps.pack(),
            uv_scale: [
                uv(uv_scale[0]),
                uv(uv_scale[1]),
                // 原保留位：AO 合并开关（0 = 独立 AO 图，旧行为）。
                maps.ao_flag(),
                maps.metallic_flag(),
            ],
            // G2：uv 变换。第二道收敛与 scene_material 同口径（非有限归零）。
            uv_transform: [
                if uv_offset[0].is_finite() { uv_offset[0].clamp(-r3e_core::UV_OFFSET_MAX, r3e_core::UV_OFFSET_MAX) } else { 0.0 },
                if uv_offset[1].is_finite() { uv_offset[1].clamp(-r3e_core::UV_OFFSET_MAX, r3e_core::UV_OFFSET_MAX) } else { 0.0 },
                if uv_rotation.is_finite() { uv_rotation.clamp(-r3e_core::UV_ROTATION_MAX, r3e_core::UV_ROTATION_MAX) } else { 0.0 },
                0.0,
            ],
            // PBR-5~8：由调用方在 build_full 之后从 MaterialData 覆盖（此处全 0 零迁移）。
            pbr_extras: [0.0; 4],
            pbr_extras2: [1.5, 0.0, 0.0, 0.0], // ior=1.5 缺省
            pbr_extras3: [0.0, 1.0, 1.0, 1.0], // attenuationColor=white 缺省
            pbr_extras4: [0.0; 4],
            ext_map_flags: [0.0; 4],
            // y = RIM 强度（0 关闭），z = RIM 幂次。第二道收敛与
            // scene_material::sanitize_rim_* 同口径，绕过文档层也不会收到 NaN。
            // RIM 关闭（强度=0）时 y/z 都写 0，保持 alpha 保留位全 0 的旧契约；
            // 只有真正开启才把幂次写进 z（避免"没开却留下非零"的假状态）。
            alpha: [
                cutoff,
                if rim_intensity.is_finite() {
                    rim_intensity.clamp(0.0, r3e_core::RIM_INTENSITY_MAX)
                } else {
                    0.0
                },
                if rim_intensity.is_finite() && rim_intensity > 0.0 && rim_power.is_finite() {
                    rim_power.clamp(r3e_core::RIM_POWER_MIN, r3e_core::RIM_POWER_MAX)
                } else {
                    0.0
                },
                0.0,
            ],
            edge: [
                edge_mode.min(4) as f32,
                if edge_threshold.is_finite() {
                    edge_threshold.clamp(0.0, 1.0)
                } else {
                    0.0
                },
                if edge_softness.is_finite() && edge_softness >= 0.0 {
                    edge_softness.min(1.0)
                } else {
                    0.05
                },
                if edge_speed.is_finite() && edge_speed >= 0.0 {
                    edge_speed.min(10.0)
                } else {
                    0.0
                },
            ],
            // D2：通道由调用方提供（场景材质声明）；无场景材质时全零 = 零迁移。
            channels,
            // D5：12 个触发时刻打包成 3 个 vec4；f32::MIN = 未触发。
            triggers: [
                [triggers[0], triggers[1], triggers[2], triggers[3]],
                [triggers[4], triggers[5], triggers[6], triggers[7]],
                [triggers[8], triggers[9], triggers[10], triggers[11]],
            ],
        }
    }
}

/// 物件级材质的可哈希键。
///
/// 用 `f32::to_bits` 做键而不是近似比较：材质参数在写入场景前已被收敛，
/// 同一份材质在任何路径下都得到逐位相同的数值，因此按位比较既精确又便宜。
/// `-0.0` 会在收敛时被归一成 `0.0`，不会出现「两个等价键」。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SurfaceKey {
    bits: [u32; 5],
}

impl SurfaceKey {
    /// 由收敛后的材质构造键（内部会再收敛一次，幂等）。
    pub fn new(material: SurfaceMaterial) -> Self {
        let m = material.sanitized();
        Self {
            bits: [
                m.metallic.to_bits(),
                m.roughness.to_bits(),
                m.emissive[0].to_bits(),
                m.emissive[1].to_bits(),
                m.emissive[2].to_bits(),
            ],
        }
    }

    /// 还原成材质参数。
    pub fn material(self) -> SurfaceMaterial {
        SurfaceMaterial {
            metallic: f32::from_bits(self.bits[0]),
            roughness: f32::from_bits(self.bits[1]),
            emissive: [
                f32::from_bits(self.bits[2]),
                f32::from_bits(self.bits[3]),
                f32::from_bits(self.bits[4]),
            ],
        }
    }

    /// 自发光分量（资产材质没有自发光字段，自发光只来自物件级覆盖）。
    pub fn emissive(self) -> [f32; 3] {
        self.material().emissive
    }

    /// 把物件级材质叠加到资产材质上：**只覆盖 metallic / roughness**。
    ///
    /// base color 与贴图仍归资产 / 物件颜色管，避免一个材质参数把贴图染掉。
    pub fn overlay(self, base: &MaterialData) -> MaterialData {
        let m = self.material();
        MaterialData {
            metallic: m.metallic,
            roughness: m.roughness,
            ..base.clone()
        }
    }
}

/// 场景材质表（`Scene::materials[]`）在渲染侧的键（M1-S4-A）。
///
/// 为什么不直接拿材质名当键：名字只是文档层的标识，改个名不该换 GPU 资源；
/// 也没有拿 `Scene` 引用——渲染层不该依赖场景结构体，键必须是**自足的值**。
/// 这里把「标量 + 五张贴图的 AssetId + uv 缩放」全塞进键里，于是：
///
/// - 两份材质只要视觉等价就共用一个 bind group；
/// - 值一旦不同就是不同键，热重载时自然重建，无需失效通知。
/// 材质名 → u64 的确定性哈希（FNV-1a）。
/// 只用于 `SceneMaterialKey` 的身份区分，不用于安全用途。
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

// 注意：PartialEq / Eq / Hash 手工实现，**排除 channels 字段**。
// channels 是随 key 一起携带的动态状态（D2 静态声明 / D4 runtime 改写），
// 不参与缓存身份——否则每帧值变都会重建 bind group。见下方 impl。
#[derive(Clone, Copy, Debug)]
pub struct SceneMaterialKey {
    /// 三标量（metallic / roughness / emissive），沿用物件级的按位打包。
    params: SurfaceKey,
    /// uv 缩放（按位存，保持 `Eq + Hash`）。
    uv: [u32; 2],
    /// G2：uv 变换 offset.xy + rotation（按位存）。进键：
    /// 变换不同的两份材质必须分到两个 bind group，否则后画的覆盖前面。
    uv_transform_bits: [u32; 3],
    /// 五张贴图的资产 id，顺序同 [`r3e_core::TEXTURE_SLOTS`]。
    textures: [Option<AssetId>; 5],
    /// 自发光 A 遮罩开关。进键：同一份材质遮罩开/关必须分到两个 bind group。
    emissive_alpha_mask: bool,
    /// normal A 视差强度（按位存，保持 `Eq + Hash`）。进键：
    /// 强度不同的两份材质必须分到两个 bind group，否则后画的覆盖前面。
    parallax_bits: u32,
    /// alpha 裁剪阈值（按位存，保持 `Eq + Hash`）。进键：
    /// 裁剪开/关或阈值不同的两份材质必须分到两个 bind group。
    alpha_cutoff_bits: u32,
    /// 造边 RIM 强度 / 幂次（P9，按位存）。进键：RIM 不同的两份材质
    /// 必须分到两个 bind group，否则后画的会覆盖前面的 uniform。
    rim_intensity_bits: u32,
    rim_power_bits: u32,
    /// 换边模式 / 阈值 / 软度（P10，按位存）。进键：不同换边的材质必须分 bind group。
    edge_mode: u32,
    edge_threshold_bits: u32,
    edge_softness_bits: u32,
    edge_speed_bits: u32,
    /// PBR-5~8 扩展参数（按位存，进身份：不同扩展的材质必须分 bind group）。
    pbr_extras_bits: [[u32; 4]; 4],
    /// 材质名的 FNV-1a 哈希（D4 补齐 B）。参与身份：动态材质时代，
    /// 名字就是通道状态的身份——两份静态相同但名字不同的材质必须分到
    /// 不同 bind group，否则 runtime 覆盖会写进同一份 buffer 互相覆盖。
    /// 用 u64 哈希而非 String 是为了保持 Copy（绘制路径按值拷贝 key）。
    name_hash: u64,
    /// 动态通道（D2）：随键携带但**不参与身份**。
    /// 由 `SceneMaterialDecl::animations` 在 `new()` 时打包，供 ensure 写入 uniform。
    channels: [[f32; 4]; 12],
    /// D5：一次性触发的绝对时刻（不进身份，同 channels）。
    /// `f32::MIN` = 未触发；其他值让 shader 用 `(time - trigger)` 算包络。
    triggers: [f32; 12],
}

impl PartialEq for SceneMaterialKey {
    fn eq(&self, other: &Self) -> bool {
        self.params == other.params
            && self.uv == other.uv
            && self.uv_transform_bits == other.uv_transform_bits
            && self.textures == other.textures
            && self.emissive_alpha_mask == other.emissive_alpha_mask
            && self.parallax_bits == other.parallax_bits
            && self.alpha_cutoff_bits == other.alpha_cutoff_bits
            && self.rim_intensity_bits == other.rim_intensity_bits
            && self.rim_power_bits == other.rim_power_bits
            && self.edge_mode == other.edge_mode
            && self.edge_threshold_bits == other.edge_threshold_bits
            && self.edge_softness_bits == other.edge_softness_bits
            && self.edge_speed_bits == other.edge_speed_bits
            && self.pbr_extras_bits == other.pbr_extras_bits
            && self.name_hash == other.name_hash
    }
}
impl Eq for SceneMaterialKey {}
impl std::hash::Hash for SceneMaterialKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.params.hash(state);
        self.uv.hash(state);
        self.uv_transform_bits.hash(state);
        self.textures.hash(state);
        self.emissive_alpha_mask.hash(state);
        self.parallax_bits.hash(state);
        self.alpha_cutoff_bits.hash(state);
        self.rim_intensity_bits.hash(state);
        self.rim_power_bits.hash(state);
        self.edge_mode.hash(state);
        self.edge_threshold_bits.hash(state);
        self.edge_softness_bits.hash(state);
        self.edge_speed_bits.hash(state);
        self.pbr_extras_bits.hash(state);
        self.name_hash.hash(state);
        // 故意不 hash channels。
    }
}

impl SceneMaterialKey {
    /// 由文档层声明构造键。`base_dir` 用于把相对贴图路径解析成参与散列的绝对路径，
    /// 必须与运行期导入贴图时用的是同一个目录，否则 id 对不上、贴图会静默缺失。
    pub fn new(decl: &SceneMaterialDecl, base_dir: Option<&Path>) -> Self {
        Self::new_with_override(decl, base_dir, None)
    }

    /// D4：带 runtime 通道覆盖的构造。静态身份字段仍取自 `decl`，
    /// 只有 channels 用覆盖值 —— 而 channels 已被 Eq/Hash 排除，
    /// 所以覆盖变化不会改变 key 身份、不会重建 bind group。
    pub fn new_with_override(
        decl: &SceneMaterialDecl,
        base_dir: Option<&Path>,
        override_anim: Option<r3e_core::MaterialAnimations>,
    ) -> Self {
        let ids = decl.texture_asset_ids(base_dir);
        let anim = override_anim.unwrap_or(decl.animations);
        Self {
            params: SurfaceKey::new(decl.params()),
            uv: [decl.uv_scale[0].to_bits(), decl.uv_scale[1].to_bits()],
            uv_transform_bits: [
                decl.uv_offset[0].to_bits(),
                decl.uv_offset[1].to_bits(),
                decl.uv_rotation.to_bits(),
            ],
            textures: ids,
            emissive_alpha_mask: decl.emissive_alpha_mask,
            parallax_bits: decl.parallax_strength.to_bits(),
            alpha_cutoff_bits: decl.alpha_cutoff.to_bits(),
            rim_intensity_bits: decl.rim_intensity.to_bits(),
            rim_power_bits: decl.rim_power.to_bits(),
            edge_mode: decl.edge_mode,
            edge_threshold_bits: decl.edge_threshold.to_bits(),
            edge_softness_bits: decl.edge_softness.to_bits(),
            edge_speed_bits: decl.edge_speed.to_bits(),
            pbr_extras_bits: {
                let (a, b, c, d) = decl.extras.pack();
                [a.map(f32::to_bits), b.map(f32::to_bits),
                 c.map(f32::to_bits), d.map(f32::to_bits)]
            },
            name_hash: fnv1a_64(decl.name.as_bytes()),
            channels: pack_channels_with_base(&anim, decl),
            triggers: [f32::MIN; 12],
        }
    }

    /// 动态通道表（D2）。调用方用它填 `MaterialUniform::channels`；
    /// 注意此字段不参与 key 的相等性与散列。
    pub fn channels(self) -> [[f32; 4]; 12] {
        self.channels
    }

    /// D5：一次性触发时刻表（不进身份）。
    pub fn triggers(self) -> [f32; 12] {
        self.triggers
    }

    /// G4-P3：材质名派生的 8 位反射掩码（FNV-1a 低 8 位），用于平面反射过滤。
    /// 场景材质由 name_hash 派生；非场景材质返回 0（不参与名过滤，始终显示反射）。
    pub fn reflect_mask(self) -> u32 {
        ((self.name_hash & 0xff) as u32).max(1)
    }

    /// G2：uv 变换（offset.xy + rotation），由身份位还原。
    pub fn uv_transform(self) -> ([f32; 2], f32) {
        (
            [
                f32::from_bits(self.uv_transform_bits[0]),
                f32::from_bits(self.uv_transform_bits[1]),
            ],
            f32::from_bits(self.uv_transform_bits[2]),
        )
    }

    /// D5：携带触发时刻的构造。静态身份字段仍取自 `decl`。
    pub fn with_triggers(mut self, triggers: [f32; 12]) -> Self {
        self.triggers = triggers;
        self
    }

    /// 还原成渲染层直吃的材质数据（贴图下标固定 0：独立图片资产里只有一条贴图记录）。
    pub fn to_material_data(self) -> MaterialData {
        let params = self.params.material();
        let slot = |id: Option<AssetId>| id.map(|asset| (asset, 0));
        MaterialData {
            name: String::new(),
            pbr_extras: Default::default(),
            ext_transmission_texture: None,
            ext_thickness_texture: None,
            ext_anisotropy_texture: None,
            ext_clearcoat_texture: None,
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: params.metallic,
            roughness: params.roughness,
            base_color_texture: slot(self.textures[0]),
            normal_texture: slot(self.textures[1]),
            roughness_texture: slot(self.textures[2]),
            // 场景材质表第三槽固定为 metallicRoughness：挂了图就按合并图解释。
            roughness_is_packed: self.textures[2].is_some(),
            occlusion_texture: slot(self.textures[3]),
            // AO 合并是路径相等的纯函数；键里已有 textures[2]/[3]，合并与独立
            // 本就是不同的键，无需额外字段，这里按同一口径推导即可。
            ao_is_packed: match (self.textures[2], self.textures[3]) {
                (Some(mr), Some(ao)) => mr == ao,
                _ => false,
            },
            emissive_texture: slot(self.textures[4]),
            emissive_alpha_mask: self.emissive_alpha_mask,
            uv_scale: [f32::from_bits(self.uv[0]), f32::from_bits(self.uv[1])],
            parallax_strength: f32::from_bits(self.parallax_bits),
            alpha_cutoff: f32::from_bits(self.alpha_cutoff_bits),
        }
    }

    /// B 级：该材质是否启用透射（用于把透射物体归入透明段）。
    pub fn has_transmission(self) -> bool {
        f32::from_bits(self.pbr_extras_bits[0][3]) > 0.0
    }

    /// PBR-5~8：扩展参数（从键里的按位存储还原）。
    pub fn pbr_extras(self) -> ([f32; 4], [f32; 4], [f32; 4], [f32; 4]) {
        (self.pbr_extras_bits[0].map(f32::from_bits),
         self.pbr_extras_bits[1].map(f32::from_bits),
         self.pbr_extras_bits[2].map(f32::from_bits),
         self.pbr_extras_bits[3].map(f32::from_bits))
    }

    /// 自发光强度（场景材质自带，不必再经物件级覆盖）。
    pub fn emissive(self) -> [f32; 3] {
        self.params.emissive()
    }

    /// 造边 RIM 参数（P9）：(强度, 幂次)。
    pub fn rim(self) -> (f32, f32) {
        (
            f32::from_bits(self.rim_intensity_bits),
            f32::from_bits(self.rim_power_bits),
        )
    }

    /// 换边参数（P10）：(模式, 阈值, 软度, 速度)。
    pub fn edge(self) -> (u32, f32, f32, f32) {
        (
            self.edge_mode,
            f32::from_bits(self.edge_threshold_bits),
            f32::from_bits(self.edge_softness_bits),
            f32::from_bits(self.edge_speed_bits),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_core::material::{DEFAULT_ROUGHNESS, MAX_EMISSIVE};

    fn sample_asset() -> MaterialData {
        MaterialData {
            name: "asset-mat".to_string(),
            base_color: [0.2, 0.4, 0.6, 1.0],
            metallic: 0.1,
            roughness: 0.9,
            base_color_texture: Some((r3e_core::AssetId(7), 3)),
            ..MaterialData::default()
        }
    }

    /// 挂了法线 / 粗糙度 / AO 三张数据贴图的资产材质。
    fn mapped_asset() -> MaterialData {
        MaterialData {
            name: "mapped".to_string(),
            normal_texture: Some((r3e_core::AssetId(7), 4)),
            roughness_texture: Some((r3e_core::AssetId(7), 5)),
            occlusion_texture: Some((r3e_core::AssetId(7), 6)),
            ..MaterialData::default()
        }
    }

    /// uniform 布局：7 个标量 vec4 + 12 通道 vec4 + 3 触发时刻 vec4，共 368 字节，无隐藏填充。
    ///
    /// S4-A 追加第五个 vec4（`uv_scale`），alphaTest 追加第六个（`alpha`）。
    /// WGSL 侧的 `struct Material` 必须同步，否则末位字段会被读到错误的偏移，
    /// 平铺倍率或裁剪阈值会静默变成 0。
    #[test]
    fn uniform_layout_matches_shader() {
        assert_eq!(std::mem::size_of::<MaterialUniform>(), 448);
        assert_eq!(std::mem::align_of::<MaterialUniform>(), 4);
        let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false);
        let base = &uniform as *const MaterialUniform as usize;
        let uv_scale = &uniform.uv_scale as *const [f32; 4] as usize;
        let alpha = &uniform.alpha as *const [f32; 4] as usize;
        assert_eq!(uv_scale - base, 64, "uv_scale 必须落在 offset 64");
        assert_eq!(alpha - base, 80, "alpha 必须落在 offset 80");
    }

    /// 扩展二十一：贴图开关落在 `params2`，不带贴图时全 0（老行为不变）。
    #[test]
    fn uniform_packs_pbr_map_flags() {
        let plain = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], true);
        assert_eq!(plain.params2, [0.0, 0.0, 0.0, 0.0], "无数据贴图时开关全 0");

        let flags = PbrMapFlags::from_material(&mapped_asset());
        assert!(flags.any());
        let mapped = MaterialUniform::build_with_maps([1.0; 4], 0.0, 0.5, [0.0; 3], true, flags);
        assert_eq!(mapped.params2, [1.0, 1.0, 1.0, 0.0]);
        // 三个开关不得影响既有的 metallic / roughness / has_tex 语义
        assert_eq!(mapped.params, plain.params);
        assert_eq!(mapped.emissive, plain.emissive);
    }

    /// 只挂一部分贴图时，其余开关必须保持 0，不能整体置 1。
    #[test]
    fn uniform_packs_partial_pbr_map_flags() {
        let only_normal = MaterialData {
            normal_texture: Some((r3e_core::AssetId(1), 0)),
            ..MaterialData::default()
        };
        assert_eq!(
            PbrMapFlags::from_material(&only_normal).pack(),
            [1.0, 0.0, 0.0, 0.0]
        );

        let only_ao = MaterialData {
            occlusion_texture: Some((r3e_core::AssetId(1), 1)),
            ..MaterialData::default()
        };
        assert_eq!(
            PbrMapFlags::from_material(&only_ao).pack(),
            [0.0, 0.0, 1.0, 0.0]
        );
    }

    /// G1：合并图标志写进 `uv_scale.w`，不新增 bind group 槽位；独立粗糙度图保持 0。
    #[test]
    fn uniform_packs_metallic_packed_flag_in_uv_scale_w() {
        let packed = MaterialData {
            roughness_texture: Some((r3e_core::AssetId(7), 5)),
            roughness_is_packed: true,
            ..MaterialData::default()
        };
        let flags = PbrMapFlags::from_material(&packed);
        assert!(flags.metallic_packed);
        assert_eq!(flags.pack(), [0.0, 1.0, 0.0, 0.0], "params2 布局不变");
        let uniform = MaterialUniform::build_full(
            [1.0; 4],
            1.0,
            0.4,
            [0.0; 3],
            false,
            flags,
            [2.0, 3.0],
            0.0,
            0.0,
            0.0,
            3.0,
            0,
            0.0,
            0.05,
            0.0,
            [[0.0; 4]; 12],
            [f32::MIN; 12],
            [0.0, 0.0], 0.0,
        );
        assert_eq!(uniform.uv_scale, [2.0, 3.0, 0.0, 1.0]);

        let standalone = MaterialData {
            roughness_texture: Some((r3e_core::AssetId(7), 6)),
            ..MaterialData::default()
        };
        let flags = PbrMapFlags::from_material(&standalone);
        assert!(!flags.metallic_packed, "独立粗糙度图不得开启 B 通道");
        let uniform = MaterialUniform::build_full(
            [1.0; 4],
            1.0,
            0.4,
            [0.0; 3],
            false,
            flags,
            [1.0, 1.0],
            0.0,
            0.0,
            0.0,
            3.0,
            0,
            0.0,
            0.05,
            0.0,
            [[0.0; 4]; 12],
            [f32::MIN; 12],
            [0.0, 0.0], 0.0,
        );
        assert_eq!(uniform.uv_scale[3], 0.0);
    }

    /// 场景材质表的 `metallicRoughness` 槽位经由 `SceneMaterialKey` 仍能还原 packed 标志。
    #[test]
    fn scene_material_key_keeps_metallic_packed_flag() {
        let mut decl = r3e_core::SceneMaterialDecl::from_params(
            "half-metal",
            SurfaceMaterial::new(1.0, 0.4),
        );
        decl.metallic_roughness = Some("tex/mr.png".to_string());
        let data = SceneMaterialKey::new(&decl, None).to_material_data();
        assert!(data.roughness_texture.is_some());
        assert!(data.roughness_is_packed);

        decl.metallic_roughness = None;
        let data = SceneMaterialKey::new(&decl, None).to_material_data();
        assert!(!data.roughness_is_packed);
    }

    /// 物件级材质覆盖不得丢掉资产上的三张数据贴图（否则一改粗糙度就没法线）。
    #[test]
    fn overlay_keeps_pbr_maps() {
        let asset = mapped_asset();
        let merged = SurfaceKey::new(SurfaceMaterial::new(0.9, 0.2)).overlay(&asset);
        assert_eq!(merged.metallic, 0.9);
        assert_eq!(merged.roughness, 0.2);
        assert_eq!(merged.normal_texture, asset.normal_texture);
        assert_eq!(merged.roughness_texture, asset.roughness_texture);
        assert_eq!(merged.occlusion_texture, asset.occlusion_texture);
    }

    /// 非法参数在打包前就收敛，GPU 侧不会收到 NaN / inf。
    #[test]
    fn uniform_sanitizes_before_upload() {
        let u = MaterialUniform::build(
            [1.0, 1.0, 1.0, 1.0],
            f32::NAN,
            f32::INFINITY,
            [f32::NEG_INFINITY, 1e9, f32::NAN],
            true,
        );
        assert_eq!(u.params[0], 0.0, "metallic NaN → 0");
        assert_eq!(u.params[1], 1.0, "roughness +inf → 1");
        assert_eq!(u.params[2], 1.0, "有贴图标记为 1");
        assert_eq!(u.emissive[0], 0.0, "负无穷自发光归零");
        assert_eq!(u.emissive[1], MAX_EMISSIVE, "超亮自发光收到上限");
        assert_eq!(u.emissive[2], 0.0, "NaN 自发光归零");
        assert!(u.params.iter().all(|v| v.is_finite()));
        assert!(u.emissive.iter().all(|v| v.is_finite()));
    }

    /// 缺省材质与着色的默认值一致。
    #[test]
    fn uniform_default_matches_surface_default() {
        let u = MaterialUniform::default();
        let s = SurfaceMaterial::default();
        assert_eq!(u.params[0], s.metallic);
        assert_eq!(u.params[1], s.roughness);
        assert_eq!(u.params[2], 0.0);
        assert_eq!(u.emissive, [0.0, 0.0, 0.0, 0.0]);
    }

    /// 键往返：同一份材质得到同一个键，不同参数得到不同的键。
    #[test]
    fn surface_key_roundtrips_and_distinguishes() {
        let m = SurfaceMaterial::new(0.75, 0.25).with_emissive([0.5, 0.0, 0.0]);
        let key = SurfaceKey::new(m);
        assert_eq!(key.material(), m);
        assert_eq!(key, SurfaceKey::new(m));

        assert_ne!(key, SurfaceKey::new(SurfaceMaterial::new(0.75, 0.26)));
        assert_ne!(key, SurfaceKey::new(SurfaceMaterial::new(0.76, 0.25)));
        assert_ne!(key, SurfaceKey::new(m.with_emissive([0.5, 0.0, 0.1])));
    }

    /// `-0.0` 与 `0.0`、NaN 与缺省都必须收敛成同一个键，避免多出冗余绘制批次。
    #[test]
    fn surface_key_collapses_equivalent_inputs() {
        let zero = SurfaceKey::new(SurfaceMaterial::new(0.0, 0.5));
        let neg_zero = SurfaceKey::new(SurfaceMaterial::new(-0.0, 0.5));
        assert_eq!(zero, neg_zero);

        let nan = SurfaceKey::new(SurfaceMaterial {
            metallic: f32::NAN,
            roughness: DEFAULT_ROUGHNESS,
            emissive: [0.0; 3],
        });
        assert_eq!(nan, SurfaceKey::new(SurfaceMaterial::default()));
    }

    /// 物件级材质只覆盖 metallic / roughness，资产的颜色与贴图保持不变。
    #[test]
    fn overlay_keeps_asset_color_and_texture() {
        let asset = sample_asset();
        let key = SurfaceKey::new(SurfaceMaterial::new(1.0, 0.1).with_emissive([2.0, 0.0, 0.0]));
        let merged = key.overlay(&asset);
        assert_eq!((merged.metallic, merged.roughness), (1.0, 0.1));
        assert_eq!(merged.base_color, asset.base_color);
        assert_eq!(merged.base_color_texture, asset.base_color_texture);
        assert_eq!(merged.name, asset.name);
        assert_eq!(key.emissive(), [2.0, 0.0, 0.0]);
    }

    /// 覆盖后的材质再打包成 uniform，数值与键上的完全一致。
    #[test]
    fn overlay_then_build_keeps_values() {
        let asset = MaterialData::default();
        let key = SurfaceKey::new(SurfaceMaterial::new(0.3, 0.7));
        let merged = key.overlay(&asset);
        let u = MaterialUniform::build(
            merged.base_color,
            merged.metallic,
            merged.roughness,
            key.emissive(),
            false,
        );
        assert_eq!(u.params, [0.3, 0.7, 0.0, 0.0]);
    }
}
