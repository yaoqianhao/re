//! 完全版 transmission B 级：物理折射四项 + 双 pass + 零迁移契约。

const SHADER: &str = include_str!("../src/shader.wgsl");
const FRAME: &str = include_str!("../src/renderer/frame.rs");
// B1 起 `PbrExtras` 本体在独立文件里；`-> PbrExtrasPacked` 的签名也跟着搬了。
// 这里只读新文件，`scene_material.rs` 已无本契约要断言的内容。
const CORE_PBR: &str = include_str!("../../r3e-core/src/pbr_extras.rs");
const PBR: &str = include_str!("../src/pbr.rs");
const MESH_CACHE: &str = include_str!("../src/renderer/mesh_cache.rs");
const INST: &str = include_str!("../src/renderer/instancing.rs");

#[test]
fn g6_b_shader_validates() {
    let m = naga::front::wgsl::parse_str(SHADER)
        .unwrap_or_else(|e| panic!("shader 解析失败: {}", e.emit_to_string(SHADER)));
    let mut v = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    v.validate(&m)
        .unwrap_or_else(|e| panic!("shader 验证失败: {e:?}"));
}

#[test]
fn g6_b_data_model() {
    for field in [
        "pub thickness: f32",
        "pub attenuation_color: [f32; 3]",
        "pub attenuation_distance: f32",
        "pub dispersion: f32",
    ] {
        assert!(CORE_PBR.contains(field), "缺少 B 级字段 {field}");
    }
    assert!(
        CORE_PBR.contains("-> PbrExtrasPacked"),
        "阶段 B 把 pack 返回值抽成类型别名"
    );
    assert!(PBR.contains("pbr_extras_bits: [[u32; 4]; 9]"));
    assert!(PBR.contains("pub fn has_transmission"));
    const PBR_TESTS: &str = include_str!("../src/pbr_tests.rs");
    assert!(
        PBR_TESTS.contains("size_of::<MaterialUniform>()"),
        "MaterialUniform 大小断言已外移（400→432→448B）"
    );
}

#[test]
fn g6_b_four_physics_features() {
    // B-1 屏幕空间折射：用 framebuffer 坐标 / viewport 求 uv。
    assert!(SHADER.contains("in.clip_position.xy / viewport"));
    assert!(SHADER.contains("textureSampleLevel(scene_color_tex, s_transmission"));
    // B-2 折射射线长度（对齐参考 getVolumeTransmissionRay 的 length，供 Beer-Lambert 用）。
    assert!(SHADER
        .contains("let refr_thickness = select(thickness, length(back_world - in.world_position)"));
    // B-3 Beer-Lambert 吸收 —— 对齐参考 applyVolumeAttenuation：pow(attenColor, rayLength/attDist)，
    // attDist==0 不衰减。旧的 `exp(-1 - c·x)` 把 attenColor 当吸收系数，语义反了
    // （DragonAttenuation 琥珀龙渲染成近黑），且 atten_color 在 mix 处被二次施加。
    assert!(SHADER.contains("pow(atten_color, vec3<f32>(refr_thickness / atten_dist))"));
    assert!(SHADER.contains("atten_dist > 0.0"));
    assert!(!SHADER.contains("exp(-vec3<f32>(1.0) - atten_color"));
    assert!(!SHADER.contains("* through * atten_color"));
    // 末尾乘 baseColor（参考 getIBLVolumeRefraction 返回 attenuatedColor * baseColor）。
    assert!(SHADER.contains("mix(ambient_term, transmitted * albedo, trans_mix)"));
    // B-4 色散（RGB 三 IOR 分别采样）。
    assert!(SHADER.contains("let spread = dispersion * 0.02"));
    assert!(SHADER.contains("r_uv"), "色散必须分通道采样");
    // B-5 粗糙透射 mip。
    assert!(SHADER.contains("let trans_lod = clamp(roughness, 0.0, 1.0) * 3.0"));
    // 直射 BTDF 半程向量退化兜底：WGSL select(f, t, cond) 仅在 length(h_t) <= 1e-5 时退回 n，
    // 条件写反（> 1e-5）会让非退化像素全钉死 |n·h|=1 导致整条龙爆亮成明黄。
    assert!(SHADER.contains("h_t = select(normalize(h_t), n, length(h_t) <= 1e-5);"));
}

#[test]
fn g6_b_two_pass_and_transparent_routing() {
    // 双 pass：opaque 结束 → copy snapshot → transparent pass。
    assert!(FRAME.contains("drop(pass)"));
    assert!(FRAME.contains("r3e-transparent-pass"));
    assert!(FRAME.contains("copy_texture_to_texture"));
    // copy 用同一 encoder（保证 resolve 后顺序）。
    assert!(FRAME.contains("encoder.copy_texture_to_texture"));
    assert!(!FRAME.contains("let mut enc = self.device.create_command_encoder"));
    // 透射材质强制归入 transparent 段，避免自己写入 snapshot。
    assert!(INST.contains("material_transmission"));
    // 场景材质键的 transmission 判定已下沉到 MeshCache::mesh_is_transmissive
    // （instancing 侧收敛成一次调用，见 transmission_segment_contract）。
    assert!(MESH_CACHE.contains("m.has_transmission()"));
    assert!(INST.contains("|| material_transmission"));
    // viewport 尺寸走 frame_time.yz 保留位。
    let inst_compact: String = INST.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(inst_compact.contains("self.size.0asf32,self.size.1asf32"));
    assert!(SHADER.contains("u_camera.frame_time.y"));
}

#[test]
fn g6_b_zero_migration() {
    // 所有 B 级效果受 transmission > 0 守卫。
    assert!(SHADER.contains("if u_material.pbr_extras.w > 0.0"));
    // 无透射场景不 copy、不重建 bind group。
    assert!(FRAME.contains("if has_transmission"));
    // 深度 store 改 Store 让 transparent pass 能 load。
    assert!(FRAME.contains("store: wgpu::StoreOp::Store,"));
}
