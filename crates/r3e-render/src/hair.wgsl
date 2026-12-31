// 独立前向毛发管线（H1）：发卡 / 发丝走自己的 shader 与 render pipeline。
// 与主 PBR 管线共享 camera / joint / 阴影组绑定布局与顶点格式，
// 但着色模型换成简化的 Kajiya-Kay 各向异性高光 + 根梢压暗 + 背光透射，
// 并以 alpha-to-coverage（MSAA）处理发卡透明边缘、写深度避免自遮挡穿插。

struct Camera {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    light_color: vec4<f32>,
    ambient: vec4<f32>,
    env_zenith: vec4<f32>,
    env_horizon: vec4<f32>,
    env_ground: vec4<f32>,
    env_sun: vec4<f32>,
    env_sun_dir: vec4<f32>,
    env_sh: array<vec4<f32>, 9>,
    env_probe: vec4<f32>,
    fog_color: vec4<f32>,
    fog_params: vec4<f32>,
    fog_extinction: vec4<f32>,
    fog_volume_count: vec4<f32>,
    fog_volumes: array<vec4<f32>, 12>,
    frame_time: vec4<f32>,
    probe_meta: vec4<f32>,
    probes: array<vec4<f32>, 16>,
    planar_meta: vec4<f32>,
    planar_params: array<vec4<f32>, 4>,
    planar_extra: array<vec4<f32>, 4>,
    planar_view_proj: array<mat4x4<f32>, 4>,
    reflection_enhance: vec4<f32>,
    pbr_improve: vec4<f32>,
    inv_view_proj: mat4x4<f32>,
    emissive_composite: vec4<f32>,
    scatter_lut: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_camera: Camera;

// 与主 shader 的 Material 逐字段同布局；毛发参数复用主通道对毛发材质不用的分量：
// params2.w = 1 发卡 / 2 发丝，surface_scale.z = 高光强度，surface_scale.w = 粗糙度，
// ext_map_flags5.w 带符号编码透射（负号 = v=1 发根），alpha.w = 根梢压暗强度。
struct Material {
    base_color: vec4<f32>,
    params: vec4<f32>,
    emissive: vec4<f32>,
    params2: vec4<f32>,
    uv_scale: vec4<f32>,
    alpha: vec4<f32>,
    edge: vec4<f32>,
    channels: array<vec4<f32>, 12>,
    triggers: array<vec4<f32>, 3>,
    uv_transform: vec4<f32>,
    pbr_extras: vec4<f32>,
    pbr_extras2: vec4<f32>,
    pbr_extras3: vec4<f32>,
    pbr_extras4: vec4<f32>,
    pbr_extras5: vec4<f32>,
    pbr_extras6: vec4<f32>,
    pbr_extras7: vec4<f32>,
    ext_map_flags: vec4<f32>,
    ext_map_flags2: vec4<f32>,
    ext_map_flags3: vec4<f32>,
    diffuse_transmission: vec4<f32>,
    ext_map_flags4: vec4<f32>,
    scatter_color: vec4<f32>,
    ext_map_flags5: vec4<f32>,
    surface_scale: vec4<f32>,
    model_scale: vec4<f32>,
    tex_uv: array<vec4<f32>, 44>,
};

@group(1) @binding(0)
var<uniform> u_material: Material;

@group(1) @binding(1)
var t_base_color: texture_2d<f32>;

@group(1) @binding(2)
var s_base_color: sampler;

@group(1) @binding(3)
var t_normal_map: texture_2d<f32>;

@group(1) @binding(4)
var t_specular_map: texture_2d<f32>;

// 毛发专用图（Depth / Root / ID）：缺省绑定白图，采样值恒为 1 → 恒等因子。
@group(1) @binding(5)
var t_hair_depth: texture_2d<f32>;

@group(1) @binding(6)
var t_hair_root: texture_2d<f32>;

@group(1) @binding(7)
var t_hair_id: texture_2d<f32>;

@group(2) @binding(0)
var<storage, read> u_joints: array<mat4x4<f32>>;

// 方向光阴影（与 shader.wgsl 的 Shadow 同布局；只读不写）。
struct Shadow {
    light_view_proj: array<mat4x4<f32>, 4>,
    split_ndc: vec4<f32>,
    params: vec4<f32>,
    params2: vec4<f32>,
};

@group(3) @binding(0)
var shadow_map: texture_depth_2d_array;

@group(3) @binding(1)
var shadow_sampler: sampler_comparison;

@group(3) @binding(2)
var<uniform> u_shadow: Shadow;

struct VsIn {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
    @location(5) m0: vec4<f32>,
    @location(6) m1: vec4<f32>,
    @location(7) m2: vec4<f32>,
    @location(8) m3: vec4<f32>,
    @location(9) color: vec4<f32>,
    @location(10) instance_meta: vec4<u32>,
    @location(11) tangent: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) world_tangent: vec3<f32>,
    @location(5) tangent_handedness: f32,
    @location(6) @interpolate(flat) instance_id: u32,
};

fn skin_matrix(base: u32, joints: vec4<u32>, weights: vec4<f32>) -> mat4x4<f32> {
    var m = mat4x4<f32>(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
    if weights.x > 0.0 {
        m += u_joints[base + joints.x] * weights.x;
    }
    if weights.y > 0.0 {
        m += u_joints[base + joints.y] * weights.y;
    }
    if weights.z > 0.0 {
        m += u_joints[base + joints.z] * weights.z;
    }
    if weights.w > 0.0 {
        m += u_joints[base + joints.w] * weights.w;
    }
    return m;
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    var local_position = in.position;
    var local_normal = in.normal;
    var local_tangent = in.tangent.xyz;
    let joint_base = in.instance_meta.x & 0xFFFFu;
    if in.weights.x + in.weights.y + in.weights.z + in.weights.w > 0.0 {
        let skinned = skin_matrix(joint_base, in.joints, in.weights);
        local_position = (skinned * vec4<f32>(local_position, 1.0)).xyz;
        let skin_adjugate = mat3x3<f32>(
            cross(skinned[1].xyz, skinned[2].xyz),
            cross(skinned[2].xyz, skinned[0].xyz),
            cross(skinned[0].xyz, skinned[1].xyz),
        );
        local_normal = skin_adjugate * local_normal;
        local_tangent = skin_adjugate * local_tangent;
    }
    let world = model * vec4<f32>(local_position, 1.0);
    let normal_matrix = mat3x3<f32>(
        cross(model[1].xyz, model[2].xyz),
        cross(model[2].xyz, model[0].xyz),
        cross(model[0].xyz, model[1].xyz),
    );
    let raw_normal = normal_matrix * local_normal;
    var out: VsOut;
    out.instance_id = in.instance_index;
    out.clip_position = u_camera.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = select(normalize(raw_normal), vec3<f32>(0.0, 1.0, 0.0), length(raw_normal) <= 1e-20);
    out.color = in.color;
    out.uv = in.uv;
    out.world_tangent = normal_matrix * local_tangent;
    out.tangent_handedness = select(-1.0, 1.0, in.tangent.w >= 0.0);
    return out;
}

fn shadow_sample_level(level: i32, biased_world: vec3<f32>, texel: f32) -> f32 {
    let clip = u_shadow.light_view_proj[level] * vec4<f32>(biased_world, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 {
        return 1.0;
    }
    let cmp_depth = ndc.z - u_shadow.params.y;
    var sum = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * texel;
            sum = sum + textureSampleCompare(shadow_map, shadow_sampler, uv + offset, level, cmp_depth);
        }
    }
    return sum / 9.0;
}

fn shadow_factor(world_position: vec3<f32>, n: vec3<f32>) -> f32 {
    if u_shadow.params.z < 0.5 {
        return 1.0;
    }
    let levels = i32(u_shadow.params2.y);
    if levels <= 0 {
        return 1.0;
    }
    let cam_clip = u_camera.view_proj * vec4<f32>(world_position, 1.0);
    if abs(cam_clip.w) < 1e-6 {
        return 1.0;
    }
    let cam_z = cam_clip.z / cam_clip.w;
    var level = -1;
    for (var i = 0; i < levels; i = i + 1) {
        if cam_z <= u_shadow.split_ndc[i] {
            level = i;
            break;
        }
    }
    if level < 0 {
        return 1.0;
    }
    let texel = u_shadow.params.x;
    let biased = world_position + n * u_shadow.params.w;
    let strength = u_shadow.params2.x;
    let visible = shadow_sample_level(level, biased, texel);
    let blend = u_shadow.params2.z;
    if blend > 0.0 && level + 1 < levels {
        var prev_split = 0.0;
        if level > 0 {
            prev_split = u_shadow.split_ndc[level - 1];
        }
        let band = (u_shadow.split_ndc[level] - prev_split) * blend;
        if band > 0.0 && cam_z > u_shadow.split_ndc[level] - band {
            let t = clamp((cam_z - (u_shadow.split_ndc[level] - band)) / band, 0.0, 1.0);
            let next_visible = shadow_sample_level(level + 1, biased, texel);
            return mix(1.0, mix(visible, next_visible, t), strength);
        }
    }
    return mix(1.0, visible, strength);
}

// 发卡贴图按 V 方向走发丝：没有顶点切线时用 UV 导数重建发丝切向。
fn strand_tangent(world_pos: vec3<f32>, uv: vec2<f32>, n: vec3<f32>) -> vec3<f32> {
    let dpx = dpdx(world_pos);
    let dpy = dpdy(world_pos);
    let dux = dpdx(uv);
    let duy = dpdy(uv);
    let det = dux.x * duy.y - dux.y * duy.x;
    if abs(det) > 1e-12 {
        let dpdv = (dpy * dux.x - dpx * duy.x) / det;
        let t = dpdv - n * dot(dpdv, n);
        if length(t) > 1e-5 {
            return normalize(t);
        }
    }
    let fallback = cross(n, vec3<f32>(0.0, 1.0, 0.0)) + vec3<f32>(1e-4, 0.0, 0.0);
    return normalize(fallback);
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let facing = select(-1.0, 1.0, front_facing);
    let geometric_n = normalize(in.world_normal) * facing;
    let l = normalize(-u_camera.light_dir.xyz);
    let v = normalize(u_camera.camera_pos.xyz - in.world_position);

    let uv = in.uv * u_material.uv_scale.xy;
    var albedo = in.color.rgb * u_material.base_color.rgb;
    var alpha = in.color.a * u_material.base_color.a;
    if u_material.params.z > 0.5 {
        let sampled = textureSample(t_base_color, s_base_color, uv);
        albedo *= sampled.rgb;
        alpha *= sampled.a;
    }
    let cutoff = u_material.alpha.x;
    if cutoff > 0.0 && alpha < cutoff {
        discard;
    }
    if alpha < 0.01 {
        discard;
    }

    // 毛发专用图：Depth 做层间自遮蔽、Root 细化根梢压暗、ID 给逐发束明暗变化。
    // 三张图都缺省绑白图（采样 = 1），以下因子退化为 1，未带图的老材质画面不变。
    let hair_depth = clamp(textureSample(t_hair_depth, s_base_color, uv).r, 0.0, 1.0);
    let hair_root = clamp(textureSample(t_hair_root, s_base_color, uv).r, 0.0, 1.0);
    let hair_id = clamp(textureSample(t_hair_id, s_base_color, uv).r, 0.0, 1.0);
    albedo *= 1.0 - 0.12 * (1.0 - hair_id);

    // 发丝切线：优先用网格切线，否则按 UV 的 V 方向从屏幕导数重建（发卡无 TANGENT 属性）。
    var t = in.world_tangent;
    if length(t) <= 1e-6 {
        t = strand_tangent(in.world_position, uv, geometric_n);
    }
    t = t - geometric_n * dot(t, geometric_n);
    if length(t) <= 1e-5 {
        t = cross(geometric_n, v);
    }
    t = normalize(t);

    // 法线贴图（切线空间，T 沿发丝 / B = cross(N, T) * 手性）。
    var n = geometric_n;
    if u_material.params2.x > 0.5 {
        let nm = textureSample(t_normal_map, s_base_color, uv).xyz * 2.0 - vec3<f32>(1.0);
        let normal_scale = max(u_material.surface_scale.x, 0.0);
        let bitangent = normalize(cross(geometric_n, t)) * in.tangent_handedness;
        n = normalize(
            t * (nm.x * normal_scale)
                + bitangent * (nm.y * normal_scale)
                + geometric_n * max(nm.z, 0.05)
        );
    }

    let h_raw = l + v;
    let h = select(normalize(h_raw), n, length(h_raw) <= 1e-4);

    // 毛发参数：params2.w 类型；surface_scale.z/w 高光强度 / 粗糙度；
    // ext_map_flags5.w 带符号透射（负号 = v=1 发根）；alpha.w 根梢压暗。
    let hair_kind = u_material.params2.w;
    var spec_strength = max(u_material.surface_scale.z, 0.0);
    if u_material.ext_map_flags2.x > 0.5 {
        let spec_map = textureSample(t_specular_map, s_base_color, uv).r;
        spec_strength *= clamp(spec_map * 2.0, 0.0, 1.5);
    }
    let hair_rough = clamp(u_material.surface_scale.w, 0.02, 1.0);
    let trans_signed = u_material.ext_map_flags5.w;
    let transmission = abs(trans_signed);
    let root_darkening = clamp(u_material.alpha.w, 0.0, 1.0);

    // Kajiya-Kay 双高光：主高光沿发丝切向偏移，次高光染浅色。
    let tangent_shift = 0.12 + 0.1 * (1.0 - hair_rough);
    let t1 = normalize(t + n * tangent_shift);
    let t2 = normalize(t - n * (tangent_shift * 1.8));
    let sin1 = sqrt(clamp(1.0 - dot(t1, h) * dot(t1, h), 0.0, 1.0));
    let sin2 = sqrt(clamp(1.0 - dot(t2, h) * dot(t2, h), 0.0, 1.0));
    let exponent = mix(180.0, 22.0, hair_rough);
    let spec1 = pow(sin1, exponent) * spec_strength;
    let spec2 = pow(sin2, exponent * 0.55) * spec_strength * 0.35;
    let spec_col = mix(vec3<f32>(1.0, 1.0, 1.0), albedo * 1.6 + vec3<f32>(0.05), 0.35);
    let specular = spec_col * (spec1 + spec2);

    // 漫反射（wrapped）+ 背光透射 + 方向光阴影。
    let ndl = dot(n, l);
    let diffuse = clamp(ndl * 0.5 + 0.5, 0.0, 1.0);
    let backlight = clamp(-ndl, 0.0, 1.0) * transmission * 0.6;
    let shadow = shadow_factor(in.world_position, n);

    // 根梢压暗：root_at_v0 时 v=0 是发根，v=1 发梢；默认发根更暗。
    let strand_v = clamp(
        select(1.0 - in.uv.y, in.uv.y, trans_signed >= 0.0),
        0.0,
        1.0,
    );
    let root_shade =
        mix(1.0 - root_darkening, 1.0, strand_v) * mix(1.0, hair_root, root_darkening);
    let depth_shade = mix(0.78, 1.0, hair_depth);

    // 环境漫射：天空-地面渐变。
    let sky = mix(
        u_camera.env_ground.rgb,
        u_camera.env_zenith.rgb,
        clamp(n.y * 0.5 + 0.5, 0.0, 1.0),
    );
    let ambient = sky * 0.45 + u_camera.ambient.rgb * 0.55;
    let light = u_camera.light_color.rgb * u_camera.light_color.w * shadow;
    var color = albedo * (ambient + light * diffuse * 0.85 + light * backlight);
    color += specular * light;
    // 发丝（strand）给一点边缘透光；发卡主要靠高光。
    if hair_kind > 1.5 {
        let rim = pow(clamp(1.0 - abs(dot(n, v)), 0.0, 1.0), 2.5) * 0.25;
        color += albedo * light * rim;
    }
    color *= root_shade * depth_shade;

    return vec4<f32>(color, alpha);
}

// 深度预通道专用（无颜色目标）：与 fs_main 同一套 alpha 裁剪口径。
@fragment
fn fs_cutout(in: VsOut) {
    let uv = in.uv * u_material.uv_scale.xy;
    var alpha = in.color.a * u_material.base_color.a;
    if u_material.params.z > 0.5 {
        alpha *= textureSample(t_base_color, s_base_color, uv).a;
    }
    let cutoff = max(u_material.alpha.x, 0.35);
    if alpha < cutoff {
        discard;
    }
}
