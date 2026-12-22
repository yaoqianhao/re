//! AIR v2 的 morph 权重动画 → 引擎 `MorphClip`。
//!
//! 单独成文件的原因与 `gltf_morph_stats.rs` 同：`air_import.rs` 已贴着 800 行
//! 上限（债务白名单里的存量），而这段是纯搬运 —— 没有 IO、没有校验，只有字段映射，
//! 拆出来两边都更好读。
//!
//! AIR 的轨道是**逐 target** 的（`AirMorphTrack` 带 `target` 下标），引擎模型是
//! 「一条通道装全部目标」。转换按 `(mesh, times, interpolation)` 聚合：同一组的
//! 轨道落进同一条 [`MorphChannel`] 的 `values[target]` 行。AIR 没有节点概念，
//! `node` 一律填 [`NO_NODE`]，运行期仍按 `mesh → 节点` 映射写回（P3 才按节点直连）。

use r3e_core::{MorphChannel, MorphClip, MorphInterp, NO_NODE};

use crate::air_import::AirMorphAnimation;
use crate::AirDoc;

/// AIR 的字符串插值 → 引擎枚举。
///
/// AIR 的 `AirMorphTrack` 只有 `interpolation: String`，**没有切线字段**，所以这里
/// 到不了 [`MorphInterp::Cubic`]：写 `"cubicspline"` 的 AIR 会被当成线性读入。
/// 这与 glTF 路径的兜底口径一致 —— 宁可线性，也不许把缺切线的轨道标成 Cubic
/// （标了也只会走线性分支，但会让 `--dump-asset` 的读数骗人）。
fn interp_of(name: &str) -> MorphInterp {
    if name.eq_ignore_ascii_case("step") {
        MorphInterp::Step
    } else {
        MorphInterp::Linear
    }
}

/// 读出全部 morph 片段。AIR 侧的通道长度不做二次校验：`air_import` 保证过结构，
/// 运行期 [`MorphChannel::sample`] 对长度不符的通道整条返回 `None`。
pub(crate) fn convert(doc: &AirDoc) -> Vec<MorphClip> {
    doc.morph_animations.iter().map(convert_clip).collect()
}

fn convert_clip(clip: &AirMorphAnimation) -> MorphClip {
    let mut channels: Vec<MorphChannel> = Vec::new();
    for track in &clip.tracks {
        let interp = interp_of(&track.interpolation);
        // 同一 mesh、同一时间轴、同一插值才共享一条通道：目标之间时间轴不同就必须拆开，
        // 否则采样值会被对齐到别人的关键帧上。
        let index = match channels
            .iter()
            .position(|c| c.mesh == track.mesh && c.times == track.times && c.interp == interp)
        {
            Some(i) => i,
            None => {
                channels.push(MorphChannel {
                    node: NO_NODE,
                    mesh: track.mesh,
                    times: track.times.clone(),
                    values: Vec::new(),
                    in_tangents: Vec::new(),
                    out_tangents: Vec::new(),
                    interp,
                });
                channels.len() - 1
            }
        };
        let channel = &mut channels[index];
        let keys = channel.times.len();
        let target = track.target as usize;
        if channel.values.len() <= target {
            // 缺的 target 补 0 行（与 glTF「缺通道补 0」同口径）。AIR 资产里 target
            // 恒从 0 连续，补行只在手写 / 裁剪过的文档上才会命中。
            channel.values.resize_with(target + 1, || vec![0.0; keys]);
        }
        channel.values[target] = track.weights.clone();
    }
    MorphClip {
        name: clip.name.clone(),
        duration: clip.duration,
        channels,
    }
}
