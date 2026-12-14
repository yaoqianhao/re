use glam::Vec3;
use r3e_physics::{PhysicsConfig, PhysicsKind};

use super::CliOptions;

impl CliOptions {
    /// 转成物理配置。后端名非法时只告警、不阻断启动。
    pub fn to_config(&self) -> PhysicsConfig {
        let kind = self.backend.as_deref().and_then(|name| {
            let parsed = PhysicsKind::parse(name);
            if parsed.is_none() {
                let removed = PhysicsKind::removed_alias(name)
                    .map(|to| format!("；`{name}` 已移除，请改用 `{to}`"))
                    .unwrap_or_default();
                log::warn!(
                    "未知物理后端 `{name}`{removed}，当前构建可用：{}",
                    PhysicsKind::available_names().join(" / ")
                );
            }
            parsed
        });
        PhysicsConfig {
            enabled: self.physics,
            kind,
            gravity: self.gravity.map(Vec3::from),
            ground: self.ground,
            ccd: self.ccd,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.physics.is_none()
            && self.backend.is_none()
            && self.gravity.is_none()
            && self.ground.is_none()
            && self.ccd.is_none()
    }
}
