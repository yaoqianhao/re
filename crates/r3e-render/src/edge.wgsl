// 造边后处理（P9）：基于单采样深度的描边与遮挡高亮。
// 数值权威在 edge_common.wgsl E7 edge_depth_outline，本文件内嵌同体副本，
// 由 edge_common_contract.rs 逐字锁定。
//
// 两个效果共用一次全屏 draw：
// * outline_intensity > 0：深度梯度 → 轮廓染色（描边）
// * occlude_intensity > 0：深度断崖的近侧 → 高亮染色（遮挡高亮）
// 两者都为 0 时渲染层整段跳过，HDR 与旧场景逐像素一致。

struct Params {
    // xyz = 描边颜色（线性 HDR），w = 描边强度（0 = 关闭）
    outline_tint: vec4<f32>,
    // x = 深度梯度阈值，y = 描边宽度像素，z = 遮挡高亮强度，w = 遮挡深度阈值
    edge_params: vec4<f32>,
    // xyz = 遮挡高亮颜色（线性 HDR），w = 保留
    occlude_tint: vec4<f32>,
    // xy = 屏幕尺寸（像素），zw = 保留
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(1) @binding(0) var t_depth: texture_depth_2d;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    let p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let q = p[vi];
    var out: VsOut;
    out.clip = vec4<f32>(q, 0.0, 1.0);
    out.uv = vec2<f32>(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5);
    return out;
}

// E7 内嵌副本（逐字来自 edge_common.wgsl）。
fn edge_depth_outline(center: f32, n: f32, s: f32, e: f32, w: f32, threshold: f32) -> f32 {
    let d = max(max(abs(center - n), abs(center - s)), max(abs(center - e), abs(center - w)));
    return smoothstep(threshold, threshold * 2.0, d);
}

fn depth_at(pixel: vec2<i32>) -> f32 {
    return textureLoad(t_depth, pixel, 0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(params.screen.xy);
    let pixel = vec2<i32>(in.clip.xy);
    let width = max(1, i32(params.edge_params.y + 0.5));

    let center = depth_at(pixel);
    // 四邻采样（按宽度偏移），clip.y 向下为屏幕 y，与 textureLoad 坐标系一致。
    let dn = depth_at(clamp(pixel + vec2<i32>(0, -width), vec2<i32>(0), dims - vec2<i32>(1)));
    let ds = depth_at(clamp(pixel + vec2<i32>(0, width), vec2<i32>(0), dims - vec2<i32>(1)));
    let de = depth_at(clamp(pixel + vec2<i32>(width, 0), vec2<i32>(0), dims - vec2<i32>(1)));
    let dw = depth_at(clamp(pixel + vec2<i32>(-width, 0), vec2<i32>(0), dims - vec2<i32>(1)));

    // 只输出增量，加法混合写回 HDR（color=(One,One)，alpha=0 不改目标）。
    var delta = vec3<f32>(0.0);

    // 描边：深度断崖处染轮廓色。远处背景（depth≈1）不参与，避免天空被描边。
    if params.outline_tint.w > 0.0 && center < 0.9999 {
        let edge = edge_depth_outline(center, dn, ds, de, dw, params.edge_params.x);
        delta = delta + params.outline_tint.rgb * edge * params.outline_tint.w;
    }

    // 遮挡高亮：近侧（depth 较小）遇到远邻时染色，突出被遮挡物的前景轮廓。
    if params.edge_params.z > 0.0 && center < 0.9999 {
        let far_neighbor = max(max(dn, ds), max(de, dw));
        let gap = far_neighbor - center;
        let occl = smoothstep(params.edge_params.w, params.edge_params.w * 2.0, gap);
        delta = delta + params.occlude_tint.rgb * occl * params.edge_params.z;
    }

    return vec4<f32>(delta, 0.0);
}
