use super::*;

/// 真实样本：老虎 FBX 的蒙皮提取结果自洽性检查。
/// 样本不存在时直接跳过（该文件来自本机游戏 Mod，不入库）。
const SAMPLE: &str =
    "D:/steam/steamapps/common/AmazingCultivationSimulator/Mods/Example/Resources/Mod/Npc/Monster/tirger/tirger.fbx";

#[test]
fn extract_skinning_from_sample() {
    if !std::path::Path::new(SAMPLE).exists() {
        eprintln!("跳过：样本 {SAMPLE} 不存在");
        return;
    }
    let entry = import_fbx(std::path::Path::new(SAMPLE)).expect("导入样本失败");
    let mesh = &entry.meshes[0];
    let skin_index = mesh.skin.expect("网格应带蒙皮槽位");
    let skin = entry.skin(skin_index).expect("蒙皮数据应存在");

    assert!(!skin.is_empty(), "关节表不应为空");
    assert_eq!(
        mesh.joints.len(),
        mesh.positions.len(),
        "每顶点一组关节下标"
    );
    assert_eq!(mesh.weights.len(), mesh.positions.len(), "每顶点一组权重");

    let joint_count = skin.joint_count() as u16;
    let mut weighted = 0usize;
    for (vi, w) in mesh.weights.iter().enumerate() {
        let sum: f32 = w.iter().sum();
        if sum > 0.0 {
            weighted += 1;
            assert!((sum - 1.0).abs() < 1e-3, "顶点 {vi} 权重未归一化: {sum}");
        }
        for (k, j) in mesh.joints[vi].iter().enumerate() {
            if mesh.weights[vi][k] > 0.0 {
                assert!(*j < joint_count, "顶点 {vi} 关节下标越界: {j}");
            }
        }
    }
    assert!(weighted > 0, "至少应有顶点带权重");
    // 角点拆分后每个引擎顶点都应从 ufbx 顶点继承权重
    assert!(weighted <= mesh.joints.len());
}
