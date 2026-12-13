//! `KHR_materials_variants` 的脚本入口（B6 收尾的最后一层）。
//!
//! 导入期只登记名字表、运行期 `Scene::select_material_variant` 负责换材质，但两者
//! 之间一直没有脚本层的落点 —— 于是「变体」只能在编辑器 RPC 或宿主代码里切，
//! 场景脚本（过场、交互、昼夜切换）碰不到。这个模块只做参数搬运：
//!
//! * **寻址按资产路径**，与装配期 `AssetSpec::path` 同源。`AssetId` 是路径的散列，
//!   所以脚本传相对路径即可（大小写 / 反斜杠 / `./` 前缀都由 `AssetId::from_path`
//!   归一化，两边判定一致）。
//! * **找不到就返回 `false` / 空串**，不清空当前选择：脚本写错名字不该把画面
//!   悄悄切回默认材质，那比「没生效」更难查。
//! * **作用域是整个资产**：分段表挂在网格上，而网格按 `MeshRef` 共享 —— 同一资产的
//!   所有实例一起换，这是当前架构唯一自洽的语义（与 core 侧注释一致）。

use super::*;

/// 注册「材质变体」域的脚本函数。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // 列出某个资产登记过的变体名（顺序就是下标含义）。没有变体时返回空数组。
    let c = ctx.clone();
    engine.register_fn("material_variants", move |path: &str| -> Array {
        if path.trim().is_empty() {
            return Array::new();
        }
        let asset = r3e_core::AssetId::from_path(path);
        c.doc
            .borrow()
            .material_variant_names(asset)
            .iter()
            .map(|name| Dynamic::from(name.clone()))
            .collect()
    });

    // 按名字选变体。名字不存在时返回 false 并**保持原选择**。
    let c = ctx.clone();
    engine.register_fn(
        "select_material_variant",
        move |path: &str, name: &str| -> bool {
            let (path, name) = (path.trim(), name.trim());
            if path.is_empty() || name.is_empty() {
                return false;
            }
            let asset = r3e_core::AssetId::from_path(path);
            c.write(|scene| scene.select_material_variant(asset, name))
        },
    );

    // 按序号选（越界返回 false）。给「变体名是本地化文本」的场景留的口子。
    let c = ctx.clone();
    engine.register_fn(
        "select_material_variant_index",
        move |path: &str, index: i64| -> bool {
            if path.trim().is_empty() || !(0..=u16::MAX as i64).contains(&index) {
                return false;
            }
            let asset = r3e_core::AssetId::from_path(path.trim());
            c.write(|scene| scene.select_material_variant_index(asset, index as u16))
        },
    );

    // 回到「未选」：渲染读各分段的默认材质。已有选择时返回 true。
    let c = ctx.clone();
    engine.register_fn("clear_material_variant", move |path: &str| -> bool {
        if path.trim().is_empty() {
            return false;
        }
        let asset = r3e_core::AssetId::from_path(path.trim());
        c.write(|scene| scene.clear_material_variant(asset))
    });

    // 当前选中的变体名；未选 / 资产没有变体时返回空串（脚本里判 `== ""` 即可）。
    let c = ctx.clone();
    engine.register_fn("selected_material_variant", move |path: &str| -> String {
        if path.trim().is_empty() {
            return String::new();
        }
        let asset = r3e_core::AssetId::from_path(path.trim());
        c.doc
            .borrow()
            .selected_material_variant_name(asset)
            .unwrap_or_default()
            .to_string()
    });
}
