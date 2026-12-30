// 毛发阴影通道专用着色器：光源正交投影 + baseColor alpha 裁剪写深度。
//
// 独立文件而不是复用 `hair.wgsl`：阴影 pass 的 group(3) 只含光源矩阵（binding 3），
// 与主通道 group(3) 的阴影采样布局不同；独立模块避免管线布局绑定冲突。

struct MaterialPrefix {
    base_color: vec4<f32>,
    params: vec4<f32>,
    emissive: vec4<f32>,
    params2: vec4<f32>,
    uv_scale: vec4<f32>,
    alpha: vec4<f32>,
};

@group(1) @binding(0)
var<uniform> u_material: MaterialPrefix;

@group(1) @binding(1)
var t_base_color: texture_2d<f32>;

@group(1) @binding(2)
var s_base_color: sampler;

@group(2) @binding(0)
var<storage, read> u_joints: array<mat4x4<f32>>;

struct ShadowPass {
    light_view_proj: mat4x4<f32>,
    pad: vec4<f32>,
};

@group(3) @binding(3)
var<uniform> u_shadow_pass: ShadowPass;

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
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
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
fn vs_shadow(in: VsIn) -> VsOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    var local_position = in.position;
    let joint_base = in.instance_meta.x & 0xFFFFu;
    if in.weights.x + in.weights.y + in.weights.z + in.weights.w > 0.0 {
        let skinned = skin_matrix(joint_base, in.joints, in.weights);
        local_position = (skinned * vec4<f32>(local_position, 1.0)).xyz;
    }
    var out: VsOut;
    out.clip_position = u_shadow_pass.light_view_proj * (model * vec4<f32>(local_position, 1.0));
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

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
