//! L3 特性覆盖验证：PBR 扩展开/关的 A/B 差异检测。
//!
//! 截图由 `assets/regression/l3/` 下的场景生成（见归档文档的产图步骤）。
//! 每个扩展用单独放大的球体场景，避免多球同屏时差异被稀释。
//! 测试只做像素比对：若某扩展开启后与 base 无差异，说明该扩展未真正生效。
//!
//! 与 `morph_deform.rs` 同一口径：设 `R3E_VISUAL_REGRESSION=1` 才跑。

use r3e_asset::visual_regression::{compare_png, RgbaFrame, Tolerance};
use std::path::Path;

fn l3_path(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/regression/l3")
        .join(name)
}

/// 体验证：开启某扩展后，画面必须有可见差异（否则等于没接上）。
fn assert_extension_changes_image_with_base(variant: &str, base_name: &str) {
    let base = l3_path(&format!("{base_name}.png"));
    let candidate = l3_path(&format!("{variant}.png"));
    if !base.exists() || !candidate.exists() {
        eprintln!("L3 截图缺失（{variant}），跳过；先运行产图步骤");
        return;
    }
    let diff = compare_png(&base, &candidate, Tolerance::exact())
        .unwrap_or_else(|e| panic!("{variant} 与 base 无法比对: {e}"));
    assert!(
        diff.bad_ratio > 0.0001,
        "{variant} 开启后与 base 无可见差异（bad_ratio={}），扩展可能未生效",
        diff.bad_ratio
    );
    eprintln!(
        "L3 {variant}: bad_ratio={:.6}, max_delta={}, bbox={:?}",
        diff.bad_ratio, diff.max_delta, diff.bbox
    );
}

fn assert_extension_changes_image(variant: &str) {
    assert_extension_changes_image_with_base(variant, "base");
}

#[test]
fn l3_clearcoat_ab() {
    if std::env::var("R3E_VISUAL_REGRESSION").as_deref() != Ok("1") {
        return;
    }
    assert_extension_changes_image("clearcoat");
}

#[test]
fn l3_anisotropy_ab() {
    if std::env::var("R3E_VISUAL_REGRESSION").as_deref() != Ok("1") {
        return;
    }
    assert_extension_changes_image("anisotropy");
}

#[test]
fn l3_transmission_ab() {
    if std::env::var("R3E_VISUAL_REGRESSION").as_deref() != Ok("1") {
        return;
    }
    assert_extension_changes_image("transmission");
}

#[test]
fn l3_sheen_ab() {
    if std::env::var("R3E_VISUAL_REGRESSION").as_deref() != Ok("1") {
        return;
    }
    assert_extension_changes_image("sheen");
}

#[test]
fn l3_base_frame_is_rendered() {
    if std::env::var("R3E_VISUAL_REGRESSION").as_deref() != Ok("1") {
        return;
    }
    let p = l3_path("base.png");
    if !p.exists() {
        return;
    }
    let frame = RgbaFrame::load_png(&p).expect("base.png 应可解码");
    assert_eq!((frame.width, frame.height), (800, 450));
}

#[test]
fn l3_emissive_strength_ab() {
    if std::env::var("R3E_VISUAL_REGRESSION").as_deref() != Ok("1") {
        return;
    }
    assert_extension_changes_image_with_base("emissive_strength", "base_emissive");
}

#[test]
fn l3_anisotropy_rotation_ab() {
    if std::env::var("R3E_VISUAL_REGRESSION").as_deref() != Ok("1") {
        return;
    }
    assert_extension_changes_image("anisotropy_rotation");
}

#[test]
fn l3_specular_ab() {
    if std::env::var("R3E_VISUAL_REGRESSION").as_deref() != Ok("1") {
        return;
    }
    assert_extension_changes_image("specular");
}

#[test]
fn l3_iridescence_ab() {
    if std::env::var("R3E_VISUAL_REGRESSION").as_deref() != Ok("1") {
        return;
    }
    assert_extension_changes_image("iridescence");
}
