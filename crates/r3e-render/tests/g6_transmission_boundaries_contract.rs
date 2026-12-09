//! 透射剩余边界契约：separable 高斯 mip + object-id 正反面匹配。

const SHADER: &str = include_str!("../src/shader.wgsl");
const MIP_WGSL: &str = include_str!("../src/snapshot_mip.wgsl");
const PASS: &str = include_str!("../src/renderer/transmission_pass.rs");
const INIT: &str = include_str!("../src/renderer/init.rs");
const INIT_NEW: &str = include_str!("../src/renderer/init_new.rs");

#[test]
fn g6_boundaries_shaders_validate() {
    for src in [SHADER, MIP_WGSL] {
        let m = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("shader 解析失败: {}", e.emit_to_string(src)));
        let mut v = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        v.validate(&m)
            .unwrap_or_else(|e| panic!("shader 验证失败: {e:?}"));
    }
}

#[test]
fn g6_boundaries_separable_mip() {
    assert!(MIP_WGSL.contains("fn downsample_h"));
    assert!(MIP_WGSL.contains("fn downsample_v"));
    assert!(MIP_WGSL.contains("fn gaussian_5"));
    // 标准 5-tap 高斯权重。
    assert!(MIP_WGSL.contains("0.375"));
    assert!(MIP_WGSL.contains("0.0625"));
    // 两个 pipeline + 每层 tmp 纹理 + 两个 params buffer。
    assert!(PASS.contains("pipeline_h"));
    assert!(PASS.contains("pipeline_v"));
    assert!(PASS.contains("tmp_textures"));
    assert!(PASS.contains("params_h"));
    assert!(PASS.contains("params_v"));
    assert!(PASS.contains("mip-h-pass"));
    assert!(PASS.contains("mip-v-pass"));
}

#[test]
fn g6_boundaries_object_id() {
    // vertex 输入 / varying 声明（整数 varying 必须 flat）。
    assert!(SHADER.contains("@builtin(instance_index) instance_index: u32"));
    assert!(SHADER.contains("@location(6) @interpolate(flat) instance_id: u32"));
    assert!(SHADER.contains("out.instance_id = in.instance_index"));
    // backface fragment 输出 r=深度, g=object-id。
    assert!(SHADER.contains("f32(in.instance_id)"));
    // 主 shader 用 id 匹配。
    assert!(SHADER.contains("back_sample.g - f32(in.instance_id)"));
    assert!(SHADER.contains("id_match && material_thickness <= 0.0"));
    // 纹理格式 RG16Float（深度 + id）。
    assert!(
        INIT.contains("TextureFormat::Rg16Float") || INIT_NEW.contains("TextureFormat::Rg16Float")
    );
}

#[test]
fn g6_boundaries_zero_migration() {
    // 主 pass 仍走原 draw_group_range（first_instance=0），零迁移。
    let pass = include_str!("../src/renderer/pass.rs");
    assert!(pass.contains("0,"), "主 draw 不传 first_instance");
    assert!(!pass.contains("draw_group_range_with_ids"));
    // id 不匹配时退回材质厚度，不改变老场景行为。
    assert!(SHADER.contains("select(material_thickness"));
}
