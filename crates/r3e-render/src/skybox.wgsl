// 环境立方体天空盒（B 级对齐）：把预滤波探针当背景铺满全屏。
//
// 参考实现（Khronos glTF-Sample-Renderer 的 `environment_renderer.js` + `cubemap.frag`）
// 的做法是：主通道先 `gl.disable(DEPTH_TEST)`、画一个全屏内表面立方体，片元按视线方向
// 采样**预滤波**立方体（`textureLod(u_GGXEnvSampler, dir, u_EnvBlurNormalized * (mips-1))`），
// 乘 `u_EnvIntensity`，再交给 tonemap 通道统一曝光 + 色调映射。
//
// 这里逐项对应：
// * `lod = blur × (levels - 1)`：参考回归页 `blurEnvironmentMap = true` → `blur = 0.6`；
//   写 -1 表示「用最清晰那层」（等价于参考的 `blurEnvironmentMap = false`）。
// * `intensity` 取 `iblIntensity × environment.iblIntensityScale`，参考回归页都是 1。
// * 旋转只作用于**采样方向**（`rotateY(rotation)`），与材质内的镜面/漫反射同一套口径。
// * 输出**线性 HDR**：本 pass 写进 `HDR_FORMAT` 目标，曝光与色调映射都留给 composite，
//   所以天空与几何走的是同一条调色链，不会出现「背景比模型亮一档」的割裂。
//
// 深度不写、测试关闭：天空是背景，必须被几何无条件覆盖；主通道先用
// `LoadOp::Clear(1.0)` 清深度再画它，顺序与参考「先清屏画天空、再画几何」一致。

struct SkyParams {
    /// xy = 方向旋转复数的 (sin, cos)，z = mip 层数，w = lod（<0 表示取 0 层）
    rot_lod: vec4<f32>,
    /// x = 强度，其余保留
    strength: vec4<f32>,
    // 矩阵：世界 → 裁剪（与相机 UBO 的 view_proj 同值，但这里只用它的逆）
    inv_view_proj: mat4x4<f32>,
    /// 相机位置（xyz），w 未用
    eye: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: SkyParams;
@group(1) @binding(0) var t_env_cube: texture_cube<f32>;
@group(1) @binding(1) var s_env_cube: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    /// 真正的 NDC。必须由顶点阶段插值传来：片元的 `@builtin(position)` 是
    /// **帧缓冲像素坐标**（原点左上、y 向下），不是裁剪空间，直接拿来反投影
    /// 会把像素坐标当 NDC 用，方向全错。
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) index: u32) -> VsOut {
    // 覆盖全屏的大三角形：位置在片元里反投影成视线方向
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VsOut;
    out.clip = vec4<f32>(corners[index], 1.0, 1.0);
    out.ndc = corners[index];
    return out;
}

/// 世界方向绕 Y 轴旋转（与 `r3e_core::Quat::from_rotation_y` 同式）。
///
/// 参考用 `rotateY(environmentRotation / 180 * PI)` 作用在采样方向上，
/// 这里同样只转方向、不转几何。
fn rotate_y(dir: vec3<f32>, sin_cos: vec2<f32>) -> vec3<f32> {
    let s = sin_cos.x;
    let c = sin_cos.y;
    return vec3<f32>(c * dir.x + s * dir.z, dir.y, -s * dir.x + c * dir.z);
}

@fragment
fn fs_sky(in: VsOut) -> @location(0) vec4<f32> {
    // 反投影：NDC 的 (x, y, 1) 在远平面 / (x, y, 0) 在近平面（wgpu 深度 0..1）。
    // 用 0 与 1 两个深度点求差得到视线方向，透视除法由矩阵自己处理。
    let ndc = in.ndc;
    let far = params.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let near = params.inv_view_proj * vec4<f32>(ndc, 0.0, 1.0);
    let dir = normalize(far.xyz / far.w - near.xyz / near.w);
    let rotated = rotate_y(dir, params.rot_lod.xy);
    let levels = max(params.rot_lod.z, 1.0);
    // lod < 0 = 不模糊（取最清晰层）；否则按参考的 blur 强度插值
    let raw_lod = params.rot_lod.w;
    let lod = select(clamp(raw_lod * (levels - 1.0), 0.0, levels - 1.0), 0.0, raw_lod < 0.0);
    let color = textureSampleLevel(t_env_cube, s_env_cube, rotated, lod).rgb;
    return vec4<f32>(max(color, vec3<f32>(0.0)) * params.strength.x, 1.0);
}