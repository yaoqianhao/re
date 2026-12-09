//! M2 F16：**真四足资产** `Akita_IP.fbx` 的结构计数冒烟。
//!
//! 为什么 `#[ignore]`：这份 FBX 有 24.8 MiB，且按 D5=A 决定**不入仓**
//! （`assets/Animation/` 见 `.gitignore:17`），CI / 干净检出上根本没有它。
//! 主测试流里跑它只会变成「看运气红」，所以隔离在 ignore 组，按需手动取证：
//!
//! ```text
//! cargo test -p r3e-asset --test quadruped_asset_smoke -- --ignored --nocapture
//! ```
//!
//! 这里锁的是 `docs/未完成/M2_F_PLAN.md` §20.1 的真值表口径：骨骼 52、clip 88
//! （全部 `Arm_Dog|` 前缀）、bbox X 0.2249 × Y 0.6383 × Z 0.9689 m、
//! 16202 顶点 / 7918 三角。声明样板 `assets/labs/anim_quadruped/quadruped.r3e.json`
//! 折用的 Walk/Trot/Idle 三个片段必须真实存在——声明写错名字时，运行期只会
//! 退化到默认片段，静默得几乎看不出来，所以由这条测试兜住。

use std::path::Path;

use r3e_asset::AssetLibrary;

/// 相对本 crate 的资产路径（`crates/r3e-asset` → 仓库根 `assets/`）。
const AKITA: &str = "../../assets/Animation/Akita_IP.fbx";

#[test]
#[ignore = "需要本地 assets/Animation/Akita_IP.fbx（24.8 MiB，D5=A 不入仓）；用 --ignored 手动跑"]
fn akita_quadruped_structure_counts() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(AKITA);
    assert!(
        path.is_file(),
        "缺资产：{}（D5=A 决定资产不入仓，请把文件放回该路径，或用 --asset 指向本地副本）",
        path.display()
    );

    let mut library = AssetLibrary::new();
    let id = library
        .load(&path)
        .unwrap_or_else(|e| panic!("Akita_IP.fbx 应能导入，实际失败: {e}"));
    let entry = library
        .get(id)
        .unwrap_or_else(|| panic!("导入后应能按 id {id:?} 取回资产条目"));

    // 骨架：52 骨（dump 的「骨骼表 #0 Arm_Dog 52 关节」）
    let (skinned_meshes, joints) = entry.skin_stats();
    assert_eq!(skinned_meshes, 1, "Akita 应恰好一张蒙皮网格");
    assert_eq!(joints, 52, "关节总数应为 52");
    assert_eq!(
        entry.skins.len(),
        1,
        "应恰好一张骨骼表（dump 的 `#0 \"Arm_Dog\"`）"
    );

    // 节点树：55 节点 = 52 骨 + 角色根等 3 个非骨节点（dump-anim 的「节点 55」）
    assert_eq!(
        entry.nodes.len(),
        55,
        "节点总数应为 55（52 骨 + 3 个非骨节点）"
    );

    // clip：88 个 AnimationStack，全部 `Arm_Dog|` 前缀
    assert_eq!(entry.animations.len(), 88, "动画栈应为 88 个");
    let bad: Vec<&str> = entry
        .animations
        .iter()
        .map(|a| a.name.as_str())
        .filter(|n| !n.starts_with("Arm_Dog|"))
        .collect();
    assert!(
        bad.is_empty(),
        "所有片段名都应带 `Arm_Dog|` 前缀，异常: {bad:?}"
    );

    // 声明样板里点名折用的三个片段必须真实存在（写错名字会静默退化到默认片段）
    for clip in ["Arm_Dog|Walk_F_IP", "Arm_Dog|Trot_F_IP", "Arm_Dog|Idle_1"] {
        assert!(
            entry.animation(clip).is_some(),
            "样板声明点名的片段 `{clip}` 不存在于资产里"
        );
    }
    // 时长口径与 dump 一致：Walk 1.00s / Trot 0.83s / Idle_1 4.17s
    for (clip, want) in [
        ("Arm_Dog|Walk_F_IP", 1.00f32),
        ("Arm_Dog|Trot_F_IP", 0.83),
        ("Arm_Dog|Idle_1", 4.17),
    ] {
        let got = entry.animation(clip).map(|a| a.duration).unwrap_or(-1.0);
        assert!(
            (got - want).abs() <= 0.02,
            "`{clip}` 时长应为 {want}s，实测 {got}s"
        );
    }

    // 体尺：bbox 尺寸（米）；unit_meters=1.0 的换算已由导入器完成
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for mesh in &entry.meshes {
        for i in 0..3 {
            min[i] = min[i].min(mesh.aabb_min[i]);
            max[i] = max[i].max(mesh.aabb_max[i]);
        }
    }
    let size = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    let want = [0.2249f32, 0.6383, 0.9689];
    for i in 0..3 {
        assert!(
            (size[i] - want[i]).abs() <= 1e-3,
            "bbox 第 {i} 轴应为 {:.4}m，实测 {:.4}m（整体 {size:?}）",
            want[i],
            size[i]
        );
    }

    // 顶点 / 三角：dump 的「16202 顶点（源文件 4065）」「7918 三角（源 face 4142，四边面拆二）」
    assert_eq!(entry.vertex_total(), 16202, "顶点总数应为 16202（拆角后）");
    assert_eq!(entry.triangle_total(), 7918, "三角总数应为 7918");

    println!(
        "Akita 实测：骨 {} / 节点 {} / clip {} / bbox {:?} / 顶点 {} / 三角 {}",
        joints,
        entry.nodes.len(),
        entry.animations.len(),
        size.map(|v| (v * 10_000.0).round() / 10_000.0),
        entry.vertex_total(),
        entry.triangle_total()
    );
}
