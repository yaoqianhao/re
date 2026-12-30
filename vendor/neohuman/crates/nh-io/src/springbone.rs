//! `VRMC_springBone` 物理弹簧导出（VRM 1.0 扩展，schema `VRMC_springBone`）。
//!
//! 为什么必须有这一层：软链骨（`nh_*_soft_*`）只写 `node.extras.nh_soft_chain`，
//! 那是**我方可读的自有记录**，不是任何引擎的标准格式。资产进 Unity/UniVRM、
//! three.js、Babylon 等宿主后，骨链是一条纯静态骨架——头发不会摆，动作里就是
//! 一片硬壳。本模块把自有记录翻译成 VRM 1.0 的 `VRMC_springBone`：
//!
//! - 每条软链 → 一条 `spring`（`joints` 按节号升序，参数逐链独立，多链件的每组
//!   各拿一份 stiffness/dragForce，不会互相串味）；
//! - 头/颈/肩/胸 四组 capsule → 四个 `colliderGroup`，全部挂到每条 spring 的
//!   `colliderGroups`：发梢不再穿肩穿胸；
//! - 全部输出按 `BTreeMap` 定序、无时间戳，同配方两次导出逐字节一致。
//!
//! 硬约束：本模块**只写 `extensions` / `extensionsUsed`**，不碰 `extras.neohuman`
//! （那由各落地通道按子键读改写，整体赋值会清空兄弟键）。

use glam::{Mat4, Quat, Vec3};
use nh_core::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// VRM 1.0 物理扩展名。
pub const VRMC_SPRING_BONE: &str = "VRMC_springBone";

/// 弹簧导出结果（供 emit 打印与测试断言）。
#[derive(Debug, Default, Clone)]
pub struct SpringBoneReport {
    /// 导出的弹簧链数（多链件每组算一条）。
    pub springs: usize,
    /// 弹簧链骨总数。
    pub joints: usize,
    /// 碰撞体数。
    pub colliders: usize,
    /// 碰撞体组数。
    pub collider_groups: usize,
    /// 因父链断开被跳过的链（wearable/组），最多记 6 条。
    pub skipped: Vec<String>,
}

/// 弹簧参数换算：自有记录的 `0..1` 口径 → VRM 的物理量纲。
///
/// - `stiffness`：VRM 取值范围约 `0..4`，自有记录满量程 1.0 对应 4.0；
/// - `damping`：自有记录即 VRM 的 `dragForce`（同为 0..1，阻尼比口径一致）；
/// - `gravity`：自有记录 1.0 = 标准重力，VRM `gravityPower` 同为无量纲倍率。
fn stiffness_to_vrm(v: f32) -> f32 {
    (v.clamp(0.0, 1.0) * 4.0 * 1e6).round() / 1e6
}

fn round6(v: f32) -> f64 {
    (v as f64 * 1e6).round() / 1e6
}

/// 节点局部平移。
fn node_translation(n: &Value) -> Vec3 {
    let t = n["translation"].as_array();
    let g = |i: usize| {
        t.and_then(|a| a.get(i))
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32
    };
    Vec3::new(g(0), g(1), g(2))
}

fn node_rotation(n: &Value) -> Quat {
    let r = n["rotation"].as_array();
    let g = |i: usize| {
        r.and_then(|a| a.get(i))
            .and_then(Value::as_f64)
            .unwrap_or(if i == 3 { 1.0 } else { 0.0 }) as f32
    };
    let q = Quat::from_xyzw(g(0), g(1), g(2), g(3));
    if q.length_squared() > 1e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// 节点到父节点的局部矩阵（不含父级，用于累乘）。
fn local_matrix(n: &Value) -> Mat4 {
    Mat4::from_scale_rotation_translation(Vec3::ONE, node_rotation(n), node_translation(n))
}

/// 逐节点世界矩阵与父索引。
fn world_and_parent(nodes: &[Value]) -> (Vec<Mat4>, Vec<usize>) {
    let mut parent = vec![usize::MAX; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        for c in n["children"].as_array().into_iter().flatten() {
            if let Some(ci) = c.as_u64() {
                if (ci as usize) < nodes.len() {
                    parent[ci as usize] = i;
                }
            }
        }
    }
    let mut world = vec![Mat4::IDENTITY; nodes.len()];
    // 骨树按前序落盘时父索引恒小于子索引，正序一遍即可；乱序文件退回逐个上溯，
    // 上溯有长度上限，环形父子引用不会死循环。
    for (i, slot) in world.iter_mut().enumerate() {
        let mut chain = Vec::new();
        let mut cur = i;
        let mut guard = 0usize;
        while cur != usize::MAX && guard <= nodes.len() {
            chain.push(cur);
            cur = parent[cur];
            guard += 1;
        }
        let mut m = Mat4::IDENTITY;
        for idx in chain.iter().rev() {
            m *= local_matrix(&nodes[*idx]);
        }
        *slot = m;
    }
    (world, parent)
}

/// 一根碰撞骨的描述：节点名 → (半径系数)。
///
/// 半径不写死毫米数，而是按该骨段长 × 系数派生：体型（`body_shape` 身高/肩宽）
/// 一变，碰撞体自己跟着变，不会出现「高个子头发穿肩、矮个子头发悬空」。
const COLLIDER_BONES: &[(&str, &str, f32)] = &[
    // (节点名, 组名, 半径 / 骨段长)
    ("head", "head", 0.55),
    ("neck_01", "neck", 0.45),
    ("clavicle_l", "shoulder_l", 0.30),
    ("clavicle_r", "shoulder_r", 0.30),
    ("spine_03", "chest", 0.55),
    // 裙摆/衣摆用：髋与大腿，避免软链穿过腿
    ("pelvis", "pelvis", 0.50),
    ("thigh_l", "thigh_l", 0.40),
    ("thigh_r", "thigh_r", 0.40),
];

/// 构建 `VRMC_springBone`。
///
/// 返回 `None` 表示没有任何软链骨（无头发/无软性件的产物不写空扩展）。
pub fn build(json: &Value) -> Option<(Value, SpringBoneReport)> {
    let nodes = json["nodes"].as_array()?;
    let mut report = SpringBoneReport::default();

    // ---- 1. 收集软链：按 (wearable, group) 归并，节号升序
    // 键排序保证输出定序，与节点写入顺序无关。
    let mut chains: BTreeMap<(String, u32), Vec<(usize, Value)>> = BTreeMap::new();
    let mut node_of_name: BTreeMap<String, usize> = BTreeMap::new();
    for (i, n) in nodes.iter().enumerate() {
        if let Some(name) = n["name"].as_str() {
            node_of_name.insert(name.to_string(), i);
        }
        let Some(st) = n.get("extras").and_then(|e| e.get("nh_soft_chain")) else {
            continue;
        };
        let wearable = st["wearable"].as_str().unwrap_or("hair").to_string();
        let group = st["group"].as_u64().unwrap_or(0) as u32;
        let seg = st["segment"].as_u64().unwrap_or(0) as u32;
        chains
            .entry((wearable, group))
            .or_default()
            .push((seg as usize, st.clone()));
    }
    if chains.is_empty() {
        return None;
    }

    let (world, parent) = world_and_parent(nodes);

    // ---- 2. 碰撞体 + 碰撞体组（头/颈/左右肩/胸，各自成组）
    let mut colliders: Vec<Value> = Vec::new();
    let mut collider_groups: Vec<Value> = Vec::new();
    let mut group_index_of: BTreeMap<String, usize> = BTreeMap::new();
    for (bone, group_name, radius_frac) in COLLIDER_BONES {
        let Some(ni) = node_of_name.get(*bone).copied() else {
            continue;
        };
        // 骨段长：优先取子节点距离，无子节点（head）时用 0.15m 兜底
        let seg_len = nodes[ni]["children"]
            .as_array()
            .and_then(|c| c.first())
            .and_then(Value::as_u64)
            .map(|ci| (world[ci as usize].w_axis.truncate() - world[ni].w_axis.truncate()).length())
            .filter(|d| *d > 1e-4)
            .unwrap_or(0.15);
        let radius = seg_len * radius_frac;
        // capsule 的 offset / tail 在**节点局部空间**：沿本节点局部 +Y 取长度，
        // 与 VRM 惯例一致（bone 的 Y 轴即骨长方向）。
        colliders.push(json!({
            "node": ni,
            "shape": {
                "capsule": {
                    "offset": [0.0, 0.0, 0.0],
                    "radius": round6(radius),
                    "tail": [0.0, round6(seg_len), 0.0],
                }
            }
        }));
        group_index_of.insert(group_name.to_string(), collider_groups.len());
        collider_groups.push(json!({
            "name": format!("nh_{group_name}"),
            "colliders": [colliders.len() - 1],
        }));
    }
    report.colliders = colliders.len();
    report.collider_groups = collider_groups.len();
    let all_groups: Vec<usize> = (0..collider_groups.len()).collect();

    // ---- 3. 每条链一条 spring
    let total_groups = chains
        .keys()
        .map(|(w, _)| w.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let mut springs: Vec<Value> = Vec::new();
    for ((wearable, group), mut items) in chains {
        items.sort_by_key(|(seg, _)| *seg);
        let st0 = &items[0].1;
        // 逐节校验父链连续：第 n 节必须挂在第 n-1 节下，否则物理链会断在半空
        let mut joints: Vec<usize> = Vec::new();
        let mut prev: Option<usize> = None;
        let mut broken = false;
        for (seg, _) in &items {
            let name = if st0["groups"].as_u64().unwrap_or(1) > 1 {
                format!("nh_{wearable}_soft_g{group:02}_{seg:02}")
            } else {
                format!("nh_{wearable}_soft_{seg:02}")
            };
            let Some(ni) = node_of_name.get(&name).copied() else {
                broken = true;
                break;
            };
            if let Some(p) = prev {
                if parent[ni] != p {
                    broken = true;
                    break;
                }
            }
            joints.push(ni);
            prev = Some(ni);
        }
        // 单节链照导：VRM 允许 1 节 spring（发饰/短饰件就是这种），只是摆幅小，
        // 丢掉它会留下「有骨无物理」的漏挂。真正无解的是断链。
        if broken || joints.is_empty() {
            // wearable={wearable} group={group} broken={broken} joints={}", joints.len());
            if report.skipped.len() < 6 {
                report.skipped.push(format!("{wearable}/组{group}"));
            }
            continue;
        }
        let name = if total_groups > 1 || st0["groups"].as_u64().unwrap_or(1) > 1 {
            format!("nh_{wearable}_g{group:02}")
        } else {
            format!("nh_{wearable}")
        };
        // 每链独立参数：多链件的组覆盖已经在软链记录里各自落值，这里直接取本条链首节
        let stiffness = st0["stiffness"].as_f64().unwrap_or(0.4) as f32;
        let damping = st0["damping"].as_f64().unwrap_or(0.5) as f32;
        let gravity = st0["gravity"].as_f64().unwrap_or(1.0) as f32;
        report.joints += joints.len();
        springs.push(json!({
            "name": name,
            "joints": joints.iter().map(|j| json!(*j)).collect::<Vec<_>>(),
            "colliderGroups": all_groups.iter().map(|g| json!(*g)).collect::<Vec<_>>(),
            "stiffness": round6(stiffness_to_vrm(stiffness)),
            "gravityPower": round6(gravity),
            "gravityDir": [0.0, -1.0, 0.0],
            "dragForce": round6(damping.clamp(0.0, 1.0)),
            "hitRadius": 0.02,
        }));
    }
    report.springs = springs.len();
    if springs.is_empty() {
        return None;
    }

    let ext = json!({
        "specVersion": "1.0",
        "colliders": colliders,
        "colliderGroups": collider_groups,
        "springs": springs,
    });
    Some((ext, report))
}

/// 把 `VRMC_springBone` 写进 glTF 根：**只动 `extensionsUsed` 与 `extensions`**。
///
/// 幂等：已存在同名扩展时整体替换（重跑 emit 不会叠加出重复链）。
pub fn apply(json: &mut Value) -> Result<Option<SpringBoneReport>> {
    let Some((ext, report)) = build(json) else {
        return Ok(None);
    };
    let obj = json
        .as_object_mut()
        .ok_or_else(|| nh_core::Error::Gltf("glTF 根节点不是对象".into()))?;
    let used = obj
        .entry("extensionsUsed")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(arr) = used.as_array_mut() {
        if !arr.iter().any(|v| v.as_str() == Some(VRMC_SPRING_BONE)) {
            arr.push(json!(VRMC_SPRING_BONE));
        }
    }
    let exts = obj
        .entry("extensions")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| nh_core::Error::Gltf("glTF extensions 不是对象".into()))?;
    exts.insert(VRMC_SPRING_BONE.to_string(), ext);
    Ok(Some(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soft_node(
        name: &str,
        wearable: &str,
        group: u32,
        seg: u32,
        segs: u32,
        groups: u32,
    ) -> Value {
        json!({
            "name": name,
            "translation": [0.0, -0.12, 0.0],
            "extras": {
                "nh_soft_chain": {
                    "wearable": wearable,
                    "segment": seg,
                    "segments": segs,
                    "group": group,
                    "groups": groups,
                    "stiffness": 0.4,
                    "damping": 0.5,
                    "gravity": 1.0,
                }
            }
        })
    }

    fn skeleton(multi: bool) -> Value {
        let mut nodes = vec![
            json!({"name": "root", "children": [1]}),
            json!({"name": "head", "children": [2]}),
            json!({"name": "neck_01", "translation": [0.0, 0.1, 0.0], "children": [3]}),
            json!({"name": "clavicle_l", "translation": [0.1, 0.0, 0.0]}),
        ];
        if multi {
            let head_children = [json!(4), json!(7)];
            // 组 0：4..6
            for seg in 1..=3u32 {
                nodes.push(soft_node(
                    &format!("nh_hair_soft_g00_{seg:02}"),
                    "hair",
                    0,
                    seg,
                    3,
                    2,
                ));
                let idx = nodes.len() - 1;
                if seg < 3 {
                    nodes[idx]["children"] = json!([idx + 1]);
                }
            }
            // 组 1：7..9
            for seg in 1..=3u32 {
                nodes.push(soft_node(
                    &format!("nh_hair_soft_g01_{seg:02}"),
                    "hair",
                    1,
                    seg,
                    3,
                    2,
                ));
                let idx = nodes.len() - 1;
                if seg < 3 {
                    nodes[idx]["children"] = json!([idx + 1]);
                }
            }
            nodes[1]["children"] = json!(head_children.to_vec());
        } else {
            for seg in 1..=4u32 {
                nodes.push(soft_node(
                    &format!("nh_hair_soft_{seg:02}"),
                    "hair",
                    0,
                    seg,
                    4,
                    1,
                ));
                let idx = nodes.len() - 1;
                if seg < 4 {
                    nodes[idx]["children"] = json!([idx + 1]);
                }
            }
            nodes[1]["children"] = json!([4]);
        }
        json!({ "asset": {"version": "2.0"}, "nodes": nodes })
    }

    #[test]
    fn single_chain_writes_one_spring_and_colliders() {
        let mut j = skeleton(false);
        let rep = apply(&mut j).unwrap().expect("应写出弹簧扩展");
        assert_eq!(rep.springs, 1);
        assert_eq!(rep.joints, 4);
        assert!(rep.colliders >= 2, "头颈碰撞体至少要生成");
        let ext = &j["extensions"][VRMC_SPRING_BONE];
        assert_eq!(ext["specVersion"], "1.0");
        assert_eq!(ext["springs"][0]["name"], "nh_hair");
        // 单链件的 colliderGroups 引用全部组
        assert_eq!(
            ext["springs"][0]["colliderGroups"]
                .as_array()
                .unwrap()
                .len(),
            rep.collider_groups
        );
        assert!(j["extensionsUsed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == VRMC_SPRING_BONE));
    }

    #[test]
    fn multi_chain_writes_one_spring_per_group_and_is_idempotent() {
        let mut j = skeleton(true);
        let rep = apply(&mut j).unwrap().expect("多链应写出两条弹簧");
        assert_eq!(rep.springs, 2);
        let first = j["extensions"][VRMC_SPRING_BONE].clone();
        // 重跑不得叠加重复链
        apply(&mut j).unwrap();
        assert_eq!(j["extensions"][VRMC_SPRING_BONE], first);
        let springs = j["extensions"][VRMC_SPRING_BONE]["springs"]
            .as_array()
            .unwrap()
            .clone();
        let names: Vec<&str> = springs.iter().filter_map(|s| s["name"].as_str()).collect();
        assert_eq!(names, vec!["nh_hair_g00", "nh_hair_g01"]);
        // 每链 3 节，互不共享骨
        for s in &springs {
            assert_eq!(s["joints"].as_array().unwrap().len(), 3);
        }
        assert_ne!(springs[0]["joints"], springs[1]["joints"]);
    }

    #[test]
    fn broken_parent_link_is_skipped_not_silently_wired() {
        let mut j = skeleton(true);
        // 把组 0 第 3 节改挂到根上（原父链断开），制造断链
        j["nodes"][5]["children"] = json!([]);
        j["nodes"][0]["children"] = json!([1, 6]);
        let rep = apply(&mut j).unwrap().expect("组 1 完好，仍应导出");
        assert_eq!(rep.springs, 1);
        assert_eq!(rep.skipped, vec!["hair/组0".to_string()]);
    }

    #[test]
    fn no_soft_chain_means_no_extension() {
        let mut j = json!({"asset": {"version": "2.0"}, "nodes": [{"name": "head"}]});
        assert!(apply(&mut j).unwrap().is_none());
        assert!(j.get("extensionsUsed").is_none());
    }
}
