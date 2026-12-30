//! 捏脸结果落地：把 `nh-customize` 求值出的 `FaceShapeOutput` 写回 GLB。
//!
//! 分工很清楚：
//! - `nh-customize` 只负责「参数 → 驱动量」的纯数学，不碰文件；
//! - 本模块负责把驱动量烧进资产：骨骼节点的 TRS 就地叠加、morph 权重写进 `mesh.weights`、
//!   材质标量写进 `extras`（几何不变）。
//!
//! 落地策略为什么是「改节点 TRS」而不是「改顶点」：
//! 1. 顶点不动 = 蒙皮数据不动 = 动画、IK、物理全部照常工作，捏脸与动画天然可叠加；
//! 2. 资产体积不变（没有每个脸型一份 mesh）；
//! 3. UE 里捏脸最终也是走骨骼 + morph，这里与引擎侧语义一致，不会出现「编辑器好看、进引擎跑形」。

use glam::{Quat, Vec3};
use nh_core::{Result, Transform};
use nh_customize::FaceShapeOutput;
use serde_json::{json, Value};

use crate::glb::GlbFile;

/// 落地结果清单，供 CLI 打印与 UE 侧核对。
#[derive(Clone, Debug, Default)]
pub struct ShapeApplyReport {
    /// 成功叠加偏移的骨骼
    pub bones_applied: Vec<String>,
    /// 骨架里找不到的骨骼（参数表与资产不匹配）
    pub bones_missing: Vec<String>,
    /// 用 matrix 而非 TRS 表达的节点，无法安全叠加（本工具不改写矩阵）
    pub bones_skipped_matrix: Vec<String>,
    /// 命中了已有 morph target 的权重
    pub morphs_applied: Vec<(String, f32)>,
    /// 资产里还没有对应形态键的权重（等美术建 key，值已记录在 extras 不丢）
    pub morphs_pending: Vec<(String, f32)>,
    /// 材质标量（原样）
    pub materials: Vec<(String, f32)>,
    /// 材质标量的 glTF 落地详情（`nh-material/1`）；资产无材质时为 `None`
    pub material_pbr: Option<crate::material_apply::MaterialApplyReport>,
    /// 重算绑定矩阵的关节数（0 表示没有走 rest 烘焙）
    pub ibm_recomputed: usize,
    /// 被烘焙位置（写入 POSITION）的顶点数
    pub positions_baked: usize,
    /// 无蒙皮权重、位置保持不变的顶点数
    pub positions_unskinned: usize,
    /// 写盘后重读校验的 `max |B' · IBM' − I|`，合格线 1e-4
    pub bind_error_max: f32,
}

impl ShapeApplyReport {
    pub fn is_clean(&self) -> bool {
        self.bones_missing.is_empty() && self.bones_skipped_matrix.is_empty()
    }

    /// 是否对资产产生了任何几何改动。
    pub fn changed_geometry(&self) -> bool {
        !self.bones_applied.is_empty() || !self.morphs_applied.is_empty()
    }
}

/// 把捏脸结果应用到 GLB，返回新文档 + 落地清单。原 `file` 不被修改。
pub fn apply_face_shape(
    file: &GlbFile,
    out: &FaceShapeOutput,
) -> Result<(GlbFile, ShapeApplyReport)> {
    let mut report = ShapeApplyReport::default();

    // ---------- 1. 骨骼：烘焙进 rest（新 rest + 顶点烘焙 + 重算绑定矩阵）
    //
    // 注意这里不是「就地把偏移叠加到节点 TRS」——那种做法不改 IBM，会让资产停在
    // 半绑定状态：静态被强行推开、动画一回到 rest 脸就弹回。烘焙细节见 face_bake。
    let (baked, rest) = crate::face_bake::bake_rest_offsets(file, &out.bones)?;
    report.bones_applied = rest.bones_baked.clone();
    report.bones_missing = rest.bones_missing.clone();
    report.bones_skipped_matrix = rest.bones_skipped_matrix.clone();
    report.ibm_recomputed = rest.ibm_recomputed;
    report.positions_baked = rest.positions_baked;
    report.positions_unskinned = rest.positions_unskinned;
    report.bind_error_max = rest.bind_error_max;

    let mut json = baked.json;

    // ---------- 2. morph：按 mesh 的 targetNames 名表匹配，命中则写权重
    let mesh_count = json["meshes"].as_array().map(|a| a.len()).unwrap_or(0);
    let mut unmatched: Vec<(String, f32)> = out.morphs.clone();
    for mi in 0..mesh_count {
        let Some(target_count) = json["meshes"][mi]["extras"]["targetNames"]
            .as_array()
            .map(|a| a.len())
        else {
            continue;
        };
        let names: Vec<String> = json["meshes"][mi]["extras"]["targetNames"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|v| v.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        // weights 缺失或长度不符时按 target 数补零，保证写值不越界
        let mut weights: Vec<f32> = json["meshes"][mi]["weights"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
            .unwrap_or_else(|| vec![0.0; target_count]);
        if weights.len() != target_count {
            weights.resize(target_count, 0.0);
        }
        let mut touched = false;
        for (name, value) in out.morphs.iter() {
            if let Some(pos) = names.iter().position(|n| n == name) {
                weights[pos] = *value;
                report.morphs_applied.push((name.clone(), *value));
                unmatched.retain(|(n, _)| n != name);
                touched = true;
            }
        }
        if touched {
            json["meshes"][mi]["weights"] = json!(weights);
            // 引用该 mesh 的节点也同步，避免引擎优先读节点级 weights
            for ni in 0..json["nodes"].as_array().map(|a| a.len()).unwrap_or(0) {
                if json["nodes"][ni]["mesh"].as_u64() == Some(mi as u64) {
                    json["nodes"][ni]["weights"] = json!(weights);
                }
            }
        }
    }
    report.morphs_pending = unmatched;

    // ---------- 3. 材质标量：写进 glTF 的 PBR 字段（几何无关），并把解析值记进 extras
    report.materials = out.materials.clone();
    report.material_pbr = crate::material_apply::apply_material_params(&mut json, &out.materials);

    // ---------- 4. 根 extras 记录一次落地快照（可审计：这个资产被哪个配方捏过）
    crate::extras::set(
        &mut json,
        "face_shape",
        json!({
            "schema": "nh-shape/1",
            "bones": &report.bones_applied,
            "morphs": report
                .morphs_applied
                .iter()
                .map(|(n, v)| json!({ "name": n, "weight": v }))
                .collect::<Vec<_>>(),
            "morphs_pending": report
                .morphs_pending
                .iter()
                .map(|(n, v)| json!({ "name": n, "weight": v }))
                .collect::<Vec<_>>(),
            "materials": report
                .materials
                .iter()
                .map(|(n, v)| json!({ "name": n, "value": v }))
                .collect::<Vec<_>>(),
            // 材质标量的真实落点：宿主只需读这一段，不必再自行解释参数含义
            "material_pbr": report.material_pbr.as_ref().map(|m| m.to_json()),
            // rest 烘焙段：证明这张脸是「烧进骨架+顶点」的，不是运行时叠加
            "rest": {
                "schema": crate::face_bake::FACE_REST_SCHEMA,
                "baked": !report.bones_applied.is_empty(),
                "ibm_recomputed": report.ibm_recomputed,
                "positions_baked": report.positions_baked,
                "positions_unskinned": report.positions_unskinned,
                "bind_error_max": report.bind_error_max,
            },
        }),
    );

    Ok((
        GlbFile {
            json,
            bin: baked.bin,
            version: file.version,
        },
        report,
    ))
}

pub(crate) fn read_trs(node: &Value) -> Transform {
    let read3 = |key: &str, default: Vec3| -> Vec3 {
        node[key]
            .as_array()
            .filter(|a| a.len() == 3)
            .map(|a| {
                Vec3::new(
                    a[0].as_f64().unwrap_or(0.0) as f32,
                    a[1].as_f64().unwrap_or(0.0) as f32,
                    a[2].as_f64().unwrap_or(0.0) as f32,
                )
            })
            .unwrap_or(default)
    };
    let translation = read3("translation", Vec3::ZERO);
    let scale = read3("scale", Vec3::ONE);
    let rotation = node["rotation"]
        .as_array()
        .filter(|a| a.len() == 4)
        .map(|a| {
            Quat::from_xyzw(
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
                a[3].as_f64().unwrap_or(1.0) as f32,
            )
            .normalize()
        })
        .unwrap_or(Quat::IDENTITY);
    Transform {
        translation,
        rotation,
        scale,
    }
}

pub(crate) fn write_trs(node: &mut Value, t: &Transform) {
    node["translation"] = json!(t.translation.to_array());
    node["rotation"] = json!(t.rotation.to_array());
    node["scale"] = json!(t.scale.to_array());
}

/// TRS **逐字段**写回授权（A 方案 rest 重建的写盘粒度）。
///
/// rest 重建只许改「被目标命中」的那些字段：段长命中 → 只写 `translation`；肩斜命中 →
/// 只写 `rotation`；`scale` 一个关节都不许碰。未授权字段**根本不写**——节点 JSON 是从
/// 输入克隆来的，"不写"就等于原样沿用输入 GLB 的原始 JSON 文本，连「原本缺省就保持缺省」
/// 这个形态也一并保住了。
///
/// 为什么不能整块 TRS 回写：整块写会把没命中的字段也重新序列化一遍，同一个 f32 进
/// `serde_json::Number`（f64）再读回来末位就差 1 ULP（实测最大 1.19e-7），缺省字段还会
/// 被补成 `[0,0,0]` / `[0,0,0,1]` / `[1,1,1]` 三个显式值——这正是"非目标骨字节级不变"
/// 被打穿的两个口子。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrsFieldMask {
    /// 允许写 `translation`。
    pub translation: bool,
    /// 允许写 `rotation`。
    pub rotation: bool,
    /// 允许写 `scale`（rest 重建从不授权）。
    pub scale: bool,
}

impl TrsFieldMask {
    /// 一个字段都不授权：这根骨压根不该出现在写回清单里。
    pub const NONE: Self = Self {
        translation: false,
        rotation: false,
        scale: false,
    };
    /// 只授权平移（骨长通道命中 / 根节点接地平移）。
    pub const TRANSLATION: Self = Self {
        translation: true,
        rotation: false,
        scale: false,
    };
    /// 只授权旋转（骨旋转通道命中，如肩斜的双侧锁骨）。
    pub const ROTATION: Self = Self {
        translation: false,
        rotation: true,
        scale: false,
    };

    /// 是否零授权。
    pub fn is_empty(self) -> bool {
        !self.translation && !self.rotation && !self.scale
    }
}

/// 按掩码写 TRS：**只写被授权的字段**，其余字段一个字节都不碰。
pub(crate) fn write_trs_fields(node: &mut Value, t: &Transform, mask: TrsFieldMask) {
    if mask.translation {
        node["translation"] = json!(t.translation.to_array());
    }
    if mask.rotation {
        node["rotation"] = json!(t.rotation.to_array());
    }
    if mask.scale {
        node["scale"] = json!(t.scale.to_array());
    }
}

#[cfg(test)]
#[path = "shape_apply_tests.rs"]
mod shape_apply_tests;
