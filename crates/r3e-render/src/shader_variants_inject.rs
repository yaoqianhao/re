//! B 阶段扩展的**变体注入片段**（漫透射 / 回反射 / 顶点色 / 第二套 UV）。
//!
//! 为什么单独一个文件：每个扩展的注入都是「一段带长注释的字符串替换」，
//! 堆在 `shader_variants.rs` 里会把那个文件推过 800 行门禁。这里的函数
//! 只做纯文本变换（输入源码 → 输出源码），不认识 pipeline / layout，
//! 所以拆出去不会有任何耦合成本。
//!
//! 共同约定：**主 shader 里一行算法都不留**。每个函数都先判自己的位，
//! 位不置时原样返回 —— 不含该扩展的资产拿到的源码与接入前逐字节相同。

use super::VariantKey;

/// 把 `KHR_materials_diffuse_transmission` 的三段算法注入变体源码。
///
/// 三处落点与 `glTF-Sample-Renderer` 一一对应：
///
/// 1. `pbr.frag:522-535` 正面让位 —— `l_diffuse ×= (1 - factor)`；
/// 2. `pbr.frag:369-377` IBL —— `mix(irr(n)·albedo, irr(-n)·colorFactor, factor)`；
/// 3. `pbr.frag:522-535` 直接光的背面 BtDF，再按 `pbr.frag:637-644` 与
///    镜面透射互斥（同挂时镜面优先，漫透射乘 `1 - transmissionFactor`）。
///
/// C-2（体积耦合，`pbr.frag:346-349 / 372 / 529`）：材质同时声明
/// `KHR_materials_volume` 时，漫透射的两处出光额外乘 Beer-Lambert 吸收
/// `pow(attenColor, thickness/attenDist)`。参考 `pbr.frag:348` 的等效厚度是
/// `thickness × (|M[0]| + |M[1]| + |M[2]|)/3`（三轴模长平均，`u_ModelMatrix`），
/// 所以这里同样乘 `u_material.model_scale` 的均值 —— 恒等缩放时该均值精确为 1，
/// 旧资产逐像素不变。挂了厚度贴图的变体按贴图 `.g` 调制（与透射路径
/// `thickness_tex` 同一通道），没挂用 uniform。
/// `thickness = 0`（薄壁）或 `attenDist = 0`（不吸收）时 `dt_absorb` 恒 1
/// —— 与参考实现「MATERIAL_VOLUME 未定义时不衰减」语义一致，纯 DT 材质逐像素不变。
///
/// 为什么不在主文件里写成 `if dt_factor > 0.0`：fs 里多出一段算术，驱动的
/// 指令重排会让**不含该扩展**的资产也出现 1 LSB 差（实测 2/921600 像素），
/// 破坏「默认像素零迁移」。变体路径下主文件逐字节不动，这个保证由构造成立。
pub(super) fn diffuse_transmission(src: &str, key: VariantKey) -> String {
    if !key.has(VariantKey::DIFFUSE_TRANSMISSION_FS) {
        return src.to_string();
    }
    // C-2：厚度的两态取值 —— 挂了厚度贴图按 `.g` 调制（THICKNESS 位在时
    // `t_ext_thickness` 的声明才存在，与 scatter 注入同一模式），没挂用 uniform。
    // `pbr.frag:348`：diffuseTransmissionThickness = thickness × 三轴模长平均。
    let dt_ms = "    // C-2：参考 `pbr.frag:348` 的三轴模长平均（u_ModelMatrix 列范数）。\n    \
         let dt_ms = (u_material.model_scale.x + u_material.model_scale.y + \
         u_material.model_scale.z) / 3.0;\n";
    let dt_thick = if key.has(VariantKey::THICKNESS) {
        format!(
            "{dt_ms}    let dt_thick_tex = textureSample(t_ext_thickness, s_base_color, \
             slot_uv(in.uv, UV_SLOT_THICKNESS)).g;\n    \
             let dt_thick = clamp(u_material.pbr_extras3.x * dt_thick_tex, 0.0, 1e4) * dt_ms;\n"
        )
    } else {
        format!("{dt_ms}    let dt_thick = clamp(u_material.pbr_extras3.x, 0.0, 1e4) * dt_ms;\n")
    };
    let mut s = src.to_string();
    // 1) 正面漫反射让位 + C-2 体积耦合参数块。放在 sheen 累加之前 —— sheen
    //    是独立的叶，不该被透射吃掉；dt_absorb 在这里声明，后面 IBL / BtDF
    //    两处注入点（都在这行之后）都能看到。
    s = s.replace(
        "    var diffuse = kd * albedo / PI;\n",
        &format!(
            "    var diffuse = kd * albedo / PI;\n    \
             // 正面漫反射按 (1 - factor) 让出一部分能量给背面（`pbr.frag:523`）。\n    \
             diffuse = diffuse * (1.0 - clamp(dt_factor, 0.0, 1.0));\n    \
             // C-2 体积耦合：漫透射的出光穿过介质厚度，按 Beer-Lambert 衰减\n    \
             // （`pbr.frag:372/529` 的 applyVolumeAttenuation）。attenColor 语义\n    \
             // 与透射路径一致：透过 1 个衰减距离后的剩余色（pow 基数）。\n    \
             {dt_thick}    \
             let dt_atten_c = clamp(u_material.pbr_extras3.yzw, vec3<f32>(0.0), vec3<f32>(1.0));\n    \
             let dt_atten_d = u_material.pbr_extras4.x;\n    \
             let dt_absorb = select(vec3<f32>(1.0),\n        \
             pow(dt_atten_c, vec3<f32>(dt_thick / max(dt_atten_d, 1e-4))),\n        \
             dt_atten_d > 0.0 && dt_thick > 0.0);\n"
        ),
    );
    // 2) IBL：正面辐照换成背面辐照，再按 factor 混合；背面项乘 C-2 吸收。
    //    背面辐照是解析 SH（`env_irradiance`），没有额外采样。
    s = s.replace(
        "        let diffuse_ibl = albedo * (1.0 - metallic) * irradiance * diffuse_shape / PI;\n",
        "        // 参考实现取 `getDiffuseLight(-n) * colorFactor`，本仓的漫反射项比它\n        \
         // 多乘 `(1 - metallic) / PI`（能量归一），透射项按同一形式写才同量纲。\n        \
         // dt_absorb：体积模式下漫透射光被介质染深（C-2，pbr.frag:372）。\n        \
         let front_ibl = albedo * (1.0 - metallic) * irradiance * diffuse_shape / PI;\n        \
         let dt_ibl = dt_color * dt_absorb * (1.0 - metallic) * env_irradiance(-n) * diffuse_shape / PI;\n        \
         let diffuse_ibl = mix(front_ibl, dt_ibl, clamp(dt_factor, 0.0, 1.0));\n",
    );
    // 3) 直接光的背面 BtDF。`-n` 就是「光穿过表面」的方向，写成 `n` 会
    //    变成和正面漫反射同向，物理上等于什么都没做。出光同样乘 C-2 吸收
    //    （`pbr.frag:529`）。
    s = s.replace(
        "    let lit = (diffuse + specular) * radiance * ndl * shadow\n",
        "    // 光从背面来时（`dot(n, l) < 0`）主漫反射已经是 0，只能靠 BtDF 透过来。\n    \
         var dt_btdf = vec3<f32>(0.0);\n    \
         if dt_factor > 0.0 {\n        \
         let back_ndl = clamp(dot(-n, l), 0.0, 1.0);\n        \
         // 参考实现：`lightIntensity * diffuseNdotL * BRDF_lambertian(colorFactor)`。\n        \
         // 阴影项参考实现没有（它没有阴影系统），本仓统一让直接光受影。\n        \
         let btdf = kd * dt_color / PI * radiance * back_ndl * shadow;\n        \
         // 镜面透射优先：两者同挂时漫透射乘 (1 - transmissionFactor)。\n        \
         let dt_scale = clamp(dt_factor, 0.0, 1.0) * (1.0 - transmission_strength);\n        \
         // 透射光从正面射出，受**正面透射率**约束而不是反射菲涅尔\n        \
         // （`pbr.frag:630-635`）：正对背光时反射菲涅尔趋近 1，会把透射抹成 0。\n        \
         let transmittance = vec3<f32>(1.0) - fresnel_schlick(ndv, dielectric_f0);\n        \
         dt_btdf = btdf * dt_scale * transmittance * dt_absorb;\n    \
         }\n\n    \
         let lit = (diffuse + specular) * radiance * ndl * shadow + dt_btdf\n",
    );
    s
}

/// 把 `KHR_materials_retroreflection` 的 IBL 替换注入变体源码。
///
/// 参考实现（`pbr.frag:423-443`）只动**镜面 IBL**，不动直接光：
///
/// ```glsl
/// vec3 v_retro = normalize(reflect(-v, n));            // = 本仓的 reflect_dir
/// vec3 f_specular_retro = getIBLRadianceGGX(n, v_retro, perceptualRoughness);
/// f_metal_brdf_ibl = mix(f_metal_brdf_ibl, f_metal_brdf_retro, factor);
/// f_dielectric_brdf_ibl = mix(f_dielectric_brdf_ibl, f_dielectric_brdf_retro, factor);
/// ```
///
/// `getIBLRadianceGGX(n, v_retro, ·)` 内部再取 `reflect(-v_retro, n)`，两次反射
/// 正好抵消回 `v` —— 也就是「沿视线方向采环境」，物理语义是光沿原路返回。
/// 本仓的等价写法：把插值方向换成 `mix(v, n, r²)`（粗糙度拉向法线的做法与
/// 正面一致），再用同一个 split-sum 系数 `ab`（`v → v_retro` 下 n·v 不变，
/// 这是参考实现注释里点明的前提）。
pub(super) fn retroreflection(src: &str, key: VariantKey) -> String {
    if !key.has(VariantKey::RETROREFLECTION_FS) {
        return src.to_string();
    }
    let mut s = src.to_string();
    s = s.replace(
        "        var specular_ibl = env_specular * f_ibl;",
        "        var specular_ibl = env_specular * f_ibl;\n        \
         // KHR_materials_retroreflection：光沿原路返回，等效于「沿视线采环境」。\n        \
         // 只换采样方向、复用同一个 IBL 菲涅尔（含多散射）—— `v → v_retro` 下 n·v 不变。\n        \
         if rr_mix > 0.0 {\n            \
         let retro_dir = mix(v, n, roughness * roughness);\n            \
         let retro_spec = env_radiance(retro_dir, roughness) * f_ibl;\n            \
         specular_ibl = mix(specular_ibl, retro_spec, rr_mix);\n        \
         }",
    );
    s
}

/// B3：逐贴图槽选 `TEXCOORD_0` / `TEXCOORD_1`。
///
/// glTF 里 `texCoord` 是**逐贴图**属性（`baseColorTexture.texCoord`,
/// `emissiveTexture.texCoord`, …），所以选择必须落到每个采样点上，不能整材质一刀切。
/// 位图放在 `ext_map_flags4.w`（20 位，bit i = `UV_SLOT_i` 用第二套 UV）——
/// 槽位号已经是 0..20 且与 `UV_SLOT_*` 常量同源，位图下标直接复用，不需要第二张表。
///
/// 换法只有一处形状：所有采样点的第一参都过 `slot_uv_pick`。
/// 主文件里没有这个函数、也没有 `in.uv1`，所以没有 `TEXCOORD_1` 的资产
/// 拿到的源码与改动前逐字节相同。
pub(super) fn texcoord1(src: &str, key: VariantKey) -> String {
    if !key.has(VariantKey::TEXCOORD_1_FS) {
        return src.to_string();
    }
    let mut s = src.to_string();
    // ① 顶点输入 + 顶点输出各加一段，vs 里透传。
    s = s.replace(
        "    @location(11) tangent: vec4<f32>,\n",
        "    @location(11) tangent: vec4<f32>,\n    \
         // B3：第二套 UV（glTF TEXCOORD_1）。\n    \
         @location(13) uv1: vec2<f32>,\n",
    );
    s = s.replace(
        "    @location(6) @interpolate(flat) instance_id: u32,\n};",
        "    @location(6) @interpolate(flat) instance_id: u32,\n    \
         // B3：第二套 UV 透传给片元着色器（逐槽按位图选）。\n    \
         @location(7) uv1: vec2<f32>,\n};",
    );
    s = s.replace(
        "    out.uv = in.uv;\n",
        "    out.uv = in.uv;\n    out.uv1 = in.uv1;\n",
    );
    // ② 选择函数。放在 `vs_main` 之前（WGSL 不要求先定义后使用，但读起来顺）。
    s = s.replace(
        "@vertex\nfn vs_main(in: VsIn) -> VsOut {",
        "/// B3：按 20 位位图选 UV 集，再交给原来的 `slot_uv` 做逐槽 texture transform。\n\
         fn slot_uv_pick(uv0: vec2<f32>, uv1: vec2<f32>, mask: u32, slot: u32) -> vec2<f32> {\n    \
         return slot_uv(select(uv0, uv1, ((mask >> slot) & 1u) == 1u), slot);\n\
         }\n\n\
         @vertex\nfn vs_main(in: VsIn) -> VsOut {",
    );
    // ③ 两个调用形状：基础贴图那五个共用 `uv_parallax`，扩展贴图全走 `in.uv`。
    let mask = "u32(u_material.ext_map_flags4.w)";
    s = s.replace(
        "slot_uv(uv_parallax, ",
        &format!("slot_uv_pick(uv_parallax, in.uv1, {mask}, "),
    );
    s = s.replace(
        "slot_uv(in.uv, ",
        &format!("slot_uv_pick(in.uv, in.uv1, {mask}, "),
    );
    s
}

/// B3：`COLOR_0` 乘进实例色。
///
/// 参考实现（`glTF-Sample-Renderer`）在 `pbr.frag` 里做
/// `baseColor *= vColor`；本仓的 `albedo` 与 `surface_alpha` 都由**实例色**
/// 参与（`in.color.rgb * base_color.rgb`），所以最省的等价写法是在顶点着色器
/// 把两者乘在一起：`out.color = in.color * in.vcolor`。
///
/// 逐顶点乘再插值 与 先插值再乘 数学等价（实例色在一次 draw 内是常量），
/// 而且**片元着色器一行都不用改** —— 顶点色只影响 alpha 时也照样生效，
/// 因为 `surface_alpha = in.color.a * base_color.a` 已经在走同一个通道。
pub(super) fn vertex_color(src: &str, key: VariantKey) -> String {
    if !key.has(VariantKey::VERTEX_COLOR_FS) {
        return src.to_string();
    }
    let mut s = src.to_string();
    // ① 顶点输入：`@location(12)` 是 `Vertex::color`（布局里一直在，只是主 shader 不声明）。
    s = s.replace(
        "    @location(11) tangent: vec4<f32>,\n",
        "    @location(11) tangent: vec4<f32>,\n    \
         // B3：顶点色（glTF COLOR_0）。只在带非白顶点色的网格的变体里声明。\n    \
         @location(12) vcolor: vec4<f32>,\n",
    );
    // ② 乘进去。锚点与 fs 的 `in.color` 用法同源，改一处即可覆盖 albedo 与 alpha。
    s = s.replace(
        "    out.color = in.color;\n",
        "    out.color = in.color * in.vcolor;\n",
    );
    s
}

/// C-5：「非三角图元且无法线」→ 按 Khronos 参考渲染器跳过光照。
///
/// 参考 `pbr.frag`：
///
/// ```glsl
/// #if defined(NOT_TRIANGLE) && !defined(HAS_NORMAL_VEC3)
/// // Points or Lines with no NORMAL attribute SHOULD be rendered without
/// // lighting and instead use the sum of the base color value and the
/// // emissive value.
/// color = f_emissive + baseColor.rgb;
/// #else
/// color = f_emissive * (1.0 - clearcoatFactor * clearcoatFresnel) + color;
/// #endif
/// ```
///
/// 与此同源的第二处是 `material_info.glsl` 的 `#ifndef NOT_TRIANGLE` 包住整段
/// 背面翻转 —— 没有法线时翻转毫无意义（法线来自屏幕导数，与绕序无关），
/// 而且会让线/点朝相机那一侧的三角形算错，所以这里把 `facing_sign` 一起退化。
///
/// `baseColor` 在参考里是**未经顶点色相乘**的材质基色（`v_Color` 在
/// `getBaseColor` 里另乘一次……实际上参考把它并进 `baseColor`），而
/// r3e 的 `albedo` 已经是 `in.color * u_material.base_color` —— 两者对
/// 「带 COLOR_0 的点线网格」等价（参考同样乘了顶点色），所以这里直接用
/// 现有的 `albedo`，不复刻 `baseColor`。
///
/// 注入点在 `fs_main` 的 unlit 早退之后、光照之前：此处 `albedo`、
/// `burn_glow`、`surface_alpha` 都已就绪，而 `lit` 尚未计算。
pub(super) fn no_normal_unlit(src: &str, key: VariantKey) -> String {
    if !key.has(VariantKey::NO_NORMAL_UNLIT_FS) {
        return src.to_string();
    }
    let mut s = src.to_string();
    // ① 背面翻转关掉：`facing_sign` 恒 1。
    //    参考把整段背面翻转包在 `#ifndef NOT_TRIANGLE` 里 —— 没有法线时
    //    翻转毫无意义（法线来自屏幕导数，与绕序无关），而且会让点/线朝相机
    //    那一侧算错。只改这一行，其余读数不变。
    s = s.replace(
        "    let facing_sign = select(-1.0, 1.0, front_facing || u_material.alpha.w < 0.5);\n",
        "    // C-5：非三角 + 无法线时不做背面翻转（参考 material_info.glsl 的 #ifndef NOT_TRIANGLE）。\n    \
         let facing_sign = 1.0;\n",
    );
    // ② 把整条光照链**截掉**，只留 emissive + baseColor。
    //
    //    截断点选「自发光合成块之后」：到这里 `albedo` / `emissive_map_term` /
    //    `dyn_emissive` / `burn_glow` / `surface_alpha` 都已就绪，而 `lit`、
    //    切线基、清漆、虹彩、散射、雾一律不必生成。用截断而不是插入
    //    `return`：WGSL 的不可达语句是要丢警告的，生成的源码最好一条都不留。
    const ANCHOR: &str = "    // 扩展二十一：切线空间法线贴图 → 世界空间法线。\n";
    const TAIL: &str = "    return vec4<f32>(final_rgb, surface_alpha);\n}\n";
    let Some(from) = s.find(ANCHOR) else {
        return s;
    };
    let Some(to) = s[from..].find(TAIL) else {
        return s;
    };
    let to = from + to + TAIL.len();
    let body = "    // C-5：非三角图元且无 NORMAL 属性 —— 与参考渲染器一致，跳过全部光照，\n    \
         // 只输出 emissive + baseColor（pbr.frag 的 NOT_TRIANGLE && !HAS_NORMAL_VEC3）。\n    \
         return vec4<f32>(\n        \
             albedo\n                \
                 + u_material.emissive.rgb * emissive_map_term * dyn_emissive\n                    \
                     * max(u_material.pbr_extras4.z, 0.0)\n                \
                 + burn_glow,\n            \
             surface_alpha,\n        \
         );\n}\n";
    s.replace_range(from..to, body);
    s
}

/// B4：`KHR_materials_scatter` 的散射注入（薄壁改写 BSDF / 体积走射线累积）。
///
/// 规范把**薄壁**模式写成一次替换（`material.KHR_materials_scatter` 的
/// dielectric_brdf 改写）：
///
/// ```text
/// base = mix(diffuse_brdf(baseColor),
///            mix(specular_btdf * baseColor,
///                scatter_bsdf(multiscatterColor, g),
///                scatterStrength),
///            transmission)
/// ```
///
/// 其中
///
/// ```text
/// scatterStrength = scatterStrengthFactor * scatterStrengthTexture.a
/// scatter_bsdf    = (1/π) · color · forward  （v 与 l 分居两半球）
///                 = (1/π) · color · backward （同半球）
/// forward = (1+g)/2, backward = (1-g)/2
/// ```
///
/// **体积**模式（`KHR_materials_volume` 且 `thicknessFactor > 0`）在参考里是
/// 另一条公式分支，判据写死在 `pbr.frag:552` 的 `if (materialInfo.thickness <= 0.0)`：
/// 表面 BSDF **一个字都不改**，散射发生在介质内部，最后整块加到颜色上
/// （`pbr.frag:657-691`）：
///
/// ```text
/// color += (singleScattering + diffuseScattering)
///        * (1 - metallic) * (1 - clearcoat·F) * (1 - iridescence) * transmission
/// ```
///
/// * `singleScattering`：沿折射后的视线在介质里走 16 步，每步累加
///   `入射光 × HG 相位 × σ_s × Beer-Lambert`（`pbr.frag:36-133`）；σ_t =
///   `-ln(attenColor)/attenDistance`、σ_s = σ_t·ρ_ss（Kulla-Conty 映射，
///   `punctual.glsl:178-189`）。入射光 = 主方向光（HG 相位）+ 环境辐照；
/// * `diffuseScattering`：屏幕空间 Burley 剖面卷积，本仓由 C-4 的
///   [`crate::scatter_pass`] 承担（主 pass 之后做）。参考在卷积**之后**乘
///   `multiscatterColor`，等价改写成本 pass 把最终色乘好颜色再写进 LUT
///   （见下面第 ⑨ 步）。
///
/// 旧实现把体积模式按「薄壁 BSDF × Beer-Lambert 吸收」处理：前向项乘
/// `absorb = pow(attenColor, t/dist)`，在 ScatteringSkull 上（t/dist ≈ 11.8）
/// 等于 1.5e-5 —— 前向散射被整块乘没、骷髅身 RGB 接近 0。那是**公式错**，
/// 不是系数偏，所以体积模式整条换成射线累积，薄壁那套 BSDF 的权重恒 0。
///
/// 本仓薄壁模式的四处落点（与参考 `pbr.frag:388-397 / 551-563` 同序）：
///
/// 1. 参数块（强度 / 颜色 / 半球份额 / 透射门 / 厚度路由）；
/// 2. 正面漫反射按 `1 - transmission` 让位 —— 规范那个最外层的 `mix` 就是把
///    漫反射整块换掉，只做加法会让 `transmission = 1` 的面板多出一份底色；
/// 3. IBL：`mix(specular_btdf, scatter, strength)` 里的 specular_btdf 在本仓是
///    「屏幕空间折射取到的背景」，散射项则是**按半球份额取的辐照**（前向用
///    `irr(-n)`、后向用 `irr(n)`，各乘自己那份份额）；
/// 4. 直接光：光在背面时主漫反射为 0（`n·l ≤ 0`），只能靠 BtDF 透过来 ——
///    与漫透射同一形状，只是颜色换成散射色、份额换成 `forward`。
pub(super) fn scatter(src: &str, key: VariantKey) -> String {
    if !key.has(VariantKey::SCATTER_FS) {
        return src.to_string();
    }
    // 两张图各自可挂：挂了才声明了纹理，也才能采样。
    let strength = if key.has(VariantKey::SCATTER_STRENGTH_TEX) {
        "    let sc_strength_tex = textureSample(t_ext_scatter_strength, s_base_color, \
         slot_uv(in.uv, UV_SLOT_SCATTER_STRENGTH)).a;\n    \
         let sc_strength = clamp(u_material.pbr_extras7.z * sc_strength_tex, 0.0, 1.0);\n"
    } else {
        "    let sc_strength = clamp(u_material.pbr_extras7.z, 0.0, 1.0);\n"
    };
    let color = if key.has(VariantKey::MULTISCATTER_COLOR_TEX) {
        "    let sc_color_tex = textureSample(t_ext_multiscatter_color, s_base_color, \
         slot_uv(in.uv, UV_SLOT_MULTISCATTER_COLOR)).rgb;\n    \
         let sc_color = clamp(u_material.scatter_color.rgb * sc_color_tex, \
         vec3<f32>(0.0), vec3<f32>(1.0));\n"
    } else {
        "    let sc_color = clamp(u_material.scatter_color.rgb, vec3<f32>(0.0), vec3<f32>(1.0));\n"
    };
    // 厚度：体积模式下参考按 `thicknessFactor × thicknessTexture.g` 取
    // （`material_info.glsl:314-317`），与漫透射路径同一个 `.g` 通道。
    let thickness = if key.has(VariantKey::THICKNESS) {
        "    let sc_thick = clamp(u_material.pbr_extras3.x * textureSample(t_ext_thickness, \
         s_base_color, slot_uv(in.uv, UV_SLOT_THICKNESS)).g, 0.0, 1e4);\n"
    } else {
        "    let sc_thick = clamp(u_material.pbr_extras3.x, 0.0, 1e4);\n"
    };
    let mut s = src.to_string();
    // ① 参数块。插在 `dielectric_f0` 之后：后面 `sc_direct` 要用它算正面透射率。
    s = s.replace(
        "    let dielectric_f0 = dielectric_f0_base * spec_factor;\n",
        &format!(
            "    let dielectric_f0 = dielectric_f0_base * spec_factor;\n\
             // B4 散射参数：强度 = 因子 × 强度图.a，颜色 = 因子 × 颜色图.rgb。\n\
             {strength}{color}{thickness}\
             // 各向异性一个参数管两件事：两半球的能量分割（薄壁），\n\
             // 相位函数的偏向前向/后向（体积）。区间 [-1, 1]。\n\
             let sc_g = clamp(u_material.pbr_extras7.w, -1.0, 1.0);\n    \
             let sc_fwd = (1.0 + sc_g) * 0.5;\n    \
             let sc_bwd = (1.0 - sc_g) * 0.5;\n    \
             // 规范要求本扩展必须与 KHR_materials_transmission 同挂才有作用。\n    \
             let sc_gate = clamp(u_material.pbr_extras.w, 0.0, 1.0) * (1.0 - metallic);\n    \
             // 路由：参考 `pbr.frag:552` 的 `if (thickness <= 0.0)` 只在薄壁下\n    \
             // 改写表面 BSDF（`scatterStrength` 权重）；体积模式改走射线累积，\n    \
             // 薄壁那套 BSDF 的权重恒 0。旧实现把体积模式也压进薄壁 BSDF、再乘\n    \
             // `1 - exp(-t·σ_t)` 与 Beer-Lambert，前向散射被整块乘没（见函数头）。\n    \
             let sc_weight = select(sc_strength, 0.0, sc_thick > 0.0);\n    \
             // 单散射 albedo ρ_ss：σ_s = σ_t · ρ_ss（Kulla-Conty 映射）。\n    \
             let sc_single = sc_multi_to_single(sc_color * sc_strength, sc_g);\n"
        ),
    );

    // ② 正面漫反射让位：规范最外层 `mix(diffuse_brdf, base, transmission)`。
    s = s.replace(
        "    var diffuse = kd * albedo / PI;\n",
        "    var diffuse = kd * albedo / PI;\n    \
         // B4 散射：透射/散射拿走的能量从正面漫反射里整块让出（不是加法）。\n    \
         // 只有**薄壁**模式这么做：体积模式的规范写法是「不改表面 BSDF，只往\n    \
         // 介质里加 σ_s」，正面漫反射仍然归表面所有。\n    \
         if sc_thick <= 0.0 { diffuse = diffuse * (1.0 - sc_gate); }\n",
    );
    debug_assert!(
        s.contains("if sc_thick <= 0.0 { diffuse = diffuse * (1.0 - sc_gate); }"),
        "薄壁的正面让位没落地"
    );

    // ③ 直接光的背面 BtDF。`ml` 与 `ndl` 互斥，一次表达式覆盖两个半球。
    s = s.replace(
        "    let radiance = u_camera.light_color.rgb * u_camera.light_color.w;\n",
        "    let radiance = u_camera.light_color.rgb * u_camera.light_color.w;\n    \
         // B4 散射的直接光：`scatter_bsdf` 的 if/else 在这里合并 —— 光与视线分居\n    \
         // 两半球时 `n·l = 0`、只剩 `dot(-n,l)`，反之亦然。\n    \
         var sc_direct = vec3<f32>(0.0);\n    \
         if sc_strength > 0.0 && sc_gate > 0.0 {\n        \
         let sc_ndl_back = clamp(dot(-n, l), 0.0, 1.0);\n        \
         let sc_btdf = sc_color * (sc_fwd * sc_ndl_back + sc_bwd * ndl) / PI;\n        \
         // 透射光从正面射出，受**正面透射率**约束而不是反射菲涅尔\n        \
         // （与漫透射同一口径：正对背光时反射菲涅尔趋近 1，会把透射抹成 0）。\n        \
         let sc_transmittance = vec3<f32>(1.0) - fresnel_schlick(ndv, dielectric_f0);\n        \
         sc_direct = sc_btdf * radiance * shadow * sc_weight * sc_gate * sc_transmittance;\n    \
         }\n",
    );
    debug_assert!(
        s.contains("sc_direct = sc_btdf"),
        "直接光的散射 BtDF 没落地"
    );

    // ④ IBL：参考 `pbr.frag:388-397` 先在 `f_specular_transmission` 上做一次
    //    `mix(trans, scatterLobe, scatterStrength)`，再按 `pbr.frag:399` 折进
    //    `f_diffuse`。薄壁的散射瓣**不**乘 Beer-Lambert：参考那条分支里没有
    //    介质厚度，`applyVolumeAttenuation` 只出现在 `MATERIAL_VOLUME` 的
    //    IBL 折射与 BtDF 上，散在散射瓣上是本仓曾自行加的耦合。
    //    体积模式下 `sc_weight = 0`，这四处 mix 退化为直通。
    s = s.replace(
        "            let f_diffuse_base = mix(diffuse_ibl, transmitted * albedo, strength);",
        "            // B4 薄壁散射：只替换透射这一叶，镜面 IBL 仍按 Fresnel 保留。\n            \
         let sc_ibl_fwd = sc_color * env_irradiance(-n) * sc_fwd * diffuse_shape / PI;\n            \
         let sc_ibl_bwd = sc_color * irradiance * sc_bwd * diffuse_shape / PI;\n            \
         let sc_trans_lobe = mix(transmitted * albedo, sc_ibl_fwd + sc_ibl_bwd, sc_weight);\n            \
         let f_diffuse_base = mix(diffuse_ibl, sc_trans_lobe, strength);",
    );
    debug_assert!(
        s.contains("let sc_trans_lobe = mix(transmitted * albedo"),
        "IBL 的散射替换没落地（锚点形状变了？）"
    );

    // ⑤ 体积单次散射。位置与参考一致：直接光之后、`lit` 合成之前
    //    （`pbr.frag:657-691` 在 punctual 循环之后、emissive 之前）。
    s = s.replace(
        "    let lit = (diffuse + specular) * radiance * ndl * shadow",
        "    // B4 体积模式：沿折射射线求单散射积分（`pbr.frag:45-133` 的闭式解）。\n    \
         // 表面 BSDF 一个字都不改，光在介质里被「染」出来 —— 旧实现把前向散射\n    \
         // 乘上 `pow(attenColor, t/dist)`（ScatteringSkull 上约 1.5e-5），骷髅身\n    \
         // 因此全黑。多散射的屏幕空间扩散由 C-4 的 scatter_pass 另行叠加。\n    \
         var sc_volume = vec3<f32>(0.0);\n    \
         if sc_thick > 0.0 && sc_strength > 0.0 && transmission_strength > 0.0 {\n        \
         sc_volume = sc_volume_single(\n            \
         v,\n            \
         clamp(u_material.pbr_extras3.yzw, vec3<f32>(0.0), vec3<f32>(1.0)),\n            \
         u_material.pbr_extras4.x,\n            \
         sc_g,\n            \
         sc_thick,\n            \
         u_material.model_scale.x,\n            \
         -l,\n            \
         radiance,\n            \
         max(env_irradiance(n), vec3<f32>(0.0)) * u_camera.env_zenith.w,\n            \
         sc_single,\n        \
         );\n        \
         // 参考 pbr.frag:690 的四个门：金属不透光、清漆盖住的部分、薄膜占走的\n        \
         // 能量、以及 transmissionFactor 本身（含贴图调制）。\n        \
         sc_volume = sc_volume * (1.0 - metallic) * (1.0 - cc_weight)\n            \
         * (1.0 - irid_factor) * transmission_strength;\n    \
         }\n    \
         let lit = (diffuse + specular) * radiance * ndl * shadow",
    );

    // ⑥ 把 `sc_direct` / `sc_volume` 接进 `lit`。两种形状都要认：漫透射注入会把
    //    这一行改写成 `… * shadow + dt_btdf`（两者规范上互斥，但坏资产可能同时
    //    写，不能崩）。
    let (from, to) = if s.contains(" * shadow + dt_btdf\n") {
        (
            " * shadow + dt_btdf\n",
            " * shadow + dt_btdf + sc_direct + sc_volume\n",
        )
    } else {
        (
            "    let lit = (diffuse + specular) * radiance * ndl * shadow\n",
            "    let lit = (diffuse + specular) * radiance * ndl * shadow + sc_direct + sc_volume\n",
        )
    };
    debug_assert!(s.contains(from), "没找到 lit 的锚点，散射项无处可接");
    s = s.replace(from, to);
    // ⑦ 参考 pbr.frag:562 是 **替换**（`transmittedLight = mix(transmittedLight,
    //    scatterLobe, scatterStrength)`）而不是加性：直射透射的镜面 BTDF 必须按
    //    `(1 - scatterStrength·gate)` 让位，否则绿色/底色透射与散射色叠加
    //    （ScatterTest 的 `multiscatterColorTexture` 行因此从红变橙）。
    //    体积模式下 `sc_weight = 0` → 让位因子 1，正对参考「体积模式不动
    //    `transmittedLight`」。
    if s.contains("        + trans_direct * radiance * shadow\n") {
        s = s.replace(
            "        + trans_direct * radiance * shadow\n",
            "        + trans_direct * radiance * shadow * (1.0 - sc_weight * sc_gate)\n",
        );
    } else {
        debug_assert!(false, "未找到 trans_direct 项，散射替换语义失效");
    }
    // ⑧ 体积散射的辅助函数（ρ_ss 映射 / HG 相位 / 射线累积）。放 `fs_main` 之前：
    //    WGSL 不要求先定义后使用，但读起来顺。
    const FS_ANCHOR: &str = "@fragment\nfn fs_main(in: VsOut, @builtin(front_facing) \
                             front_facing: bool) -> @location(0) vec4<f32> {";
    debug_assert!(s.contains(FS_ANCHOR), "找不到 fs_main 锚点");
    s = s.replacen(FS_ANCHOR, &format!("{VOLUME_HELPERS}{FS_ANCHOR}"), 1);

    // ⑨ 多散射的 LUT 写法（`pbr.frag:675-682`）。参考在**卷积之后**乘
    //    `multiscatterColor`：`diffuseScattering = mean(LUT) × multiscatterColor`。
    //    卷积对 RGB 是线性的、LUT 的 alpha 门又保证同一材质，所以「先乘再存」
    //    与「先存再乘」逐像素等价，本仓选前者 —— 卷积 pass 只拿得到颜色纹理，
    //    拿不到逐材质的颜色因子。
    //
    //    LUT 通道由 `u_camera.scatter_lut.x` 标记（`frame.rs` 给 LUT pre-pass
    //    单独绑一份把它置 1 的相机 uniform），主通道恒 0 → 逐像素零迁移。
    //    alpha 在 LUT 里改写成 `pbr.frag:690` 的四道门（非透射 / 金属 / 清漆 /
    //    薄膜占走能量的像素不进卷积核）；主通道的 alpha 不动。
    const RET_ANCHOR: &str = "    return vec4<f32>(final_rgb, surface_alpha);\n}";
    debug_assert!(s.contains(RET_ANCHOR), "找不到 fs_main 的返回锚点");
    s = s.replace(
        RET_ANCHOR,
        "    // B4：散射 LUT pre-pass —— 存「最终色 × multiscatterColor」，alpha 存门。\n    \
         if u_camera.scatter_lut.x > 0.5 {\n        \
         final_rgb = final_rgb * sc_color;\n        \
         surface_alpha = sc_gate * (1.0 - cc_weight) * (1.0 - irid_factor);\n    \
         }\n    \
         return vec4<f32>(final_rgb, surface_alpha);\n}",
    );
    s
}

/// 体积散射的三段辅助函数（只在带 `SCATTER_FS` 的变体里出现）。
///
/// 逐字对齐参考：`punctual.glsl:178-189` 的 `multiToSingleScatter`、
/// `pbr.frag:36-43` 的 `henyeyGreenstein`、`pbr.frag:45-133` 的
/// `getVolumeSingleScattering`。差异是三处结构性适配：
///
/// * 参考在 `getVolumeSingleScattering` 内部遍历 `u_Lights`；本仓的主光是
///   `u_camera.light_color`（单方向光），局部光源走独立的 `local_lighting`，
///   所以光路只含主光 + 环境辐照（R1 抓图都是单光场景）；
/// * 环境项乘 `env_zenith.w`（本仓 IBL 强度开关），与 `ambient_term` 同口径；
/// * 16 步中点求积换成同一条积分的**闭式解**（入射光沿射线是常量，见函数注释）
///   —— 步进在稠密介质上会把颜色塌成单通道，数值上不再是公式的值。
const VOLUME_HELPERS: &str =
    "// B4 体积散射：多散射 albedo → 单散射 albedo（Kulla & Conty 2017）。\n\
fn sc_multi_to_single(rho_ms: vec3<f32>, g: f32) -> vec3<f32> {\n    \
    let s0 = vec3<f32>(4.09712) + vec3<f32>(4.20863) * rho_ms\n        \
        - sqrt(vec3<f32>(9.59217) + vec3<f32>(41.6808) * rho_ms\n            \
            + vec3<f32>(17.7126) * rho_ms * rho_ms);\n    \
    let s_cl = clamp(s0, vec3<f32>(0.0), vec3<f32>(1.0));\n    \
    // 输入为 0 时强制 s = 1，保证 rho_ss 精确为 0（参考的 zeroInput 分支）。\n    \
    let zero_in = select(vec3<f32>(0.0), vec3<f32>(1.0), rho_ms == vec3<f32>(0.0));\n    \
    let s = mix(s_cl, vec3<f32>(1.0), zero_in);\n    \
    let rho_ss = (vec3<f32>(1.0) - s * s) / (vec3<f32>(1.0) - g * s * s);\n    \
    return clamp(rho_ss, vec3<f32>(0.0), vec3<f32>(1.0));\n\
}\n\
/// Henyey-Greenstein 相位函数（Henyey & Greenstein 1941）。\n\
fn sc_henyey_greenstein(g: f32, cos_theta: f32) -> f32 {\n    \
    let g2 = g * g;\n    \
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4);\n    \
    return (1.0 - g2) / (4.0 * PI * pow(denom, 1.5));\n\
}\n\
/// 体积单次散射 —— `pbr.frag:45-133` 那条射线积分的**闭式解**。\n\
///\n\
/// 参考沿折射射线走 16 步，每步累加 `σ_s · e^{-σ_t·t·(1+cosRay)} · stepLen`。\n\
/// 本仓的入射光（主方向光 + 环境辐照）沿射线是常量、`cosRay` 恒 1（薄壁口径），\n\
/// 所以这条积分有精确解：\n\
///\n\
/// ```text\n\
/// ∫₀^L σ_s e^{-2σ_t t} dt = (ρ_ss / 2) · (1 - e^{-2σ_t L})      // σ_s = σ_t·ρ_ss\n\
/// ```\n\
///\n\
/// 这不是「换一条近似」，而是同一条公式求值：16 步中点求积在稠密介质上\n\
/// （`2σ_t·L/16 ≫ 1`）会塌成「只有红通道存活」的假色 —— ScatterColorAndDensity\n\
/// 的 0.058 cm 行正是这个工况（R 每步 0.35 个 e 折、G 每步 1.2 个），\n\
/// 实测球体被染成亮红；闭式解给出 ρ_ss/2（黄），与公式一致。\n\
fn sc_volume_single(\n    \
    view_dir: vec3<f32>,\n    \
    atten_color: vec3<f32>,\n    \
    atten_dist: f32,\n    \
    g: f32,\n    \
    thickness: f32,\n    \
    model_scale: f32,\n    \
    light_dir: vec3<f32>,\n    \
    light_intensity: vec3<f32>,\n    \
    ambient_irr: vec3<f32>,\n    \
    single_scatter: vec3<f32>,\n\
) -> vec3<f32> {\n    \
    // 薄壁口径：厚度按模型矩阵第一列的长度换算到世界空间（与\n    \
    // `getVolumeTransmissionRay` 的 modelScale 同源），弦长 = 厚度 × 缩放。\n    \
    let chord_len = thickness * model_scale;\n    \
    // σ_t = -ln(attenColor)/attenDist；attenDist = 0 表示既不吸收也不散射。\n    \
    var sigma_t = vec3<f32>(0.0);\n    \
    if atten_dist > 0.0 {\n        \
        let atten = max(atten_color, vec3<f32>(1e-4));\n        \
        sigma_t = max(-log(atten) / atten_dist, vec3<f32>(0.0));\n    \
    }\n    \
    // 入射光：主方向光的 HG 相位散射 + 环境当各向同性入射（`getDiffuseLight/π`）。\n    \
    let outgoing_dir = normalize(view_dir);\n    \
    let phase = sc_henyey_greenstein(g, dot(light_dir, outgoing_dir));\n    \
    let inscatter = light_intensity * phase + ambient_irr / PI;\n    \
    // 厚度积分：(1 - e^{-2σ_t L}) / 2 · ρ_ss。σ_t = 0 时该式精确为 0。\n    \
    let optical = vec3<f32>(0.5) * (vec3<f32>(1.0) - exp(-2.0 * sigma_t * chord_len));\n    \
    return inscatter * single_scatter * optical;\n\
}\n\n";

/// 中性化被删纹理的采样调用。每个纹理的采样表达式形态不同，逐一匹配。
pub(super) fn neutralize_sampling(src: &str, key: VariantKey) -> String {
    let mut s = src.to_string();
    // normal：视差高度采样（.a → 0.5）与法线采样（vec3 → 中性法线 0,0,1 经 *2-1）。
    if !key.has(VariantKey::NORMAL_MAP) {
        s = s.replace("textureSample(t_normal_map, s_uv, uv_tiled).a", "0.5");
        s = s.replace(
            "textureSample(t_normal_map, s_uv, uv_nm).xyz * 2.0 - 1.0",
            "vec3<f32>(0.0, 0.0, 1.0)",
        );
    }
    // roughness：packed 采样（vec4 → 中性 (1,1,1,1)，乘后不变）。
    if !key.has(VariantKey::ROUGHNESS_MAP) {
        s = s.replace(
            "textureSample(t_roughness_map, s_uv, uv_mr)",
            "vec4<f32>(1.0)",
        );
    }
    // occlusion：.r → 1.0（不衰减）。
    if !key.has(VariantKey::OCCLUSION_MAP) {
        s = s.replace("textureSample(t_occlusion_map, s_uv, uv_ao).r", "1.0");
    }
    // emissive：etex vec4 → 全 0（不发光）。
    if !key.has(VariantKey::EMISSIVE_MAP) {
        s = s.replace(
            "textureSample(t_emissive_map, s_uv, uv_em)",
            "vec4<f32>(0.0)",
        );
    }
    // planar：单次数组采样 → vec3(0)（G4-P3 合并后只有一张 4 层数组）。
    if !key.has(VariantKey::PLANAR) {
        s = s.replace(
            "textureSampleLevel(t_planar, s_env, uv, i, 0.0).rgb",
            "vec3<f32>(0.0)",
        );
    }
    // transmission：既有采样 → 1.0（不调制）。
    if !key.has(VariantKey::TRANSMISSION) {
        s = s.replace(
            "ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, uv_trans)",
            "1.0",
        );
    }
    s
}
