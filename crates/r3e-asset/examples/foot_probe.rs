//! 脚部锚点探针：实测「脚踝 → 脚底」的垂直厚度（`§19 F09` 的真值来源）。
//!
//! # 为什么需要它
//!
//! IK 的目标点必须是**脚底**贴地，而两骨骼链的末端是**脚踝**。两者相差一个脚掌
//! 厚度：拿 `0` 当偏移就等于把脚踝按到地表上，脚掌自然埋进地里。这个厚度是资产
//! 属性（绑定姿态下脚踝到脚底的距离），必须实测，不能凭感觉填常量。
//!
//! # 口径
//!
//! 全部在**绑定姿态**下量：节点世界矩阵由 `AssetEntry::nodes` 的局部 TRS 沿父链
//! 累乘得到（不是动画采样值），顶点用导入时已烘焙到资产世界空间的 `positions`。
//!
//! * `脚踝 y`：节点名匹配 `foot` / `ankle` 的世界 `y`；
//! * `脚底 y`：该脚踝权重 > `W_MIN` 的顶点里最低的 `y`（没有蒙皮顶点时退回
//!   子孙节点里名字含 `claw` / `toe` / `ball` 的最低 `y`）；
//! * `厚度 = 脚踝 y - 脚底 y`，负值按 `0` 记（绑定姿态下脚踝本来就在脚底之下）。
//!
//! # 用法
//!
//! ```text
//! cargo run -p r3e-asset --example foot_probe -- assets/Animation/Akita_IP.fbx
//! ```
//!
//! 资产不入仓（F16 决策 D5），所以本探针只在本地有资产时才有真值可打印；
//! 它没有退出码约定，纯只读打印。

use std::collections::HashMap;

use r3e_core::Mat4;

/// 判定顶点归属某脚踝关节的权重下限。
const W_MIN: f32 = 0.5;

/// 名字里带这些片段的节点算「脚踝」。
const ANKLE_HINTS: [&str; 2] = ["foot", "ankle"];
/// 名字里带这些片段的节点算「脚掌末端」（没有蒙皮顶点时的回退口径）。
const TOE_HINTS: [&str; 3] = ["claw", "toe", "ball"];

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("用法: foot_probe <file.fbx> [更多文件...]");
        std::process::exit(2);
    }
    args.sort();
    for path in args {
        println!("==== {path}");
        match r3e_asset::import_fbx(std::path::Path::new(&path)) {
            Ok(entry) => report(&entry),
            Err(err) => println!("  导入失败: {err}"),
        }
    }
}

fn report(entry: &r3e_asset::AssetEntry) {
    let world = node_worlds(entry);
    let mut printed = 0usize;
    for (i, node) in entry.nodes.iter().enumerate() {
        let lower = node.name.to_ascii_lowercase();
        if !ANKLE_HINTS.iter().any(|h| lower.contains(h)) {
            continue;
        }
        let ankle_y = world[i].w_axis.y;
        let sole_vertex = sole_from_skin(entry, node.index);
        let sole_bones = lowest_descendant(entry, &world, node.index);
        let (sole_y, source) = match (sole_vertex, sole_bones) {
            (Some(v), _) => (v, "蒙皮顶点"),
            (None, Some(v)) => (v, "末端骨"),
            (None, None) => (ankle_y, "无（回退 0）"),
        };
        let thickness = (ankle_y - sole_y).max(0.0);
        println!(
            "  [{}] y={:.4} 脚底 y={:.4}（{}）厚度={:.4} m",
            node.path, ankle_y, sole_y, source, thickness
        );
        printed += 1;
    }
    if printed == 0 {
        println!("  未发现名字含 {:?} 的节点", ANKLE_HINTS);
    }
    // 全体网格最低点：交叉验证「脚底就是资产最低点」这条假设是否成立
    let lowest = entry
        .meshes
        .iter()
        .flat_map(|m| m.positions.iter().map(|p| p[1]))
        .fold(f32::INFINITY, f32::min);
    if lowest.is_finite() {
        println!("  全网格最低顶点 y={lowest:.4}");
    }
}

/// 每个节点的绑定姿态世界矩阵（沿父链累乘局部 TRS）。
fn node_worlds(entry: &r3e_asset::AssetEntry) -> Vec<Mat4> {
    let mut cache: HashMap<u32, Mat4> = HashMap::new();
    (0..entry.nodes.len())
        .map(|i| world_of(entry, &mut cache, entry.nodes[i].index))
        .collect()
}

fn world_of(entry: &r3e_asset::AssetEntry, cache: &mut HashMap<u32, Mat4>, index: u32) -> Mat4 {
    if let Some(m) = cache.get(&index) {
        return *m;
    }
    let Some(node) = entry.nodes.iter().find(|n| n.index == index) else {
        return Mat4::IDENTITY;
    };
    let local = Mat4::from_scale_rotation_translation(
        r3e_core::Vec3::from(node.scale),
        r3e_core::Quat::from_array(node.rotation),
        r3e_core::Vec3::from(node.position),
    );
    let m = match node.parent {
        // 父节点可能排在子节点之后：递归求，父链有限不会爆栈
        Some(parent) => world_of(entry, cache, parent) * local,
        None => local,
    };
    cache.insert(index, m);
    m
}

/// 该关节名下权重 > `W_MIN` 的顶点里最低的 `y`。
fn sole_from_skin(entry: &r3e_asset::AssetEntry, node_index: u32) -> Option<f32> {
    let mut lowest = f32::INFINITY;
    for mesh in &entry.meshes {
        let Some(skin_index) = mesh.skin else {
            continue;
        };
        let Some(skin) = entry.skin(skin_index) else {
            continue;
        };
        // 关节槽位 = SkinData.joints 的下标，顶点里的 joints 就是这个下标
        let slots: Vec<usize> = skin
            .joints
            .iter()
            .enumerate()
            .filter(|(_, j)| j.node_index == node_index)
            .map(|(i, _)| i)
            .collect();
        if slots.is_empty() {
            continue;
        }
        for (vi, pos) in mesh.positions.iter().enumerate() {
            let Some(j) = mesh.joints.get(vi) else {
                continue;
            };
            let Some(w) = mesh.weights.get(vi) else {
                continue;
            };
            let hit = slots.iter().any(|slot| {
                j.iter()
                    .zip(w.iter())
                    .any(|(&jj, &ww)| jj as usize == *slot && ww > W_MIN)
            });
            if hit {
                lowest = lowest.min(pos[1]);
            }
        }
    }
    lowest.is_finite().then_some(lowest)
}

/// 该节点的子孙里名字含 `claw` / `toe` / `ball` 的最低世界 `y`。
fn lowest_descendant(entry: &r3e_asset::AssetEntry, world: &[Mat4], index: u32) -> Option<f32> {
    let mut lowest = f32::INFINITY;
    for (i, node) in entry.nodes.iter().enumerate() {
        let lower = node.name.to_ascii_lowercase();
        if !TOE_HINTS.iter().any(|h| lower.contains(h)) {
            continue;
        }
        if !is_descendant(entry, node.index, index) {
            continue;
        }
        lowest = lowest.min(world[i].w_axis.y);
    }
    lowest.is_finite().then_some(lowest)
}

/// `child` 是否在 `ancestor` 之下（不含自身）。
fn is_descendant(entry: &r3e_asset::AssetEntry, child: u32, ancestor: u32) -> bool {
    let mut cur = entry
        .nodes
        .iter()
        .find(|n| n.index == child)
        .and_then(|n| n.parent);
    let mut guard = 0usize;
    while let Some(parent) = cur {
        if parent == ancestor {
            return true;
        }
        guard += 1;
        if guard > entry.nodes.len() {
            return false;
        }
        cur = entry
            .nodes
            .iter()
            .find(|n| n.index == parent)
            .and_then(|n| n.parent);
    }
    false
}
