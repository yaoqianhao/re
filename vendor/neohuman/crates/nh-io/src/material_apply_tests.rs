//! `material_apply` 的落地单测：映射表端点、材质挑选、幂等、宿主解析项。

use serde_json::{json, Value};

use super::{
    apply_material_params, brow_alpha, lip_tint_rgb, skin_roughness_factor, skin_tone_rgb,
    MATERIAL_SCHEMA,
};

fn doc() -> Value {
    json!({
        "asset": { "version": "2.0" },
        "materials": [
            { "name": "M_nh_toufa_long_01", "pbrMetallicRoughness": { "baseColorFactor": [0.18, 0.12, 0.09, 1.0] } },
            { "name": "M_UE4Man_Body", "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 }, "metallicFactor": 0.0 } }
        ]
    })
}

fn params(items: &[(&str, f32)]) -> Vec<(String, f32)> {
    items.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
}

#[test]
fn skin_tone_ramp_endpoints_and_neutral_midpoint() {
    let deep = skin_tone_rgb(0.0);
    assert!((deep[0] - 0.72).abs() < 1e-6 && (deep[1] - 0.58).abs() < 1e-6);
    let mid = skin_tone_rgb(0.5);
    assert_eq!(
        mid,
        [1.0, 1.0, 1.0],
        "0.5 必须是中性白，否则出厂贴图被平白染色"
    );
    let fair = skin_tone_rgb(1.0);
    assert!((fair[1] - 0.90).abs() < 1e-6 && (fair[2] - 0.82).abs() < 1e-6);
    // 越界值应被夹紧而不是外插
    assert_eq!(skin_tone_rgb(-1.0), deep);
    assert_eq!(skin_tone_rgb(3.0), fair);
}

#[test]
fn roughness_and_face_layer_mappings() {
    assert!((skin_roughness_factor(0.0) - 0.25).abs() < 1e-6);
    assert!((skin_roughness_factor(1.0) - 0.95).abs() < 1e-6);
    assert!((skin_roughness_factor(0.5) - 0.60).abs() < 1e-6);
    assert!((brow_alpha(0.0) - 0.35).abs() < 1e-6);
    assert!((brow_alpha(1.0) - 1.0).abs() < 1e-6);
    let lip = lip_tint_rgb(1.0);
    assert!(lip[0] > lip[1] && lip[0] > lip[2], "唇色拉满应偏红");
}

#[test]
fn writes_skin_material_not_first_material() {
    let mut d = doc();
    let rep =
        apply_material_params(&mut d, &params(&[("mat_skin_tone", 0.2)])).expect("应命中皮肤材质");
    assert_eq!(rep.material_index, 1, "必须挑 body/skin 材质，不是第 0 个");
    assert_eq!(rep.material_name, "M_UE4Man_Body");
    // 头发材质不受影响
    assert_eq!(
        d["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"][0],
        0.18
    );
    let f = &d["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"];
    assert!(f.as_array().is_some_and(|a| a.len() == 4));
    assert_eq!(
        d["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"]["index"],
        0
    );
    assert_eq!(rep.written[0].target, "baseColorFactor");
}

#[test]
fn roughness_written_as_pbr_field() {
    let mut d = doc();
    let rep = apply_material_params(&mut d, &params(&[("mat_skin_roughness", 0.5)]))
        .expect("应命中皮肤材质");
    let r = d["materials"][1]["pbrMetallicRoughness"]["roughnessFactor"]
        .as_f64()
        .unwrap();
    assert!((r - 0.60).abs() < 1e-6);
    assert!(rep.touched_pbr());
}

#[test]
fn lip_and_brow_go_to_host_resolved_extras() {
    let mut d = doc();
    let rep = apply_material_params(
        &mut d,
        &params(&[("mat_lip_color", 1.0), ("mat_brow_density", 0.0)]),
    )
    .expect("应命中皮肤材质");
    // 不能污染整脸 baseColorFactor
    assert!(d["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"].is_null());
    assert!(!rep.touched_pbr());
    let ex = &d["materials"][1]["extras"]["neohuman"];
    assert_eq!(ex["schema"], MATERIAL_SCHEMA);
    assert_eq!(ex["resolved"]["lipTint"][0].as_f64().unwrap(), 0.86);
    assert_eq!(ex["resolved"]["browAlpha"].as_f64().unwrap(), 0.35);
    assert_eq!(ex["host_resolved"], json!(["lip_color", "brow_density"]));
    assert_eq!(ex["contract"], "docs/host-material-contract.md");
    // 原始参数值也留档，宿主可复算
    assert_eq!(ex["params"]["lip_color"].as_f64().unwrap(), 1.0);
}

#[test]
fn idempotent_across_repeated_apply() {
    let mut once = doc();
    let mut twice = doc();
    let p = params(&[
        ("mat_skin_tone", 0.73),
        ("mat_skin_roughness", 0.41),
        ("mat_lip_color", 0.62),
        ("mat_brow_density", 0.88),
    ]);
    apply_material_params(&mut once, &p).unwrap();
    apply_material_params(&mut twice, &p).unwrap();
    apply_material_params(&mut twice, &p).unwrap();
    assert_eq!(once, twice, "同一组参数重复落地必须逐字段相同");
}

#[test]
fn missing_material_or_empty_params_returns_none() {
    let mut empty = json!({ "materials": [] });
    assert!(apply_material_params(&mut empty, &params(&[("mat_skin_tone", 0.5)])).is_none());
    let mut d = doc();
    assert!(apply_material_params(&mut d, &[]).is_none());
    // 无 materials 段的文档不应 panic
    let mut no_mats = json!({ "asset": {} });
    assert!(apply_material_params(&mut no_mats, &params(&[("mat_skin_tone", 0.5)])).is_none());
}

#[test]
fn unknown_material_param_is_recorded_not_dropped() {
    let mut d = doc();
    let rep = apply_material_params(&mut d, &params(&[("mat_gloss_boost", 0.25)]))
        .expect("应命中皮肤材质");
    assert_eq!(rep.written[0].target, "extras");
    assert_eq!(
        d["materials"][1]["extras"]["neohuman"]["resolved"]["gloss_boost"]
            .as_f64()
            .unwrap(),
        0.25
    );
}
