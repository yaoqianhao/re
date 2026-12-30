//! 内嵌预览的可调光源旋钮（从 `preview_host.rs` 拆出）。
//!
//! 拆分的直接原因：把 `preview_host.rs` 留给粒子特效预览的入口，别让单文件
//! 顶到 800 行门禁。类型本身与宿主无关——启动器面板只认这几个值。

/// 内嵌预览的可调光源（启动器「光源」面板 → 每帧下发）。
///
/// 只管**平行光 + 环境项**：内嵌预览是「看模型」用的，局部点光 / 聚光属于场景内容
/// （走 `scene.light.upsert`），不该被一个视图旋钮盖掉。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewLights {
    /// 太阳方位角（度，绕 +Y）：0 = 太阳在 +Z 侧，正值往 +X 转。
    pub yaw_deg: f32,
    /// 太阳高度角（度）：90 = 正上方，0 = 贴地平线。
    pub pitch_deg: f32,
    /// 太阳强度：直接光与天空太阳盘共用，0 = 阴天。
    pub sun_intensity: f32,
    /// 色温：0 = 冷（偏蓝），0.5 = 中性，1 = 暖（偏橙）。
    pub warmth: f32,
    /// 环境（IBL）总强度。
    pub env_intensity: f32,
    /// 常数环境光（`light.ambient`），与环境段叠加。
    pub ambient: f32,
}

impl Default for PreviewLights {
    fn default() -> Self {
        // 与 `load_model` 的默认打光对齐：中性色温、1.5 太阳、0.3 环境光。
        Self {
            yaw_deg: 35.0,
            pitch_deg: 45.0,
            sun_intensity: 1.5,
            warmth: 0.5,
            env_intensity: 1.0,
            ambient: 0.3,
        }
    }
}

/// 棚拍辅光（正面补光）的局部光源 key。
pub const STUDIO_FILL_LIGHT_KEY: &str = "nh_studio.fill";
/// 棚拍轮廓光（背光）的局部光源 key。
pub const STUDIO_RIM_LIGHT_KEY: &str = "nh_studio.rim";

impl PreviewLights {
    /// 指向太阳的单位向量（世界空间）。高度角夹在 ±89°，避免与「正上/正下」退化。
    pub fn sun_dir(&self) -> [f32; 3] {
        let yaw = self.yaw_deg.to_radians();
        let pitch = self.pitch_deg.clamp(-89.0, 89.0).to_radians();
        let level = pitch.cos();
        [level * yaw.sin(), pitch.sin(), level * yaw.cos()]
    }

    /// 色温 → 线性 RGB：在「冷 / 中性 / 暖」三点之间线性插值。
    pub fn sun_color(&self) -> [f32; 3] {
        const COOL: [f32; 3] = [0.72, 0.84, 1.0];
        const NEUTRAL: [f32; 3] = [1.0, 0.97, 0.94];
        const WARM: [f32; 3] = [1.0, 0.70, 0.42];
        let t = self.warmth.clamp(0.0, 1.0);
        let (from, to, k) = if t <= 0.5 {
            (COOL, NEUTRAL, t / 0.5)
        } else {
            (NEUTRAL, WARM, (t - 0.5) / 0.5)
        };
        [0, 1, 2].map(|axis| from[axis] + (to[axis] - from[axis]) * k)
    }
}

impl crate::preview_host::PreviewHost {
    /// 给角色预览追加棚拍辅光 / 轮廓光（局部点光，0 强度 = 移除）。
    ///
    /// 仅用于工作台类预览：主光仍是方向光，这两盏灯补正面阴影与背面轮廓。
    pub fn set_studio_rig(&mut self, fill_intensity: f32, rim_intensity: f32) {
        let fill_intensity = if fill_intensity.is_finite() {
            fill_intensity.clamp(0.0, 50.0)
        } else {
            0.0
        };
        let rim_intensity = if rim_intensity.is_finite() {
            rim_intensity.clamp(0.0, 50.0)
        } else {
            0.0
        };
        self.document.borrow_mut().write(|scene| {
            use r3e_core::LocalLight;
            if fill_intensity <= 1e-4 {
                r3e_core::remove_local(&mut scene.lights, STUDIO_FILL_LIGHT_KEY);
            } else {
                let mut fill = LocalLight::point(
                    STUDIO_FILL_LIGHT_KEY,
                    [-0.75, 0.10, 1.0],
                    [1.0, 0.92, 0.84],
                    fill_intensity,
                );
                fill.range = 4.0;
                r3e_core::upsert_local(&mut scene.lights, fill);
            }
            if rim_intensity <= 1e-4 {
                r3e_core::remove_local(&mut scene.lights, STUDIO_RIM_LIGHT_KEY);
            } else {
                let mut rim = LocalLight::point(
                    STUDIO_RIM_LIGHT_KEY,
                    [0.55, 0.55, -0.85],
                    [0.78, 0.88, 1.0],
                    rim_intensity,
                );
                rim.range = 4.0;
                r3e_core::upsert_local(&mut scene.lights, rim);
            }
            if fill_intensity > 1e-4 || rim_intensity > 1e-4 {
                scene.lights_enabled = true;
            }
        });
    }
}
