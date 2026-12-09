//! glTF 扩展贴图解析契约：transmissionTexture（限制 3 部分实施）。

use r3e_asset::import_glb;
use std::path::Path;

#[test]
fn gltf_transmission_texture_parsed() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../glTF-Sample-Assets/Models/TransmissionTest/glTF-Binary/TransmissionTest.glb");
    if !p.exists() {
        return;
    }
    let e = import_glb(&p).unwrap();
    let with_tex = e
        .materials
        .iter()
        .filter(|m| m.ext_transmission_texture.is_some())
        .count();
    assert!(
        with_tex >= 3,
        "TransmissionTest 应有多张 transmissionTexture，实际 {with_tex}"
    );
    // 贴图下标必须落在有效范围。
    for m in &e.materials {
        if let Some(i) = m.ext_transmission_texture {
            assert!(
                (i as usize) < e.textures.len(),
                "transmissionTexture 下标越界"
            );
        }
    }
}

#[test]
fn gltf_ext_textures_neutral_default() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../glTF-Sample-Assets/Models/Avocado/glTF-Binary/Avocado.glb");
    if !p.exists() {
        return;
    }
    let e = import_glb(&p).unwrap();
    for m in &e.materials {
        assert_eq!(m.ext_transmission_texture, None);
        assert_eq!(m.ext_thickness_texture, None);
        assert_eq!(m.ext_anisotropy_texture, None);
        assert_eq!(m.ext_clearcoat_texture, None);
    }
}
