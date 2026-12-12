//! `KHR_node_visibility` 的导入侧契约（B6 第一步）。
//!
//! 这三个样例（`NodeVisibilityTest` / `CubeVisibility` / `LightVisibility`）在 B6 之前
//! 是「靠跳过校验蒙过去」的：`gltf` crate 不认识这个扩展 → 严格校验失败 →
//! `load_after_strict_failure` 走 `from_slice_without_validation` → 解析成功，但
//! `visible: false` 没有任何消费方，隐藏节点照旧进场景。
//!
//! 接的时候有一条最容易漏的语义：**不可见会传给后代**（规范原文：若节点不可见，
//! 其所有后代也不可见）。`NodeVisibilityTest` 正是为这条设计的，而且用了两组对照：
//!
//! * 节点 10 **自己声明 `visible: true`**，但 8 → 9 两代祖先都是 `visible: false`
//!   —— 有效可见性必须是 **false**。「只看自己那一行」的实现会把它当成可见；
//! * 节点 4 的扩展是一个**空对象**（`visible` 未定义）—— 缺省是 `true`，
//!   不能把「有扩展但没字段」误读成 false。
//!
//! 因此 `NodeAsset::visible` 存的是**沿父链算过**的有效值，而不是本节点自己的声明。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry};

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

fn load(model: &str) -> Option<AssetEntry> {
    let path = sample(model)?;
    Some(import_gltf(&path).unwrap_or_else(|e| panic!("{model} 导入失败: {e}")))
}

/// 按 glTF 里的节点名取一个节点的有效可见性。
fn visible_of(entry: &AssetEntry, name: &str) -> bool {
    entry
        .nodes
        .iter()
        .find(|n| n.name == name)
        .unwrap_or_else(|| panic!("找不到节点 `{name}`"))
        .visible
}

#[test]
fn inheritance_beats_the_nodes_own_declaration() {
    let Some(entry) = load("NodeVisibilityTest") else {
        eprintln!("跳过：缺少 NodeVisibilityTest 样例");
        return;
    };

    // 1. 自己 false：直接不可见。
    assert!(!visible_of(&entry, "visible:false"));
    // 2. 自己 `visible: true`，但父链 8(false) → 9(false) 全是 false：
    //    有效值必须是 false。只读自己那一行的实现会在这里翻车。
    let node10 = entry
        .nodes
        .iter()
        .find(|n| n.name == "visible:true" && n.mesh.is_some())
        .expect("节点 10 应挂着 mesh");
    assert_eq!(node10.index, 10);
    assert!(
        !node10.visible,
        "节点 10 声明 visible:true，但祖先 8 → 9 都不可见，有效值必须是 false"
    );

    // 3. `visible` 未定义（扩展是空对象）→ 缺省 true。
    let node4 = entry
        .nodes
        .iter()
        .find(|n| n.index == 4)
        .expect("节点 4 应存在");
    assert!(node4.visible, "`visible` 未定义时缺省可见，不能读成 false");
}

#[test]
fn mesh_nodes_carry_the_effective_flag() {
    let Some(entry) = load("NodeVisibilityTest") else {
        eprintln!("跳过：缺少 NodeVisibilityTest 样例");
        return;
    };
    // 该样例 8 个网格节点，期望值逐条列出（顺序 = 节点下标）：
    //   节点 1 / 4 / 5 可见；节点 2 / 6 / 10 / 13 / 14 不可见。
    let expect: [(u32, bool); 8] = [
        (1, true),
        (2, false),
        (4, true),
        (5, true),
        (6, false),
        (10, false),
        (13, false),
        (14, false),
    ];
    for (index, want) in expect {
        let node = entry
            .nodes
            .iter()
            .find(|n| n.index == index)
            .unwrap_or_else(|| panic!("节点 {index} 不存在"));
        assert_eq!(node.visible, want, "节点 {index} 的有效可见性");
        assert!(node.mesh.is_some(), "节点 {index} 应挂网格");
    }
}

#[test]
fn cube_sample_hides_the_invisible_cube_only() {
    let Some(entry) = load("CubeVisibility") else {
        eprintln!("跳过：缺少 CubeVisibility 样例");
        return;
    };
    assert!(!visible_of(&entry, "InvisibleCube"));
    assert!(visible_of(&entry, "AnimatedVisibility"));
    assert!(visible_of(&entry, "VisibleCube"));
    // 扩展只写在两个节点上，但 `InvisibleCube` 有**两层后代**（节点 2、3 自己没声明），
    // 所以不可见的节点应当是 1 / 2 / 3 三个 —— 这正是「继承」与「只看自己」的分界。
    let hidden: Vec<u32> = entry
        .nodes
        .iter()
        .filter(|n| !n.visible)
        .map(|n| n.index)
        .collect();
    assert_eq!(hidden, vec![1, 2, 3], "隐藏集合应是 InvisibleCube 及其后代");
    // 三个节点共用同一个 glTF mesh：本仓按「一节点一 MeshAsset」展开，因此每条
    // 网格资产都能各自带上自己的可见性，不会互相覆盖。
    assert_eq!(
        entry.meshes.len(),
        5,
        "5 个 mesh 节点各成一条 MeshAsset（其中三条引用同一个 mesh 0）"
    );
}

#[test]
fn lights_inherit_visibility_so_their_nodes_are_hidden() {
    let Some(entry) = load("LightVisibility") else {
        eprintln!("跳过：缺少 LightVisibility 样例");
        return;
    };
    // 样例：节点 1 = InvisibleLight(false)，2 / 3 是它的后代（自己没声明），
    // 4 = VisibleLight，5 = AnimatedVisibility(true)。
    let by_index = |i: u32| {
        entry
            .nodes
            .iter()
            .find(|n| n.index == i)
            .unwrap_or_else(|| panic!("节点 {i} 不存在"))
            .visible
    };
    assert!(!by_index(1), "InvisibleLight 自己声明了 false");
    assert!(!by_index(2), "后代没声明，但父节点不可见 ⇒ 不可见");
    assert!(!by_index(3), "孙节点同理");
    assert!(by_index(4), "VisibleLight 应可见");
    assert!(by_index(5), "AnimatedVisibility 应可见");

    // 灯必须能按 `node_index` 反查到自己那一行 —— 运行时就是靠这条决定装不装。
    let hidden_lights: Vec<&str> = entry
        .lights
        .iter()
        .filter(|l| !entry.nodes[l.node_index as usize].visible)
        .map(|l| l.name.as_str())
        .collect();
    assert_eq!(
        hidden_lights.len(),
        3,
        "1 / 2 / 3 三盏灯应全部落到隐藏集合：{hidden_lights:?}"
    );
}

#[test]
fn assets_without_the_extension_are_all_visible() {
    // 零迁移守卫：没有该扩展的资产，`visible` 必须全 true（渲染结果逐字节不变）。
    let Some(entry) = load("Box") else {
        eprintln!("跳过：缺少 Box 样例");
        return;
    };
    assert!(!entry.nodes.is_empty());
    assert!(
        entry.nodes.iter().all(|n| n.visible),
        "Box 不该有不可见节点"
    );
}

/// `CubeVisibility` / `LightVisibility` 各有一条 `KHR_animation_pointer` 通道驱动
/// `visible`（`/nodes/5/…/visible`，11 帧、0.5s 一翻、`STEP`）。
///
/// 导入侧的两处硬要求：pointer 要指到正确的**节点下标**（不是「第一个隐藏节点」这
/// 种推断），取值要从**布尔 accessor** 读出来（`UNSIGNED_BYTE`，不是 `f32`）。
#[test]
fn animated_visibility_imports_as_step_track() {
    for model in ["CubeVisibility", "LightVisibility"] {
        let Some(entry) = load(model) else {
            eprintln!("跳过：缺少 {model} 样例");
            continue;
        };
        assert_eq!(
            entry.visibility_animations.len(),
            1,
            "{model} 应只有一条可见性轨道"
        );
        let track = &entry.visibility_animations[0];
        assert_eq!(
            track.node_index, 5,
            "{model}: 被驱动的是 AnimatedVisibility"
        );
        assert_eq!(track.keys.len(), 11, "{model}: 11 个关键帧");
        assert!((track.duration() - 5.0).abs() < 1e-5);
        // 0 / 0.5 / 1.0 … 交替：奇数帧不可见。
        for (i, k) in track.keys.iter().enumerate() {
            assert_eq!(k.visible, i % 2 == 0, "{model}: 第 {i} 帧的值");
            assert!((k.time - i as f32 * 0.5).abs() < 1e-5);
        }
        // STEP 语义：恰好落在关键帧上取该帧的值（左值），不是前一帧。
        assert_eq!(track.sample(0.0), Some(true));
        assert_eq!(track.sample(0.49), Some(true));
        assert_eq!(track.sample(0.5), Some(false));
    }
}

/// 没有 pointer 可见性通道的资产必须产出空表 —— 零迁移守卫。
#[test]
fn static_visibility_assets_have_no_track() {
    for model in ["NodeVisibilityTest", "Box"] {
        let Some(entry) = load(model) else {
            eprintln!("跳过：缺少 {model} 样例");
            continue;
        };
        assert!(
            entry.visibility_animations.is_empty(),
            "{model} 不该有节点可见性动画"
        );
    }
}
