//! `KHR_materials_volume` 的 `modelScale` 契约（对齐 glTF-Sample-Renderer）。
//!
//! 参考 `punctual.glsl::getVolumeTransmissionRay`：
//! ```glsl
//! vec3 modelScale = vec3(length(M[0].xyz), length(M[1].xyz), length(M[2].xyz));
//! return normalize(refract(-v, n, 1.0/ior)) * thickness * modelScale;
//! ```
//! `ibl.glsl::getIBLVolumeRefraction` 用 `position + transmissionRay` 投影出射点，
//! `applyVolumeAttenuation` 用 `length(transmissionRay) / attenuationDistance`；
//! `pbr.frag:348` 的漫透射厚度另取「三轴模长平均」。
//!
//! r3e 顶点已把节点世界矩阵烘进 `positions`，GPU 实例矩阵里不再有缩放，
//! 所以 modelScale 只能由 `MeshProvider::mesh_model_scale` 从 `MeshAsset::node_local_matrix`
//! 经 `MaterialKey` 送进 `MaterialUniform::model_scale`。恒等缩放必须逐像素零迁移。

const SHADER: &str = include_str!("../src/shader.wgsl");
const INJECT: &str = include_str!("../src/shader_variants_inject.rs");
const PBR: &str = include_str!("../src/pbr.rs");
const UNIFORMS: &str = include_str!("../src/renderer/uniforms.rs");
const MESH_CACHE: &str = include_str!("../src/renderer/mesh_cache.rs");
const MATERIAL: &str = include_str!("../src/renderer/material.rs");
const MESH_PROVIDER: &str = include_str!("../../r3e-asset/src/mesh_provider.rs");
const CORE_MESH: &str = include_str!("../../r3e-core/src/mesh.rs");

#[test]
fn material_uniform_carries_model_scale_before_tex_uv() {
    // tex_uv 必须仍在末尾；model_scale 插在它前面，固定偏移热写点（112/304/360）不动。
    assert_eq!(
        std::mem::offset_of!(r3e_render::MaterialUniform, tex_uv),
        624
    );
    assert_eq!(std::mem::size_of::<r3e_render::MaterialUniform>(), 1328);
    assert!(PBR.contains("pub model_scale: [f32; 4],"));
    assert!(PBR.contains("model_scale: [1.0, 1.0, 1.0, 0.0],"));
    assert!(SHADER.contains("model_scale: vec4<f32>,"));
}

#[test]
fn provider_exposes_node_world_scale() {
    assert!(CORE_MESH.contains("fn mesh_model_scale(&self, _key: MeshRef) -> [f32; 3]"));
    assert!(CORE_MESH.contains("[1.0, 1.0, 1.0]\n    }"));
    assert!(MESH_PROVIDER.contains("fn mesh_model_scale(&self, key: MeshRef) -> [f32; 3]"));
    assert!(MESH_PROVIDER.contains("mesh_asset.node_local_matrix"));
    // 三列范数，逐列对应 modelScale 的 x/y/z。
    assert!(MESH_PROVIDER.contains("axis(m[0][0], m[0][1], m[0][2])"));
    assert!(MESH_PROVIDER.contains("axis(m[2][0], m[2][1], m[2][2])"));
    // 分层提供者必须转发，否则默认实现恒 1 会静默焊死整条通路。
    assert!(MESH_CACHE.contains("fn mesh_model_scale(&self, key: MeshRef) -> [f32; 3]"));
}

#[test]
fn scale_participates_in_material_identity_and_upload() {
    assert!(UNIFORMS.contains("AssetScaled {"));
    assert!(UNIFORMS.contains("AssetSurfaceScaled {"));
    assert!(UNIFORMS.contains("pub(crate) fn with_model_scale(self, scale: [f32; 3])"));
    assert!(UNIFORMS.contains("if scale_bits == [1.0_f32.to_bits(); 3]"));
    assert!(UNIFORMS.contains("pub(crate) fn model_scale(self) -> [f32; 3]"));
    assert!(MESH_CACHE.contains(".with_model_scale(self.model_scale)"));
    assert!(MESH_CACHE.contains("let model_scale = self.provider.mesh_model_scale(key);"));
    assert!(MATERIAL.contains("uniform.model_scale = [ms[0], ms[1], ms[2], 0.0];"));
    // 新键同样要拿到逐槽 UV 动画覆盖（与 Asset 同口径）。
    assert!(MATERIAL.contains("| MaterialKey::AssetScaled { asset, index, .. }"));
}

#[test]
fn ibl_volume_ray_uses_componentwise_model_scale() {
    // 出射点 = world_position + normalize(refract) * thickness * modelScale（逐分量）。
    assert!(SHADER.contains("world_pos + normalize(dir) * thickness * model_scale"));
    assert!(SHADER.contains("let ms = u_material.model_scale.xyz;"));
    assert!(SHADER.contains("let ms_is_identity = all(ms == vec3<f32>(1.0));"));
    // 四次调用（含色散三条）都要带 ms。
    assert_eq!(
        SHADER
            .matches("refraction_uv(in.world_position, normalize(n), v, refr_thickness")
            .count(),
        4
    );
    for lit in [
        "refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior - spread, ms)",
        "refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior, ms)",
        "refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior + spread, ms)",
    ] {
        assert!(SHADER.contains(lit), "缺少带 modelScale 的折射射线：{lit}");
    }
    // Beer-Lambert 指数用 length(transmissionRay)；色散取 blue 分支 IOR。
    assert!(SHADER.contains("let ray_ior = ior + dispersion * 0.025 * (ior - 1.0);"));
    assert!(SHADER.contains("let volume_ray = volume_unit * refr_thickness * ms;"));
    assert!(SHADER
        .contains("let ray_len = select(length(volume_ray), refr_thickness, ms_is_identity);"));
    assert!(SHADER.contains("pow(atten_color, vec3<f32>(ray_len / atten_dist))"));
    // 恒等缩放 select 回标量 thickness → 旧资产逐位一致。
    assert!(SHADER.contains("pow(atten_c, vec3<f32>(ray_len / atten_d))"));
}

#[test]
fn punctual_and_diffuse_transmission_share_the_same_ray() {
    assert!(
        SHADER.contains("let transmission_ray = refr_dir * thick_t * u_material.model_scale.xyz;")
    );
    assert!(
        SHADER.contains("let ray_len = select(thick_t, length(transmission_ray), thick_t > 0.0);")
    );
    assert!(SHADER.contains("let l_shift = normalize(l * 100.0 - transmission_ray);"));
    // pbr.frag:348 的 diffuseTransmissionThickness = thickness × 三轴模长平均。
    assert!(INJECT.contains("let dt_ms = (u_material.model_scale.x + u_material.model_scale.y +"));
    assert!(INJECT.contains("u_material.model_scale.z) / 3.0;"));
    assert!(INJECT.contains("clamp(u_material.pbr_extras3.x, 0.0, 1e4) * dt_ms;"));
    assert!(INJECT.contains("clamp(u_material.pbr_extras3.x * dt_thick_tex, 0.0, 1e4) * dt_ms;"));
}
