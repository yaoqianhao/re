//! 资产灯的装配（P1-C：`KHR_lights_punctual` → 场景光照）。
//!
//! 导入层已经把灯搬成「世界空间 + 物理单位」的 [`LightAsset`]，这一层只做三件事：
//!
//! 1. **点光 / 聚光 → `scene.lights`**，走 `upsert_local_light`，因此和脚本建的灯共用
//!    同一张表、同一个 [`MAX_LOCAL_LIGHTS`] 上限，也会被同一套 `sanitized()` 收一遍。
//! 2. **方向光 → `scene.light`**（引擎只有一盏主方向光）。多个方向光时第一个生效、
//!    其余显式告警——静默丢弃会让人以为「灯导进来了但没亮」。
//! 3. **key 带实例变换**：同一资产按不同变换装两次是两套灯，key 必须跟着变换走，
//!    否则第二次 `upsert` 会把第一次的灯原地覆盖掉。
//!
//! 零迁移：资产没有灯时本模块一行都不写场景，`scene.light` 与 `scene.lights` 保持原样。

use glam::{Mat3, Vec3};

use r3e_asset::{AssetEntry, LightAsset, LightAssetKind};
use r3e_core::{LocalLight, LocalLightKind, Scene, MAX_LIGHT_RANGE};

use crate::app::AssetSpec;

/// 把一份资产的灯装进场景，返回真正落地的灯数。
pub(crate) fn spawn_asset_lights(
    scene: &mut Scene,
    entry: &AssetEntry,
    spec: &AssetSpec,
    path_str: &str,
) -> usize {
    if entry.lights.is_empty() {
        return 0;
    }
    // 实例旋转/缩放：资产的灯和网格必须吃同一份变换，否则灯会从侧面/背面照，
    // 也不会随资产缩放 —— 场景 `assets.scale`（如 R1 把模型归一化到单位盒 0.15）
    // 只缩网格、灯留在原尺寸时，range 1.125 会盖满整块面板，点光测试全片偏绿。
    // 缩放取三轴最大值（range 是标量；glTF 规范灯无独立尺寸，按网格口径同缩）。
    let rot = spec_rotation(spec);
    let scale = spec
        .scale
        .map_or(1.0, |s| s[0].abs().max(s[1].abs()).max(s[2].abs()));
    let offset = Vec3::from_array(spec.position.unwrap_or([0.0; 3]));
    let tag = instance_tag(spec);
    let mut applied = 0usize;
    let mut directional_taken = false;
    let mut overflow = 0usize;

    // `KHR_node_visibility`：灯挂在节点上，节点（或它的任一祖先）不可见 ⇒ 这盏灯
    // 根本不该进场景。`LightVisibility` 就是靠这条：三个节点挂同一盏灯，其中
    // `InvisibleLight` 连同它的两层后代全藏着，只有另外两盏该亮。
    let invisible: Vec<&LightAsset> = entry
        .lights
        .iter()
        .filter(|l| {
            !entry
                .nodes
                .get(l.node_index as usize)
                .is_none_or(|n| n.visible)
        })
        .collect();
    if !invisible.is_empty() {
        log::info!(
            "资产 `{path_str}`：{} 盏灯所在节点被 `KHR_node_visibility` 隐藏，不装配",
            invisible.len()
        );
    }
    for light in &entry.lights {
        if invisible.iter().any(|l| std::ptr::eq(*l, light)) {
            continue;
        }
        match light.kind {
            LightAssetKind::Directional => {
                if directional_taken {
                    // 引擎只有一盏主光；多的方向光报出来，由作者决定要不要拆场景。
                    log::warn!(
                        "资产 `{path_str}` 的方向光 `{}` 被忽略：主光已被同资产的第一盏方向光占据",
                        light.name
                    );
                    continue;
                }
                apply_directional(scene, light, rot);
                directional_taken = true;
                applied += 1;
            }
            LightAssetKind::Point | LightAssetKind::Spot => {
                let local = to_local_light(light, rot, scale, offset, &tag, path_str);
                if scene.upsert_local_light(local) {
                    applied += 1;
                } else {
                    overflow += 1;
                }
            }
        }
    }

    if overflow > 0 {
        log::warn!(
            "资产 `{path_str}` 有 {overflow} 盏灯因局部光源表已满（上限 {}) 未能装配\
             ——场景里已有 {} 盏灯（含脚本建的）；需要更多请先腾位置或把这类灯烘进资产",
            r3e_core::MAX_LOCAL_LIGHTS,
            scene.lights.len()
        );
    }
    applied
}

/// 灯 → 引擎主方向光。方向随实例旋转走，颜色与强度按 glTF 原值。
fn apply_directional(scene: &mut Scene, light: &LightAsset, rot: Mat3) {
    let dir = rot * Vec3::from_array(light.direction);
    scene.light.direction = if dir.length_squared() > 1e-12 {
        dir.normalize()
    } else {
        Vec3::from_array(light.direction)
    };
    scene.light.color = Vec3::from_array(light.color);
    scene.light.intensity = light.intensity;
}

/// 灯 → 引擎局部光源。
///
/// `range` 缺省时用 [`MAX_LIGHT_RANGE`] 近似 glTF 的「无截断」：窗函数
/// `(1-(d/r)^4)²` 在 r = 500 时对 10m 内的距离几乎是 1，退化回纯 1/d²。
fn to_local_light(
    light: &LightAsset,
    rot: Mat3,
    scale: f32,
    offset: Vec3,
    tag: &str,
    path_str: &str,
) -> LocalLight {
    let dir = rot * Vec3::from_array(light.direction);
    LocalLight {
        key: format!("{path_str}@{tag}#{}", light.name),
        kind: match light.kind {
            LightAssetKind::Spot => LocalLightKind::Spot,
            _ => LocalLightKind::Point,
        },
        // 位置与 range 都随资产实例缩放（与网格同一份 scale）。
        pos: (rot * (Vec3::from_array(light.position) * scale) + offset).to_array(),
        color: light.color,
        // 光强也按相似变换补偿：距离与 range 同缩 s 后 1/d² 会放大 1/s²，
        // intensity × s² 才能保持「几何相对亮度不变」（R1 归一化到单位盒 0.15
        // 时不补偿会亮 43 倍，点光测试面板整片过曝）。
        intensity: light.intensity * scale * scale,
        range: light.range.map_or(MAX_LIGHT_RANGE, |r| r * scale),
        dir: if dir.length_squared() > 1e-12 {
            dir.normalize().to_array()
        } else {
            light.direction
        },
        inner_deg: light.inner_deg,
        outer_deg: light.outer_deg,
        // 资产灯默认不投影：glTF 里没有「这盏灯要不要投影」的信息，替作者打开
        // 只会在老场景上凭空多出 6 次深度 pass。
        cast_shadow: false,
        shadow_bias: LocalLight::default().shadow_bias,
        channels: LocalLight::default().channels,
    }
    .sanitized()
}

/// 实例旋转矩阵（`AssetSpec::rotation` 是 XYZ 欧拉角，与网格节点同一套约定）。
fn spec_rotation(spec: &AssetSpec) -> Mat3 {
    let e = spec.rotation.unwrap_or([0.0; 3]);
    Mat3::from_quat(glam::Quat::from_euler(
        glam::EulerRot::XYZ,
        e[0],
        e[1],
        e[2],
    ))
}

/// 实例标签 = 平移三元组，保留 3 位小数。
///
/// 3 位（毫米级）足够区分「同一资产摆在不同位置」，又能在热重载重复装配时得到**同一个**
/// key —— 这正是 `upsert` 语义要的「同 key 覆盖，不累积」。
pub(crate) fn instance_tag(spec: &AssetSpec) -> String {
    let p = spec.position.unwrap_or([0.0; 3]);
    format!("{:.3},{:.3},{:.3}", p[0], p[1], p[2])
}
