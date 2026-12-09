use super::*;

fn decl(name: &str) -> SceneMaterialDecl {
    SceneMaterialDecl {
        name: name.to_string(),
        ..SceneMaterialDecl::default()
    }
}

#[test]
fn 同名覆盖保持位置且只拦新增() {
    let mut list = Vec::new();
    assert!(upsert_material(&mut list, decl("brick")));
    assert!(upsert_material(&mut list, decl("wood")));
    let mut next = decl("brick");
    next.roughness = 0.2;
    assert!(upsert_material(&mut list, next));
    assert_eq!(list.len(), 2, "同名覆盖不该追加");
    assert_eq!(list[0].name, "brick", "覆盖应保持原位置");
    assert_eq!(list[0].roughness, 0.2);

    let mut full = Vec::new();
    for i in 0..SCENE_MATERIAL_MAX {
        assert!(upsert_material(&mut full, decl(&format!("m{i}"))));
    }
    assert!(
        !upsert_material(&mut full, decl("overflow")),
        "满载时新名字必须被拒"
    );
    let mut over = decl("m0");
    over.roughness = 0.9;
    assert!(upsert_material(&mut full, over), "满载不拦覆盖");
}

#[test]
fn 空名被拒且收敛路径为空串归一成none() {
    let mut list = Vec::new();
    assert!(!upsert_material(&mut list, decl("   ")));
    assert!(list.is_empty());

    let mut d = decl("brick");
    d.albedo = Some("   ".to_string());
    d.normal = Some("tex\\brick_n.png".to_string());
    let d = d.sanitized();
    assert_eq!(d.albedo, None, "全空白路径应归一成 None");
    assert_eq!(
        d.normal.as_deref(),
        Some("tex/brick_n.png"),
        "反斜杠应统一成正斜杠"
    );
}

#[test]
fn 标量走同一套收敛且uv缩放夹紧() {
    let mut d = decl("brick");
    d.metallic = f32::NAN;
    d.roughness = 5.0;
    d.emissive = [f32::INFINITY, -1.0, 0.5];
    d.uv_scale = [0.0, 100000.0];
    let d = d.sanitized();
    assert_eq!(d.metallic, 0.0, "NaN 回缺省");
    assert_eq!(d.roughness, 1.0, "超界夹到 1");
    assert_eq!(d.emissive[0], crate::material::MAX_EMISSIVE);
    assert_eq!(d.emissive[1], 0.0);
    assert_eq!(d.uv_scale[0], 1.0, "非正 uv 缩放回到不缩放");
    assert_eq!(d.uv_scale[1], UV_SCALE_MAX);
}

#[test]
fn textures按槽顺序产出且跳过未声明() {
    let mut d = decl("brick");
    d.emissive_map = Some("tex/e.png".to_string());
    d.albedo = Some("tex/a.png".to_string());
    let slots: Vec<&str> = d.textures().map(|(slot, _)| slot).collect();
    assert_eq!(slots, vec!["albedo", "emissiveMap"]);
    assert_eq!(d.texture_count(), 2);
}

#[test]
fn metallic_roughness槽位推导合并图标志() {
    let mut d = decl("half-metal");
    d.metallic = 1.0;
    d.metallic_roughness = Some("tex/mr.png".to_string());
    let data = d.to_material_data(None);
    assert!(data.roughness_texture.is_some());
    assert!(
        data.roughness_is_packed,
        "metallicRoughness 槽位应开启 B 通道金属度"
    );

    let mut plain = decl("rough-only");
    plain.roughness = 0.4;
    let data = plain.to_material_data(None);
    assert!(!data.roughness_is_packed, "没挂合并图时保持旧行为");
}

#[test]
fn normalize_all丢空名与同名前项() {
    let mut a = decl("brick");
    a.roughness = 0.2;
    let mut b = decl("brick");
    b.roughness = 0.9;
    let out = normalize_all(vec![decl(""), a, b, decl("   ")]);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].roughness, 0.9, "同名后者覆盖前者");
}
