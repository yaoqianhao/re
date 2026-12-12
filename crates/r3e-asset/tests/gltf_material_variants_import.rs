//! `KHR_materials_variants`（材质变体）的导入契约（B6 后半）。
//!
//! 变体在像素上「看不出问题」：默认渲染本来就用 `primitive.material`，忽略整个扩展
//! 也能出图 —— 这正是它长期没人接的原因。断言必须落在数据面：
//!
//! 1. **名字表在资产级、下标在分段级**：`AssetEntry::material_variants` 一份，
//!    每个 `MaterialPart::variant_materials` 与它**等长**（这是下游 `u16` 选择器的契约）；
//! 2. **「没有覆盖」≠「没有变体」**：没被任何 mapping 覆盖的分段拿到的是全 `None`
//!    数组（长度仍是变体数），不是空数组 —— 空数组意味着「这个资产没有变体」；
//! 3. **一材质多变体**：一条 mapping 的 `variants` 是数组，同一材质可以服务多个变体，
//!    摊平后这几个槽位都指向它。

use std::path::PathBuf;

use r3e_asset::import_gltf;

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

#[test]
fn shoe_has_three_variants_on_its_single_part() {
    let Some(path) = sample("MaterialsVariantsShoe") else {
        eprintln!("跳过：缺少 MaterialsVariantsShoe 样例");
        return;
    };
    let entry = import_gltf(&path).expect("MaterialsVariantsShoe 应能导入");
    assert_eq!(
        entry.material_variants,
        vec!["midnight", "beach", "street"],
        "变体名顺序必须与 glTF 声明一致 —— 它就是下游的下标含义"
    );
    assert_eq!(entry.meshes.len(), 1);
    let mesh = &entry.meshes[0];
    assert_eq!(mesh.material_parts.len(), 1, "鞋只有一个 primitive");
    let part = &mesh.material_parts[0];
    assert_eq!(
        part.variant_materials,
        vec![Some(0), Some(1), Some(2)],
        "三个变体各指一个材质，且与默认材质（0）不同"
    );
    assert_eq!(part.material_index, Some(0), "默认材质仍是 midnight");
}

#[test]
fn unmapped_primitive_gets_all_none_not_empty() {
    let Some(path) = sample("DragonAttenuation") else {
        eprintln!("跳过：缺少 DragonAttenuation 样例");
        return;
    };
    let entry = import_gltf(&path).expect("DragonAttenuation 应能导入");
    assert_eq!(
        entry.material_variants,
        vec!["Attenuation", "Surface Color"]
    );
    assert_eq!(entry.meshes.len(), 2);

    // 网格 0 的 primitive 没有 mappings —— 但资产**有**变体，所以槽位表是
    // 「与变体等长的全 None」，不是空数组。两者语义不同，混用会让渲染层在读
    // `variants[sel]` 时把「这个变体没覆盖我」当成「没有变体」而越界。
    let unmapped = &entry.meshes[0].material_parts[0];
    assert_eq!(unmapped.variant_materials, vec![None, None]);
    assert!(unmapped.variant_materials.len() == entry.material_variants.len());

    // 网格 1 两个变体各指一个材质：变体 0 复用默认材质，变体 1 换成另一个。
    let mapped = &entry.meshes[1].material_parts[0];
    assert_eq!(mapped.variant_materials, vec![Some(1), Some(2)]);
    assert_eq!(mapped.material_index, Some(1));
}

#[test]
fn assets_without_variants_keep_empty_tables() {
    // 零迁移守卫：没有该扩展的资产，名字表与每个分段的槽位表都必须为空 ——
    // 渲染层因此根本不会进变体分支。
    let Some(path) = sample("Box") else {
        eprintln!("跳过：缺少 Box 样例");
        return;
    };
    let entry = import_gltf(&path).expect("Box 应能导入");
    assert!(entry.material_variants.is_empty());
    for mesh in &entry.meshes {
        for part in &mesh.material_parts {
            assert!(
                part.variant_materials.is_empty(),
                "`{}` 没有变体，分段槽位表必须为空",
                mesh.name
            );
        }
    }
}
