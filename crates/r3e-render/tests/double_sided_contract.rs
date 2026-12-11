//! doubleSided 能力契约：双面管线存在、shader 背面法线翻转、材质数据带标志。

const SHADER: &str = include_str!("../src/shader.wgsl");
const DS_PIPELINE: &str = include_str!("../src/renderer/double_sided_pipeline.rs");
const MATERIAL: &str = include_str!("../src/renderer/material.rs");

#[test]
fn double_sided_pipeline_exists_with_cull_none_and_depth_write() {
    assert!(
        DS_PIPELINE.contains("r3e-double-sided-pipeline"),
        "缺少双面管线"
    );
    // 双面管线必须 cull=None 且写深度（与 transparent 管线的区别）
    let segment = DS_PIPELINE;
    assert!(segment.contains("cull_mode: None"), "双面管线必须关闭剔除");
    assert!(
        segment.contains("depth_write_enabled: Some(true)"),
        "双面不透明管线必须写深度"
    );
}

#[test]
fn shader_flips_normal_on_back_face_for_double_sided() {
    assert!(
        SHADER.contains("@builtin(front_facing) front_facing: bool"),
        "fs_main 缺少 front_facing 内建"
    );
    assert!(
        SHADER.contains("u_material.alpha.w < 0.5"),
        "必须用 alpha.w 标志限定只对双面材质翻转"
    );
}

#[test]
fn gpu_material_carries_double_sided_flag() {
    assert!(
        MATERIAL.contains("double_sided: data.double_sided"),
        "GpuMaterial 必须从 MaterialData 携带 double_sided"
    );
    assert!(
        MATERIAL.contains("uniform.alpha[3] = if data.double_sided"),
        "双面标志必须写进 alpha.w 保留位"
    );
}
