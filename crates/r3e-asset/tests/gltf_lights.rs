//! `KHR_lights_punctual` 导入契约（P1-C）。
//!
//! 夹具全部来自 Khronos 官方样例，各自钉住一件事：
//!
//! - `DirectionalLight`：只有一个方向光，节点无旋转 ⇒ 方向就是本地 -Z；
//!   用来钉住朝向约定与 lux 原值。
//! - `PointLightIntensityTest`：8 盏点光，全部带 `range` 并带 -90°X 的节点旋转，
//!   用来钉住 candela 原值、range 透传与「位置带父链、朝向随节点旋转」。
//! - `LightVisibility`：3 个灯定义被 5 个节点引用（其中一个定义挂三次），
//!   用来钉住「一盏灯 = 一个节点」这条展开规则，以及弧度 → 度的锥角换算。
//! - `LightsPunctualLamp`：5 盏点光、强度跨两个数量级，用来钉住不做任何标定系数。
//! - `PlaysetLightTest`：1500 candela + 512.25 lux，两者都超过旧的强度上限 200，
//!   用来钉住「上限必须能让真实 candela 通过」。
//!
//! 样例缺失时跳过（`glTF-Sample-Assets` 是仓库资产，精简镜像里可能没有）。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry, LightAsset, LightAssetKind};

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

fn entry(model: &str) -> Option<AssetEntry> {
    let path = sample(model)?;
    Some(import_gltf(&path).unwrap_or_else(|e| panic!("{model} 必须能导入: {e}")))
}

fn assert_vec3_close(actual: [f32; 3], expect: [f32; 3], what: &str) {
    for (a, e) in actual.iter().zip(expect) {
        assert!(
            (a - e).abs() < 1e-4,
            "{what} 应为 {expect:?}，实际 {actual:?}"
        );
    }
}

#[test]
fn directional_light_takes_node_orientation() {
    let Some(entry) = entry("DirectionalLight") else {
        eprintln!("跳过：样例 DirectionalLight 不存在");
        return;
    };
    assert_eq!(entry.lights.len(), 1, "该样例只有一盏方向光");
    let light = &entry.lights[0];
    assert_eq!(light.kind, LightAssetKind::Directional);
    // 节点 `Sun_Orientation` 无平移无旋转 ⇒ 位置在原点，方向就是本地 -Z。
    assert_vec3_close(light.position, [0.0, 0.0, 0.0], "方向光位置");
    assert_vec3_close(light.direction, [0.0, 0.0, -1.0], "方向光朝向");
    // lux 原值 1、颜色 (0.9, 0.8, 0.1) 都按 glTF 原样带出。
    assert!((light.intensity - 1.0).abs() < 1e-6, "intensity 应原样透传");
    assert_vec3_close(light.color, [0.9, 0.8, 0.1], "方向光颜色");
    // 方向光不受距离衰减，range 一律丢掉。
    assert!(light.range.is_none(), "方向光不该带 range");
    assert!(
        light.name.contains("Sun_Orientation"),
        "名字取自节点：{}",
        light.name
    );
}

#[test]
fn point_lights_keep_candela_range_and_world_position() {
    let Some(entry) = entry("PointLightIntensityTest") else {
        eprintln!("跳过：样例 PointLightIntensityTest 不存在");
        return;
    };
    assert_eq!(entry.lights.len(), 8, "8 个灯节点各成一盏");
    for light in &entry.lights {
        assert_eq!(light.kind, LightAssetKind::Point);
        // 这个样例全部是 intensity = 1，range 显式 1.125。
        assert!(
            (light.intensity - 1.0).abs() < 1e-6,
            "intensity 必须原样透传"
        );
        assert!(
            (light.range.unwrap_or(0.0) - 1.125).abs() < 1e-6,
            "range 必须透传，实际 {:?}",
            light.range
        );
        // 节点自身带 -90°X 旋转：本地 -Z 先转到 -Y（朝下），同向坐标系不改变它。
        assert_vec3_close(light.direction, [0.0, -1.0, 0.0], "点光朝向");
    }

    // 位置必须**带上父链**：灯节点自身只有 (0,0,0.2)，水平/竖直位置全在父节点上。
    // 只取节点局部变换的话这里会全落到 (0,0,-0.2)，这就是「世界变换有没有真的应用」。
    let cases: [(&str, [f32; 3]); 6] = [
        ("Light 4 - White", [0.0, -2.5, 0.2]),
        ("Light 1 - Red", [-2.25, 0.0, 0.2]),
        ("Light 3 - Blue", [2.25, 0.0, 0.2]),
        ("Light 2 - Green", [0.0, 0.0, 0.2]),
        ("Light 5 - Gray", [2.25, -2.5, 0.2]),
        ("Light 6 B", [-2.25, -2.5, 0.2]),
    ];
    for (name, want) in cases {
        let light = entry
            .lights
            .iter()
            .find(|l| l.name.contains(name))
            .unwrap_or_else(|| panic!("找不到灯 `{name}`"));
        assert_vec3_close(light.position, want, name);
    }

    // 8 盏里必须红/绿/蓝/灰/白都在，不能把颜色洗成白色。
    let colors: Vec<[f32; 3]> = entry.lights.iter().map(|l| l.color).collect();
    for want in [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
    ] {
        assert!(
            colors
                .iter()
                .any(|c| c.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6)),
            "缺少颜色 {want:?}"
        );
    }
}

#[test]
fn spot_cone_angles_are_converted_to_degrees() {
    let Some(entry) = entry("LightVisibility") else {
        eprintln!("跳过：样例 LightVisibility 不存在");
        return;
    };
    // 3 个灯定义被 5 个节点引用 —— 场景里是 5 盏灯，不是 3 盏。
    assert_eq!(entry.lights.len(), 5, "一盏灯按节点展开");
    let spot = entry
        .lights
        .iter()
        .find(|l| l.name.contains("VisibleLight"))
        .expect("必须找到可见的聚光灯");
    assert_eq!(spot.kind, LightAssetKind::Spot);
    // 样例里 `VisibleLight` 的节点平移就是 (0, 0, 1)，坐标恒等映射后原样带出；
    // 朝向无旋转 ⇒ 局部 -Z = 世界 (0, 0, -1)。两条互为反向是**样例本身**的写法，
    // 不是镜像残留：旧的 -Z 镜像口径会把位置写成 -1、朝向写成 +1。
    assert_vec3_close(spot.position, [0.0, 0.0, 1.0], "聚光位置");
    assert_vec3_close(spot.direction, [0.0, 0.0, -1.0], "聚光朝向");
    // 0.65 rad / 0.8 rad → 37.2429° / 45.8366°
    assert!(
        (spot.inner_deg - 0.65_f32.to_degrees()).abs() < 1e-4,
        "内角应是 0.65 rad，实际 {}°",
        spot.inner_deg
    );
    assert!(
        (spot.outer_deg - 0.8_f32.to_degrees()).abs() < 1e-4,
        "外角应是 0.8 rad，实际 {}°",
        spot.outer_deg
    );
    // 红色那盏被三个节点引用（自身 + 两层子节点），必须展开成三盏。
    let reds = entry
        .lights
        .iter()
        .filter(|l| (l.color[0] - 1.0).abs() < 1e-6 && l.color[1].abs() < 1e-6)
        .count();
    assert_eq!(reds, 3, "同一个灯定义挂三个节点就是三盏灯");
}

#[test]
fn lamp_asset_is_not_rescaled() {
    let Some(entry) = entry("LightsPunctualLamp") else {
        eprintln!("跳过：样例 LightsPunctualLamp 不存在");
        return;
    };
    assert_eq!(entry.lights.len(), 5);
    let mut intensities: Vec<f32> = entry.lights.iter().map(|l| l.intensity).collect();
    intensities.sort_by(f32::total_cmp);
    // 15 / 1.5 / 80 / 80 / 180 —— 一个系数都别乘，否则这套数字对不上。
    let want = [1.5_f32, 15.0, 80.0, 80.0, 180.0];
    for (got, expect) in intensities.iter().zip(want) {
        assert!(
            (got - expect).abs() < 1e-3,
            "intensity 应为 {want:?}，实际 {intensities:?}"
        );
    }
    // 这个样例没写 range ⇒ 保持 None，交给运行时按最大半径兜底。
    assert!(entry.lights.iter().all(|l| l.range.is_none()));
}

#[test]
fn playset_intensity_exceeds_legacy_cap() {
    let Some(entry) = entry("PlaysetLightTest") else {
        eprintln!("跳过：样例 PlaysetLightTest 不存在");
        return;
    };
    assert_eq!(entry.lights.len(), 2);
    let sun: &LightAsset = entry
        .lights
        .iter()
        .find(|l| l.kind == LightAssetKind::Directional)
        .expect("必须有方向光");
    let led = entry
        .lights
        .iter()
        .find(|l| l.kind == LightAssetKind::Point)
        .expect("必须有点光");
    // 512.25 lux / 1500 candela：都超过旧的 200 上限。这条断言的意义是
    // 「导入层不许为了迁就旧上限而把物理值改小」——要改的是上限，不是数据。
    assert!((sun.intensity - 512.25).abs() < 1e-2, "lux 原值");
    assert!((led.intensity - 1500.0).abs() < 1e-1, "candela 原值");
    assert!(
        led.intensity > 200.0,
        "该样例正是用来证明旧上限挡不住真实 candela"
    );
}

#[test]
fn assets_without_lights_report_none() {
    // 反向对照：没有该扩展的资产必须交回空表，装配时也就不该碰场景光照。
    let Some(entry) = entry("Box") else {
        eprintln!("跳过：样例 Box 不存在");
        return;
    };
    assert!(entry.lights.is_empty(), "Box 没有 KHR_lights_punctual");
}
