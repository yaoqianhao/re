//! 材质变体的登记与选择（`KHR_materials_variants`，B6 后半）。
//!
//! 导入期只把「变体名表」和「每个分段的变体 → 材质下标」带出来，**默认渲染读的仍是
//! 分段的默认材质** —— 16 个模型 / 32 个变体里带该扩展的一律按原样出图，零迁移。
//! 换变体是运行期的一次显式调用，作用域是**整个资产**（同一资产的所有实例一起换）：
//! 分段表挂在网格上，而网格按 `MeshRef` 共享，这是当前架构唯一自洽的作用域。
//!
//! 名字 → 序号在这里解析一次：渲染层只需要一个 `u16`，不必认识变体名。

use std::collections::HashMap;

use crate::AssetId;

/// 一个资产的变体表：名字（顺序即变体下标）+ 当前选择。
#[derive(Debug, Clone, Default)]
pub struct MaterialVariantSet {
    /// 变体名，顺序与 glTF `extensions.KHR_materials_variants.variants[]` 一致。
    pub names: Vec<String>,
    /// 当前选中的变体下标；`None` = 未选（渲染用各分段的默认材质）。
    pub selected: Option<u16>,
}

impl crate::Scene {
    /// 登记一个资产的变体名表。名字为空时不登记（返回 0）。
    ///
    /// 重复登记（同一资产被装配两次）保留第一次的表与选择 —— 变体是数据属性，
    /// 不该因为多摆了一个实例就被重置。
    pub fn register_material_variants(&mut self, asset: AssetId, names: Vec<String>) -> usize {
        if names.is_empty() {
            return 0;
        }
        let count = names.len();
        self.material_variants
            .entry(asset)
            .or_insert_with(|| MaterialVariantSet {
                names,
                selected: None,
            });
        count
    }

    /// 某个资产登记过的变体名（没有变体时返回空切片）。
    pub fn material_variant_names(&self, asset: AssetId) -> &[String] {
        self.material_variants
            .get(&asset)
            .map(|set| set.names.as_slice())
            .unwrap_or(&[])
    }

    /// 当前选中的变体名（未选时为 `None`）。
    pub fn selected_material_variant_name(&self, asset: AssetId) -> Option<&str> {
        let set = self.material_variants.get(&asset)?;
        set.names.get(set.selected? as usize).map(String::as_str)
    }

    /// 当前选中的变体序号。
    pub fn selected_material_variant(&self, asset: AssetId) -> Option<u16> {
        self.material_variants.get(&asset)?.selected
    }

    /// 按名字选变体。找不到这个名字时返回 `false` 并**保持原选择**（不静默清空）。
    pub fn select_material_variant(&mut self, asset: AssetId, name: &str) -> bool {
        let Some(set) = self.material_variants.get_mut(&asset) else {
            log::warn!("资产 {asset:?} 没有材质变体");
            return false;
        };
        match set.names.iter().position(|n| n == name) {
            Some(index) => {
                set.selected = Some(index as u16);
                true
            }
            None => {
                log::warn!("资产 {asset:?} 没有名为 `{name}` 的材质变体");
                false
            }
        }
    }

    /// 按序号选变体（越界返回 `false`）。
    pub fn select_material_variant_index(&mut self, asset: AssetId, index: u16) -> bool {
        let Some(set) = self.material_variants.get_mut(&asset) else {
            return false;
        };
        if index as usize >= set.names.len() {
            log::warn!(
                "资产 {asset:?} 的变体下标 {index} 越界（共 {} 个）",
                set.names.len()
            );
            return false;
        }
        set.selected = Some(index);
        true
    }

    /// 回到「未选变体」状态（渲染回落到各分段的默认材质）。
    pub fn clear_material_variant(&mut self, asset: AssetId) -> bool {
        self.material_variants
            .get_mut(&asset)
            .is_some_and(|set| set.selected.take().is_some())
    }

    /// 渲染侧每帧要的那张表：`资产 → 当前变体序号`（只含已选的资产）。
    pub fn material_variant_selections(&self) -> HashMap<AssetId, u16> {
        self.material_variants
            .iter()
            .filter_map(|(asset, set)| set.selected.map(|v| (*asset, v)))
            .collect()
    }
}
