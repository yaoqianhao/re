//! 完全版 transmission B 级：物理折射四项 + 双 pass + 零迁移契约。

const SHADER: &str = include_str!("../src/shader.wgsl");
const FRAME: &str = include_str!("../src/renderer/frame.rs");
// B1 起 `PbrExtras` 本体在独立文件里；`-> PbrExtrasPacked` 的签名也跟着搬了。
// 这里只读新文件，`scene_material.rs` 已无本契约要断言的内容。
const CORE_PBR: &str = include_str!("../../r3e-core/src/pbr_extras.rs");
const PBR: &str = include_str!("../src/pbr.rs");
const MESH_CACHE: &str = include_str!("../src/renderer/mesh_cache.rs");
const INST: &str = include_str!("../src/renderer/instancing.rs");
const HAIR_SUPPORT: &str = include_str!("../src/renderer/hair_support.rs");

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
    // B-1 屏幕空间折射：射线出射点投影到 NDC 再映射到 framebuffer uv。
    // 2026-12-24 起投影收进 `project_uv`（供折射与偏移上限共用），
    // 折射偏移另经 `limit_refract` 按物体厚度的屏幕尺度自适应。
    assert!(SHADER.contains("fn project_uv(p: vec3<f32>) -> vec2<f32>"));
    assert!(SHADER.contains("let clip = u_camera.view_proj * vec4<f32>(p, 1.0);"));
    assert!(SHADER.contains("let exit_pos = world_pos + normalize(dir) * thickness * model_scale;"));
    assert!(SHADER.contains("limit_refract(base, project_uv(exit_pos), limit)"));
    assert!(SHADER.contains("textureSampleLevel(scene_color_tex, s_transmission"));
    // B-2 折射射线长度（对齐参考 getVolumeTransmissionRay 的 length，供 Beer-Lambert 用）。
    assert!(SHADER.contains("let refr_thickness = material_thickness;"));
    // B-3 Beer-Lambert 吸收 —— 对齐参考 applyVolumeAttenuation：pow(attenColor, rayLength/attDist)，
    // attDist==0 不衰减。旧的 `exp(-1 - c·x)` 把 attenColor 当吸收系数，语义反了
    // （DragonAttenuation 琥珀龙渲染成近黑），且 atten_color 在 mix 处被二次施加。
    assert!(SHADER.contains("pow(atten_color, vec3<f32>(ray_len / atten_dist))"));
    // 射线长度必须带上节点 modelScale（参考 getVolumeTransmissionRay 的逐分量乘法）。
    assert!(SHADER.contains("let volume_ray = volume_unit * refr_thickness * ms;"));
    assert!(SHADER.contains("atten_dist > 0.0"));
    assert!(!SHADER.contains("exp(-vec3<f32>(1.0) - atten_color"));
    assert!(!SHADER.contains("* through * atten_color"));
    // 末尾乘 baseColor（参考 getIBLVolumeRefraction 返回 attenuatedColor * baseColor）。
    // 合成口径与参考 pbr.frag:399/433 对齐：漫反射基底（含透射）先落到 f_diffuse_base，
    // 再按 F 与镜面混合成 f_diel，最后按 metallic 在介质/金属之间选，整体乘环境强度。
    assert!(
        SHADER.contains("let f_diffuse_base = mix(diffuse_ibl, transmitted * albedo, strength);")
    );
    // `diel_brdf` / `metal_brdf` 必须是 `var`：虹彩要在这两条叶子上**再 mix 一次**
    // （参考 pbr.frag:419-420 在透射折进 f_diffuse 之后才做虹彩）。
    assert!(SHADER.contains("var diel_brdf = mix(f_diffuse_base, env_specular, f_diel);"));
    assert!(SHADER.contains("var metal_brdf = env_specular * f_metal;"));
    assert!(SHADER
        .contains("ambient_term = mix(diel_brdf, metal_brdf, metallic) * u_camera.env_zenith.w;"));
    // B-4 色散（RGB 三 IOR 分别采样）。
    assert!(SHADER.contains("let spread = dispersion * 0.025"));
    assert!(SHADER.contains("r_uv"), "色散必须分通道采样");
    // B-5 粗糙透射 mip：参考 `ibl.glsl:71` 按 log2(宽) × roughness × applyIorToRoughness。
    // 2026-12-24：系数必须是**固定的参考宽 1024**，不能乘当前快照宽 ——
    // 乘当前宽会让 `2^lod/宽` 随分辨率变糊（8K 比 1080p 糊 39%）。
    assert!(SHADER.contains("log2(1024.0) * roughness * clamp(ior * 2.0 - 2.0, 0.0, 1.0)"));
    assert!(
        !SHADER.contains("fb_lod_max * roughness"),
        "roughness 项不得再乘当前快照宽"
    );
    assert!(SHADER
        .contains("let fb_lod_max = log2(max(f32(textureDimensions(scene_color_tex).x), 2.0));"));
    // 等效分辨率补偿：参考的 opaqueFramebuffer 恒为 1024²，这里的 snapshot 是窗口尺寸。
    // 不减 `log2(1024/宽)` 的话，同一个 lod 在小尺寸 snapshot 上代表更强的模糊。
    assert!(
        SHADER.contains("let fb_lod_offset = log2(1024.0) - fb_lod_max;"),
        "lod 必须先换算到参考的 1024² 基准"
    );
    assert!(
        SHADER.contains("- fb_lod_offset,"),
        "补偿项必须从 lod 里减掉"
    );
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
    // 三段化：BLEND 段在 snapshot 之前画一次、透射之后再合成一次。
    assert!(INST.contains("Segment::Blend"));
    assert!(FRAME.contains("blend_start"));
    assert!(FRAME.contains("groups[blend_start..transparent_start]"));
    // 场景材质键的 transmission 判定已下沉到 MeshCache::mesh_is_transmissive
    // （instancing 侧收敛成一次调用，见 transmission_segment_contract）。
    assert!(MESH_CACHE.contains("m.has_transmission()"));
    assert!(INST.contains("is_blend"));
    // H0 起分段判定下沉到 hair_support::classify（instancing 只消费结果）。
    assert!(
        INST.contains("else if material_transmission")
            || HAIR_SUPPORT.contains("else if material_transmission")
    );
    // 尺寸仍写入 frame_time.yz（viewport 保留位，供其它通道使用）。
    let inst_compact: String = INST.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(inst_compact.contains("self.size.0asf32,self.size.1asf32"));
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
