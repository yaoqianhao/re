//! `KHR_animation_pointer` → `KHR_lights_punctual/lights/N/intensity` 的导入。
//!
//! 与 `gltf_visibility_anim` 同属 pointer 通道，但两处关键差别：
//!
//! 1. **寻址是灯定义下标**（`/extensions/KHR_lights_punctual/lights/N/intensity` 里的 `N`），
//!    不是节点下标。一个定义能被多个节点引用，所以这里的 `N` 要到运行时才展开成
//!    多盏场景灯（靠 `LightAsset::light_index`）。
//! 2. **取值是标量**，采样器可以用 `LINEAR`（强度的渐变本来就是连续量）。
//!    `CUBICSPLINE` 的切线装不进「一时刻一值」的 `IntensityKey`，所以按区间加密成
//!    密集关键帧再交给线性采样 —— 与 B5 的节点动画同一口径（那里也是先加密后线性）。
//!
//! 只认**以 `/intensity` 结尾**的路径：`.../lights/N/color` 之类同族属性（颜色也是
//! 三通道动画）不在本轨道里，免得把颜色当强度塞进标量。

use r3e_core::intensity_anim::{IntensityKey, IntensityTrack};

use crate::gltf_uv_anim::{pointer_from_extras, read_scalar_f32};

/// `/extensions/KHR_lights_punctual/lights/N/intensity` → `N`。
fn light_of_intensity_pointer(pointer: &str) -> Option<u32> {
    let rest = pointer.strip_prefix("/extensions/KHR_lights_punctual/lights/")?;
    let index = rest.strip_suffix("/intensity")?;
    index.parse().ok()
}

/// `CUBICSPLINE` 每条原始区间的内插点数（与 `gltf_anim` 的节点动画同值）。
///
/// 加密之后线性采样的误差已经肉眼不可见；再密只是把关键帧表撑大。
const CUBIC_SUBDIV: usize = 4;

/// 把 `CUBICSPLINE` 的三段式输出（入切线、顶点、出切线）加密成等距关键帧。
///
/// 输入 `raw` 已按 `count × 3` 切好；返回 `(times, values)`，长度相同。
/// 区间内部用 Hermite 求值（`glTF` 规范附录的 cubic spline 公式）。
fn densify_cubic(times: &[f32], raw: &[Vec<f32>]) -> (Vec<f32>, Vec<f32>) {
    let n = times.len();
    if raw.len() < n * 3 || n < 2 {
        // 退化：拿顶点值当线性关键帧，不引入切线噪声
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
        let m0 = raw[i * 3 + 2][0] * dt; // 出切线 × 区间长度
        let p1 = raw[(i + 1) * 3 + 1][0];
        let m1 = raw[(i + 1) * 3][0] * dt; // 入切线 × 区间长度
        for step in 0..CUBIC_SUBDIV {
            let w = step as f32 / CUBIC_SUBDIV as f32;
            let w2 = w * w;
            let w3 = w2 * w;
            // Hermite：h00·p0 + h10·m0 + h01·p1 + h11·m1
            let value = (2.0 * w3 - 3.0 * w2 + 1.0) * p0
                + (w3 - 2.0 * w2 + w) * m0
                + (-2.0 * w3 + 3.0 * w2) * p1
                + (w3 - w2) * m1;
            out_times.push(times[i] + dt * w);
            out_values.push(value);
        }
    }
    // 末帧补齐：加密点在每个区间左端点，最后一帧不在其中
    out_times.push(times[n - 1]);
    out_values.push(raw[(n - 1) * 3 + 1][0]);
    (out_times, out_values)
}

/// 扫描所有动画的 `lights/*/intensity` 通道，产出强度轨道。
pub(super) fn import_intensity_tracks(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
) -> Vec<IntensityTrack> {
    // 同一个灯定义可能被多条通道驱动（跨动画）：后写覆盖先写，与规范的
    // 「同一属性只有一条通道」一致；真出现多条也有确定结果。
    let mut per_light: std::collections::BTreeMap<u32, IntensityTrack> =
        std::collections::BTreeMap::new();

    for anim in document.animations() {
        for ch in anim.channels() {
            let Some(pointer) = pointer_from_extras(&ch) else {
                continue;
            };
            let Some(light) = light_of_intensity_pointer(&pointer) else {
                continue;
            };
            let sampler = ch.sampler();
            let times = read_scalar_f32(sampler.input(), buffers);
            let raw: Vec<Vec<f32>> = read_components(sampler.output(), buffers);
            if times.is_empty() || raw.is_empty() {
                log::warn!("glTF: 强度动画 `{pointer}` 时间或值为空，跳过");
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
                // 单关键帧是常量通道，不参与播放（与可见性 / UV 同口径）
                if values.len() != times.len() {
                    log::warn!(
                        "glTF: 强度动画 `{pointer}` 时间 {} 项 / 值 {} 项不匹配，跳过",
                        times.len(),
                        values.len()
                    );
                }
                continue;
            }
            let keys: Vec<IntensityKey> = times
                .iter()
                .zip(values)
                .map(|(time, intensity)| IntensityKey {
                    time: *time,
                    intensity,
                })
                .collect();
            per_light.insert(
                light,
                IntensityTrack {
                    light_index: light,
                    step,
                    keys,
                },
            );
            log::info!(
                "glTF: 灯强度动画 lights#{light}：{} 关键帧 / {:.2}s（{}）",
                per_light[&light].keys.len(),
                per_light[&light].duration(),
                if step { "STEP" } else { "线性" }
            );
        }
    }

    per_light.into_values().collect()
}

/// 读 accessor 的原始 f32 分量组（`Vec3`/`Vec4` 的通道也能读，取第 0 个当强度）。
///
/// 与 `gltf_uv_anim::read_vec` 分开是因为那个只接受 `Scalar` / `Vec2`；强度的
/// `CUBICSPLINE` 输出仍是标量，但坏的导出器偶尔会写成 `Vec3`，这里照收再取首列。
fn read_components(acc: gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Vec<Vec<f32>> {
    let Some(view) = acc.view() else {
        return Vec::new();
    };
    let Some(buf) = buffers.get(view.buffer().index()) else {
        return Vec::new();
    };
    if acc.data_type() != gltf::accessor::DataType::F32 {
        log::warn!(
            "glTF: 强度动画 accessor 非 F32（{:?}），跳过",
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
            log::warn!("glTF: 强度动画 accessor 维度不支持（{other:?}），跳过");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_to_light_index() {
        assert_eq!(
            light_of_intensity_pointer("/extensions/KHR_lights_punctual/lights/3/intensity"),
            Some(3)
        );
        // 同族属性不能被误认成强度
        assert_eq!(
            light_of_intensity_pointer("/extensions/KHR_lights_punctual/lights/3/color"),
            None
        );
        assert_eq!(
            light_of_intensity_pointer("/extensions/KHR_lights_punctual/lights/3/range"),
            None
        );
        assert_eq!(light_of_intensity_pointer("/nodes/0/translation"), None);
        assert_eq!(
            light_of_intensity_pointer("/extensions/KHR_lights_punctual/lights/x/intensity"),
            None
        );
    }

    #[test]
    fn cubic_densify_passes_through_the_vertices() {
        // 两个关键帧 0 → 4，切线都为 0：等距加密后仍应落在 0 与 4 之间，
        // 且首末两帧严格等于顶点值（加密不能把端点挪走）
        let times = vec![0.0, 1.0];
        let raw = vec![
            vec![0.0], // 入切线
            vec![0.0], // 顶点
            vec![0.0], // 出切线
            vec![0.0],
            vec![4.0],
            vec![0.0],
        ];
        let (t, v) = densify_cubic(&times, &raw);
        assert_eq!(t.len(), CUBIC_SUBDIV + 1);
        assert_eq!(v.len(), t.len());
        assert_eq!(v[0], 0.0);
        assert_eq!(*v.last().unwrap(), 4.0);
        assert!(v.windows(2).all(|w| w[1] >= w[0] - 1e-6), "应单调递增");
    }
}
