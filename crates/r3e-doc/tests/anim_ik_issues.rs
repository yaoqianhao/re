//! IK 地面目标必须按脚底口径解读的静态校验契约（M2 F09）。code：`anim.ik.sole_anchor`。
//!
//! 与 `tests/anim_event_issues.rs` 同一立场：负例从「合法场景」出发只破坏一个约束，断言
//! 必须出现指定 code；正向用例确认不误报。`assert_warn` 的首个字符串实参恒为 code，
//! `xtask invariants` 按此扫源码，换写法会让能力清单漂移。
//!
//! 刻意不测「`foot` 路径解析不到」：IK 路径是资产导入期的原始视图，静态层只有场景节点
//! 名，校验它必然误杀；节点存在性由运行期按资产路径解析兜底（见 `refs.rs` 的文档注释）。

use std::sync::Arc;

use r3e_core::anim::AnimInstance;
use r3e_core::anim_ik::{IkChainDecl, IkDecl, DEFAULT_IK_GROUND_OFFSET, IK_SOLE_THICKNESS_MAX};
use r3e_core::{AnimClip, Scene};
use r3e_doc::{Document, Severity};

const CODE: &str = "anim.ik.sole_anchor";

fn clip() -> Arc<AnimClip> {
    Arc::new(AnimClip {
        name: "walk".to_string(),
        duration: 2.0,
        tracks: Vec::new(),
    })
}

/// 一条腿链 + 给定 `ground_offset` 的动画实例。
fn scene_with_offset(ground_offset: f32) -> Scene {
    let mut scene = Scene::new();
    let mut inst = AnimInstance::new("demo/walk", clip());
    inst.ik.set_decl(Some(IkDecl::new(vec![IkChainDecl::new(
        "Armature/hip_l",
        "Armature/knee_l",
        "Armature/foot_l",
    )
    .with_offset(ground_offset)])));
    scene.add_anim_instance(inst);
    scene
}

fn codes(doc: &Document) -> Vec<&'static str> {
    doc.validate().into_iter().map(|i| i.code).collect()
}

fn assert_warn(doc: &Document, code: &str) {
    let found = codes(doc);
    assert!(found.contains(&code), "期望 {code}，实得 {found:?}");
    let warn = doc
        .validate()
        .into_iter()
        .find(|i| i.code == code)
        .expect("应报 anim.ik.sole_anchor");
    assert_eq!(warn.severity, Severity::Warn, "本 code 恒为 Warn");
}

/// 该 code 报出的那条 issue 正文（挑第一条）。
fn message(doc: &Document) -> String {
    doc.validate()
        .into_iter()
        .find(|i| i.code == CODE)
        .map(|i| i.msg)
        .expect("应报 anim.ik.sole_anchor")
}

// ---------- 正向 ----------

/// 缺省（等于 `DEFAULT_IK_EXTRA_OFFSET`）与厘米级微调都是合法写法：不报本 code。
#[test]
fn default_and_small_offsets_are_silent() {
    for offset in [0.0_f32, 0.02, -0.05] {
        let doc = Document::new(scene_with_offset(offset));
        let found = codes(&doc);
        assert!(
            !found.contains(&CODE),
            "ground_offset={offset} 属于厚度之外的微调，不该报本 code，实得 {found:?}"
        );
    }
}

/// 没声明 IK 的实例完全不进这条校验。
#[test]
fn anim_without_ik_is_silent() {
    let mut scene = Scene::new();
    scene.add_anim_instance(AnimInstance::new("demo/walk", clip()));
    let found = codes(&Document::new(scene));
    assert!(!found.contains(&CODE), "未声明 IK 不该报，实得 {found:?}");
}

// ---------- 负向 ----------

/// 精确抵消兜底厚度 = 把目标按回脚踝，等于退回 F09 之前的旧口径：脚会埋进地表。
#[test]
fn swallowing_the_sole_fallback_is_warned() {
    let doc = Document::new(scene_with_offset(-DEFAULT_IK_GROUND_OFFSET));
    assert_warn(&doc, "anim.ik.sole_anchor");
    let msg = message(&doc);
    assert!(
        msg.contains("demo/walk") && msg.contains("第 0 条腿链"),
        "报错应点名到具体实例与链下标，实际：{msg}"
    );
    assert!(
        msg.contains("埋进地表"),
        "报错应说明后果（脚底埋进地表），实际：{msg}"
    );
}

/// 把厚度量级写进微调量：厚度是几何事实，场景侧声明它必然与真实脚掌对不上。
#[test]
fn offset_beyond_sole_scale_is_warned() {
    let doc = Document::new(scene_with_offset(IK_SOLE_THICKNESS_MAX + 0.1));
    assert_warn(&doc, "anim.ik.sole_anchor");
    let msg = message(&doc);
    assert!(
        msg.contains(&format!("{:.1}", IK_SOLE_THICKNESS_MAX + 0.1)),
        "报错应给出实际写入的偏移量，实际：{msg}"
    );
}

/// 负向越界同样拦：`-0.6 m` 会把脚按到地表以下半米。
#[test]
fn negative_offset_beyond_sole_scale_is_warned() {
    let doc = Document::new(scene_with_offset(-(IK_SOLE_THICKNESS_MAX + 0.2)));
    assert_warn(&doc, "anim.ik.sole_anchor");
}
