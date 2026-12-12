//! `KHR_materials_variants`（材质变体）的导入。
//!
//! gltf-json 1.4 不认识这个扩展，`primitives[].extensions` 里是裸 `serde_json`，
//! 所以这里和 `KHR_interactivity` / `KHR_physics_rigid_bodies` 一样走原始 JSON
//! （见 `gltf_ext_import` 的模块注释）。
//!
//! **形态**：变体名表在根部 `extensions.KHR_materials_variants.variants[]`，真正的映射
//! 挂在**每个 primitive** 的 `extensions.KHR_materials_variants.mappings[]` 上 ——
//! 一条 mapping 是「一个材质 + 它适用于哪些变体下标」。同一材质可以服务多个变体，
//! 一个变体也可以不覆盖某个 primitive（此时用 `primitive.material` 的默认材质）。
//!
//! 导入只做两件事：把名字表带走（`AssetEntry::material_variants`），把每个分段的
//! 「变体 → 材质下标」摊平成与变体名等长的数组（`MaterialPart::variant_materials`）。
//! **默认渲染不变**：没有显式选择时渲染读的仍是 `material_index`。

use serde_json::Value;

pub(crate) struct Variants {
    names: Vec<String>,
    /// `per_mesh[m][p][v]` = 网格 `m` 的第 `p` 个 primitive 在变体 `v` 下的材质下标。
    per_mesh: Vec<Vec<Vec<Option<u32>>>>,
}

impl Variants {
    /// 从整份原始 JSON 解析。缺这张表时返回空壳（`is_empty()` 为真）。
    pub(crate) fn parse(doc: Option<&Value>) -> Self {
        let Some(doc) = doc else {
            return Self::empty();
        };
        let names: Vec<String> = doc
            .get("extensions")
            .and_then(|e| e.get("KHR_materials_variants"))
            .and_then(|v| v.get("variants"))
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .map(|v| {
                        v.get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();
        if names.is_empty() {
            return Self::empty();
        }

        let mut per_mesh: Vec<Vec<Vec<Option<u32>>>> = Vec::new();
        if let Some(meshes) = doc.get("meshes").and_then(Value::as_array) {
            for mesh in meshes {
                let mut per_prim: Vec<Vec<Option<u32>>> = Vec::new();
                let prims = mesh
                    .get("primitives")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                for prim in prims {
                    let mut slots = vec![None; names.len()];
                    if let Some(mappings) = prim
                        .get("extensions")
                        .and_then(|e| e.get("KHR_materials_variants"))
                        .and_then(|v| v.get("mappings"))
                        .and_then(Value::as_array)
                    {
                        for mapping in mappings {
                            let Some(material) = mapping
                                .get("material")
                                .and_then(Value::as_u64)
                                .map(|m| m as u32)
                            else {
                                continue;
                            };
                            let Some(list) = mapping.get("variants").and_then(Value::as_array)
                            else {
                                continue;
                            };
                            for idx in list.iter().filter_map(Value::as_u64) {
                                // 越界的变体下标是坏数据：丢掉这一条而不是 panic。
                                match slots.get_mut(idx as usize) {
                                    Some(slot) => *slot = Some(material),
                                    None => log::warn!(
                                        "glTF: KHR_materials_variants 的变体下标 {idx} 越界（共 {} 个变体），已忽略",
                                        names.len()
                                    ),
                                }
                            }
                        }
                    }
                    per_prim.push(slots);
                }
                per_mesh.push(per_prim);
            }
        }

        // 没有一条 mapping 覆盖任何变体 —— 等于没有这个扩展，按空壳处理。
        if per_mesh
            .iter()
            .all(|prims| prims.iter().all(|slots| slots.iter().all(Option::is_none)))
        {
            return Self::empty();
        }
        Self { names, per_mesh }
    }

    fn empty() -> Self {
        Self {
            names: Vec::new(),
            per_mesh: Vec::new(),
        }
    }

    pub(crate) fn names(&self) -> &[String] {
        &self.names
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// 某个 primitive 的「变体 → 材质下标」槽位表（长度恒等于变体数）。
    ///
    /// 表里没有该网格 / 该分段时返回全 `None` 而不是空数组：调用方要知道
    /// 「这个变体没有覆盖我，用默认材质」，空数组会让它误以为「没有变体」。
    pub(crate) fn part(&self, mesh: usize, prim: usize) -> Vec<Option<u32>> {
        match self.per_mesh.get(mesh).and_then(|prims| prims.get(prim)) {
            Some(slots) => slots.clone(),
            None => vec![None; self.names.len()],
        }
    }
}
