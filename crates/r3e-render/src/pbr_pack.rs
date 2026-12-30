//! 材质 uniform 的打包辅助：MDEX 通道表（D1/D2）与 KHR_texture_transform 槽位表。
//!
//! 从 `pbr.rs` 拆出：该文件已经贴着 lint-size 的 800 行门禁，而这两块
//! 都是「把 core 的描述塞进定长数组」的机械映射，与 `MaterialUniform`
//! 的字段声明没有耦合，独立成文件更好读。

use crate::pbr::MaterialUniform;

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

/// 非场景材质（glTF 资产 / 物件 surface 覆盖 / 默认材质）的 12 槽静态通道基值。
///
/// `shader.wgsl` 的 `dyn_emissive / dyn_metallic / dyn_roughness / dyn_alpha /
/// dyn_parallax` 等全部经 `u_material.channels[i]` 求值。若非场景材质留全零，
/// 会把所有 glTF 资产的金属度、粗糙度、alphaCutoff、视差强度全部抹成 0
/// （此前 cf6f0a83 只补了槽 0 emissive，遗漏了槽 1/2/3/5/7/10）。
pub fn static_channels(
    metallic: f32,
    roughness: f32,
    alpha_cutoff: f32,
    parallax_strength: f32,
) -> [[f32; 4]; 12] {
    let surface = r3e_core::SurfaceMaterial {
        metallic,
        roughness,
        emissive: [0.0; 3],
    }
    .sanitized();
    let cutoff = if !alpha_cutoff.is_finite() || alpha_cutoff < 0.0 {
        0.0
    } else {
        alpha_cutoff.min(r3e_core::ALPHA_CUTOFF_MAX)
    };
    let parallax = if !parallax_strength.is_finite() || parallax_strength < 0.0 {
        0.0
    } else {
        parallax_strength.min(r3e_core::PARALLAX_STRENGTH_MAX)
    };
    let mut out = [[0.0_f32; 4]; 12];
    out[0][0] = 1.0; // emissive 乘算基值
    out[1][0] = surface.metallic;
    out[2][0] = surface.roughness;
    out[3][0] = cutoff;
    out[5][0] = 3.0; // rim_power 缺省
    out[7][0] = 0.05; // edge_softness 缺省
    out[10][0] = parallax;
    out
}

/// `PbrMapFlags` 的三个「写入保留位」标志。
///
/// 从 `pbr.rs` 搬到这里，是为了让那个文件留在 800 行门禁之下 —— 它们只是
/// `bool → 0.0/1.0` 的纯函数，与打包逻辑同属「uniform 位布局」这一层，搬来不割裂语义。
impl crate::pbr::PbrMapFlags {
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
}

impl MaterialUniform {
    /// 全恒等的槽位表：每个槽位 `(offset=0, rotation=0, 未挂载)` + `(scale=1,1)`。
    ///
    /// scale 显式写 1 而不是 0：挂载标志为 0 时着色器根本不看它，但保留真实
    /// 数值能让抓帧/日志里读到的 uniform 是自解释的，不会误导后来者。
    pub(crate) const fn identity_slot_uv() -> [[f32; 4]; 2 * r3e_core::UV_SLOT_COUNT] {
        let mut out = [[0.0_f32; 4]; 2 * r3e_core::UV_SLOT_COUNT];
        let mut slot = 0;
        while slot < r3e_core::UV_SLOT_COUNT {
            out[2 * slot + 1] = [1.0, 1.0, 0.0, 0.0];
            slot += 1;
        }
        out
    }

    /// 写入 glTF 两个**标量包装器属性**：`normalTexture.scale` / `occlusionTexture.strength`。
    ///
    /// 两项只在挂了对应贴图时才真正被着色器读到；没挂图时写 1.0，抓帧读数自解释
    /// （写 0 会误导后来者以为「强度为零」）。
    ///
    /// 收敛规则：非有限 / 负值回 1.0。**`0.0` 必须原样留下** —— 它是
    /// `occlusionTexture.strength` 的合法值（完全不遮蔽），归一成 1.0 就丢了语义。
    pub fn with_surface_scale(
        mut self,
        maps: crate::pbr::PbrMapFlags,
        normal_scale: f32,
        ao_strength: f32,
    ) -> Self {
        let unit = |v: f32| {
            if v.is_finite() && v >= 0.0 {
                v
            } else {
                1.0
            }
        };
        self.surface_scale = [
            if maps.normal { unit(normal_scale) } else { 1.0 },
            if maps.occlusion {
                unit(ao_strength)
            } else {
                1.0
            },
            self.surface_scale[2],
            0.0,
        ];
        self
    }

    /// 写入 `KHR_materials_clearcoat.clearcoatNormalTexture.scale`（存入 `surface_scale.z`）。
    /// 未挂清漆法线图或非法值回落 1.0；`0.0` 原样保留（清漆法线全平）。
    pub fn with_clearcoat_normal_scale(mut self, has_map: bool, scale: f32) -> Self {
        self.surface_scale[2] = if has_map && scale.is_finite() && scale >= 0.0 {
            scale
        } else {
            1.0
        };
        self
    }

    /// H0/H1 毛发契约：把 `HairProfile` 参数写入保留位供 `hair.wgsl` 读取。
    /// 非毛发材质原样返回（保留位不变，旧画面逐位一致）。
    pub fn with_hair(mut self, hair: Option<r3e_core::hair::HairProfile>) -> Self {
        if let Some(hair) = hair {
            let hair = hair.sanitized();
            self.params2[3] = match hair.kind {
                r3e_core::hair::HairKind::Card => 1.0,
                r3e_core::hair::HairKind::Strand => 2.0,
            };
            self.surface_scale[2] = hair.specular_strength;
            self.surface_scale[3] = hair.roughness;
            self.ext_map_flags5[3] = if hair.root_at_v0 {
                hair.transmission
            } else {
                -hair.transmission
            };
            // 毛发管线固定双面，alpha.w 的 doubleSided 语义不再需要，改存根梢压暗强度。
            self.alpha[3] = hair.root_darkening;
        }
        self
    }

    /// 写入逐贴图槽位的 `KHR_texture_transform`（offset / scale / rotation）。
    ///
    /// 恒等槽位写成挂载标志 0 —— 着色器直通返回原 uv，旧资产采样坐标逐位不变。
    /// 每个字段都过一遍 [`r3e_core::UvTransform::sanitized`]，与导入层同口径。
    pub fn with_slot_uv(
        mut self,
        slot_uv: &[r3e_core::UvTransform; r3e_core::UV_SLOT_COUNT],
    ) -> Self {
        self.tex_uv = Self::identity_slot_uv();
        for (slot, transform) in slot_uv.iter().enumerate() {
            let t = transform.sanitized();
            if t.is_identity() {
                continue;
            }
            self.tex_uv[2 * slot] = [t.offset[0], t.offset[1], t.rotation, 1.0];
            self.tex_uv[2 * slot + 1] = [t.scale[0], t.scale[1], 0.0, 0.0];
        }
        self
    }
}
