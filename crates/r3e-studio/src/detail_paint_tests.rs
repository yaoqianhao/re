//! 细节层逐项遍历单测：13 层 / 58 个字段每一个都要能改变最终输出。

use nh_customize::detail_edit::{fields, Field, FieldKind};
use nh_customize::{detail_get, detail_set, DetailSpec, IrisWeave, LipFrame, PupilForm};
use serde_json::{json, Value};

use crate::detail_map::FaceDetailMap;
use crate::detail_paint::{apply_detail_iris, paint_details_rgba};

const SIZE: usize = 320;

fn test_map() -> FaceDetailMap {
    FaceDetailMap {
        eye_uv: [[0.34, 0.50], [0.66, 0.50]],
        eye_half: [0.075, 0.018],
        brow_uv: [[0.34, 0.414], [0.66, 0.414]],
        cheek_uv: [[0.28, 0.612], [0.72, 0.612]],
        nose_uv: [0.5, 0.582],
        forehead_uv: [0.5, 0.26],
    }
}

/// 带竖向渐变与细微条纹的皮肤底图：避免纯色底导致擦除/染色类字段「改了个寂寞」。
fn base_texture() -> Vec<u8> {
    let mut img = vec![255u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        let fy = y as f32 / SIZE as f32;
        for x in 0..SIZE {
            let fx = x as f32 / SIZE as f32;
            let i = (y * SIZE + x) * 4;
            img[i] = (198.0 - fy * 34.0 + (fx * 31.0).sin() * 5.0) as u8;
            img[i + 1] = (170.0 - fy * 26.0 + (fx * 17.0).cos() * 4.0) as u8;
            img[i + 2] = (150.0 - fy * 20.0 + (fx * 13.0).sin() * 3.0) as u8;
        }
    }
    img
}

fn paint(spec: &DetailSpec, map: &FaceDetailMap) -> Vec<u8> {
    let mut img = base_texture();
    paint_details_rgba(
        SIZE as u32,
        SIZE as u32,
        &mut img,
        spec,
        map,
        LipFrame::base(),
    );
    img
}

fn eye_spec(spec: &DetailSpec) -> nh_io::EyeTintSpec {
    let mut tint = nh_io::EyeTintSpec {
        iris: [0.1, 0.1, 0.1],
        pupil: [0.01, 0.01, 0.01],
        sclera: [1.0, 1.0, 1.0],
        pupil_mix: 1.0,
        sclera_mix: 0.0,
        pupil_follow: false,
        weave: IrisWeave::Solid,
        weave_strength: 0.55,
        form: PupilForm::Round,
        pupil_scale: 1.0,
        highlight: 0.0,
        slots: Vec::new(),
    };
    apply_detail_iris(&mut tint, spec);
    tint
}

/// 写一张 16×16 明暗棋盘 PNG，供 `texture` 字段测试使用。
fn test_texture_path() -> String {
    let path = std::env::temp_dir().join(format!("nh_detail_tex_{}.png", std::process::id()));
    let mut img = image::RgbaImage::new(16, 16);
    for y in 0..16 {
        for x in 0..16 {
            let on = ((x / 2) + (y / 2)) % 2 == 0;
            let c = if on {
                [30, 30, 30, 255]
            } else {
                [230, 210, 190, 255]
            };
            img.put_pixel(x, y, image::Rgba(c));
        }
    }
    img.save(&path).expect("应能写出测试贴图");
    path.display().to_string()
}

/// 给每层构造「已开启」的规范 spec（只设置 opens 字段，其余走契约默认值）。
fn active_spec(layer: &str) -> DetailSpec {
    let mut spec = DetailSpec::default();
    let open = fields()
        .iter()
        .find(|f| f.layer == layer && f.opens)
        .expect("每层都应有 opens 字段");
    let value = match open.kind {
        FieldKind::Unit { .. } => json!(0.5),
        FieldKind::Enum { options } => json!(options
            .iter()
            .find(|option| **option != "none")
            .copied()
            .expect("层开关必须有非 none 档")),
        _ => panic!("层开关应为 Unit 或 Enum"),
    };
    detail_set(&mut spec, layer, open.field, &value).expect("开启细节层应成功");
    spec
}

fn alt_value(field: &Field, texture: &str, current: Option<&Value>) -> Value {
    match field.kind {
        FieldKind::Unit { .. } => {
            let value = current.and_then(|v| v.as_f64()).unwrap_or(0.5) as f32;
            let next = if value < 0.35 {
                0.85
            } else if value > 0.80 {
                0.35
            } else {
                0.80
            };
            json!(next)
        }
        FieldKind::Scale { .. } => {
            let value = current.and_then(|v| v.as_f64()).unwrap_or(1.0);
            json!(if value < 5.0 { 25.0 } else { 0.5 })
        }
        FieldKind::Enum { options } => {
            let value = current.and_then(|v| v.as_str()).unwrap_or("");
            let next = options
                .iter()
                .find(|option| **option != value && **option != "none")
                .or_else(|| options.iter().find(|option| **option != value))
                .copied()
                .unwrap_or("");
            json!(next)
        }
        FieldKind::Color => {
            let value = current.and_then(|v| v.as_str()).unwrap_or("");
            json!(if value != "#ff2020" {
                "#ff2020"
            } else {
                "#2040ff"
            })
        }
        FieldKind::Regions => {
            let has_forehead = current
                .and_then(|v| v.as_array())
                .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("forehead")));
            if has_forehead {
                json!(["cheek", "nose"])
            } else {
                json!(["forehead"])
            }
        }
        FieldKind::Text => {
            let _ = current;
            json!(texture)
        }
    }
}

#[test]
fn every_detail_field_changes_output() {
    let map = test_map();
    let texture = test_texture_path();
    let all = fields();
    assert_eq!(all.len(), 58, "细节层应有 58 个字段");
    let untouched = base_texture();
    let mut checked = 0usize;
    let mut failures: Vec<String> = Vec::new();
    let mut empty_layers: Vec<String> = Vec::new();
    for (layer, _) in nh_customize::DETAIL_LAYERS {
        let layer_fields: Vec<&Field> = all.iter().filter(|f| f.layer == layer).collect();
        assert!(!layer_fields.is_empty(), "{layer} 层没有登记字段");
        let base_active = active_spec(layer);
        if layer == "iris" {
            let bare = eye_spec(&DetailSpec::default());
            let base = eye_spec(&base_active);
            if base == bare {
                empty_layers.push(layer.to_owned());
            }
            for field in layer_fields {
                let mut variant = base_active.clone();
                let current = detail_get(&base_active, layer, field.field);
                let alt = alt_value(field, &texture, current.as_ref());
                detail_set(&mut variant, layer, field.field, &alt)
                    .unwrap_or_else(|e| panic!("{layer}.{} 设置失败：{e}", field.field));
                let variant_eye = eye_spec(&variant);
                checked += 1;
                if variant_eye == base {
                    failures.push(format!("{layer}.{}", field.field));
                }
                if matches!(field.kind, FieldKind::Enum { .. }) && variant_eye == bare {
                    empty_layers.push(format!("{layer}.{}=enum没生效", field.field));
                }
            }
            continue;
        }
        let base_image = paint(&base_active, &map);
        if base_image == untouched {
            empty_layers.push(layer.to_owned());
        }
        for field in layer_fields {
            // 面纹 / 伤痕的自定义贴图字段必须先把 preset 切到 custom，再比较「有贴图 vs 无贴图」。
            let mut field_base = base_active.clone();
            if field.field == "texture" && matches!(layer, "face_mark" | "scar") {
                detail_set(&mut field_base, layer, "preset", &json!("custom"))
                    .expect("切到 custom");
            }
            let base_for_field = if field_base == base_active {
                base_image.clone()
            } else {
                paint(&field_base, &map)
            };
            let mut variant = field_base.clone();
            let current = detail_get(&field_base, layer, field.field);
            let alt = alt_value(field, &texture, current.as_ref());
            detail_set(&mut variant, layer, field.field, &alt)
                .unwrap_or_else(|e| panic!("{layer}.{} 设置失败：{e}", field.field));
            let variant_image = paint(&variant, &map);
            checked += 1;
            if variant_image == base_for_field {
                failures.push(format!("{layer}.{}", field.field));
            }
            if matches!(field.kind, FieldKind::Enum { .. }) && variant_image == untouched {
                empty_layers.push(format!("{layer}.{}=空输出", field.field));
            }
        }
    }
    let _ = std::fs::remove_file(&texture);
    assert_eq!(checked, 58, "应逐项检查 58 个字段");
    assert!(
        failures.is_empty(),
        "以下细节字段改了之后输出没有任何变化（未生效）：{failures:?}"
    );
    assert!(
        empty_layers.is_empty(),
        "以下细节层或枚举档位开启后没有绘制任何像素：{empty_layers:?}"
    );
}
