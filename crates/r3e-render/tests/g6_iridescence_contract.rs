//! KHR_materials_iridescence 语义契约。
//!
//! 对着 `glTF-Sample-Renderer/source/Renderer/shaders/iridescence.glsl` 与
//! `pbr.frag` 的四处调用钉住「参量在哪、替换语义、厚度两端」。这几条一旦被
//! 改回叠加式或把两端写反，`IridescenceSuzanne` / `IridescenceLamp` 等 7 个
//! 虹彩样例的色带会整体偏移，但画面仍然「有彩色」，肉眼看不出是回归。

const SHADER: &str = include_str!("../src/shader.wgsl");
const VARIANTS: &str = include_str!("../src/shader_variants.rs");
const EXTRAS: &str = include_str!("../../r3e-asset/src/gltf_material_extras.rs");

#[test]
fn thin_film_matches_belcour_2017() {
    // `evalIridescence` 的关键步骤逐条核。
    // ① 厚度趋 0 时 iridescenceIor 退回外部介质（否则薄膜「不存在」却有干涉色）。
    assert!(SHADER
        .contains("let irid_ior = mix(outside_ior, eta2, smoothstep(0.0, 0.03, thin_film_nm));"));
    // ② Snell 折射到基础层，全内反射直接返回 1。
    assert!(SHADER.contains(
        "let sin2_t2 = pow(outside_ior / irid_ior, 2.0) * (1.0 - cos_theta1 * cos_theta1);"
    ));
    assert!(SHADER.contains("if cos2_t2 < 0.0 {"));
    assert!(SHADER.contains("return vec3<f32>(1.0); // 全反射"));
    // ③ 两界面相位差：phi21 恒为 PI - phi12，phi23 逐通道按 baseIOR < iridescenceIor。
    assert!(SHADER.contains("let phi21 = PI - phi12;"));
    assert!(SHADER.contains("if base_ior.x < irid_ior { phi23.x = PI; }"));
    // ④ 复合项钳位与 dirac 对：R123 ∈ [1e-5, 0.9999]，m = 1..2。
    assert!(SHADER.contains("let r123 = clamp(r12 * r23, vec3<f32>(1e-5), vec3<f32>(0.9999));"));
    assert!(SHADER.contains("var cm = rs - vec3<f32>(t121);"));
    assert!(SHADER.contains("for (var m = 1; m <= 2; m++)"));
    // ⑤ 出界负色钳到 0（参考末尾 `max(I, vec3(0.0))`）。
    assert!(SHADER.contains("return max(i_, vec3<f32>(0.0));"));
    // ⑥ XYZ → Rec.709 矩阵数字必须与参考一字不差。
    assert!(SHADER.contains("3.2404542 * x - 1.5371385 * y - 0.4985314 * z"));
    assert!(SHADER.contains("-0.9692660 * x + 1.8760108 * y + 0.0415560 * z"));
    assert!(SHADER.contains("0.0556434 * x - 0.2040259 * y + 1.0572252 * z"));
}

#[test]
fn iridescence_replaces_the_base_fresnel_instead_of_adding() {
    // 参考 pbr.frag:586-587 / 419-420 都是 `mix(基础BRDF, 虹彩BRDF, iridescenceFactor)`。
    // 写成加性会让镜面能量翻倍（本仓早期就这么错过一次）。
    assert!(
        SHADER.contains("specular = mix(specular, spec_irid, irid_factor);"),
        "直射镜面必须是 mix 替换"
    );
    assert!(
        SHADER.contains("diffuse = mix(diffuse, diff_irid, irid_factor);"),
        "直射漫反射必须是 mix 替换"
    );
    assert!(
        SHADER.contains("specular_ibl = mix(specular_ibl, spec_irid_ibl, irid_factor);"),
        "IBL 镜面必须是 mix 替换"
    );
    assert!(
        SHADER.contains(
            "diffuse_ibl_irid = mix(diffuse_ibl_irid, (1.0 - a_max) * diffuse_ibl, irid_factor);"
        ),
        "IBL 漫反射让位系数必须是 (1 - max(irid_f_diel))，对应 rgb_mix 的 (1-max)·base"
    );
    // 让位系数只取**介质**那份菲涅尔的最大分量（参考用 iridescenceFresnel_dielectric）。
    assert!(SHADER.contains("let a_max = max(irid_f_diel.x, max(irid_f_diel.y, irid_f_diel.z));"));
    // 介质与金属各算一份（基础层 F0 不同）。
    assert!(
        SHADER.contains("let irid_f_metal = eval_iridescence(1.0, irid_ior, ndv, thick, albedo);")
    );
    assert!(SHADER
        .contains("let irid_f_diel = eval_iridescence(1.0, irid_ior, ndv, thick, dielectric_f0);"));
    // 直射的漫反射叶仍受 metallic 门控（金属没有漫反射）。
    assert!(SHADER.contains("let diff_irid = (1.0 - a_max) * (1.0 - metallic) * albedo / PI;"));
}

#[test]
fn thickness_factor_and_texture_use_the_right_ends() {
    // 无厚度图：厚度就是 `iridescenceThicknessMaximum`（规范缺省 400），
    // 不是 Minimum —— 取 Minimum 会让干涉色整体偏到蓝紫端。
    assert!(
        EXTRAS.contains("if let Some(v) = num(Some(ir), \"iridescenceThicknessMaximum\") {"),
        "厚度缺省必须读 Maximum"
    );
    assert!(
        EXTRAS.contains("if let Some(v) = num(Some(ir), \"iridescenceThicknessMinimum\") {"),
        "有厚度图时才用得上 Minimum"
    );
    // 规范属性名是 camelCase 的 `iridescenceIor`；写全大写永远读不到。
    assert!(EXTRAS.contains("\"iridescenceIor\""));
    assert!(
        !EXTRAS.contains("\"iridescenceIOR\""),
        "规范属性名是小写 or"
    );
    // min > max 写反时按 max 收口，避免 mix 外插出负厚度。
    assert!(EXTRAS.contains("if e.iridescence_thickness_min > e.iridescence_thickness {"));

    // 有厚度图时 `mix(最小, 最大, tex.g)`：两端显式排序，`.g` 是插值参数。
    let compact: String = VARIANTS.split_whitespace().collect();
    assert!(compact.contains("letthick_lo=min(u_material.pbr_extras7.x,u_material.pbr_extras6.z);"));
    assert!(compact.contains("letthick_hi=max(u_material.pbr_extras7.x,u_material.pbr_extras6.z);"));
    assert!(
        compact.contains("clamp(mix(thick_lo,thick_hi,thick_tex),0.0,1e4)"),
        "厚度必须是 mix(min, max, tex.g)"
    );
    // 强度贴图取 `.r`（规范 material_info.glsl:331）。
    assert!(
        compact.contains("textureSample(t_ext_iridescence,")
            || compact.contains("sample_wrap(t_ext_iridescence")
    );
}

#[test]
fn zero_thickness_disables_the_effect() {
    // 参考 pbr.frag:333-335：`iridescenceThickness == 0` 时 factor 归零。
    assert!(
        SHADER.contains(
            "irid_factor = select(clamp(u_material.pbr_extras6.x, 0.0, 1.0), 0.0, thick <= 0.0);"
        ),
        "厚度为 0 必须把 factor 清零（无薄膜就无干涉）"
    );
    // 两条光照分支都在 factor > 0 里才做 eval_iridescence，避免无谓计算与 NaN。
    assert!(SHADER.contains("if irid_factor > 0.0 && ndl > 0.0 {"));
    assert!(SHADER.contains("if irid_factor > 0.0 {"));
}

#[test]
fn iridescence_survives_the_transmission_ibl_branch() {
    // 缺陷（2026-12-22 P0）：虹彩 × 透射。透射 IBL 分支按参考重算 f_diel / f_metal
    // 之后直接覆盖 `ambient_term`，把上面算好的虹彩整块丢掉 —— IridescenceSuzanne
    // 的中/右两只头（都是 transmissionFactor 挂在虹彩上）几乎全黑。
    // 参考 pbr.frag:418-420 是在**把透射折进 f_diffuse 之后**才 mix 虹彩，所以修复
    // 的正确形态是「重算之后再来一次 mix」，而不是提前把虹彩并进 diffuse_ibl。
    let base = SHADER
        .find("let f_diffuse_base = mix(diffuse_ibl, transmitted * albedo, strength);")
        .expect("透射分支的 f_diffuse 基底不见了");
    let overwrite = SHADER
        .find("ambient_term = mix(diel_brdf, metal_brdf, metallic) * u_camera.env_zenith.w;")
        .expect("透射分支的 ambient_term 覆盖点不见了");
    let diel = SHADER
        .find("diel_brdf = mix(diel_brdf, diel_irid, irid_factor);")
        .expect("介质叶的虹彩 mix 丢了 —— ambient_term 会把虹彩整块覆盖");
    let metal = SHADER
        .find("metal_brdf = mix(metal_brdf, env_specular * irid_f_metal, irid_factor);")
        .expect("金属叶的虹彩 mix 丢了（参考 pbr.frag:419）");
    assert!(
        base < diel && base < metal && diel < overwrite && metal < overwrite,
        "虹彩 mix 必须夹在「透射折进 f_diffuse」与「ambient_term 覆盖」之间"
    );
    // `rgb_mix(a, b, c) = a·(1-c) + b·c`：菲涅尔是**逐通道**权重，
    // 写成标量（用 a_max 之类）会把色带压成单色。
    assert!(
        SHADER.contains(
            "let diel_irid = f_diffuse_base * (vec3<f32>(1.0) - irid_f_diel)\n                    + env_specular * irid_f_diel;"
        ),
        "介质叶的虹彩混合必须是逐通道 rgb_mix"
    );
    // 薄膜菲涅尔必须在分支内部用自己的 F0 重算（金属用 albedo、介质用 dielectric_f0），
    // 直接复用上面 2056 那一段的局部变量是不可能的 —— 它们不在作用域里。
    assert!(
        SHADER.contains("let irid_f_metal = eval_iridescence(1.0, irid_ior, ndv, thick, albedo);")
    );
}
