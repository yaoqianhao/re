//! AIR v2 的 morph 权重动画 → 引擎 `MorphClip`。
//!
//! 单独成文件的原因与 `gltf_morph_stats.rs` 同：`air_import.rs` 已贴着 800 行
//! 上限（债务白名单里的存量），而这段是纯搬运 —— 没有 IO、没有校验，只有字段映射，
//! 拆出来两边都更好读。

use r3e_core::{MorphClip, MorphInterp, MorphTrack};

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
/// 运行期 `MorphTrack::sample` 对长度不符的轨道返回 `None`。
pub(crate) fn convert(doc: &AirDoc) -> Vec<MorphClip> {
    doc.morph_animations
        .iter()
        .map(|clip| MorphClip {
            name: clip.name.clone(),
            duration: clip.duration,
            tracks: clip
                .tracks
                .iter()
                .map(|track| MorphTrack {
                    mesh: track.mesh,
                    target: track.target,
                    times: track.times.clone(),
                    weights: track.weights.clone(),
                    interp: interp_of(&track.interpolation),
                    ..Default::default()
                })
                .collect(),
        })
        .collect()
}
