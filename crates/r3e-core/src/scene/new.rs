//! `Scene::new`：一处列全所有字段的初值。
//!
//! 从 `scene.rs` 搬到子模块只为单文件行数门禁（`xtask/size_debt.json` 上限 800 行）；
//! 字段仍归 `scene.rs` 声明，这里只负责把每个字段写成「旧场景读进来之前」的形态：
//! 表类字段一律空、开关一律 `true`、可选段一律 `None`，这样任何没声明的段都不会
//! 改变渲染结果（零迁移）。

use super::*;

impl Scene {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            order: Vec::new(),
            name_index: HashMap::new(),
            next_id: 1,
            layout_version: 1,
            name: "untitled".to_string(),
            time: 0.0,
            frame: 0,
            camera: Camera::default(),
            light: Light::default(),
            environment: None,
            postfx: None,
            fog: None,
            fog_volumes: Vec::new(),
            volumetric_fog: None,
            god_rays: None,
            background: Vec4::new(0.05, 0.06, 0.08, 1.0),
            physics: PhysicsSceneDesc::default(),
            input_settings: InputSettings::default(),
            assets: Vec::new(),
            instances: Vec::new(),
            prefab_handles: HashMap::new(),
            prefabs: PrefabTable::new(),
            animations: Vec::new(),
            anim_event_queue: crate::anim_event_fire::AnimEventQueue::new(),
            anim_clips: HashMap::new(),
            skins: Vec::new(),
            morphs: Vec::new(),
            morph_anims: Vec::new(),
            morph_write_scratch: Vec::new(),
            morph_weight_scratch: Vec::new(),
            morph_index: HashMap::new(),
            color_anims: Vec::new(),
            uv_anims: Vec::new(),
            visibility_anims: Vec::new(),
            intensity_anims: Vec::new(),
            asset_cameras: Vec::new(),
            camera_anims: Vec::new(),
            applied_asset_camera: None,
            asset_ibl: None,
            graphs: Vec::new(),
            material_variants: std::collections::HashMap::new(),
            material_uv_overrides: std::collections::HashMap::new(),
            texts: Vec::new(),
            text_enabled: true,
            ui: Vec::new(),
            ui_enabled: true,
            ui_above_text: false,
            lights: Vec::new(),
            lights_enabled: true,
            terrain: Vec::new(),
            spawns: Vec::new(),
            materials: Vec::new(),
            material_channel_overrides: std::collections::HashMap::new(),
            material_trigger_times: std::collections::HashMap::new(),
            dynamics_channel_budget: 12,
            texture_base_dir: None,
            occlusion: OcclusionSettings::default(),
            environment_map: None,
            probes: Vec::new(),
            planar_reflections: Vec::new(),
            reflection_enhancements: ReflectionEnhancements::default(),
            pbr_improvements: PbrImprovements::default(),
            emissive_compositing: EmissiveCompositing::default(),
        }
    }
}
