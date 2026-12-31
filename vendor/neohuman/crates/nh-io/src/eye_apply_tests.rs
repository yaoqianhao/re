use super::*;

fn spec() -> EyeTintSpec {
    EyeTintSpec {
        iris: [0.8, 0.1, 0.1],
        pupil: [0.05, 0.02, 0.02],
        sclera: [0.95, 0.9, 0.9],
        pupil_mix: 0.6,
        sclera_mix: 0.0,
        pupil_follow: false,
        weave: nh_customize::IrisWeave::Radial,
        weave_strength: 0.55,
        form: nh_customize::PupilForm::Slit,
        pupil_scale: 1.2,
        highlight: 0.0,
        slots: vec![
            EyeSlotTarget {
                material: 0,
                role: EyeSlotRole::Iris,
            },
            EyeSlotTarget {
                material: 1,
                role: EyeSlotRole::Pupil,
            },
            EyeSlotTarget {
                material: 2,
                role: EyeSlotRole::Sclera,
            },
        ],
    }
}

fn doc() -> Value {
    serde_json::json!({
        "materials": [
            { "name": "lambert20" },
            { "name": "lambert23" },
            { "name": "lambert24" },
        ]
    })
}

#[test]
fn iris_gets_a_multiply_factor_and_pupil_gets_a_replace_factor() {
    let mut json = doc();
    let report = apply_eye_tint(&mut json, &spec());
    assert_eq!(report.slots.len(), 2, "眼白没开染色就不该被写：{report:?}");
    assert_eq!(
        json["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"],
        serde_json::json!([0.8, 0.1, 0.1, 1.0])
    );
    assert_eq!(
        json["materials"][0]["extras"]["neohuman"]["eye"]["blend"],
        serde_json::json!("multiply"),
        "虹膜必须标成乘法，宿主才敢保留贴图细节"
    );
    assert_eq!(
        json["materials"][1]["extras"]["neohuman"]["eye"]["blend"],
        serde_json::json!("replace"),
        "瞳孔贴图近黑，只能替换"
    );
    // pupil_mix=0.6、瞳孔色 0.05：最终色是 0.03，不是原样的 0.05 ——
    // 强度必须揉进绝对值，否则导出比面板深一大截。
    let pupil = json["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"][0]
        .as_f64()
        .unwrap();
    assert!((pupil - 0.03).abs() < 1e-6, "pupil={pupil}");
    assert!(
        json["materials"][2]["pbrMetallicRoughness"].is_null(),
        "没染的眼白不许被改"
    );
}

#[test]
fn whole_eyeball_tinting_also_writes_the_sclera() {
    let mut json = doc();
    let mut s = spec();
    s.sclera_mix = 0.5;
    let report = apply_eye_tint(&mut json, &s);
    assert_eq!(report.slots.len(), 3);
    assert_eq!(
        json["materials"][2]["extras"]["neohuman"]["eye"]["role"],
        serde_json::json!("sclera")
    );
    // sclera_mix=0.5、眼白基色按白算 → r 保持 1（染的是(1+0.95)/2≈0.975），
    // g 从 1 掉到 (1+0.9*0.06)/2 附近：整球染色必须是"淡染"，不能一眼血红。
    let sclera = json["materials"][2]["pbrMetallicRoughness"]["baseColorFactor"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect::<Vec<_>>();
    assert!(sclera[0] > 0.97, "眼白应仍接近白：{sclera:?}");
    assert!(
        sclera[1] < 0.99 && sclera[1] > 0.5,
        "眼白应被淡染：{sclera:?}"
    );
    assert!(report.missing.is_empty(), "{report:?}");
}

#[test]
fn unlinking_the_pupil_leaves_it_unwritten() {
    let mut json = doc();
    let mut s = spec();
    s.pupil_mix = 0.0;
    let report = apply_eye_tint(&mut json, &s);
    assert_eq!(report.slots.len(), 1, "{report:?}");
    assert!(json["materials"][1]["pbrMetallicRoughness"].is_null());
}

#[test]
fn a_missing_slot_is_reported_instead_of_silently_skipped() {
    let mut json = doc();
    let mut s = spec();
    s.slots.retain(|t| t.role != EyeSlotRole::Pupil);
    let report = apply_eye_tint(&mut json, &s);
    assert_eq!(report.missing, vec!["pupil"], "要了却没地方写，必须报告");
}

#[test]
fn an_out_of_range_material_index_is_not_a_panic() {
    let mut json = doc();
    let mut s = spec();
    s.slots.push(EyeSlotTarget {
        material: 99,
        role: EyeSlotRole::Iris,
    });
    let report = apply_eye_tint(&mut json, &s);
    assert!(report.missing.contains(&"iris"), "{report:?}");
}

#[test]
fn writing_twice_is_byte_identical() {
    let mut once = doc();
    apply_eye_tint(&mut once, &spec());
    let mut twice = doc();
    apply_eye_tint(&mut twice, &spec());
    apply_eye_tint(&mut twice, &spec());
    assert_eq!(once, twice, "同配方两次落地必须一致");
}

#[test]
fn empty_slots_do_not_touch_the_document() {
    let mut json = doc();
    let before = json.clone();
    let mut s = spec();
    s.slots.clear();
    let report = apply_eye_tint(&mut json, &s);
    assert!(report.is_empty());
    assert_eq!(json, before);
}

/// 花纹 / 瞳孔形状只挂在虹膜槽：这两个参数是**虹膜贴图空间**里的解析式图案，
/// 瞳孔形状也是画在虹膜 UV 上的，往瞳孔槽上再写一遍会让人误以为它自己也能画。
#[test]
fn pattern_rides_on_the_iris_slot_only() {
    let mut json = doc();
    apply_eye_tint(&mut json, &spec());
    let iris = &json["materials"][0]["extras"]["neohuman"]["eye"];
    assert_eq!(iris["schema"], serde_json::json!(EYE_SCHEMA));
    assert_eq!(iris["role"], serde_json::json!("iris"));
    assert_eq!(iris["pattern"]["weave"], serde_json::json!("radial"));
    assert_eq!(iris["pattern"]["form"], serde_json::json!("slit"));
    let scale = iris["pattern"]["pupil_scale"].as_f64().unwrap();
    assert!((scale - 1.2).abs() < 1e-6, "pupil_scale={scale}");
    let strength = iris["pattern"]["strength"].as_f64().unwrap();
    assert!((strength - 0.55).abs() < 1e-6, "strength={strength}");

    let pupil = &json["materials"][1]["extras"]["neohuman"]["eye"];
    assert!(pupil["pattern"].is_null(), "瞳孔槽不该带花纹参数：{pupil}");
    assert_eq!(pupil["pupil_follow"], serde_json::json!(false));
}

/// 三层各写各的：瞳孔不再按"虹膜乘系数"算，独立色直接落地。
#[test]
fn pupil_lands_its_own_color_when_it_does_not_follow_the_iris() {
    let mut json = doc();
    let mut s = spec();
    s.pupil_mix = 1.0;
    s.pupil = [0.02, 0.4, 0.9];
    apply_eye_tint(&mut json, &s);
    let factor = json["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect::<Vec<_>>();
    assert!((factor[1] - 0.4).abs() < 1e-6, "瞳孔绿通道：{factor:?}");
    assert!((factor[2] - 0.9).abs() < 1e-6, "瞳孔蓝通道：{factor:?}");
    // 虹膜那一槽仍是自己的色，没被瞳孔色带走。
    assert_eq!(
        json["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"],
        serde_json::json!([0.8, 0.1, 0.1, 1.0])
    );
}
