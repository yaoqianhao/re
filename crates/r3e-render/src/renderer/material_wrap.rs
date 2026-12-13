//! B5：逐贴图环绕模式（glTF `samplers[].wrapS/wrapT`）的材质侧装配。
//!
//! 从 `material.rs` 拆出（那个文件贴着 800 行门禁）。这里只做三件事：
//! 1. 判定材质要不要走 `WRAP_TEX` 变体；
//! 2. 把 22 个槽位的模式号打包成着色器读的 `u_wrap`（每槽 4 位）；
//! 3. 列出变体 bind group 里 31（uniform）与 32..=38（七个采样器）的条目。
//!
//! **零迁移的判定口径**：未声明的槽位沿用各自的历史采样器 —— 基础五图是
//! `Repeat/Repeat`（binding 8）、扩展图是 `ClampToEdge`（binding 2）。只有
//! **已挂图**的槽位显式声明了与历史不同的模式，才切到逐槽采样路径；没挂图的
//! 槽位声明了什么都不会出现在画面上，不值得为它多建一条变体。

use r3e_core::texture_wrap::{wrap_split, WrapAxis};
use r3e_core::{
    UV_SLOT_BASE_COLOR, UV_SLOT_COUNT, UV_SLOT_EMISSIVE, UV_SLOT_METALLIC_ROUGHNESS,
    UV_SLOT_NORMAL, UV_SLOT_OCCLUSION,
};

use super::*;

/// 基础五图的历史采样器模式（`Repeat/Repeat`，即 binding 8 的 `s_uv`）。
const LEGACY_WRAP_BASE: u8 = 1;
/// 扩展贴图的历史采样器模式（`ClampToEdge`，即 binding 2 的 `s_base_color`）。
const LEGACY_WRAP_EXT: u8 = 5;

/// 扩展贴图槽（`ext_flags` 下标顺序 = `EXT_SLOTS`）→ UV 槽位。
const EXT_UV_SLOTS: [usize; 17] = [
    r3e_core::UV_SLOT_TRANSMISSION,
    r3e_core::UV_SLOT_THICKNESS,
    r3e_core::UV_SLOT_ANISOTROPY,
    r3e_core::UV_SLOT_CLEARCOAT,
    r3e_core::UV_SLOT_SPECULAR,
    r3e_core::UV_SLOT_SPECULAR_COLOR,
    r3e_core::UV_SLOT_SHEEN_COLOR,
    r3e_core::UV_SLOT_SHEEN_ROUGHNESS,
    r3e_core::UV_SLOT_IRIDESCENCE,
    r3e_core::UV_SLOT_IRIDESCENCE_THICKNESS,
    r3e_core::UV_SLOT_CLEARCOAT_ROUGHNESS,
    r3e_core::UV_SLOT_CLEARCOAT_NORMAL,
    r3e_core::UV_SLOT_DIFFUSE_TRANSMISSION,
    r3e_core::UV_SLOT_DIFFUSE_TRANSMISSION_COLOR,
    r3e_core::UV_SLOT_RETROREFLECTION,
    r3e_core::UV_SLOT_SCATTER_STRENGTH,
    r3e_core::UV_SLOT_MULTISCATTER_COLOR,
];

/// 贴图环绕模式的 GPU 侧状态：变体是否启用、模式号 uniform、七个补充采样器。
pub(crate) struct WrapState {
    pub(crate) needs_variant: bool,
    /// `u_wrap`：每槽 4 位。只在变体启用时创建。
    pub(crate) buffer: Option<wgpu::Buffer>,
    /// binding 32..=38，顺序 = `shader_variants::wrap_mode_ids()`。
    pub(crate) samplers:
        [wgpu::Sampler; crate::shader_variants::VariantKey::WRAP_SAMPLER_COUNT as usize],
}

impl WrapState {
    /// 建七个补充采样器。参数与 `sampler` / `repeat_sampler` 完全相同，只有
    /// 寻址方式不同 —— 过滤方式属于另一个独立批次（`magFilter/minFilter`）。
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let mut samplers: Vec<wgpu::Sampler> = Vec::with_capacity(7);
        for id in crate::shader_variants::wrap_mode_ids() {
            let (s, t) = wrap_split(id).expect("补充采样器的模式号必须是 2..9 中的七个");
            let address = |axis: WrapAxis| match axis {
                WrapAxis::Repeat => wgpu::AddressMode::Repeat,
                WrapAxis::ClampToEdge => wgpu::AddressMode::ClampToEdge,
                WrapAxis::MirroredRepeat => wgpu::AddressMode::MirrorRepeat,
            };
            samplers.push(device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(&format!("r3e-material-wrap-sampler-{id}")),
                address_mode_u: address(s),
                address_mode_v: address(t),
                // 2D 贴图没有第三轴；沿用法线图那一组的历史取值。
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: ANISOTROPY_CLAMP,
                ..Default::default()
            }));
        }
        Self {
            needs_variant: false,
            buffer: None,
            samplers: samplers.try_into().expect("恰好七个"),
        }
    }

    /// 按材质算出每槽模式号，并在需要时建好 `u_wrap`。
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &MaterialData,
        base_bound: [bool; 5],
        ext_flags: [f32; 17],
    ) {
        let (ids, needs) = resolve(data, base_bound, ext_flags);
        self.buffer = None;
        self.needs_variant = false;
        if !needs {
            return;
        }
        let words = pack_words(&ids);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-material-wrap-ubo"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut bytes = [0u8; 16];
        for (i, w) in words.iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&w.to_ne_bytes());
        }
        queue.write_buffer(&buffer, 0, &bytes);
        self.buffer = Some(buffer);
        self.needs_variant = true;
    }

    /// 变体 bind group 的 31（uniform）与 32..=38（七个采样器）条目。
    pub(crate) fn entries(&self) -> Vec<wgpu::BindGroupEntry<'_>> {
        let Some(buffer) = self.buffer.as_ref() else {
            return Vec::new();
        };
        let mut out = vec![wgpu::BindGroupEntry {
            binding: crate::shader_variants::VariantKey::WRAP_UNIFORM_BINDING,
            resource: buffer.as_entire_binding(),
        }];
        for (binding, sampler) in
            crate::shader_variants::wrap_sampler_bindings().zip(self.samplers.iter())
        {
            out.push(sampler_binding(binding, sampler));
        }
        out
    }
}

/// 每槽 4 位 → 三个 `u32`（22 × 4 = 88 位），第四个字补零凑满 `vec4<u32>`。
fn pack_words(ids: &[u8; UV_SLOT_COUNT]) -> [u32; 4] {
    let mut words = [0u32; 4];
    for (slot, &id) in ids.iter().enumerate() {
        debug_assert!(id <= 9, "模式号必须装进 4 位：{id}");
        words[slot / 8] |= (id as u32) << ((slot % 8) * 4);
    }
    words
}

/// 逐槽位模式号与「要不要变体」的判定（纯函数，不碰 GPU）。
///
/// 返回值第一项：每个槽位恒为 `1..=9` —— 未声明的槽位填各自的历史模式，
/// 着色器的 `switch` 因此不需要「未声明」分支。
fn resolve(
    data: &MaterialData,
    base_bound: [bool; 5],
    ext_flags: [f32; 17],
) -> ([u8; UV_SLOT_COUNT], bool) {
    let mut ids = [0u8; UV_SLOT_COUNT];
    let mut needs = false;
    let mut put = |slot: usize, bound: bool, legacy: u8| {
        let declared = data.wrap_modes[slot];
        let id = if declared == r3e_core::texture_wrap::WRAP_UNDECLARED {
            legacy
        } else {
            declared
        };
        ids[slot] = id;
        needs |= bound && id != legacy;
    };
    put(UV_SLOT_BASE_COLOR, base_bound[0], LEGACY_WRAP_BASE);
    put(UV_SLOT_NORMAL, base_bound[1], LEGACY_WRAP_BASE);
    put(UV_SLOT_METALLIC_ROUGHNESS, base_bound[2], LEGACY_WRAP_BASE);
    put(UV_SLOT_OCCLUSION, base_bound[3], LEGACY_WRAP_BASE);
    put(UV_SLOT_EMISSIVE, base_bound[4], LEGACY_WRAP_BASE);
    for (i, &slot) in EXT_UV_SLOTS.iter().enumerate() {
        put(slot, ext_flags[i] > 0.5, LEGACY_WRAP_EXT);
    }
    (ids, needs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> MaterialData {
        MaterialData::default()
    }

    /// 未声明：基础图落 `Repeat/Repeat`、扩展图落 `Clamp/Clamp`，不要变体。
    #[test]
    fn undeclared_slots_keep_the_legacy_samplers() {
        let (ids, needs) = resolve(&data(), [true; 5], [1.0; 17]);
        assert!(!needs);
        assert_eq!(ids[UV_SLOT_BASE_COLOR], LEGACY_WRAP_BASE);
        assert_eq!(ids[UV_SLOT_EMISSIVE], LEGACY_WRAP_BASE);
        assert_eq!(ids[r3e_core::UV_SLOT_TRANSMISSION], LEGACY_WRAP_EXT);
        assert!(ids.iter().all(|&id| (1..=9).contains(&id)));
    }

    /// 声明与历史相同（基础图写 `REPEAT`）不算；声明得不同才算。
    #[test]
    fn only_a_declared_difference_on_a_bound_slot_triggers_the_variant() {
        // 只有 transmission 挂了图的扩展标志表。
        let ext = |transmission: f32| {
            let mut flags = [0.0; 17];
            flags[0] = transmission;
            flags
        };

        let mut d = data();
        d.wrap_modes[UV_SLOT_BASE_COLOR] = 1; // 显式 REPEAT = 历史，不触发
        assert!(!resolve(&d, [true; 5], ext(0.0)).1);

        d.wrap_modes[UV_SLOT_BASE_COLOR] = 5; // CLAMP_TO_EDGE，与历史的 Repeat 不同
        let (ids, needs) = resolve(&d, [true; 5], ext(0.0));
        assert!(needs);
        assert_eq!(ids[UV_SLOT_BASE_COLOR], 5);

        // 同样的声明落在没挂图的槽位上：画面不会变，不该多建一条变体。
        assert!(!resolve(&d, [false; 5], ext(0.0)).1);

        // 扩展图反过来：历史是 Clamp，声明 CLAMP 不算「不同」，显式 REPEAT 才算。
        let mut e = data();
        e.wrap_modes[r3e_core::UV_SLOT_TRANSMISSION] = 5;
        assert!(!resolve(&e, [false; 5], ext(1.0)).1);
        e.wrap_modes[r3e_core::UV_SLOT_TRANSMISSION] = 1;
        let (ids, needs) = resolve(&e, [false; 5], ext(1.0));
        assert!(needs);
        assert_eq!(ids[r3e_core::UV_SLOT_TRANSMISSION], 1);
    }

    /// 与着色器 `wrap_id` 的取法同构：第 `slot` 槽 = 第 `slot/8` 个字的第 `slot%8` 个 4 位。
    #[test]
    fn pack_words_lays_out_four_bits_per_slot() {
        let mut ids = [0u8; UV_SLOT_COUNT];
        for (i, id) in ids.iter_mut().enumerate() {
            *id = (i as u8 % 9) + 1;
        }
        let words = pack_words(&ids);
        assert_eq!(words[3], 0, "22 个槽只占三个字");
        for (slot, &id) in ids.iter().enumerate() {
            let got = ((words[slot / 8] >> ((slot % 8) * 4)) & 0xF) as u8;
            assert_eq!(got, id, "第 {slot} 槽");
        }
    }
}
