//! 捏脸骨骼偏移的 rest 烘焙（M2 核心）。
//!
//! # 为什么必须烘焙
//!
//! 早前的做法是「把偏移就地叠加到节点 TRS」，但**不改绑定矩阵**。这在数学上是一个
//! 半绑定状态：静态时顶点因为 `B' · IBM` ≠ 单位阵而被强行推开，看起来捏脸生效了；
//! 一旦任何动画把骨骼写回 rest（或引擎按 IBM 反算 ref pose 后重置），脸就弹回原形。
//! 需求第七节明确禁止这种做法：捏脸偏移必须在**导出时**烘焙进 rest 姿态并重算绑定矩阵，
//! 不得留到运行时叠在表情通道上。
//!
//! # 正确的烘焙三件套
//!
//! 设原始 rest 世界矩阵 `B_j`、原绑定矩阵 `IBM_j = B_j⁻¹`、捏脸后新 rest `B'_j = B_j · D_j`。
//!
//! 1. **节点 TRS**：写成新 rest `B'_j`（局部 `local ∘= D`）；
//! 2. **顶点烘焙**：把每个顶点按新 rest 蒙皮一次 `v' = Σ w_j · (B'_j · IBM_j) · v`，
//!    就地写回 `POSITION`。顶点数、索引、UV、形态键名表一律不动，拓扑指纹不变；
//! 3. **重算绑定矩阵**：`IBM'_j = (B'_j)⁻¹`，使 `B' · IBM' ≡ I`。
//!
//! 三件套做完后的语义：**rest 姿态与绑定矩阵自洽**，静态就是捏脸后的形状；
//! 表情动画从新 rest 出发叠加增量，不会再抹掉捏脸偏移。这与需求第八节对体型的
//! P0 原则同源——形状不能放在「会被动画覆盖的通道」里。

use std::collections::BTreeSet;

use glam::{Mat4, Vec3};
use nh_core::{Result, Transform};
use serde_json::Value;

use crate::glb::GlbFile;
use crate::shape_apply::{read_trs, write_trs, write_trs_fields, TrsFieldMask};

/// 烘焙结果在 `extras.neohuman.face_rest` 里的 schema 标识。
pub const FACE_REST_SCHEMA: &str = "nh-face-rest/1";

/// 烘焙清单，供 CLI 打印、契约记录与验收核对。
#[derive(Clone, Debug, Default)]
pub struct FaceRestReport {
    /// 成功改写 rest 的骨骼
    pub bones_baked: Vec<String>,
    /// 骨架里找不到的骨骼（参数表与资产不匹配）
    pub bones_missing: Vec<String>,
    /// 用 matrix 而非 TRS 表达的节点，无法安全改写（本工具不改写矩阵）
    pub bones_skipped_matrix: Vec<String>,
    /// 重算绑定矩阵的关节数
    pub ibm_recomputed: usize,
    /// 被烘焙位置的顶点数
    pub positions_baked: usize,
    /// 无蒙皮权重（权重全 0）因而保持原位的顶点数
    pub positions_unskinned: usize,
    /// 无法烘焙的 primitive（缺 POSITION / JOINTS_0 / WEIGHTS_0 等）
    pub primitives_skipped: Vec<String>,
    /// 写盘后从 BIN 重读校验得到的 `max |B' · IBM' − I|`，应接近 0
    pub bind_error_max: f32,
    /// 被标记为「不拖拽顶点」的关节数（见 [`bake_rest_replacements_ex`]）。
    ///
    /// 这些关节的 rest 只是**重新定位**（面骨几何适配），不是真实姿态变化：
    /// 顶点不该跟着骨走，只应该重算 `IBM' = (B')⁻¹` 让 rest 蒙皮恒等。
    pub no_drag_joints: usize,
}

impl FaceRestReport {
    pub fn is_clean(&self) -> bool {
        self.bones_missing.is_empty() && self.bones_skipped_matrix.is_empty()
    }

    /// 是否真的产生了烘焙动作。
    pub fn baked_anything(&self) -> bool {
        !self.bones_baked.is_empty()
    }
}

/// 把一组骨骼局部偏移烘焙成新 rest + 重算绑定矩阵 + 烘焙顶点位置。
///
/// `offsets` 的语义与 `apply_face_shape` 一致：**在骨骼父空间生效**的增量，
/// 新局部变换 = `local.composed(delta)`。原 `file` 不被修改。
pub fn bake_rest_offsets(
    file: &GlbFile,
    offsets: &[(String, Transform)],
) -> Result<(GlbFile, FaceRestReport)> {
    let mut report = FaceRestReport::default();
    let mut json = file.json.clone();
    let node_count = json["nodes"].as_array().map(|a| a.len()).unwrap_or(0);
    if node_count == 0 {
        return Ok((
            GlbFile {
                json,
                bin: file.bin.clone(),
                version: file.version,
            },
            report,
        ));
    }

    // ---------- 1. 改写局部 TRS：local ∘= delta
    let mut local: Vec<Mat4> = (0..node_count)
        .map(|ni| read_trs(&json["nodes"][ni]).to_mat4())
        .collect();
    for (bone, delta) in offsets {
        let idx =
            (0..node_count).find(|&i| json["nodes"][i]["name"].as_str() == Some(bone.as_str()));
        let Some(idx) = idx else {
            report.bones_missing.push(bone.clone());
            continue;
        };
        if json["nodes"][idx].get("matrix").is_some() {
            report.bones_skipped_matrix.push(bone.clone());
            continue;
        }
        let trs = read_trs(&json["nodes"][idx]);
        let new_trs = trs.composed(delta);
        write_trs(&mut json["nodes"][idx], &new_trs);
        local[idx] = new_trs.to_mat4();
        report.bones_baked.push(bone.clone());
    }

    // ---------- 2/3/4/5. 新 rest 全局矩阵 → 顶点烘焙 → 重算 IBM → 自洽校验
    finish_bake(json, file, &local, report, &BTreeSet::new())
}

/// 一根骨的 rest **替换**指令：新局部 TRS + 允许写回哪些字段。
///
/// 掩码是写盘侧的最后一道闸：`fields` 里没打开的字段，`bake_rest_replacements` 连碰都不碰，
/// 于是该字段保持输入 GLB 的原始 JSON（含"原本缺省则仍缺省"）。
#[derive(Clone, Debug)]
pub struct RestReplacement {
    /// 骨名（与 `nodes[*].name` 精确匹配）。
    pub bone: String,
    /// 新 rest 局部 TRS。
    pub local: Transform,
    /// 允许写回哪些字段。
    pub fields: TrsFieldMask,
}

/// 把一组骨骼局部变换**整体替换**为新 rest（A 方案 rest 重建的写盘入口）。
///
/// 与 [`bake_rest_offsets`] 的差异在第 1 步：那边是「local ∘= delta」，这里是
/// 「local := 新 rest」，且**逐字段**写——只写 [`RestReplacement::fields`] 授权的字段。
/// 第 2~5 步（新 rest 全局矩阵 → `B'·IBM` 重蒙皮 → 重算 IBM → 反读自洽校验）**共用同一份
/// 实现**，A 方案 C6「一次重建、一次重算、一次重蒙皮」因此天然成立，不存在第二份
/// `B'·IBM` 推导。
///
/// 未出现在 `replacements` 里的骨，以及出现但字段未授权的字段，**一个字节都不改写**：
/// 节点 JSON 由输入克隆而来，不写即原样，缺省字段也不会被补成显式默认值。
pub fn bake_rest_replacements(
    file: &GlbFile,
    replacements: &[RestReplacement],
) -> Result<(GlbFile, FaceRestReport)> {
    bake_rest_replacements_ex(file, replacements, &BTreeSet::new())
}

/// [`bake_rest_replacements`] 的带「不拖拽关节」版本。
///
/// `no_drag` 里的关节名（通常是全部 `face_*`）走**只重算 IBM、不拖动顶点**的路径：
/// 它们的 rest 变化来自面骨几何适配（把骨摆到脸上），不是真实姿态变化，顶点留在原处，
/// 由 `IBM' = (B')⁻¹` 保证 rest 蒙皮恒等。若照常烘焙，顶点会被 `B' · IBM` 沿骨位移
/// 整体搬走——脸皮会跟着面骨被甩到头侧，形态崩坏（mote3 默认基座实测如此）。
pub fn bake_rest_replacements_ex(
    file: &GlbFile,
    replacements: &[RestReplacement],
    no_drag: &BTreeSet<String>,
) -> Result<(GlbFile, FaceRestReport)> {
    let mut report = FaceRestReport::default();
    let mut json = file.json.clone();
    let node_count = json["nodes"].as_array().map(|a| a.len()).unwrap_or(0);
    if node_count == 0 || replacements.is_empty() {
        return Ok((
            GlbFile {
                json,
                bin: file.bin.clone(),
                version: file.version,
            },
            report,
        ));
    }

    let mut local: Vec<Mat4> = (0..node_count)
        .map(|ni| read_trs(&json["nodes"][ni]).to_mat4())
        .collect();
    for replacement in replacements {
        let bone = &replacement.bone;
        if replacement.fields.is_empty() {
            // 零授权 = 不许写（上层不该发这种指令，写盘侧也不给它开绿灯）
            continue;
        }
        let idx =
            (0..node_count).find(|&i| json["nodes"][i]["name"].as_str() == Some(bone.as_str()));
        let Some(idx) = idx else {
            report.bones_missing.push(bone.clone());
            continue;
        };
        if json["nodes"][idx].get("matrix").is_some() {
            report.bones_skipped_matrix.push(bone.clone());
            continue;
        }
        // 有效局部 TRS = 输入原始 TRS 叠加被授权字段的新值：未授权字段取输入的原始数值
        // （连"缺省"这个状态一起保持），保证"写进 JSON 的"与"喂给蒙皮的"是同一份。
        let mut effective = read_trs(&json["nodes"][idx]);
        if replacement.fields.translation {
            effective.translation = replacement.local.translation;
        }
        if replacement.fields.rotation {
            effective.rotation = replacement.local.rotation;
        }
        if replacement.fields.scale {
            effective.scale = replacement.local.scale;
        }
        write_trs_fields(&mut json["nodes"][idx], &effective, replacement.fields);
        local[idx] = effective.to_mat4();
        report.bones_baked.push(bone.clone());
    }
    if report.bones_baked.is_empty() {
        return Ok((
            GlbFile {
                json,
                bin: file.bin.clone(),
                version: file.version,
            },
            report,
        ));
    }

    finish_bake(json, file, &local, report, no_drag)
}

/// 第 2~5 步的共同实现：由局部矩阵求新全局矩阵 → 重蒙皮 → 重算 IBM → 反读校验。
fn finish_bake(
    json: Value,
    file: &GlbFile,
    local: &[Mat4],
    mut report: FaceRestReport,
    no_drag: &BTreeSet<String>,
) -> Result<(GlbFile, FaceRestReport)> {
    let node_count = json["nodes"].as_array().map(|a| a.len()).unwrap_or(0);
    let parent = build_parents(&json, node_count);
    let world = world_matrices(local, &parent);

    let mut out = GlbFile {
        json,
        bin: file.bin.clone(),
        version: file.version,
    };
    bake_skin_vertices(&mut out, &world, &mut report, no_drag)?;
    recompute_inverse_bind(&mut out, &world, &mut report)?;

    Ok((out, report))
}

/// 由 `children` 反推 `parent`。非法/越界引用一律忽略（保持宽松读入的风格）。
fn build_parents(json: &Value, node_count: usize) -> Vec<Option<usize>> {
    let mut parent = vec![None; node_count];
    let Some(nodes) = json["nodes"].as_array() else {
        return parent;
    };
    for (i, node) in nodes.iter().enumerate().take(node_count) {
        let Some(children) = node["children"].as_array() else {
            continue;
        };
        for c in children {
            let Some(ci) = c.as_u64().map(|v| v as usize) else {
                continue;
            };
            if ci < node_count && ci != i {
                parent[ci] = Some(i);
            }
        }
    }
    parent
}

/// 迭代式求全局矩阵：先沿父链收集，再反序累乘，避免深骨架递归爆栈。
fn world_matrices(local: &[Mat4], parent: &[Option<usize>]) -> Vec<Mat4> {
    let n = local.len();
    let mut world = vec![Mat4::IDENTITY; n];
    let mut done = vec![false; n];
    for start in 0..n {
        if done[start] {
            continue;
        }
        let mut chain = Vec::new();
        let mut cur = Some(start);
        while let Some(c) = cur {
            if done[c] || chain.len() > n {
                break;
            }
            chain.push(c);
            cur = parent[c];
        }
        for &ni in chain.iter().rev() {
            if done[ni] {
                continue;
            }
            world[ni] = match parent[ni] {
                Some(p) => world[p] * local[ni],
                None => local[ni],
            };
            done[ni] = true;
        }
    }
    world
}

fn mat4_from_cols(flat: &[f32]) -> Mat4 {
    let mut cols = [0.0f32; 16];
    cols.copy_from_slice(&flat[..16]);
    Mat4::from_cols_array(&cols)
}

/// 按「新 rest × 原绑定矩阵」把蒙皮顶点推到新位置，就地写回 POSITION。
///
/// 必须在重算 IBM **之前**调用：这里用的是原绑定矩阵，正是「旧绑定 → 新 rest」
/// 的那段位移，也就是捏脸真正造成的形变。
fn bake_skin_vertices(
    out: &mut GlbFile,
    world: &[Mat4],
    report: &mut FaceRestReport,
    no_drag: &BTreeSet<String>,
) -> Result<()> {
    let json = out.json.clone();
    let node_count = json["nodes"].as_array().map(|a| a.len()).unwrap_or(0);
    let skin_count = json["skins"].as_array().map(|a| a.len()).unwrap_or(0);
    if skin_count == 0 {
        return Ok(());
    }

    // node → (mesh, skin)：只有同时挂了 mesh 和 skin 的节点才走 GPU 蒙皮
    let mut mesh_skins: Vec<(usize, usize)> = Vec::new();
    for ni in 0..node_count {
        let mesh = json["nodes"][ni]["mesh"].as_u64();
        let skin = json["nodes"][ni]["skin"].as_u64();
        if let (Some(m), Some(s)) = (mesh, skin) {
            mesh_skins.push((m as usize, s as usize));
        }
    }
    if mesh_skins.is_empty() {
        return Ok(());
    }

    // 同一个 POSITION accessor 只烘焙一次（共享网格被多个节点引用时不能叠加两次）
    let mut baked_pos: BTreeSet<usize> = BTreeSet::new();

    for (mesh, skin) in mesh_skins {
        let joints: Vec<usize> = json["skins"][skin]["joints"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_u64().unwrap_or(0) as usize).collect())
            .unwrap_or_default();
        let Some(ibm_acc) = json["skins"][skin]["inverseBindMatrices"].as_u64() else {
            report
                .primitives_skipped
                .push(format!("skin {skin}: missing inverseBindMatrices"));
            continue;
        };
        let (_, ibm_flat) = out.accessor_f32(ibm_acc as usize)?;
        if ibm_flat.len() != joints.len() * 16 || joints.is_empty() {
            report.primitives_skipped.push(format!(
                "skin {skin}: inverseBindMatrices size {} != joints {}",
                ibm_flat.len(),
                joints.len()
            ));
            continue;
        }
        // 每关节的「旧绑定 → 新 rest」矩阵；`no_drag` 里的关节取单位阵，
        // 即「骨动、顶点不动」，由后面的 IBM 重算保证 rest 蒙皮恒等。
        let mut no_drag_hit = 0usize;
        let per_joint: Vec<Mat4> = (0..joints.len())
            .map(|j| {
                let node = joints[j];
                let name = json["nodes"].get(node).and_then(|n| n["name"].as_str());
                if name.map(|n| no_drag.contains(n)).unwrap_or(false) {
                    no_drag_hit += 1;
                    return Mat4::IDENTITY;
                }
                let ib = mat4_from_cols(&ibm_flat[j * 16..j * 16 + 16]);
                let w = world.get(joints[j]).copied().unwrap_or(Mat4::IDENTITY);
                w * ib
            })
            .collect();
        report.no_drag_joints += no_drag_hit;

        let prim_count = json["meshes"]
            .get(mesh)
            .and_then(|m| m["primitives"].as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        for pi in 0..prim_count {
            let prim = &json["meshes"][mesh]["primitives"][pi];
            let pos_acc = prim["attributes"]["POSITION"].as_u64();
            let jnt_acc = prim["attributes"]["JOINTS_0"].as_u64();
            let wgt_acc = prim["attributes"]["WEIGHTS_0"].as_u64();
            let (Some(pos_acc), Some(jnt_acc), Some(wgt_acc)) = (pos_acc, jnt_acc, wgt_acc) else {
                report.primitives_skipped.push(format!(
                    "mesh {mesh}/primitive {pi}: missing POSITION/JOINTS_0/WEIGHTS_0"
                ));
                continue;
            };
            let pos_acc = pos_acc as usize;
            if !baked_pos.insert(pos_acc) {
                continue;
            }

            let (pos_comps, pos) = out.accessor_f32(pos_acc)?;
            if pos_comps != 3 {
                report.primitives_skipped.push(format!(
                    "mesh {mesh}/primitive {pi}: POSITION has {pos_comps} components"
                ));
                continue;
            }
            let (jnt_comps, jnt) = out.accessor_u32(jnt_acc as usize)?;
            let (wgt_comps, wgt) = out.accessor_f32(wgt_acc as usize)?;
            if jnt_comps != 4 || wgt_comps != 4 {
                report.primitives_skipped.push(format!(
                    "mesh {mesh}/primitive {pi}: JOINTS_0/WEIGHTS_0 not VEC4"
                ));
                continue;
            }
            let vcount = pos.len() / 3;
            if jnt.len() < vcount * 4 || wgt.len() < vcount * 4 {
                report.primitives_skipped.push(format!(
                    "mesh {mesh}/primitive {pi}: skin attribute count mismatch (verts {vcount})"
                ));
                continue;
            }

            let mut new_pos = Vec::with_capacity(pos.len());
            for v in 0..vcount {
                let p0 = Vec3::new(pos[v * 3], pos[v * 3 + 1], pos[v * 3 + 2]);
                let mut acc = Vec3::ZERO;
                let mut wsum = 0.0f32;
                for k in 0..4 {
                    let w = wgt[v * 4 + k];
                    if w <= 1e-6 {
                        continue;
                    }
                    let ji = jnt[v * 4 + k] as usize;
                    let Some(m) = per_joint.get(ji) else {
                        continue;
                    };
                    acc += m.transform_point3(p0) * w;
                    wsum += w;
                }
                if wsum <= 1e-6 {
                    // 无蒙皮权重：该顶点不受骨骼控制，保持原位
                    new_pos.extend_from_slice(&[p0.x, p0.y, p0.z]);
                    report.positions_unskinned += 1;
                    continue;
                }
                let p = acc / wsum;
                new_pos.extend_from_slice(&[p.x, p.y, p.z]);
            }
            out.write_accessor_f32(pos_acc, &new_pos)?;
            report.positions_baked += vcount;
        }
    }
    Ok(())
}

/// 重算 `IBM'_j = (B'_j)⁻¹`，并从 BIN 重读做一次自洽校验。
fn recompute_inverse_bind(
    out: &mut GlbFile,
    world: &[Mat4],
    report: &mut FaceRestReport,
) -> Result<()> {
    let json = out.json.clone();
    let skin_count = json["skins"].as_array().map(|a| a.len()).unwrap_or(0);
    let mut err_max = 0.0f32;

    for skin in 0..skin_count {
        let joints: Vec<usize> = json["skins"][skin]["joints"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_u64().unwrap_or(0) as usize).collect())
            .unwrap_or_default();
        let Some(ibm_acc) = json["skins"][skin]["inverseBindMatrices"].as_u64() else {
            continue;
        };
        let ibm_acc = ibm_acc as usize;
        if joints.is_empty() {
            continue;
        }
        let mut flat = Vec::with_capacity(joints.len() * 16);
        for j in &joints {
            let w = world.get(*j).copied().unwrap_or(Mat4::IDENTITY);
            flat.extend_from_slice(&w.inverse().to_cols_array());
        }
        out.write_accessor_f32(ibm_acc, &flat)?;
        report.ibm_recomputed += joints.len();

        // 从写盘后的字节重读，避免「算完就信自己」的假绿
        let (_, back) = out.accessor_f32(ibm_acc)?;
        if back.len() != joints.len() * 16 {
            continue;
        }
        for (j, joint_node) in joints.iter().enumerate() {
            let ib = mat4_from_cols(&back[j * 16..j * 16 + 16]);
            let w = world.get(*joint_node).copied().unwrap_or(Mat4::IDENTITY);
            let prod = w * ib;
            for c in 0..4 {
                for r in 0..4 {
                    let want = if c == r { 1.0 } else { 0.0 };
                    err_max = err_max.max((prod.col(c)[r] - want).abs());
                }
            }
        }
    }
    report.bind_error_max = err_max;
    Ok(())
}
