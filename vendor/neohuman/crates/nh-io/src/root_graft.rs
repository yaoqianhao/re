//! 根骨补齐：把预设的根骨（`root`）真正纳入 `skin.joints`。
//!
//! 背景：`nh-skin` 的预设骨架（`mannequin_91`）以 `root` 为唯一根骨。外部资产常见两种偏差：
//! 1. **完全没有 `root` 节点**（骨架是多根森林，`pelvis` / `ik_foot_root` / `ik_hand_root` 并列）；
//! 2. **有 `root` 节点、但它没登记在 `skin.joints` 里**（FBX 转 glTF 后 armature 对象残留），
//!    于是导入侧只认 joints → 骨架少一根，落进 UE / UEFN 时骨数对不上、根运动没有承载点。
//!
//! 本模块统一处理成「`root` 是唯一根骨且已登记为关节」，两种偏差两种走法：
//! - **提升**（情况 2）：节点已在场景图里且已经是顶层关节的父 → 只把它追加进 `joints`
//!   并补一行 IBM，场景图一个字都不动；
//! - **新建**（情况 1）：新建节点接管所有无父关节，挂到场景根，再追加 joints / IBM。
//!
//! 两条路都遵守同一条硬约束：**只往 `joints` 末尾追加**，既有关节索引与权重索引因此整体不变。

use glam::Mat4;
use nh_core::{Result, Transform};
use serde_json::{json, Value};

use crate::glb::GlbFile;

/// 根骨补齐结果（`added = false` 时 `reason` 说明为何没补）。
#[derive(Clone, Debug, Default)]
pub struct RootGraftReport {
    /// 是否真的把根骨并入了骨架。
    pub added: bool,
    /// 目标根骨名。
    pub bone: String,
    /// 是否新建了节点（`false` 表示复用文件里已有的同名节点）。
    pub created_node: bool,
    /// 该根骨管辖的关节名（新建时是被接管的原顶层关节；提升时是它原有的子关节）。
    pub children: Vec<String>,
    /// 补之前 / 之后的 `skin.joints` 长度。
    pub joints_before: usize,
    pub joints_after: usize,
    /// 未补齐时的原因，或补齐时的补充说明。
    pub reason: Option<String>,
}

impl RootGraftReport {
    pub fn summary(&self) -> String {
        if self.added {
            format!(
                "根骨补齐：{} `{}`，管辖关节 {} 根 {:?}；joints {} → {}",
                if self.created_node {
                    "新建"
                } else {
                    "提升已有节点"
                },
                self.bone,
                self.children.len(),
                self.children,
                self.joints_before,
                self.joints_after
            )
        } else {
            format!(
                "根骨补齐：跳过（{}）",
                self.reason.as_deref().unwrap_or("无需补齐")
            )
        }
    }
}

/// 保证 `bone` 是骨架里已登记的根骨。已登记则原样返回。
///
/// `local` 只在**新建节点**时用作初始局部变换；后续 rest 重建会按预设覆写它。
pub fn graft_root(
    mut file: GlbFile,
    bone: &str,
    local: Transform,
) -> Result<(GlbFile, RootGraftReport)> {
    let mut report = RootGraftReport {
        bone: bone.to_string(),
        ..Default::default()
    };
    let node_count = file.json["nodes"].as_array().map(|a| a.len()).unwrap_or(0);
    if node_count == 0 {
        report.reason = Some("无 nodes".into());
        return Ok((file, report));
    }
    let skin_count = file.json["skins"].as_array().map(|a| a.len()).unwrap_or(0);
    if skin_count == 0 {
        report.reason = Some("无 skins（静态网格）".into());
        return Ok((file, report));
    }

    let joints: Vec<usize> = file.json["skins"][0]["joints"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_u64().map(|x| x as usize))
                .filter(|&j| j < node_count)
                .collect()
        })
        .unwrap_or_default();
    report.joints_before = joints.len();
    report.joints_after = report.joints_before;
    if joints.is_empty() {
        report.reason = Some("skin.joints 为空".into());
        return Ok((file, report));
    }

    let nodes: Vec<Value> = file.json["nodes"].as_array().cloned().unwrap_or_default();
    let parent = crate::glb_write::parent_map(&nodes);
    let name_of = |i: usize| nodes[i]["name"].as_str().unwrap_or("").to_string();

    // ---------- 情况 2：已有同名节点
    if let Some(existing) = (0..node_count).find(|&i| name_of(i) == bone) {
        if joints.contains(&existing) {
            report.reason = Some(format!("`{bone}` 已登记在 skin.joints"));
            return Ok((file, report));
        }
        let world = crate::glb_write::global_of(&nodes, &parent, existing);
        let ibm = world.to_mat4().inverse().to_cols_array();
        let children: Vec<String> = nodes[existing]["children"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_u64().map(|x| name_of(x as usize)))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(arr) = file.json["skins"][0]["joints"].as_array_mut() {
            arr.push(json!(existing));
        }
        append_ibm_row(&mut file, report.joints_before, ibm)?;
        report.added = true;
        report.created_node = false;
        report.children = children;
        report.joints_after = report.joints_before + 1;
        report.reason = Some(format!(
            "同名节点已存在于场景图（index {existing}）但未登记为关节"
        ));
        return Ok((file, report));
    }

    // ---------- 情况 1：完全没有同名节点，新建一根接管所有无父关节
    let roots: Vec<usize> = joints
        .iter()
        .copied()
        .filter(|&j| parent[j].is_none())
        .collect();
    if roots.is_empty() {
        report.reason = Some("所有关节都挂在非关节节点下，未新建".into());
        return Ok((file, report));
    }

    let child_names: Vec<String> = roots.iter().map(|&r| name_of(r)).collect();
    let new_index = node_count;
    let node = json!({
        "name": bone,
        "children": roots.iter().map(|&r| json!(r)).collect::<Vec<Value>>(),
        "translation": [local.translation.x, local.translation.y, local.translation.z],
        "rotation": [
            local.rotation.x,
            local.rotation.y,
            local.rotation.z,
            local.rotation.w
        ],
        "scale": [local.scale.x, local.scale.y, local.scale.z],
    });
    if let Some(arr) = file.json["nodes"].as_array_mut() {
        arr.push(node);
    }

    // 场景根：摘掉被接管的原顶层关节，挂上新根；非关节根（body 等）保持原位
    if let Some(scenes) = file.json["scenes"].as_array_mut() {
        if let Some(scene) = scenes.first_mut() {
            let mut next: Vec<Value> = scene["nodes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|v| {
                            v.as_u64()
                                .map(|x| !roots.contains(&(x as usize)))
                                .unwrap_or(true)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            next.push(json!(new_index));
            scene["nodes"] = Value::Array(next);
        }
    }

    if let Some(arr) = file.json["skins"][0]["joints"].as_array_mut() {
        arr.push(json!(new_index));
    }
    let local_mat =
        Mat4::from_scale_rotation_translation(local.scale, local.rotation, local.translation);
    append_ibm_row(
        &mut file,
        report.joints_before,
        local_mat.inverse().to_cols_array(),
    )?;
    // `skeleton` 若原指被接管的节点，一并改指新根
    if file.json["skins"][0]["skeleton"].is_u64() {
        file.json["skins"][0]["skeleton"] = json!(new_index);
    }

    report.added = true;
    report.created_node = true;
    report.children = child_names;
    report.joints_after = report.joints_before + 1;
    report.reason = Some("原骨架为多根森林，已新建根骨".into());
    Ok((file, report))
}

/// 把一行 IBM（列主序 16 个 f32）追加到 `skin.inverseBindMatrices` 末尾。
///
/// 原 accessor 长度先按 `rows_before` 对齐再追加，保证 `count == joints.len()`；
/// 追加走新的 bufferView/accessor（旧数据原样保留，旧 accessor 弃用）。
fn append_ibm_row(file: &mut GlbFile, rows_before: usize, row: [f32; 16]) -> Result<()> {
    let Some(ibm_index) = file.json["skins"][0]["inverseBindMatrices"]
        .as_u64()
        .map(|v| v as usize)
    else {
        // 没有 IBM accessor 时不补：引擎会按 identity 处理，结构与 joints 仍然自洽
        return Ok(());
    };
    let (_, mut values) = file.accessor_f32(ibm_index)?;
    values.resize(rows_before * 16, 0.0);
    values.extend_from_slice(&row);
    let new_accessor = push_mat4_accessor(&mut file.json, &mut file.bin, &values);
    file.json["skins"][0]["inverseBindMatrices"] = json!(new_accessor);
    Ok(())
}

/// 追加一个 MAT4 float accessor（IBM 专用；glTF 不要求 MAT4 带 min/max）。
fn push_mat4_accessor(json: &mut Value, bin: &mut Vec<u8>, values: &[f32]) -> usize {
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    for v in values {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let views = json["bufferViews"].as_array().map(|a| a.len()).unwrap_or(0);
    json["bufferViews"].as_array_mut().unwrap().push(json!({
        "buffer": 0,
        "byteOffset": aligned,
        "byteLength": values.len() * 4,
    }));
    let index = json["accessors"].as_array().map(|a| a.len()).unwrap_or(0);
    json["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView": views,
        "componentType": 5126,
        "count": values.len() / 16,
        "type": "MAT4",
        "extras": { "generator": "neohuman::nh-io root_graft" },
    }));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    index
}
