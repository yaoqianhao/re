//! KHR_animation_pointer 材质颜色轨道解析。
//!
//! gltf-json 1.4 无法直接表示 pointer 通道（Target.node 必需、Property 仅四值）。
//! `gltf_strict_repair::repair_pointer_targets` 把 pointer 路径编码进通道 extras
//! `_r3e_color_pointer`，这里据此识别并从 sampler 的 accessor 直接读 RGBA 关键帧。

use gltf::accessor::DataType;

/// 从一个动画通道的 extras 里取出 pointer 字符串。
fn pointer_from_extras(ch: &gltf::animation::Channel<'_>) -> Option<String> {
    // gltf 的 extras 是 Option<Box<RawValue>>，先反序列化成 Value 再取字段。
    let extra = ch.extras().as_ref()?;
    let value: serde_json::Value = serde_json::from_str(extra.get()).ok()?;
    value
        .get("_r3e_color_pointer")?
        .as_str()
        .map(|s| s.to_string())
}

/// 解析 `/materials/N/pbrMetallicRoughness/baseColorFactor` 取 N。
fn material_index_from_pointer(pointer: &str) -> Option<u32> {
    let rest = pointer.strip_prefix("/materials/")?;
    let end = rest.find('/').unwrap_or(rest.len());
    rest[..end].parse::<u32>().ok()
}

/// 读 accessor 的原始字节并转 f32；支持 SCALAR/VEC3/VEC4 的 F32。
fn read_f32_accessor(acc: gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Vec<Vec<f32>> {
    let Some(view) = acc.view() else {
        return Vec::new();
    };
    let Some(buf) = buffers.get(view.buffer().index()) else {
        return Vec::new();
    };
    if acc.data_type() != DataType::F32 {
        log::warn!(
            "glTF: 颜色动画 accessor 非 F32（{:?}），跳过",
            acc.data_type()
        );
        return Vec::new();
    }
    let ncomp = match acc.dimensions() {
        gltf::accessor::Dimensions::Scalar => 1,
        gltf::accessor::Dimensions::Vec3 => 3,
        gltf::accessor::Dimensions::Vec4 => 4,
        other => {
            log::warn!("glTF: 颜色动画 accessor 维度不支持（{other:?}），跳过");
            return Vec::new();
        }
    };
    let stride = view.stride().unwrap_or(ncomp * 4);
    let base = view.offset() + acc.offset();
    let mut out = Vec::with_capacity(acc.count());
    for i in 0..acc.count() {
        let off = base + i * stride;
        if off + ncomp * 4 > buf.len() {
            break;
        }
        let mut v = Vec::with_capacity(ncomp);
        for c in 0..ncomp {
            v.push(f32::from_le_bytes([
                buf[off + c * 4],
                buf[off + c * 4 + 1],
                buf[off + c * 4 + 2],
                buf[off + c * 4 + 3],
            ]));
        }
        out.push(v);
    }
    out
}

/// 扫描 document 里所有动画的 pointer 通道，产出材质颜色轨道。
pub(super) fn import_color_tracks(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
) -> Vec<r3e_core::ColorTrack> {
    let mut tracks: Vec<r3e_core::ColorTrack> = Vec::new();
    for anim in document.animations() {
        for ch in anim.channels() {
            let Some(pointer) = pointer_from_extras(&ch) else {
                continue;
            };
            // 只支持 baseColorFactor；其它 pointer（可见性等）暂跳过
            if !pointer.ends_with("/pbrMetallicRoughness/baseColorFactor") {
                log::debug!("glTF: pointer `{pointer}` 暂不支持，跳过");
                continue;
            }
            let Some(mat_idx) = material_index_from_pointer(&pointer) else {
                log::warn!("glTF: 无法解析 pointer 的材质下标 `{pointer}`，跳过");
                continue;
            };
            let sampler = ch.sampler();
            let times = read_f32_accessor(sampler.input(), buffers);
            let colors = read_f32_accessor(sampler.output(), buffers);
            if times.len() != colors.len() || times.is_empty() {
                log::warn!(
                    "glTF: 颜色动画 times/colors 长度不符（{}/{}），跳过",
                    times.len(),
                    colors.len()
                );
                continue;
            }
            let mut keys = Vec::with_capacity(times.len());
            for (t, c) in times.iter().zip(colors.iter()) {
                if c.len() != 4 {
                    continue;
                }
                keys.push(r3e_core::ColorKey {
                    time: t[0],
                    color: [c[0], c[1], c[2], c[3]],
                });
            }
            if keys.is_empty() {
                continue;
            }
            keys.sort_by(|a, b| {
                a.time
                    .partial_cmp(&b.time)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            log::info!(
                "glTF: 材质颜色动画 material#{mat_idx}：{} 关键帧 / {:.2}s",
                keys.len(),
                keys.last().unwrap().time
            );
            tracks.push(r3e_core::ColorTrack {
                material_index: mat_idx,
                keys,
            });
        }
    }
    tracks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_material_index() {
        assert_eq!(
            material_index_from_pointer("/materials/0/pbrMetallicRoughness/baseColorFactor"),
            Some(0)
        );
        assert_eq!(
            material_index_from_pointer("/materials/12/pbrMetallicRoughness/baseColorFactor"),
            Some(12)
        );
        assert_eq!(material_index_from_pointer("/nodes/0/translation"), None);
    }
}
