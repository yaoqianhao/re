//! `KHR_animation_pointer` → `cameras/N/<prop>` 的导入（C-8）。
//!
//! 与 `gltf_intensity_anim` 同构：寻址是 **`cameras[]` 定义下标**，可动属性是六个
//! 投影标量（`yfov` / `znear` / `zfar` / `aspectRatio` / `xmag` / `ymag`）。
//! 采样器处理逐字沿用灯强度那条：STEP 保语义、CUBICSPLINE 加密（切线装不进
//! 「一时刻一值」的关键帧）、单关键帧跳过。
//!
//! 相机位置 / 朝向不在这条通道里——那是节点 TRS 动画的职责。

use r3e_core::camera_anim::{CameraKey, CameraProp, CameraTrack};

use crate::gltf_uv_anim::{pointer_from_extras, read_scalar_f32};

/// `/cameras/N/<prop>` → `(N, prop)`。其余路径（节点 / 材质 / 扩展根）一律 `None`。
fn camera_of_pointer(pointer: &str) -> Option<(u32, CameraProp)> {
    let rest = pointer.strip_prefix("/cameras/")?;
    let (index, prop) = rest.split_once('/')?;
    let index = index.parse().ok()?;
    Some((index, CameraProp::parse(prop)?))
}

/// `CUBICSPLINE` 每条原始区间的内插点数（与 `gltf_intensity_anim` 同值）。
const CUBIC_SUBDIV: usize = 4;

/// 把 `CUBICSPLINE` 的三段式输出加密成等距关键帧（Hermite 区间内插，端点保持）。
///
/// 与 [`crate::gltf_intensity_anim::densify_cubic`] 逐字同构——两条通道的数据形状
/// 完全一样（标量时间轴 × 标量值），唯一差别是值的语义。
fn densify_cubic(times: &[f32], raw: &[Vec<f32>]) -> (Vec<f32>, Vec<f32>) {
    let n = times.len();
    if raw.len() < n * 3 || n < 2 {
        let values: Vec<f32> = (0..n.min(raw.len() / 3))
            .map(|i| raw[i * 3 + 1][0])
            .collect();
        return (times[..values.len()].to_vec(), values);
    }
    let mut out_times = Vec::with_capacity(n * CUBIC_SUBDIV);
    let mut out_values = Vec::with_capacity(n * CUBIC_SUBDIV);
    for i in 0..n - 1 {
        let dt = times[i + 1] - times[i];
        let p0 = raw[i * 3 + 1][0];
        let m0 = raw[i * 3 + 2][0] * dt;
        let p1 = raw[(i + 1) * 3 + 1][0];
        let m1 = raw[(i + 1) * 3][0] * dt;
        for step in 0..CUBIC_SUBDIV {
            let w = step as f32 / CUBIC_SUBDIV as f32;
            let w2 = w * w;
            let w3 = w2 * w;
            let value = (2.0 * w3 - 3.0 * w2 + 1.0) * p0
                + (w3 - 2.0 * w2 + w) * m0
                + (-2.0 * w3 + 3.0 * w2) * p1
                + (w3 - w2) * m1;
            out_times.push(times[i] + dt * w);
            out_values.push(value);
        }
    }
    out_times.push(times[n - 1]);
    out_values.push(raw[(n - 1) * 3 + 1][0]);
    (out_times, out_values)
}

/// 读 accessor 的原始 f32 分量组（与强度那条同款：坏的导出器会把标量写成 Vec3）。
fn read_components(acc: gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Vec<Vec<f32>> {
    let Some(view) = acc.view() else {
        return Vec::new();
    };
    let Some(buf) = buffers.get(view.buffer().index()) else {
        return Vec::new();
    };
    if acc.data_type() != gltf::accessor::DataType::F32 {
        log::warn!(
            "glTF: 相机动画 accessor 非 F32（{:?}），跳过",
            acc.data_type()
        );
        return Vec::new();
    }
    let n = match acc.dimensions() {
        gltf::accessor::Dimensions::Scalar => 1,
        gltf::accessor::Dimensions::Vec2 => 2,
        gltf::accessor::Dimensions::Vec3 => 3,
        gltf::accessor::Dimensions::Vec4 => 4,
        other => {
            log::warn!("glTF: 相机动画 accessor 维度不支持（{other:?}），跳过");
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

/// 扫描所有动画的 `cameras/N/<prop>` 通道，产出相机投影轨道。
///
/// 同一（相机，属性）被多条通道驱动时后写覆盖先写（与强度那条同口径）。
pub(super) fn import_camera_tracks(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
) -> Vec<CameraTrack> {
    // key = (相机定义下标, 属性)；BTreeMap 让输出顺序确定（便于判据与日志比对）
    let mut per_target: std::collections::BTreeMap<(u32, CameraProp), CameraTrack> =
        std::collections::BTreeMap::new();

    for anim in document.animations() {
        for ch in anim.channels() {
            let Some(pointer) = pointer_from_extras(&ch) else {
                continue;
            };
            let Some((camera, prop)) = camera_of_pointer(&pointer) else {
                continue;
            };
            let sampler = ch.sampler();
            let times = read_scalar_f32(sampler.input(), buffers);
            let raw: Vec<Vec<f32>> = read_components(sampler.output(), buffers);
            if times.is_empty() || raw.is_empty() {
                log::warn!("glTF: 相机动画 `{pointer}` 时间或值为空，跳过");
                continue;
            }
            let cubic = sampler.interpolation() == gltf::animation::Interpolation::CubicSpline;
            let step = sampler.interpolation() == gltf::animation::Interpolation::Step;
            let (times, values) = if cubic {
                densify_cubic(&times, &raw)
            } else {
                let values: Vec<f32> = raw.iter().map(|v| v[0]).collect();
                (times.clone(), values)
            };
            if times.len() < 2 || values.len() != times.len() {
                if values.len() != times.len() {
                    log::warn!(
                        "glTF: 相机动画 `{pointer}` 时间 {} 项 / 值 {} 项不匹配，跳过",
                        times.len(),
                        values.len()
                    );
                }
                continue;
            }
            let keys: Vec<CameraKey> = times
                .iter()
                .zip(values)
                .map(|(time, value)| CameraKey { time: *time, value })
                .collect();
            let n_keys = keys.len();
            let duration = keys.last().map_or(0.0, |k| k.time);
            per_target.insert(
                (camera, prop),
                CameraTrack {
                    camera_index: camera,
                    prop,
                    step,
                    keys,
                },
            );
            log::info!(
                "glTF: 相机动画 cameras#{camera}/{prop:?}：{n_keys} 关键帧 / {duration:.2}s（{}）",
                if step { "STEP" } else { "线性" }
            );
        }
    }

    per_target.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_pointer_parses_all_six_props() {
        assert_eq!(
            camera_of_pointer("/cameras/0/yfov"),
            Some((0, CameraProp::YFov))
        );
        assert_eq!(
            camera_of_pointer("/cameras/2/aspectRatio"),
            Some((2, CameraProp::Aspect))
        );
        assert_eq!(
            camera_of_pointer("/cameras/1/xmag"),
            Some((1, CameraProp::XMag))
        );
        assert_eq!(
            camera_of_pointer("/cameras/1/ymag"),
            Some((1, CameraProp::YMag))
        );
        assert_eq!(
            camera_of_pointer("/cameras/3/znear"),
            Some((3, CameraProp::ZNear))
        );
        assert_eq!(
            camera_of_pointer("/cameras/3/zfar"),
            Some((3, CameraProp::ZFar))
        );
        // 不存在的属性、节点侧路径、越界下标一律不认
        assert_eq!(camera_of_pointer("/cameras/0/color"), None);
        assert_eq!(camera_of_pointer("/cameras/x/yfov"), None);
        assert_eq!(camera_of_pointer("/nodes/0/translation"), None);
        assert_eq!(camera_of_pointer("/materials/0/pbrMetallicRoughness"), None);
        assert_eq!(
            camera_of_pointer("/extensions/KHR_lights_punctual/lights/0/intensity"),
            None
        );
    }
}
