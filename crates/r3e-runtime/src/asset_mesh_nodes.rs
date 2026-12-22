//! 资产网格节点装配的纯换算（从 `asset_scene.rs` 拆出：该文件已顶到 `xtask`
//! lint-size 的 800 行债务上限，新增逻辑必须另起文件，否则「行数只减不增」被打破）。
//!
//! 这里只做数据换算，不碰场景状态：实例 TRS → 场景节点 TRS、节点名去重。

use glam::{EulerRot, Quat, Vec3};
use r3e_asset::MeshAsset;
use r3e_core::Scene;

use crate::app::AssetSpec;

/// 一个待 spawn 的网格节点变换：位置 / XYZ 欧拉角（**角度制**，`ObjectDesc` 的口径）/ 缩放。
#[derive(Clone, Copy)]
pub(crate) struct InstanceTrs {
    pub(crate) position: [f32; 3],
    pub(crate) rotation_deg: [f32; 3],
    pub(crate) scale: [f32; 3],
}

fn normalized(q: Quat) -> Quat {
    if q.length_squared() > 1e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// 网格 → 逐实例的节点 TRS（含资产摆放 `spec`）。
///
/// 参考渲染器（`source/gltf/scene.js`）的模型矩阵是
/// `instanceWorldTransforms = worldTransform · instanceMatrix`：资产摆放
/// （场景 JSON / 脚本的 `assets.position/rotation/scale`）在实例**外层**。
/// 原实现拿实例 TRS 直接顶替节点变换，等于把整条资产摆放吃掉 —— 抓图工具按
/// 「资产 AABB 单位化 + 资产缩放」摆位时，缩放一丢相机就落进实例云内部，
/// SimpleInstancing 的 125 个方块只剩 1 个在画面里。
///
/// 不实例化的网格按恒等实例走同一条路，复合结果是 `spec` 本身。
///
/// `spec.rotation` 与 `ObjectDesc.rotation` 同口径（**角度制**，见
/// `Scene::spawn` 里的 `set_euler_deg`），这里必须换成弧度再进 `Quat`：
/// 少这步，资产摆位写 `[0, 90, 0]` 会被当成 90 弧度，节点被转成 5156°。
pub(crate) fn instance_transforms(mesh: &MeshAsset, spec: &AssetSpec) -> Vec<InstanceTrs> {
    let e = spec.rotation.unwrap_or([0.0; 3]);
    let spec_q = normalized(Quat::from_euler(
        EulerRot::XYZ,
        e[0].to_radians(),
        e[1].to_radians(),
        e[2].to_radians(),
    ));
    let spec_t = Vec3::from_array(spec.position.unwrap_or([0.0; 3]));
    let spec_s = Vec3::from_array(spec.scale.unwrap_or([1.0; 3]));
    let instances: &[([f32; 3], [f32; 4], [f32; 3])] = if mesh.instance_trs.is_empty() {
        &[([0.0; 3], [0.0, 0.0, 0.0, 1.0], [1.0; 3])]
    } else {
        &mesh.instance_trs
    };
    instances
        .iter()
        .map(|(t, r, s)| {
            // `T_spec · R_spec · S_spec · (T_inst · R_inst · S_inst)`：实例平移先被
            // 外层缩放 / 旋转带走，旋转相乘，缩放逐轴相乘 —— 两者都不含剪切时与
            // 直接做 4×4 乘法一致。
            let position = spec_t + spec_q * (spec_s * Vec3::from_array(*t));
            let rotation = spec_q * normalized(Quat::from_array(*r));
            // `to_euler` 给弧度，`ObjectDesc.rotation` 要角度制；不换算就是「零点几度」
            // 的微倾（SimpleInstancing 的方块会全部立正）。
            let euler = rotation.to_euler(EulerRot::XYZ);
            InstanceTrs {
                position: position.to_array(),
                rotation_deg: [
                    euler.0.to_degrees(),
                    euler.1.to_degrees(),
                    euler.2.to_degrees(),
                ],
                scale: (spec_s * Vec3::from_array(*s)).to_array(),
            }
        })
        .collect()
}

/// 场景里取一个不重名的节点名：`base`、`base#1`、`base#2`…
pub(crate) fn unique_name(scene: &Scene, base: &str) -> String {
    let mut name = base.to_string();
    let mut suffix = 0u32;
    while scene.find_id(&name).is_some() {
        suffix += 1;
        name = format!("{base}#{suffix}");
    }
    name
}
