//! 逐贴图 UV 动画的**运行期 + 渲染侧**契约（B5 后半）。
//!
//! 导入侧把 `KHR_animation_pointer` 合成 `UvTrack` 之后，这条链还有三个独立环节，
//! 任一环节单边改动都会静默失效（画面「动了但动错了」或「不动」）。
//!
//! **Scene 覆盖表**：`update_animations` 每帧聚出 `(资产, 材质) → [(槽, 关键帧)]`。
//! 清除必须**无条件**——实例删光之后上一帧的覆盖若留在表里，渲染侧永远读得到
//! 「最后一条实例的最后一帧」，槽位再也回不到静态值。
//!
//! **热写落点**：动画只能改 `tex_uv` 里那 32 字节（head `[offset.xy, rotation, 1]`
//! 加 tail `[scale.xy, _, _]`）。不重建 buffer、不涨 uniform；偏移对不上就是往
//! channels / triggers 里写字，而它们正挨在 `tex_uv` 前面。
//!
//! **退场还原**：轨道消失时槽要写回建材质时抓的静态值，否则冻在最后一帧。
//!
//! 前两条能在这里跑真逻辑；第三条依赖 wgpu 设备，只能锚在源码上（本仓惯例）。

use r3e_core::anim::UvAnimInstance;
use r3e_core::{Scene, UvKey, UvTrack, UV_SLOT_BASE_COLOR, UV_SLOT_NORMAL};
use r3e_render::MaterialUniform;
use std::sync::Arc;

const MATERIAL_RS: &str = include_str!("../src/renderer/material.rs");
const SHADER: &str = include_str!("../src/shader.wgsl");

fn track(slot: u8, keys: &[(f32, f32)]) -> UvTrack {
    UvTrack {
        material_index: 0,
        slot,
        keys: keys
            .iter()
            .map(|(time, x)| UvKey {
                time: *time,
                offset: [*x, 0.0],
                rotation: 0.0,
                scale: [1.0, 1.0],
            })
            .collect(),
    }
}

fn instance(name: &str, track: UvTrack) -> UvAnimInstance {
    let material_index = track.material_index;
    UvAnimInstance {
        name: name.to_string(),
        track: Arc::new(track),
        asset: r3e_core::AssetId(7),
        material_index,
        time: 0.0,
        speed: 1.0,
        looping: true,
        playing: true,
    }
}

#[test]
fn scene_collects_one_override_per_animated_slot() {
    // 同一材质两槽同时动：覆盖表的值必须是**两条**，不是互相顶掉的一条 ——
    // 这正是 `AnimationPointerUVs` 的常态（底色与金属粗糙度各转各的）。
    let mut scene = Scene::new();
    scene.uv_anims.push(instance(
        "a",
        track(UV_SLOT_BASE_COLOR as u8, &[(0.0, 0.0), (2.0, 1.0)]),
    ));
    scene.uv_anims.push(instance(
        "b",
        track(UV_SLOT_NORMAL as u8, &[(0.0, 0.0), (2.0, 2.0)]),
    ));

    scene.update_animations(1.0);

    let got = scene
        .material_uv_overrides
        .get(&(r3e_core::AssetId(7), 0))
        .expect("(资产, 材质) 应有覆盖");
    assert_eq!(got.len(), 2, "两槽各一条：{got:?}");
    let by_slot: std::collections::BTreeMap<u8, f32> =
        got.iter().map(|(s, k)| (*s, k.offset[0])).collect();
    assert!((by_slot[&(UV_SLOT_BASE_COLOR as u8)] - 0.5).abs() < 1e-5);
    assert!((by_slot[&(UV_SLOT_NORMAL as u8)] - 1.0).abs() < 1e-5);
}

#[test]
fn overrides_clear_when_the_last_instance_is_removed() {
    // 实例删光之后覆盖表必须**空**：留着的话渲染侧会一直读到旧值，
    // 槽位永远回不到静态变换（比不动还难查）。
    let mut scene = Scene::new();
    scene.uv_anims.push(instance(
        "a",
        track(UV_SLOT_BASE_COLOR as u8, &[(0.0, 0.0), (2.0, 1.0)]),
    ));
    scene.update_animations(0.5);
    assert!(!scene.material_uv_overrides.is_empty());

    scene.uv_anims.clear();
    scene.update_animations(0.5);
    assert!(
        scene.material_uv_overrides.is_empty(),
        "没有实例了，覆盖表必须清空：{:?}",
        scene.material_uv_overrides
    );
}

#[test]
fn override_tracks_the_sampled_time_and_loops() {
    let mut scene = Scene::new();
    scene.uv_anims.push(instance(
        "a",
        track(UV_SLOT_BASE_COLOR as u8, &[(0.0, 0.0), (2.0, 1.0)]),
    ));

    scene.update_animations(0.5);
    let x = |s: &Scene| {
        s.material_uv_overrides[&(r3e_core::AssetId(7), 0)][0]
            .1
            .offset[0]
    };
    assert!((x(&scene) - 0.25).abs() < 1e-5);

    scene.update_animations(0.5);
    assert!((x(&scene) - 0.5).abs() < 1e-5);

    // 循环：越过 2 秒回到起点一侧，而不是停在末值。
    scene.update_animations(1.5);
    assert!((x(&scene) - 0.25).abs() < 1e-5, "2.5s 应回卷到 0.5s 处");
}

#[test]
fn hot_write_lands_on_the_tex_uv_region() {
    // `write_uv_slot` 用固定字节偏移热写，偏移必须与 uniform 里 `tex_uv` 的真位置一致。
    // 这里用「布局算术 + 源码锚点」两头夹：布局算出来是 608 / 每槽 32 字节，
    // 源码里也必须真的按这两个数写，否则就是往 channels / triggers 里写字。
    let offset = std::mem::offset_of!(MaterialUniform, tex_uv);
    assert_eq!(offset, 608);
    let slot_bytes = 2 * std::mem::size_of::<[f32; 4]>();
    assert_eq!(slot_bytes, 32);
    assert_eq!(
        offset + r3e_core::UV_SLOT_COUNT * slot_bytes,
        std::mem::size_of::<MaterialUniform>(),
        "tex_uv 必须是 uniform 的最后一段，末尾不留空洞"
    );

    // 2026-12-13：偏移改成由 `offset_of!` 派生，不再硬编码数字 ——
    // 硬编码的 592 在 `surface_scale` 插入后会让热写整体错 16 字节。
    assert!(
        MATERIAL_RS.contains(
            "const TEX_UV_OFFSET: u64 = std::mem::offset_of!(MaterialUniform, tex_uv) as u64;"
        ),
        "热写偏移必须由 `offset_of!(MaterialUniform, tex_uv)` 派生，不许写死数字"
    );
    assert!(
        MATERIAL_RS.contains("const TEX_UV_SLOT_BYTES: u64 = 32;"),
        "每槽两个 vec4"
    );
    assert!(
        MATERIAL_RS.contains("TEX_UV_OFFSET + slot as u64 * TEX_UV_SLOT_BYTES"),
        "偏移必须按槽号线性推进，写死常量会串槽"
    );
}

#[test]
fn hot_write_uses_the_same_slot_layout_as_static_packing() {
    // 静态打包（`with_slot_uv`）与运行期热写（`write_uv_slot`）必须是**同一套**
    // 字段顺序，否则动画化之后该槽的 offset / rotation / scale 会互换。
    let mut slots = [r3e_core::UvTransform::IDENTITY; r3e_core::UV_SLOT_COUNT];
    slots[UV_SLOT_BASE_COLOR] = r3e_core::UvTransform {
        offset: [0.25, 0.5],
        rotation: 0.75,
        scale: [1.5, 1.5],
    };
    let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false).with_slot_uv(&slots);
    let i = 2 * UV_SLOT_BASE_COLOR;
    assert_eq!(uniform.tex_uv[i], [0.25, 0.5, 0.75, 1.0]);
    assert_eq!(uniform.tex_uv[i + 1], [1.5, 1.5, 0.0, 0.0]);

    // 运行期那一侧的四个分量来源必须逐字对上（head: offset.xy / rotation / 1.0，
    // tail: scale.xy / 0 / 0）。
    assert!(
        MATERIAL_RS.contains("[key.offset[0], key.offset[1], key.rotation, 1.0],"),
        "head 的字段顺序必须与 `with_slot_uv` 相同"
    );
    assert!(
        MATERIAL_RS.contains("[key.scale[0], key.scale[1], 0.0, 0.0],"),
        "tail 的字段顺序必须与 `with_slot_uv` 相同"
    );
    // 第四分量强制 1：动画一旦动到某槽，这个槽就必须参与 `slot_uv` 采样。
    // 静态恒等槽的挂载位是 0，动画若照抄 0 就等于什么都没写。
    assert!(
        SHADER.contains("if head.w < 0.5 {"),
        "shader 用 head.w 当挂载位"
    );
}

#[test]
fn animated_slots_are_restored_to_static_when_the_track_goes_away() {
    // 退场还原：轨道消失（实例删除 / 资产替换）后槽必须写回建材质时抓的静态值。
    // 这一步只能在源码上锚：真跑需要 wgpu 设备。
    assert!(
        MATERIAL_RS.contains("uv_static"),
        "必须有静态值快照，否则退场后槽冻在最后一帧"
    );
    assert!(
        MATERIAL_RS.contains("Self::write_uv_slot(queue, buffer, *slot, *head, *tail);"),
        "未被覆盖到的已动画槽要写回静态值"
    );
    // 「资产材质恒返回 Some」：空表是退场信号，返回 None 就永远触发不了还原。
    assert!(
        MATERIAL_RS.contains(".cloned()\n                    .unwrap_or_default(),"),
        "资产材质必须返回 Some(空表) 而不是 None"
    );
}
