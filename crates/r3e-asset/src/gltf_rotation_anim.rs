//! KHR_animation_pointer → KHR_texture_transform/rotation 轨道解析。
//!
//! 与颜色通道同构：pointer 路径由 `gltf_strict_repair` 编码进 extras，
//! 这里读 SCALAR 弧度关键帧。同时提取材质各贴图槽的**静态** rotation。

/// 通道 extras 里的 pointer 字符串。
fn pointer_from_extras(ch: &gltf::animation::Channel<'_>) -> Option<String> {
    let extra = ch.extras().as_ref()?;
    let value: serde_json::Value = serde_json::from_str(extra.get()).ok()?;
    value
        .get("_r3e_color_pointer")?
        .as_str()
        .map(str::to_string)
}

/// `/materials/N/.../KHR_texture_transform/rotation` → N。
fn material_index(pointer: &str) -> Option<u32> {
    pointer
        .strip_prefix("/materials/")?
        .split('/')
        .next()?
        .parse()
        .ok()
}

/// 扫描所有动画的 pointer 通道，产出 UV 旋转轨道。
pub(super) fn import_rotation_tracks(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
) -> Vec<r3e_core::RotationTrack> {
    let mut tracks = Vec::new();
    for anim in document.animations() {
        for ch in anim.channels() {
            let Some(pointer) = pointer_from_extras(&ch) else {
                continue;
            };
            if !pointer.ends_with("/KHR_texture_transform/rotation") {
                continue;
            }
            let Some(mat) = material_index(&pointer) else {
                continue;
            };
            let sampler = ch.sampler();
            let read = |acc: gltf::Accessor<'_>| -> Vec<f32> {
                let Some(view) = acc.view() else {
                    return Vec::new();
                };
                let Some(buf) = buffers.get(view.buffer().index()) else {
                    return Vec::new();
                };
                if acc.data_type() != gltf::accessor::DataType::F32
                    || acc.dimensions() != gltf::accessor::Dimensions::Scalar
                {
                    return Vec::new();
                }
                let stride = view.stride().unwrap_or(4);
                let base = view.offset() + acc.offset();
                (0..acc.count())
                    .filter_map(|i| {
                        let off = base + i * stride;
                        buf.get(off..off + 4)?
                            .try_into()
                            .ok()
                            .map(f32::from_le_bytes)
                    })
                    .collect()
            };
            let times = read(sampler.input());
            let angles = read(sampler.output());
            if times.is_empty() || times.len() != angles.len() {
                continue;
            }
            let mut keys: Vec<r3e_core::RotationKey> = times
                .into_iter()
                .zip(angles)
                .map(|(time, angle)| r3e_core::RotationKey { time, angle })
                .collect();
            keys.sort_by(|a, b| {
                a.time
                    .partial_cmp(&b.time)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            log::info!(
                "glTF: 材质 UV 旋转动画 material#{mat}：{} 关键帧 / {:.2}s",
                keys.len(),
                keys.last().unwrap().time
            );
            tracks.push(r3e_core::RotationTrack {
                material_index: mat,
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
    fn parse_material_from_pointer() {
        assert_eq!(
            material_index("/materials/2/normalTexture/extensions/KHR_texture_transform/rotation"),
            Some(2)
        );
        assert_eq!(
            material_index("/materials/0/pbrMetallicRoughness/baseColorFactor"),
            Some(0)
        );
    }
}
