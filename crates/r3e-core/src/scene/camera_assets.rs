//! 资产相机的登记与启用（`cameras` 核心规范，B6）。
//!
//! 资产导入后，相机只是一张「可选用清单」；`apply_asset_camera` 才把它接管成渲染相机。
//! 这样做的理由见 [`crate::camera::SceneCamera`] 的文档：相机节点没有几何，自动套用会
//! 凭空改掉所有带相机资产的构图。

use crate::camera::{Projection, SceneCamera};
use crate::{Camera, Scene};

impl Scene {
    /// 登记一台资产相机（运行时调用；不改变当前渲染相机）。
    ///
    /// 重名时追加 `#N`：同一份资产按不同变换摆两次是两套取景，名字必须分得开。
    pub fn register_asset_camera(&mut self, mut camera: SceneCamera) -> String {
        if self.asset_cameras.iter().any(|c| c.name == camera.name) {
            let base = camera.name.clone();
            let mut n = 1;
            while self.asset_cameras.iter().any(|c| c.name == camera.name) {
                camera.name = format!("{base}#{n}");
                n += 1;
            }
        }
        let name = camera.name.clone();
        self.asset_cameras.push(camera);
        name
    }

    /// 已登记相机名（按登记顺序）。
    pub fn asset_camera_names(&self) -> Vec<String> {
        self.asset_cameras.iter().map(|c| c.name.clone()).collect()
    }

    /// 按名字取一台已登记的相机。
    pub fn asset_camera(&self, name: &str) -> Option<&SceneCamera> {
        self.asset_cameras.iter().find(|c| c.name == name)
    }

    /// 把某台资产相机接管为渲染相机。名字不存在时返回 `false`。
    ///
    /// 透视与正交都接：正交直接落到 [`Projection::Orthographic`]，**不做
    /// `xmag/ymag → yfov` 的换算** —— 两者没有对应关系，硬换会让画面
    /// 「看起来像但比例全错」，比不生效更难查。
    pub fn apply_asset_camera(&mut self, name: &str) -> bool {
        let Some(cam) = self.asset_cameras.iter().find(|c| c.name == name) else {
            log::warn!("场景里没有相机 `{name}`");
            return false;
        };
        // 记账（C-8）：相机投影动画据此判断要不要把采样值同步进渲染相机。
        self.applied_asset_camera = Some(name.to_string());
        self.camera = Camera {
            position: cam.position,
            target: cam.target,
            up: cam.up,
            fov_deg: cam.fov_deg,
            znear: cam.znear,
            zfar: cam.zfar,
            // 相机自己声明了 `aspectRatio` 就用它；`None` 时保留当前视口比例，
            // 免得把「跟随视口」实现成锁死 16:9。
            aspect: cam.aspect.unwrap_or(self.camera.aspect),
            projection: match cam.orthographic {
                Some((xmag, ymag)) => Projection::orthographic(xmag, ymag),
                None => Projection::Perspective,
            },
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec3, Vec3 as V};

    fn cam(name: &str, ortho: Option<(f32, f32)>) -> SceneCamera {
        SceneCamera {
            name: name.to_string(),
            asset: crate::AssetId::from_path("models/cameras.gltf"),
            position: V::new(1.0, 2.0, 3.0),
            target: V::new(1.0, 2.0, 2.0),
            up: Vec3::Y,
            fov_deg: 40.0,
            znear: 0.01,
            zfar: 100.0,
            aspect: Some(1.0),
            orthographic: ortho,
        }
    }

    #[test]
    fn applying_replaces_the_render_camera() {
        let mut scene = Scene::new();
        let before = scene.camera;
        scene.register_asset_camera(cam("Cameras/Camera0", None));
        assert!(scene.apply_asset_camera("Cameras/Camera0"));
        assert_eq!(scene.camera.position, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(scene.camera.target, Vec3::new(1.0, 2.0, 2.0));
        assert!((scene.camera.fov_deg - 40.0).abs() < 1e-6);
        assert!((scene.camera.aspect - 1.0).abs() < 1e-6);
        assert_ne!(scene.camera.position, before.position, "确实被换掉了");
    }

    #[test]
    fn orthographic_is_taken_over_without_conversion() {
        let mut scene = Scene::new();
        scene.register_asset_camera(cam("Cameras/Ortho", Some((2.0, 1.5))));
        assert!(scene.apply_asset_camera("Cameras/Ortho"));
        assert_eq!(
            scene.camera.projection,
            Projection::Orthographic {
                xmag: 2.0,
                ymag: 1.5
            },
            "xmag/ymag 必须原样落地，不能换成 yfov"
        );
    }

    #[test]
    fn duplicate_names_get_suffixed() {
        let mut scene = Scene::new();
        assert_eq!(
            scene.register_asset_camera(cam("A/Cam", None)),
            "A/Cam".to_string()
        );
        assert_eq!(
            scene.register_asset_camera(cam("A/Cam", None)),
            "A/Cam#1".to_string()
        );
        assert_eq!(scene.asset_camera_names(), vec!["A/Cam", "A/Cam#1"]);
    }

    #[test]
    fn missing_name_leaves_the_camera_alone() {
        let mut scene = Scene::new();
        let before = scene.camera;
        assert!(!scene.apply_asset_camera("nope"));
        assert_eq!(scene.camera.position, before.position);
    }
}
