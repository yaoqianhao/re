//! B5：逐贴图环绕模式（glTF `samplers[].wrapS/wrapT`）与 B-3 过滤模式的材质侧装配。
//!
//! 从 `material.rs` 拆出（那个文件贴着 800 行门禁）。这里只做四件事：
//! 1. 判定材质要不要走 `WRAP_TEX` 变体；
//! 2. 把 22 个槽位的环绕模式号打包成着色器读的 `u_wrap`（每槽 4 位）；
//! 3. 列出变体 bind group 里 31（uniform）与 32..=38（七个采样器）的条目；
//! 4. **B-3**：按材质算出过滤类（`magFilter/minFilter`），并给每类缓存一组采样器。
//!
//! **零迁移的判定口径**：未声明的槽位沿用各自的历史采样器 —— 基础五图是
//! `Repeat/Repeat`（binding 8）、扩展图是 `ClampToEdge`（binding 2）。只有
//! **已挂图**的槽位显式声明了与历史不同的模式，才切到逐槽采样路径；没挂图的
//! 槽位声明了什么都不会出现在画面上，不值得为它多建一条变体。
//!
//! **为什么过滤模式是材质级而不是逐槽**：材质 bind group 只有两个材质采样器槽
//! （binding 2 / 8）+ 变体的七个补充槽，WebGPU 默认上限 16；逐槽精确需要
//! `22 槽 × 12 组 mag/min × 9 组 wrap` 量级的采样器矩阵，只能改成「每张贴图一个
//! bind group」，那是另一整块工程（`B3_B2_PLAN.md` §5 的 B-3b）。这里取
//! 「base color 优先、否则按槽序第一个已声明的槽」，同一材质出现两个不同的类时
//! 打一条 warn 点名冲突槽，不静默。

use std::collections::HashMap;

use r3e_core::texture_filter::{filter_split, MagFilter, MinFilter};
use r3e_core::texture_wrap::{wrap_split, WrapAxis};
use r3e_core::{
    UV_SLOT_BASE_COLOR, UV_SLOT_COUNT, UV_SLOT_EMISSIVE, UV_SLOT_METALLIC_ROUGHNESS,
    UV_SLOT_NORMAL, UV_SLOT_OCCLUSION,
};

use super::*;

/// 基础五图未声明时的模式号与历史采样器模式（`Repeat/Repeat`，即 binding 8 的
/// `s_uv`）—— 两者恰好相同：规范缺省就是 `REPEAT`，历史路径也是它，fallback
/// 与主路径采样器对象天然对齐，基础槽永远不需要为「未声明」进变体。
pub(crate) const LEGACY_WRAP_BASE: u8 = 1;
/// 扩展贴图未声明时的模式号：**规范缺省 `REPEAT`**（B-4，2026-12-14）。
/// B-4 之前这里取的是下面的 `LEGACY_EXT_SAMPLER`（5 = ClampToEdge），
/// 即「没写 sampler 的扩展贴图按历史采样器来」；规范修正后按规范缺省来。
pub(crate) const LEGACY_WRAP_EXT: u8 = 1;
/// 扩展贴图**历史采样器**的模式（`ClampToEdge`，即 binding 2 的 `s_base_color`）。
///
/// fallback 不再取它，但主路径（非变体）的扩展图采样对象仍然是它 —— 所以
/// needs 判定要与它对齐（判据见 [`resolve`] 的文档）：needs=False 必须蕴含
/// 「每个已挂图的槽位的生效模式 = 主路径采样器的模式」，否则变体关闭时
/// 声明会被主路径采样器静默覆盖。
pub(crate) const LEGACY_EXT_SAMPLER: u8 = 5;

/// 扩展贴图槽（`ext_flags` 下标顺序 = `EXT_SLOTS`）→ UV 槽位。
pub(crate) const EXT_UV_SLOTS: [usize; 17] = [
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

/// 一组过滤参数（`magFilter` + `minFilter`）。
///
/// 不含 wrap：wrap 是逐槽的（`u_wrap` 的 4 位模式号），这里是材质级的过滤类。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct SamplerClass {
    mag: MagFilter,
    min: MinFilter,
}

impl SamplerClass {
    /// 历史参数：`LINEAR` + `LINEAR_MIPMAP_LINEAR`（也是规范缺省）。
    pub(crate) const LEGACY: Self = Self {
        mag: MagFilter::Linear,
        min: MinFilter::LinearMipmapLinear,
    };

    /// 槽位值（`r3e_core::texture_filter` 的编码）→ 过滤类；未声明返回 `None`。
    pub(crate) fn from_slot_value(id: u8) -> Option<Self> {
        filter_split(id).map(|(mag, min)| Self { mag, min })
    }

    /// 放大过滤。
    pub(crate) fn mag_filter(self) -> wgpu::FilterMode {
        match self.mag {
            MagFilter::Nearest => wgpu::FilterMode::Nearest,
            MagFilter::Linear => wgpu::FilterMode::Linear,
        }
    }

    /// 层内（同一 mip）的缩小过滤。
    pub(crate) fn min_filter(self) -> wgpu::FilterMode {
        if self.min.nearest_within() {
            wgpu::FilterMode::Nearest
        } else {
            wgpu::FilterMode::Linear
        }
    }

    /// 层间过滤。只在 `lod_max_clamp > 0` 时有意义。
    pub(crate) fn mipmap_filter(self) -> wgpu::MipmapFilterMode {
        if self.min.nearest_between_mips() {
            wgpu::MipmapFilterMode::Nearest
        } else {
            wgpu::MipmapFilterMode::Linear
        }
    }

    /// LOD 上限。`minFilter` 不含 mipmap 时必须钉在 0 ——
    /// `mipmap_filter` 只决定层间插值，不决定要不要跨层。
    pub(crate) fn lod_max_clamp(self) -> f32 {
        if self.min.uses_mipmaps() {
            f32::MAX
        } else {
            0.0
        }
    }

    /// 各向异性上限。
    ///
    /// WebGPU 校验：`anisotropy_clamp != 1` 时**所有**过滤必须是线性
    /// （`Invalid filter mode for mipmapFilter: Nearest`，R1 抓图时实测）。
    /// 所以只有「三处过滤全线性」的类才吃各向异性，其余一律取 1。
    pub(crate) fn anisotropy_clamp(self) -> u16 {
        let all_linear = self.mag == MagFilter::Linear
            && !self.min.nearest_within()
            && !self.min.nearest_between_mips();
        if all_linear {
            ANISOTROPY_CLAMP
        } else {
            1
        }
    }

    /// 采样器标签后缀：历史类不加后缀，保证改造前后的
    /// `r3e-material-sampler` / `r3e-material-repeat-sampler` 标签逐字不变。
    fn label_suffix(self) -> String {
        if self == Self::LEGACY {
            String::new()
        } else {
            format!("-{:?}-{:?}", self.mag, self.min)
        }
    }
}

/// 一个过滤类对应的一整套采样器：两个材质槽（binding 2 / 8）+ 变体的七个补充槽。
struct SamplerSet {
    clamp: wgpu::Sampler,
    repeat: wgpu::Sampler,
    /// binding 32..=38，顺序 = `shader_variants::wrap_mode_ids()`。
    wrap: [wgpu::Sampler; crate::shader_variants::VariantKey::WRAP_SAMPLER_COUNT as usize],
}

impl SamplerSet {
    fn create(device: &wgpu::Device, class: SamplerClass) -> Self {
        let suffix = class.label_suffix();
        let base = |address: wgpu::AddressMode, w: wgpu::AddressMode, label: String| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(&label),
                address_mode_u: address,
                address_mode_v: address,
                address_mode_w: w,
                mag_filter: class.mag_filter(),
                min_filter: class.min_filter(),
                mipmap_filter: class.mipmap_filter(),
                lod_max_clamp: class.lod_max_clamp(),
                anisotropy_clamp: class.anisotropy_clamp(),
                ..Default::default()
            })
        };
        let clamp = base(
            wgpu::AddressMode::ClampToEdge,
            wgpu::AddressMode::ClampToEdge,
            format!("r3e-material-sampler{suffix}"),
        );
        let repeat = base(
            wgpu::AddressMode::Repeat,
            wgpu::AddressMode::Repeat,
            format!("r3e-material-repeat-sampler{suffix}"),
        );
        let mut wrap: Vec<wgpu::Sampler> = Vec::with_capacity(7);
        for id in crate::shader_variants::wrap_mode_ids() {
            let (s, t) = wrap_split(id).expect("补充采样器的模式号必须是 2..9 中的七个");
            let address = |axis: WrapAxis| match axis {
                WrapAxis::Repeat => wgpu::AddressMode::Repeat,
                WrapAxis::ClampToEdge => wgpu::AddressMode::ClampToEdge,
                WrapAxis::MirroredRepeat => wgpu::AddressMode::MirrorRepeat,
            };
            wrap.push(device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(&format!("r3e-material-wrap-sampler-{id}{suffix}")),
                address_mode_u: address(s),
                address_mode_v: address(t),
                // 2D 贴图没有第三轴；沿用法线图那一组的历史取值。
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: class.mag_filter(),
                min_filter: class.min_filter(),
                mipmap_filter: class.mipmap_filter(),
                lod_max_clamp: class.lod_max_clamp(),
                anisotropy_clamp: class.anisotropy_clamp(),
                ..Default::default()
            }));
        }
        Self {
            clamp,
            repeat,
            wrap: wrap.try_into().expect("恰好七个"),
        }
    }
}

/// 材质级的过滤判定结果（纯值，便于单测）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilterPick {
    /// 本材质要用的过滤类。
    pub(crate) class: SamplerClass,
    /// 决定的槽位（`None` = 没有任何已声明且已挂图的槽，走历史类）。
    pub(crate) slot: Option<usize>,
    /// 与决定槽冲突的其它已声明槽（按槽序）。
    pub(crate) conflicts: Vec<usize>,
}

/// 贴图环绕模式与过滤模式的 GPU 侧状态。
pub(crate) struct WrapState {
    pub(crate) needs_variant: bool,
    /// `u_wrap`：每槽 4 位。只在变体启用时创建。
    pub(crate) buffer: Option<wgpu::Buffer>,
    /// 当前材质的过滤类（binding 2 / 8 与变体的七个补充槽都取这一组）。
    current: SamplerClass,
    /// 逐类缓存。历史类在构造时预建，其余按需创建、按类复用。
    sets: HashMap<SamplerClass, SamplerSet>,
    /// 混合过滤的材质名：warn 只打一次，避免材质热重载时刷屏。
    mixed_warned: std::collections::HashSet<String>,
}

impl WrapState {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let mut sets = HashMap::new();
        sets.insert(
            SamplerClass::LEGACY,
            SamplerSet::create(device, SamplerClass::LEGACY),
        );
        Self {
            needs_variant: false,
            buffer: None,
            current: SamplerClass::LEGACY,
            sets,
            mixed_warned: std::collections::HashSet::new(),
        }
    }

    /// binding 2 的采样器（`ClampToEdge` + 当前过滤类）。
    pub(crate) fn clamp_sampler(&self) -> &wgpu::Sampler {
        &self.sets[&self.current].clamp
    }

    /// binding 8 的采样器（`Repeat` + 当前过滤类）。
    pub(crate) fn repeat_sampler(&self) -> &wgpu::Sampler {
        &self.sets[&self.current].repeat
    }

    /// 按材质算出每槽模式号与过滤类，并在需要时建好 `u_wrap`。
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &MaterialData,
        base_bound: [bool; 5],
        ext_flags: [f32; 17],
    ) {
        let bound = bound_mask(base_bound, ext_flags);
        self.apply_filter(device, data, &bound);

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

    /// 过滤类落地：切当前类、按需建采样器、混合声明披露。
    fn apply_filter(
        &mut self,
        device: &wgpu::Device,
        data: &MaterialData,
        bound: &[bool; UV_SLOT_COUNT],
    ) {
        let pick = resolve_filter(data, bound);
        self.current = pick.class;
        self.sets
            .entry(pick.class)
            .or_insert_with(|| SamplerSet::create(device, pick.class));
        if !pick.conflicts.is_empty() && self.mixed_warned.insert(data.name.clone()) {
            log::warn!(
                "材质 {:?} 的贴图过滤模式不一致：按槽 {} 的 {:?} 采样，槽 {:?} 声明不同（逐槽精确需 B-3b）",
                data.name,
                pick.slot.unwrap_or(0),
                pick.class,
                pick.conflicts
            );
        }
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
        for (binding, sampler) in crate::shader_variants::wrap_sampler_bindings()
            .zip(self.sets[&self.current].wrap.iter())
        {
            out.push(sampler_binding(binding, sampler));
        }
        out
    }
}

/// 「哪些槽位确实挂了图」的掩码（`prepare` 的两个入参合成一张表）。
fn bound_mask(base_bound: [bool; 5], ext_flags: [f32; 17]) -> [bool; UV_SLOT_COUNT] {
    let mut bound = [false; UV_SLOT_COUNT];
    let base = [
        UV_SLOT_BASE_COLOR,
        UV_SLOT_NORMAL,
        UV_SLOT_METALLIC_ROUGHNESS,
        UV_SLOT_OCCLUSION,
        UV_SLOT_EMISSIVE,
    ];
    for (i, &slot) in base.iter().enumerate() {
        bound[slot] = base_bound[i];
    }
    for (i, &slot) in EXT_UV_SLOTS.iter().enumerate() {
        bound[slot] = ext_flags[i] > 0.5;
    }
    bound
}

/// 材质级过滤判定：**base color 优先**，否则按槽序第一个「已挂图且已声明」的槽。
///
/// 只看已挂图的槽：没挂图的槽声明了什么都不会出现在画面上，让它参与裁定
/// 会把一个不可见的槽的 filter 套到可见贴图上。
fn resolve_filter(data: &MaterialData, bound: &[bool; UV_SLOT_COUNT]) -> FilterPick {
    let declared = |slot: usize| -> Option<SamplerClass> {
        if !bound[slot] {
            return None;
        }
        SamplerClass::from_slot_value(data.filter_modes[slot])
    };
    let (class, slot) = match declared(UV_SLOT_BASE_COLOR) {
        Some(class) => (class, Some(UV_SLOT_BASE_COLOR)),
        None => match (0..UV_SLOT_COUNT).find_map(|s| declared(s).map(|c| (c, s))) {
            Some((class, slot)) => (class, Some(slot)),
            None => (SamplerClass::LEGACY, None),
        },
    };
    let conflicts: Vec<usize> = (0..UV_SLOT_COUNT)
        .filter(|&s| Some(s) != slot)
        .filter(|&s| declared(s).is_some_and(|c| c != class))
        .collect();
    FilterPick {
        class,
        slot,
        conflicts,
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
/// 返回值第一项：每个槽位恒为 `1..=9` —— 未声明的槽位填各自的规范缺省
/// （基础五图 `Repeat/Repeat`、扩展图 `Repeat/Repeat`，B-4 起），着色器的
/// `switch` 因此不需要「未声明」分支。
///
/// **needs 的判定口径（B-4 修订）**：`bound && 生效模式 != 该槽历史采样器的模式`。
///
/// - 基础五图的历史采样器是 binding 8（`s_uv` = Repeat），fallback 也是它
///   → 未声明/声明 Repeat 都不触发；声明别的才触发；
/// - 扩展图的历史采样器是 binding 2（`s_base_color` = ClampToEdge），
///   fallback（B-4 起）是 **Repeat** → 未声明/声明 Repeat/声明 Mirror 都触发，
///   只有「已挂图且显式声明 Clamp」不触发 —— 此时主路径采样器恰好就是声明，
///   不进变体也逐字节正确。
///
/// 这条口径保证 needs=False 必然蕴含「主路径语义 = 逐槽语义」：
/// needs=False ⇒ 全部已挂图扩展槽 id=5、基础槽 id=1 ⇒ 主路径
/// （扩展图 Clamp、基础图 Repeat）逐槽相等。
///
/// **过滤模式不参与这里的判定**：filter 是材质级、binding 2/8 本来就存在，
/// 换类只是换绑在那两个槽上的采样器对象，不需要着色器变体。这条性质是
/// `B3_B2_PLAN.md` §2.2 的判据 11。
///
/// `pub(crate)` 只为把 B-4 的判据放进 `renderer/tests.rs`（本文件贴着 800 行
/// 门禁，测试挤不下）；生产代码只有本模块的 `prepare` 调它。
pub(crate) fn resolve(
    data: &MaterialData,
    base_bound: [bool; 5],
    ext_flags: [f32; 17],
) -> ([u8; UV_SLOT_COUNT], bool) {
    let mut ids = [0u8; UV_SLOT_COUNT];
    let mut needs = false;
    let mut put = |slot: usize, bound: bool, legacy: u8, fallback: u8| {
        let declared = data.wrap_modes[slot];
        let id = if declared == r3e_core::texture_wrap::WRAP_UNDECLARED {
            fallback
        } else {
            declared
        };
        ids[slot] = id;
        needs |= bound && id != legacy;
    };
    put(
        UV_SLOT_BASE_COLOR,
        base_bound[0],
        LEGACY_WRAP_BASE,
        LEGACY_WRAP_BASE,
    );
    put(
        UV_SLOT_NORMAL,
        base_bound[1],
        LEGACY_WRAP_BASE,
        LEGACY_WRAP_BASE,
    );
    put(
        UV_SLOT_METALLIC_ROUGHNESS,
        base_bound[2],
        LEGACY_WRAP_BASE,
        LEGACY_WRAP_BASE,
    );
    put(
        UV_SLOT_OCCLUSION,
        base_bound[3],
        LEGACY_WRAP_BASE,
        LEGACY_WRAP_BASE,
    );
    put(
        UV_SLOT_EMISSIVE,
        base_bound[4],
        LEGACY_WRAP_BASE,
        LEGACY_WRAP_BASE,
    );
    for (i, &slot) in EXT_UV_SLOTS.iter().enumerate() {
        put(
            slot,
            ext_flags[i] > 0.5,
            LEGACY_EXT_SAMPLER,
            LEGACY_WRAP_EXT,
        );
    }
    (ids, needs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_core::texture_filter::{filter_id, FILTER_DEFAULT, FILTER_UNDECLARED};

    fn data() -> MaterialData {
        MaterialData::default()
    }

    fn bound_all() -> [bool; UV_SLOT_COUNT] {
        [true; UV_SLOT_COUNT]
    }

    /// 未声明：基础图落 `Repeat/Repeat`、扩展图落 `Repeat/Repeat`（B-4：规范缺省），
    /// 扩展槽触发变体（主路径采样器是 Clamp，必须由 `sample_wrap` 的 case 1 接管）。
    /// B-4 的 7 条判据在 `renderer/tests.rs::b4_spec_default_wrap`（本文件贴门禁）。
    #[test]
    fn undeclared_slots_default_to_spec_repeat() {
        let (ids, _needs) = resolve(&data(), [true; 5], [1.0; 17]);
        assert!(ids[UV_SLOT_BASE_COLOR] == LEGACY_WRAP_BASE);
        assert_eq!(ids[r3e_core::UV_SLOT_TRANSMISSION], LEGACY_WRAP_EXT);
        assert_eq!(
            wrap_split(ids[r3e_core::UV_SLOT_TRANSMISSION]),
            Some((WrapAxis::Repeat, WrapAxis::Repeat)),
            "未声明扩展槽的 fallback 必须是规范缺省 REPEAT"
        );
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

        // 扩展图：历史采样器是 Clamp（B-4 起 fallback 是 Repeat）。
        // 显式 CLAMP = 主路径采样器 → 不触发；显式 REPEAT / 未声明 → 触发。
        let mut e = data();
        e.wrap_modes[r3e_core::UV_SLOT_TRANSMISSION] = 5;
        assert!(!resolve(&e, [false; 5], ext(1.0)).1);
        e.wrap_modes[r3e_core::UV_SLOT_TRANSMISSION] = 1;
        let (ids, needs) = resolve(&e, [false; 5], ext(1.0));
        assert!(needs);
        assert_eq!(ids[r3e_core::UV_SLOT_TRANSMISSION], 1);
        let (ids, needs) = resolve(&data(), [false; 5], ext(1.0));
        assert!(needs, "未声明扩展槽走规范缺省 Repeat，必须进变体");
        assert_eq!(ids[r3e_core::UV_SLOT_TRANSMISSION], LEGACY_WRAP_EXT);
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

    /// 判据 7：类取自 base color 的声明，与其它槽无关。
    #[test]
    fn sampler_class_follows_declared_base_color() {
        let mut d = data();
        d.filter_modes[UV_SLOT_BASE_COLOR] = filter_id(MagFilter::Nearest, MinFilter::Nearest);
        d.filter_modes[UV_SLOT_OCCLUSION] = FILTER_DEFAULT;
        let pick = resolve_filter(&d, &[true; UV_SLOT_COUNT]);
        assert_eq!(
            pick.class,
            SamplerClass {
                mag: MagFilter::Nearest,
                min: MinFilter::Nearest
            }
        );
        assert_eq!(pick.slot, Some(UV_SLOT_BASE_COLOR));
        assert_eq!(pick.conflicts, vec![UV_SLOT_OCCLUSION]);
    }

    /// 判据 8：混合声明取 base color 的类并把冲突槽报出来（供 warn 点名）。
    #[test]
    fn mixed_slot_filters_are_reported_and_base_color_wins() {
        let mut d = data();
        d.filter_modes[UV_SLOT_BASE_COLOR] = FILTER_UNDECLARED;
        d.filter_modes[UV_SLOT_OCCLUSION] =
            filter_id(MagFilter::Nearest, MinFilter::LinearMipmapLinear);
        d.filter_modes[UV_SLOT_EMISSIVE] = filter_id(MagFilter::Linear, MinFilter::Linear);
        let pick = resolve_filter(&d, &[true; UV_SLOT_COUNT]);
        // base color 未声明 → 按槽序第一个已声明已挂图的槽（occlusion）。
        assert_eq!(pick.slot, Some(UV_SLOT_OCCLUSION));
        assert_eq!(pick.class.mag, MagFilter::Nearest);
        assert_eq!(pick.conflicts, vec![UV_SLOT_EMISSIVE]);
    }

    /// 判据 9：未声明或声明等于历史参数 → 历史类，且不因 filter 启用 wrap 变体。
    #[test]
    fn undeclared_or_default_filter_stays_legacy() {
        let d = data();
        let pick = resolve_filter(&d, &bound_all());
        assert_eq!(pick.class, SamplerClass::LEGACY);
        assert_eq!(pick.slot, None);
        assert!(pick.conflicts.is_empty());

        let mut same = data();
        same.filter_modes[UV_SLOT_BASE_COLOR] = FILTER_DEFAULT;
        let pick = resolve_filter(&same, &bound_all());
        assert_eq!(
            pick.class,
            SamplerClass::LEGACY,
            "写了缺省 = 历史参数，不换采样器"
        );

        // 没挂图的槽声明什么都不算：不能把不可见的槽的 filter 套到画面上。
        let mut unbound = data();
        unbound.filter_modes[UV_SLOT_OCCLUSION] = filter_id(MagFilter::Nearest, MinFilter::Nearest);
        let mut bound = bound_all();
        bound[UV_SLOT_OCCLUSION] = false;
        assert_eq!(resolve_filter(&unbound, &bound).class, SamplerClass::LEGACY);
    }

    /// 判据 10：6 种 min × 2 种 mag 的采样器描述逐行等于规范语义表。
    #[test]
    fn sampler_descriptor_table_matches_gltf_semantics() {
        use wgpu::{FilterMode, MipmapFilterMode};
        // (min, 层内过滤, 层间过滤, lod 上限)
        let table = [
            (
                MinFilter::Nearest,
                FilterMode::Nearest,
                MipmapFilterMode::Nearest,
                0.0,
            ),
            (
                MinFilter::Linear,
                FilterMode::Linear,
                MipmapFilterMode::Nearest,
                0.0,
            ),
            (
                MinFilter::NearestMipmapNearest,
                FilterMode::Nearest,
                MipmapFilterMode::Nearest,
                f32::MAX,
            ),
            (
                MinFilter::LinearMipmapNearest,
                FilterMode::Linear,
                MipmapFilterMode::Nearest,
                f32::MAX,
            ),
            (
                MinFilter::NearestMipmapLinear,
                FilterMode::Nearest,
                MipmapFilterMode::Linear,
                f32::MAX,
            ),
            (
                MinFilter::LinearMipmapLinear,
                FilterMode::Linear,
                MipmapFilterMode::Linear,
                f32::MAX,
            ),
        ];
        for mag in [MagFilter::Nearest, MagFilter::Linear] {
            let want_mag = match mag {
                MagFilter::Nearest => FilterMode::Nearest,
                MagFilter::Linear => FilterMode::Linear,
            };
            for (min, min_filter, mipmap, lod) in table {
                let class = SamplerClass { mag, min };
                assert_eq!(class.mag_filter(), want_mag, "{mag:?}/{min:?} 的放大过滤");
                assert_eq!(class.min_filter(), min_filter, "{min:?} 的层内过滤");
                assert_eq!(class.mipmap_filter(), mipmap, "{min:?} 的层间过滤");
                assert_eq!(class.lod_max_clamp(), lod, "{min:?} 的 LOD 上限");
            }
        }
    }

    /// 判据 11：只有 filter 声明（wrap 全缺省、且没挂扩展贴图）的材质不启用
    /// `WRAP_TEX` 变体 —— 换类只是换 binding 2/8 的采样器对象，管线不重编译。
    #[test]
    fn filter_alone_does_not_enable_the_wrap_variant() {
        let mut d = data();
        d.filter_modes[UV_SLOT_BASE_COLOR] = filter_id(MagFilter::Nearest, MinFilter::Linear);
        // B-4 之后「未声明扩展槽」会触发变体（fallback=Repeat ≠ 主路径 Clamp），
        // 所以这条判据的材质只挂基础五图 —— filter 变化本身仍然不该触发变体。
        let (ids, needs) = resolve(&d, [true; 5], [0.0; 17]);
        assert!(!needs, "filter 不该触发逐槽 wrap 变体");
        assert_eq!(ids[UV_SLOT_BASE_COLOR], LEGACY_WRAP_BASE);
        assert_ne!(
            resolve_filter(&d, &bound_all()).class,
            SamplerClass::LEGACY,
            "但过滤类必须真的换了，否则这条判据是空转"
        );
    }

    /// 判据 10b：任一处过滤是最近邻时各向异性必须降到 1 ——
    /// WebGPU 在 `anisotropy_clamp != 1` 时要求全部线性，否则
    /// `create_sampler` 直接校验失败（R1 抓图实测踩过）。
    #[test]
    fn anisotropy_drops_to_one_when_any_filter_is_nearest() {
        assert_eq!(SamplerClass::LEGACY.anisotropy_clamp(), ANISOTROPY_CLAMP);
        let cases = [
            (MagFilter::Nearest, MinFilter::LinearMipmapLinear),
            (MagFilter::Linear, MinFilter::LinearMipmapNearest),
            (MagFilter::Linear, MinFilter::Nearest),
            (MagFilter::Linear, MinFilter::Linear),
        ];
        for (mag, min) in cases {
            let class = SamplerClass { mag, min };
            assert_eq!(class.anisotropy_clamp(), 1, "{mag:?}/{min:?} 必须降到 1");
        }
    }

    /// 判据 12：历史类是改造前的参数（`Linear` / `Linear` / `Linear` / 不钳 LOD）。
    #[test]
    fn legacy_sampler_descriptor_is_unchanged() {
        use wgpu::{FilterMode, MipmapFilterMode};
        let class = SamplerClass::LEGACY;
        assert_eq!(class.mag_filter(), FilterMode::Linear);
        assert_eq!(class.min_filter(), FilterMode::Linear);
        assert_eq!(class.mipmap_filter(), MipmapFilterMode::Linear);
        assert_eq!(class.lod_max_clamp(), f32::MAX);
        assert_eq!(class.label_suffix(), "", "历史采样器的 label 必须逐字不变");
        assert_eq!(SamplerClass::from_slot_value(FILTER_UNDECLARED), None);
        assert_eq!(SamplerClass::from_slot_value(13), None);
    }
}
