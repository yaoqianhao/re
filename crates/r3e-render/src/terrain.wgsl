// 地形通道着色器（M2-C03b）。
//
// 这是**独立管线**：顶点入口是 `vs_terrain`、片元入口是 `fs_terrain`，与 PBR 的
// `vs_main` / `fs_main` 完全不共享顶点缓冲布局。地形顶点只带 position / normal /
// uv / 4 层权重，不带关节、不带切线、不做实例化——把它硬塞进 PBR 顶点布局的代价是
// 动每一个既有着色器入口，收益为零。
//
// 着色口径：4 层材质颜色按逐顶点权重加权混合，然后走最朴素的 lambert 直射 + 半球环境。
// 这里刻意不做 PBR 的粗糙度/金属度/IBL：地形是背景大面，观感靠颜色层次而非高光细节，
// 而且不采样环境贴图意味着这条管线自己就能跑起来，不依赖 PBR 的 bind group。

struct Camera {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    // x = 直射光强度，y = 环境强度，z/w 保留
    light: vec4<f32>,
    sun_dir: vec4<f32>,
    // ---- B7c 场景雾：与 shader.wgsl::Camera 尾部同源（3 vec4 + 雾体积 13 vec4）----
    // xyz = 散射色，w = SceneFogMode 编号（0=off/1 linear/2 exp/3 exp2/4 height）
    fog_color: vec4<f32>,
    // x = near, y = far, z = density, w = height_falloff
    fog_params: vec4<f32>,
    // xyz = 吸收色，w = height（雾顶世界 Y）
    fog_extinction: vec4<f32>,
    // x = 有效体积数（0 = 关闭）
    fog_volume_count: vec4<f32>,
    fog_volumes: array<vec4<f32>, 12>,
    // 与 shader.wgsl::Camera 尾部同源：x = scene.time（秒），缺省 0。
    frame_time: vec4<f32>,
};

struct Layers {
    // 4 层基色，逐层 rgb + 未用 alpha
    base: array<vec4<f32>, 4>,
    // x = 环境半球上色系数，y = 直射系数，z/w 保留
    shaping: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var<uniform> layers: Layers;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) weights: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) weights: vec4<f32>,
};

@vertex
fn vs_terrain(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = camera.view_proj * vec4<f32>(in.position, 1.0);
    out.world = in.position;
    out.normal = in.normal;
    out.uv = in.uv;
    out.weights = in.weights;
    return out;
}

fn mix_layers(weights: vec4<f32>) -> vec3<f32> {
    var color = vec3<f32>(0.0);
    // 权重由 CPU 侧归一化过，这里不再除和：shader 里多一次除法不会更安全，
    // 只会让「权重和不为 1」这类 bug 在 GPU 上被悄悄吃掉。
    color += layers.base[0].rgb * weights.x;
    color += layers.base[1].rgb * weights.y;
    color += layers.base[2].rgb * weights.z;
    color += layers.base[3].rgb * weights.w;
    return color;
}

// ---- B7c 场景雾：与 shader.wgsl / r3e_core::scene_fog_factor 逐字对应 ----
fn terrain_scene_fog_factor(dist: f32, world_y: f32) -> f32 {
    let mode = u32(camera.fog_color.w + 0.5);
    if mode == 0u { return 0.0; }
    if mode == 1u {
        return clamp((dist - camera.fog_params.x) / max(camera.fog_params.y - camera.fog_params.x, 1e-4), 0.0, 1.0);
    }
    let density = camera.fog_params.z;
    if mode == 2u {
        return clamp(1.0 - exp(-density * dist), 0.0, 1.0);
    }
    if mode == 3u {
        let d = density * dist;
        return clamp(1.0 - exp(-d * d), 0.0, 1.0);
    }
    let height_weight = clamp((camera.fog_extinction.w - world_y) / max(camera.fog_params.w, 0.01), 0.0, 1.0);
    let dist_term = 1.0 - exp(-density * dist);
    return clamp(height_weight * dist_term, 0.0, 1.0);
}

// B6 L3 雾体积（与 shader.wgsl::fog_volume_one 逐字对应）。
fn terrain_fog_volume_one(raw0: vec4<f32>, raw1: vec4<f32>, raw2: vec4<f32>, wp: vec3<f32>) -> f32 {
    let shape = u32(raw0.w + 0.5);
    let density = raw2.w;
    if shape == 0u || density <= 0.0 { return 0.0; }
    let feather = clamp(raw1.w, 0.0, 1.0);
    var edge = 0.0;
    if shape == 1u {
        let d = abs(wp - raw0.xyz) / max(raw1.xyz, vec3<f32>(1e-4));
        edge = max(d.x, max(d.y, d.z));
    } else {
        edge = length(wp - raw0.xyz) / max(raw1.x, 1e-4);
    }
    let inner = max(1.0 - feather, 0.0);
    let t = clamp((edge - inner) / max(1.0 - inner, 1e-5), 0.0, 1.0);
    let fade = 1.0 - t * t * (3.0 - 2.0 * t);
    return clamp(density * fade, 0.0, 1.0);
}

fn terrain_fog_volume_at(wp: vec3<f32>) -> vec4<f32> {
    let count = min(u32(camera.fog_volume_count.x + 0.5), 4u);
    var best = 0.0;
    var tint = vec3<f32>(0.0);
    for (var i = 0u; i < count; i = i + 1u) {
        let b = i * 3u;
        let f = terrain_fog_volume_one(
            camera.fog_volumes[b], camera.fog_volumes[b + 1u], camera.fog_volumes[b + 2u], wp);
        if f > best {
            best = f;
            tint = camera.fog_volumes[b + 2u].rgb;
        }
    }
    return vec4<f32>(tint, best);
}

@fragment
fn fs_terrain(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let to_sun = normalize(-camera.sun_dir.xyz);
    // 半 lambert：地形法线朝下（背光面）不该全黑，抬一手衰减下限
    let diffuse = max(dot(n, to_sun), 0.0) * 0.5 + 0.5;
    let ambient = n.y * 0.5 + 0.5;

    let base = mix_layers(in.weights);
    var lit = base
        * (camera.light.y * (0.4 + 0.6 * ambient) + camera.light.x * diffuse);

    // B7c 场景雾：与主 PBR pass 同一套公式/参数，地形不再"穿雾不染色"。
    // mode=0 时整段跳过，逐像素与旧地形一致（旧场景零迁移）。
    if camera.fog_color.w > 0.5 {
        let fog_dist = length(camera.eye.xyz - in.world);
        let factor = terrain_scene_fog_factor(fog_dist, in.world.y);
        if factor > 0.0 {
            let fog_tint = mix(camera.fog_color.rgb, camera.fog_extinction.rgb, factor);
            lit = mix(lit, fog_tint, factor);
        }
    }
    // B7c 雾体积：地形进入局部雾体积时按权重混向散射色。
    if camera.fog_volume_count.x > 0.5 {
        let vol = terrain_fog_volume_at(in.world);
        if vol.w > 0.0 {
            lit = mix(lit, vol.rgb, vol.w);
        }
    }

    return vec4<f32>(clamp(lit, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
