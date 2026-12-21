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
    // 每层一组独立参数缓冲。逐层共用一个缓冲时，`encode()` 在同一次
    // submit 前把各层参数连续写进去，GPU 执行时读到的全是最后一层
    // （i=2 / sigma=1.5）的值，前两层的 textureStore 按错误尺寸越界，
    // mip 1..3 全是垃圾 —— 表现是「lod>0 的透射一片死黑，而换 mip
    // 生成算法画面一字不变」。这一条把「逐层独立缓冲」钉住。
    assert!(PASS.contains("params_h: Vec<wgpu::Buffer>"));
    assert!(PASS.contains("params_v: Vec<wgpu::Buffer>"));
    assert!(PASS.contains("write_buffer(&self.params_h[i]"));
    assert!(PASS.contains("write_buffer(&self.params_v[i]"));
    assert!(
        !PASS.contains("write_buffer(&self.params_h,"),
        "退回单缓冲会让前三层 mip 静默失效"
    );
    assert!(PASS.contains("pipeline_h"));
    assert!(PASS.contains("pipeline_v"));
    assert!(PASS.contains("tmp_textures"));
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
    // 主 shader 不再用 backface 实测厚度（对齐参考 getVolumeTransmissionRay：
    // 只用 thicknessFactor × thicknessTexture.g），但 pass 侧仍显式输出 object-id
    // 供诊断/后续复用；采样点与匹配逻辑移除的现状也钉在这里，避免悄悄回退。
    assert!(!SHADER.contains("textureLoad(backface_depth_tex"));
    assert!(!SHADER.contains("back_sample.g - f32(in.instance_id)"));
    assert!(SHADER.contains("let refr_thickness = material_thickness;"));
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
    // 厚度统一取材质厚度因子：无 backface 覆盖路径，行为与参考一致。
    assert!(SHADER.contains("let refr_thickness = material_thickness;"));
}
