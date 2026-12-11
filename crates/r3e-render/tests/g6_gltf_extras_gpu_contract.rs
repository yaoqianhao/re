//! glTF 扩展参数到 GPU uniform 的链路契约。

const MESH: &str = include_str!("../../r3e-core/src/mesh.rs");
const SM: &str = include_str!("../../r3e-core/src/scene_material.rs");
const TI: &str = include_str!("../../r3e-asset/src/texture_import.rs");
const MAT: &str = include_str!("../src/renderer/material.rs");

#[test]
fn gltf_extras_reach_gpu() {
    // AIR → MaterialData：字段存在且从 info 传递。
    assert!(MESH.contains("pub pbr_extras: crate::scene_material::PbrExtras"));
    // clippy 已去掉 Copy 类型上的 .clone()，断言跟随当前源码形态。
    assert!(TI.contains("pbr_extras: info.pbr_extras,"));
    // 场景材质 → MaterialData：extras 随场景声明填入。
    assert!(SM.contains("pbr_extras: self.extras"));
    // MaterialUniform：SceneMaterialKey 优先，回退 MaterialData.pbr_extras。
    assert!(MAT.contains("let extras = if let Some(m) = scene_material"));
    assert!(
        MAT.contains("data.pbr_extras.pack()"),
        "阶段 B 的 pbr_extras5/6 必须写入 uniform"
    );
    assert!(MAT.contains("uniform.pbr_extras4 = extras.3"));
    assert!(MAT.contains("uniform.pbr_extras6 = extras.5"));
    assert!(
        MAT.contains("uniform.pbr_extras7 = extras.6"),
        "薄膜厚度下界（第 7 组）也必须写入 uniform"
    );
}

#[test]
fn gltf_extras_neutral_default() {
    // PbrExtras 缺省中性，旧资产零迁移。
    assert!(SM.contains("clearcoat: 0.0"));
    assert!(SM.contains("ior: 1.5"));
    assert!(SM.contains("attenuation_color: [1.0, 1.0, 1.0]"));
    // MaterialData::default 也中性。
    assert!(MESH.contains("pbr_extras: crate::scene_material::PbrExtras::default()"));
}
