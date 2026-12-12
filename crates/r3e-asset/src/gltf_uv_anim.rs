//! `KHR_animation_pointer` → `KHR_texture_transform` 的**逐贴图** UV 动画解析。
//!
//! 旧实现（`gltf_rotation_anim`）只认 `rotation`，而且丢掉「是哪张图」——
//! 一条轨道按**材质级**施加，于是同一材质的底色与金属粗糙度被一起转。
//! `AnimationPointerUVs` 正是靠「各转各的」出效果：103 条通道 = 21 个贴图槽 ×
//! {offset, rotation, scale} 减去样例里没动画化的几槽。
//!
//! 三条通道是三条独立 accessor，时间轴可以不同；这里在导入期合成一条
//! [`UvTrack`]：合并三条的时间、逐个时刻求值，**缺值的那一路保留材质静态值**。
//! 运行时只做一次二分，拿到的是「该时刻这一槽完整的 UV 变换」。
//!
//! 静态基线从 `MaterialInfo::slot_uv[slot]` 取 —— 动画化的是 `KHR_texture_transform`
//! 的属性本身（**替换**而非叠加），所以没有对应通道的分量必须显式写回静态值，
//! 否则 `AnimationPointerUVs` 里「只动 offset 的槽」会把静态旋转与缩放抹成恒等。

use gltf::accessor::DataType;
use r3e_core::uv_transform::*;
use r3e_core::{UvKey, UvTrack};

use crate::MaterialInfo;

/// 贴图名 → UV 槽位。
fn slot_of_texture_name(name: &str) -> Option<u8> {
    let slot = match name {
        "baseColorTexture" => UV_SLOT_BASE_COLOR,
        "normalTexture" => UV_SLOT_NORMAL,
        "metallicRoughnessTexture" => UV_SLOT_METALLIC_ROUGHNESS,
        "occlusionTexture" => UV_SLOT_OCCLUSION,
        "emissiveTexture" => UV_SLOT_EMISSIVE,
        "transmissionTexture" => UV_SLOT_TRANSMISSION,
        "thicknessTexture" => UV_SLOT_THICKNESS,
        "clearcoatTexture" => UV_SLOT_CLEARCOAT,
        "specularTexture" => UV_SLOT_SPECULAR,
        "specularColorTexture" => UV_SLOT_SPECULAR_COLOR,
        "sheenColorTexture" => UV_SLOT_SHEEN_COLOR,
        "sheenRoughnessTexture" => UV_SLOT_SHEEN_ROUGHNESS,
        "iridescenceTexture" => UV_SLOT_IRIDESCENCE,
        "iridescenceThicknessTexture" => UV_SLOT_IRIDESCENCE_THICKNESS,
        "anisotropyTexture" => UV_SLOT_ANISOTROPY,
        "clearcoatRoughnessTexture" => UV_SLOT_CLEARCOAT_ROUGHNESS,
        "clearcoatNormalTexture" => UV_SLOT_CLEARCOAT_NORMAL,
        "diffuseTransmissionTexture" => UV_SLOT_DIFFUSE_TRANSMISSION,
        "diffuseTransmissionColorTexture" => UV_SLOT_DIFFUSE_TRANSMISSION_COLOR,
        "retroreflectionTexture" => UV_SLOT_RETROREFLECTION,
        "scatterStrengthTexture" => UV_SLOT_SCATTER_STRENGTH,
        "multiscatterColorTexture" => UV_SLOT_MULTISCATTER_COLOR,
        _ => return None,
    };
    Some(slot as u8)
}

/// pointer 的「贴图段」→ UV 槽位。
///
/// 路径形如 `/materials/3/pbrMetallicRoughness/baseColorTexture/extensions/
/// KHR_texture_transform/offset`，或
/// `/materials/3/extensions/KHR_materials_clearcoat/clearcoatNormalTexture/extensions/
/// KHR_texture_transform/offset`。
///
/// **不能取 `KHR_texture_transform` 的前一段**：`KHR_texture_transform` 挂在该贴图
/// 节点自己的 `extensions` 对象里，前一段永远是字面量 `extensions`（官方样例 103 条
/// 通道全部如此）。直接按路径逐段找认识的贴图名，既不受这段间隔影响，也不会被
/// `KHR_materials_*` 的扩展层次带偏——那些段名一个都不在槽位表里。
///
/// 先要求路径里真的出现 `/KHR_texture_transform/`：否则 `baseColorFactor` 这类
/// **非贴图** pointer 也会被认成贴图槽 0。
fn slot_of_pointer(pointer: &str) -> Option<u8> {
    if !pointer.contains("/KHR_texture_transform/") {
        return None;
    }
    pointer.split('/').find_map(slot_of_texture_name)
}

/// pointer 的 `/materials/N` → N。
fn material_index(pointer: &str) -> Option<u32> {
    pointer
        .strip_prefix("/materials/")?
        .split('/')
        .next()?
        .parse()
        .ok()
}

/// 通道 extras 里的 pointer 字符串。
///
/// `gltf_strict_repair` 在校验失败后把 pointer 抄进 channel 的 extras
/// （`_r3e_color_pointer`），三条 pointer 轨道共用这一处读取。
pub(super) fn pointer_from_extras(ch: &gltf::animation::Channel<'_>) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(ch.extras().as_ref()?.get()).ok()?;
    value
        .get("_r3e_color_pointer")?
        .as_str()
        .map(str::to_string)
}

/// 读 accessor 的原始 f32；`ncomp` 只接受 1（rotation）与 2（offset / scale）。
fn read_vec(acc: gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Vec<Vec<f32>> {
    let Some(view) = acc.view() else {
        return Vec::new();
    };
    let Some(buf) = buffers.get(view.buffer().index()) else {
        return Vec::new();
    };
    if acc.data_type() != DataType::F32 {
        log::warn!("glTF: UV 动画 accessor 非 F32，跳过");
        return Vec::new();
    }
    let n = match acc.dimensions() {
        gltf::accessor::Dimensions::Scalar => 1,
        gltf::accessor::Dimensions::Vec2 => 2,
        other => {
            log::warn!("glTF: UV 动画 accessor 维度不支持（{other:?}），跳过");
            return Vec::new();
        }
    };
    let stride = view.stride().unwrap_or(n * 4);
    let base = view.offset() + acc.offset();
    let mut out = Vec::with_capacity(acc.count());
    for i in 0..acc.count() {
        let off = base + i * stride;
        if off + n * 4 > buf.len() {
            break;
        }
        out.push(
            (0..n)
                .map(|c| {
                    f32::from_le_bytes([
                        buf[off + c * 4],
                        buf[off + c * 4 + 1],
                        buf[off + c * 4 + 2],
                        buf[off + c * 4 + 3],
                    ])
                })
                .collect(),
        );
    }
    out
}

/// 时间轴（`sampler.input`）的 f32 标量列；可见性轨道共用。
pub(super) fn read_scalar_f32(acc: gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Vec<f32> {
    read_vec(acc, buffers)
        .into_iter()
        .filter_map(|v| v.first().copied())
        .collect()
}

/// 单条通道：时间 + 值（offset / scale 是 vec2，rotation 是标量）。
#[derive(Default)]
struct Channel {
    times: Vec<f32>,
    /// vec2 通道。
    vec: Vec<[f32; 2]>,
    /// 标量通道（rotation）。
    scalar: Vec<f32>,
}

impl Channel {
    /// 线性采样；没有该通道时返回 `None`（调用方回落到静态值）。
    fn sample_vec(&self, t: f32) -> Option<[f32; 2]> {
        let (a, b, w) = self.span(t)?;
        Some([
            self.vec[a][0] + (self.vec[b][0] - self.vec[a][0]) * w,
            self.vec[a][1] + (self.vec[b][1] - self.vec[a][1]) * w,
        ])
    }

    fn sample_scalar(&self, t: f32) -> Option<f32> {
        let (a, b, w) = self.span(t)?;
        Some(self.scalar[a] + (self.scalar[b] - self.scalar[a]) * w)
    }

    /// 返回 `(左端点下标, 右端点下标, 区间内参数)`；空通道返回 `None`。
    fn span(&self, t: f32) -> Option<(usize, usize, f32)> {
        if self.times.is_empty() {
            return None;
        }
        let last = self.times.len() - 1;
        if t <= self.times[0] {
            return Some((0, 0, 0.0));
        }
        if t >= self.times[last] {
            return Some((last, last, 0.0));
        }
        for i in 0..last {
            if t >= self.times[i] && t <= self.times[i + 1] {
                let span = self.times[i + 1] - self.times[i];
                let w = if span.abs() < 1e-9 {
                    0.0
                } else {
                    (t - self.times[i]) / span
                };
                return Some((i, i + 1, w));
            }
        }
        Some((last, last, 0.0))
    }
}

/// 一个 (材质, 槽位) 的三条通道。
#[derive(Default)]
struct SlotChannels {
    offset: Channel,
    rotation: Channel,
    scale: Channel,
}

/// 扫描所有动画的 pointer 通道，产出逐槽 UV 动画轨道。
pub(super) fn import_uv_tracks(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    materials: &[MaterialInfo],
) -> Vec<UvTrack> {
    use std::collections::HashMap;
    let mut per_slot: HashMap<(u32, u8), SlotChannels> = HashMap::new();
    let mut skipped = 0usize;

    for anim in document.animations() {
        for ch in anim.channels() {
            let Some(pointer) = pointer_from_extras(&ch) else {
                continue;
            };
            let Some(mat) = material_index(&pointer) else {
                continue;
            };
            let Some(slot) = slot_of_pointer(&pointer) else {
                skipped += 1;
                continue;
            };
            let Some(kind) = pointer.rsplit('/').next() else {
                continue;
            };
            let sampler = ch.sampler();
            let times: Vec<f32> = read_vec(sampler.input(), buffers)
                .into_iter()
                .map(|v| v[0])
                .collect();
            if times.is_empty() {
                continue;
            }
            let raw = read_vec(sampler.output(), buffers);
            if raw.len() != times.len() {
                log::warn!(
                    "glTF: UV 动画 {pointer} 时间 {} 项 / 值 {} 项不匹配，跳过",
                    times.len(),
                    raw.len()
                );
                continue;
            }
            let entry = per_slot.entry((mat, slot)).or_default();
            match kind {
                "offset" => {
                    entry.offset.times = times;
                    entry.offset.vec = raw.iter().map(|v| [v[0], v[1]]).collect();
                }
                "scale" => {
                    entry.scale.times = times;
                    entry.scale.vec = raw.iter().map(|v| [v[0], v[1]]).collect();
                }
                "rotation" => {
                    entry.rotation.times = times;
                    entry.rotation.scalar = raw.iter().map(|v| v[0]).collect();
                }
                other => log::debug!("glTF: UV 动画不认识的字段 `{other}`，跳过"),
            }
        }
    }
    if skipped > 0 {
        log::debug!("glTF: {skipped} 条 pointer 通道没能映射到 UV 槽位");
    }

    let mut tracks: Vec<UvTrack> = Vec::new();
    for ((mat, slot), ch) in per_slot {
        let base = materials
            .get(mat as usize)
            .and_then(|m| m.slot_uv.get(slot as usize))
            .copied()
            .unwrap_or(UvTransform::IDENTITY);
        // 合并三条通道的时间轴：任一通道在这些时刻都要求值，
        // 否则「只动 offset」的槽会在旋转通道的关键帧处跳一下。
        let mut times = ch.offset.times.clone();
        times.extend(ch.rotation.times.iter().copied());
        times.extend(ch.scale.times.iter().copied());
        times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        if times.len() < 2 {
            continue; // 常量通道不参与播放
        }
        let keys: Vec<UvKey> = times
            .iter()
            .map(|t| UvKey {
                time: *t,
                offset: ch.offset.sample_vec(*t).unwrap_or(base.offset),
                rotation: ch.rotation.sample_scalar(*t).unwrap_or(base.rotation),
                scale: ch.scale.sample_vec(*t).unwrap_or(base.scale),
            })
            .collect();
        log::info!(
            "glTF: UV 动画 material#{mat} slot {slot}：{} 关键帧 / {:.2}s",
            keys.len(),
            keys.last().map_or(0.0, |k| k.time)
        );
        tracks.push(UvTrack {
            material_index: mat,
            slot,
            keys,
        });
    }
    tracks.sort_by_key(|t| (t.material_index, t.slot));
    tracks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointers_map_to_slots_by_texture_name() {
        assert_eq!(
            slot_of_pointer("/materials/2/normalTexture/extensions/KHR_texture_transform/rotation"),
            Some(UV_SLOT_NORMAL as u8)
        );
        assert_eq!(
            slot_of_pointer(
                "/materials/0/pbrMetallicRoughness/baseColorTexture/extensions/\
                 KHR_texture_transform/offset"
            ),
            Some(UV_SLOT_BASE_COLOR as u8)
        );
        assert_eq!(
            slot_of_pointer(
                "/materials/1/extensions/KHR_materials_clearcoat/clearcoatNormalTexture/\
                 extensions/KHR_texture_transform/scale"
            ),
            Some(UV_SLOT_CLEARCOAT_NORMAL as u8)
        );
        // 名字互相包含的两张图必须各归各槽：`specularTexture` 不能吃掉
        // `specularColorTexture`（官方样例里两张都动画化了）。
        assert_eq!(
            slot_of_pointer(
                "/materials/61/extensions/KHR_materials_specular/specularTexture/\
                 extensions/KHR_texture_transform/offset"
            ),
            Some(UV_SLOT_SPECULAR as u8)
        );
        assert_eq!(
            slot_of_pointer(
                "/materials/61/extensions/KHR_materials_specular/specularColorTexture/\
                 extensions/KHR_texture_transform/offset"
            ),
            Some(UV_SLOT_SPECULAR_COLOR as u8)
        );
        // 不是贴图槽的 pointer（如 baseColorFactor）返回 None，不能瞎猜成 slot 0。
        assert_eq!(
            slot_of_pointer("/materials/0/pbrMetallicRoughness/baseColorFactor"),
            None
        );
        // 贴图名在、但没挂 `KHR_texture_transform`（只有 `texCoord` 之类）也算非 UV。
        assert_eq!(
            slot_of_pointer("/materials/0/emissiveTexture/texCoord"),
            None
        );
    }

    #[test]
    fn material_index_parses() {
        assert_eq!(
            material_index("/materials/12/emissiveTexture/extensions/KHR_texture_transform/scale"),
            Some(12)
        );
        assert_eq!(material_index("/nodes/0/rotation"), None);
    }
}
