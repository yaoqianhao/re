//! 材质参数的 GLB 落地（`nh-material/1`）。
//!
//! # 为什么单开一层
//!
//! 捏脸的 34 / 39 项参数里，`skin_tone` / `skin_roughness` / `brow_density` / `lip_color`
//! 走的是 `ParamKind::Material`：它们不驱动骨骼也不烘形态键，只产出「材质标量」。
//! 0.9.x 之前这四项只被抄进 `extras.neohuman.face_shape.materials`，引擎侧读不到，
//! 于是「肤色可调」在交付物里等于没实现 —— 工作台自己都写着「仅回显，不写 GLB」。
//!
//! 这一层负责把材质标量真正写进 glTF 的 PBR 字段，并对其余无法用 PBR 标量表达的项
//! 给出可被宿主消费的**解析值**，而不是让宿主去猜参数含义。
//!
//! # 映射表（全部与参数值域 0..1 一一对应，纯函数、可复算）
//!
//! | 参数 | glTF 落点 | 值域 → 值 |
//! | --- | --- | --- |
//! | `skin_tone` | `pbrMetallicRoughness.baseColorFactor` | 0 → 冷深（0.72, 0.58, 0.50），0.5 → 中性白（1, 1, 1），1 → 暖浅（1.00, 0.90, 0.82） |
//! | `skin_roughness` | `pbrMetallicRoughness.roughnessFactor` | 0 → 0.25，1 → 0.95（线性） |
//! | `lip_color` | `extras.neohuman.material.resolved.lipTint` | 0 → (0.55, 0.30, 0.30)，0.5 → (0.78, 0.42, 0.42)，1 → (0.86, 0.24, 0.28) |
//! | `brow_density` | `extras.neohuman.material.resolved.browAlpha` | 0 → 0.35，1 → 1.00（线性） |
//!
//! `lipTint` / `browAlpha` 不能直接乘到整张皮肤的 `baseColorFactor`：那会把整脸一起染红、
//! 把整脸一起变淡。它们需要唇部 / 眉部掩码，而掩码属于美术贴图资产。因此这里写「解析后的
//! 绝对值 + 明确的宿主消费规则」（见 `docs/host-material-contract.md`），宿主按掩码通道
//! 混一次即可，参数语义不再需要反推。
//!
//! # 幂等
//!
//! 所有落点都是**绝对覆盖**而非叠加：同一组参数无论写一次还是写十次，结果逐字节相同。
//! 这也是 `emit` 「同配方两次产出 GLB 完全一致」得以继续成立的前提。

use serde_json::{json, Value};

/// 材质段契约版本。
pub const MATERIAL_SCHEMA: &str = "nh-material/1";

/// 皮肤材质的名字线索（小写子串命中即认）。
///
/// 资产来自不同 DCC，材质命名各异（`M_UE4Man_Body` / `M_SKIN` / `M_Face`…），
/// 但都绕不开这几个词根；命中顺序按数组先后，保证同一资产每次选到同一个材质。
const SKIN_MATERIAL_HINTS: [&str; 5] = ["body", "skin", "face", "head", "mannequin"];

/// 单项材质的落地记录。
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialParamWrite {
    /// 参数 id（`mat_` 前缀已剥掉）
    pub id: String,
    /// 参数值（0..1）
    pub value: f32,
    /// 实际落点：`baseColorFactor` / `roughnessFactor` / `extras`
    pub target: &'static str,
}

/// 材质落地报告。
#[derive(Clone, Debug, Default)]
pub struct MaterialApplyReport {
    /// 被写入的材质下标
    pub material_index: usize,
    /// 被写入的材质名
    pub material_name: String,
    /// 写入的 `baseColorFactor`（含 alpha）
    pub base_color: Option<[f32; 4]>,
    /// 写入的 `roughnessFactor`
    pub roughness: Option<f32>,
    /// 逐项落点
    pub written: Vec<MaterialParamWrite>,
    /// 需要宿主按掩码解析的参数 id
    pub host_resolved: Vec<String>,
}

impl MaterialApplyReport {
    /// 是否有任何 PBR 字段被改写（`extras` 之外的几何无关改动）。
    pub fn touched_pbr(&self) -> bool {
        self.base_color.is_some() || self.roughness.is_some()
    }

    /// 供契约 / 命令行打印的 JSON 快照。
    pub fn to_json(&self) -> Value {
        json!({
            "schema": MATERIAL_SCHEMA,
            "material": self.material_name,
            "material_index": self.material_index,
            "base_color_factor": self.base_color.map(|c| {
                vec![round6(c[0]), round6(c[1]), round6(c[2]), round6(c[3])]
            }),
            "roughness_factor": self.roughness.map(round6),
            "written": self
                .written
                .iter()
                .map(|w| json!({ "id": w.id, "value": round6(w.value), "target": w.target }))
                .collect::<Vec<_>>(),
            "host_resolved": &self.host_resolved,
            "note": "baseColorFactor 乘在 baseColorTexture 之上；lipTint/browAlpha 需按掩码通道由宿主混算，规则见 docs/host-material-contract.md",
        })
    }
}

fn round6(v: f32) -> f64 {
    (f64::from(v) * 1_000_000.0).round() / 1_000_000.0
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// 肤色 0..1 → `baseColorFactor` 的 rgb（0.5 = 中性 1,1,1，出厂贴图不被改动）。
pub fn skin_tone_rgb(tone: f32) -> [f32; 3] {
    const DEEP: [f32; 3] = [0.72, 0.58, 0.50];
    const NEUTRAL: [f32; 3] = [1.0, 1.0, 1.0];
    const FAIR: [f32; 3] = [1.00, 0.90, 0.82];
    let t = tone.clamp(0.0, 1.0);
    if t <= 0.5 {
        lerp3(DEEP, NEUTRAL, t / 0.5)
    } else {
        lerp3(NEUTRAL, FAIR, (t - 0.5) / 0.5)
    }
}

/// 粗糙度 0..1 → `roughnessFactor`。
pub fn skin_roughness_factor(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    0.25 + 0.70 * v
}

/// 唇色 0..1 → 用于掩码混算的线性 rgb。
pub fn lip_tint_rgb(v: f32) -> [f32; 3] {
    const LOW: [f32; 3] = [0.55, 0.30, 0.30];
    const MID: [f32; 3] = [0.78, 0.42, 0.42];
    const HIGH: [f32; 3] = [0.86, 0.24, 0.28];
    let t = v.clamp(0.0, 1.0);
    if t <= 0.5 {
        lerp3(LOW, MID, t / 0.5)
    } else {
        lerp3(MID, HIGH, (t - 0.5) / 0.5)
    }
}

/// 眉浓密度 0..1 → 眉层不透明度倍数。
pub fn brow_alpha(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    0.35 + 0.65 * v
}

/// 去掉材质标量名上的 `mat_` 前缀（`mat_skin_tone` → `skin_tone`）。
fn strip_prefix(name: &str) -> &str {
    name.strip_prefix("mat_").unwrap_or(name)
}

fn pick_skin_material(materials: &[Value]) -> Option<usize> {
    for hint in SKIN_MATERIAL_HINTS {
        if let Some(i) = materials.iter().position(|m| {
            m["name"]
                .as_str()
                .map(|n| n.to_ascii_lowercase().contains(hint))
                .unwrap_or(false)
        }) {
            return Some(i);
        }
    }
    if materials.is_empty() {
        None
    } else {
        Some(0)
    }
}

/// 把材质标量写进 glTF 文档。返回 `None` 表示文档没有材质或参数为空（不改文档）。
///
/// 入参 `materials` 是 `FaceShapeOutput::materials` 的原样拷贝：`(mat_xxx, 0..1)`。
pub fn apply_material_params(
    json: &mut Value,
    params: &[(String, f32)],
) -> Option<MaterialApplyReport> {
    if params.is_empty() {
        return None;
    }
    let materials = json["materials"].as_array()?.clone();
    let index = pick_skin_material(&materials)?;
    let name = materials[index]["name"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let mut report = MaterialApplyReport {
        material_index: index,
        material_name: name,
        ..Default::default()
    };

    let mut resolved = serde_json::Map::new();
    for (raw, value) in params {
        let id = strip_prefix(raw).to_string();
        let v = value.clamp(0.0, 1.0);
        match id.as_str() {
            "skin_tone" => {
                let rgb = skin_tone_rgb(v);
                let factor = [rgb[0], rgb[1], rgb[2], 1.0];
                let mat = &mut json["materials"][index];
                if !mat["pbrMetallicRoughness"].is_object() {
                    mat["pbrMetallicRoughness"] = json!({});
                }
                mat["pbrMetallicRoughness"]["baseColorFactor"] = json!([
                    round6(factor[0]),
                    round6(factor[1]),
                    round6(factor[2]),
                    round6(factor[3])
                ]);
                // 带贴图时 glTF 的语义是 factor × texture；这里显式记一笔，免得宿主
                // 以为 factor 是「最终颜色」而把贴图丢掉。
                mat["extras"]["neohuman"]["base_color_multiplies_texture"] = json!(true);
                report.base_color = Some(factor);
                report.written.push(MaterialParamWrite {
                    id,
                    value: v,
                    target: "baseColorFactor",
                });
            }
            "skin_roughness" => {
                let r = skin_roughness_factor(v);
                let mat = &mut json["materials"][index];
                if !mat["pbrMetallicRoughness"].is_object() {
                    mat["pbrMetallicRoughness"] = json!({});
                }
                mat["pbrMetallicRoughness"]["roughnessFactor"] = json![round6(r)];
                report.roughness = Some(r);
                report.written.push(MaterialParamWrite {
                    id,
                    value: v,
                    target: "roughnessFactor",
                });
            }
            "lip_color" => {
                let rgb = lip_tint_rgb(v);
                resolved.insert(
                    "lipTint".into(),
                    json!([round6(rgb[0]), round6(rgb[1]), round6(rgb[2])]),
                );
                report.host_resolved.push(id.clone());
                report.written.push(MaterialParamWrite {
                    id,
                    value: v,
                    target: "extras",
                });
            }
            "brow_density" => {
                resolved.insert("browAlpha".into(), json![round6(brow_alpha(v))]);
                report.host_resolved.push(id.clone());
                report.written.push(MaterialParamWrite {
                    id,
                    value: v,
                    target: "extras",
                });
            }
            // 未知材质参数不静默丢弃：原样记账，宿主按名字自决
            _ => {
                resolved.insert(id.clone(), json![round6(v)]);
                report.written.push(MaterialParamWrite {
                    id,
                    value: v,
                    target: "extras",
                });
            }
        }
    }

    let mat = &mut json["materials"][index];
    if !mat["extras"].is_object() {
        mat["extras"] = json!({});
    }
    mat["extras"]["neohuman"]["schema"] = json!(MATERIAL_SCHEMA);
    mat["extras"]["neohuman"]["params"] = json!(params
        .iter()
        .map(|(k, v)| { (strip_prefix(k).to_string(), json![round6(*v)]) })
        .collect::<serde_json::Map<String, Value>>());
    mat["extras"]["neohuman"]["resolved"] = Value::Object(resolved);
    mat["extras"]["neohuman"]["host_resolved"] = json!(&report.host_resolved);
    mat["extras"]["neohuman"]["contract"] = json!("docs/host-material-contract.md");

    Some(report)
}

#[cfg(test)]
#[path = "material_apply_tests.rs"]
mod material_apply_tests;
