//! 场景 JSON 的编辑器视图：物体（objects）、相机、资产与动画 notify 事件。
//!
//! 直接操作 `Value`，只写用户改过的字段；删除 / 新增物体时同步 `parent` 引用。

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::json_util::*;

#[derive(Clone, Debug, PartialEq)]
pub struct CameraFields {
    pub position: [f32; 3],
    pub target: [f32; 3],
    pub fov_y_deg: f32,
}

/// `assets[].anim.events` 的一行；`payload` 原样透传，不在界面里编辑。
#[derive(Clone, Debug, PartialEq)]
pub struct AnimEventRow {
    pub clip: String,
    pub frame: u32,
    pub name: String,
    pub payload: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct SceneDoc {
    pub path: PathBuf,
    pub root: Value,
    pub dirty: bool,
}

impl SceneDoc {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("读取场景失败 {}：{e}", path.display()))?;
        Self::from_text(path, &text)
    }

    pub fn from_text(path: &Path, text: &str) -> Result<Self, String> {
        let root: Value =
            serde_json::from_str(text).map_err(|e| format!("场景 JSON 解析失败：{e}"))?;
        if !root.is_object() {
            return Err("场景根必须是 JSON 对象".to_owned());
        }
        Ok(Self {
            path: path.to_path_buf(),
            root,
            dirty: false,
        })
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(&self.root).map_err(|e| format!("场景序列化失败：{e}"))
    }

    pub fn save(&self) -> Result<(), String> {
        let text = self.to_json()?;
        std::fs::write(&self.path, text)
            .map_err(|e| format!("写入场景失败 {}：{e}", self.path.display()))
    }

    pub fn objects(&self) -> &[Value] {
        self.root
            .get("objects")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn objects_mut(&mut self) -> &mut Vec<Value> {
        self.dirty = true;
        ensure_array(&mut self.root, "objects")
    }

    pub fn object_names(&self) -> Vec<String> {
        self.objects()
            .iter()
            .map(|o| str_or(o, "name", "（未命名）"))
            .collect()
    }

    pub fn find_object(&self, name: &str) -> Option<usize> {
        self.objects()
            .iter()
            .position(|o| str_or(o, "name", "") == name)
    }

    fn unique_name(&self, base: &str) -> String {
        let names = self.object_names();
        if !names.iter().any(|n| n == base) {
            return base.to_owned();
        }
        let mut i = 1usize;
        loop {
            let candidate = format!("{base}_{i}");
            if !names.iter().any(|n| n == &candidate) {
                return candidate;
            }
            i += 1;
        }
    }

    pub fn add_object(&mut self, base: &str) -> usize {
        let name = self.unique_name(base);
        let obj = json!({
            "name": name,
            "mesh": "cube",
            "position": [0.0, 1.0, 0.0],
            "scale": [0.5, 0.5, 0.5],
            "color": [0.8, 0.8, 0.8, 1.0],
        });
        let objects = self.objects_mut();
        objects.push(obj);
        objects.len() - 1
    }

    pub fn duplicate_object(&mut self, index: usize) -> Option<usize> {
        let original = self.objects().get(index)?.clone();
        let base = str_or(&original, "name", "obj");
        let name = self.unique_name(&format!("{base}_copy"));
        let mut copy = original;
        set_str(&mut copy, "name", &name);
        let objects = self.objects_mut();
        objects.push(copy);
        Some(objects.len() - 1)
    }

    pub fn remove_object(&mut self, index: usize) {
        let objects = self.objects_mut();
        if index < objects.len() {
            objects.remove(index);
        }
    }

    /// 改名：检查非空且唯一，并同步其它物体指向旧名字的 `parent`。
    pub fn rename_object(&mut self, index: usize, new_name: &str) -> Result<(), String> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err("物体名不能为空".to_owned());
        }
        let old = {
            let Some(obj) = self.objects().get(index) else {
                return Err("物体下标越界".to_owned());
            };
            str_or(obj, "name", "")
        };
        if old == trimmed {
            return Ok(());
        }
        if self.find_object(trimmed).is_some() {
            return Err(format!("物体名已存在：{trimmed}"));
        }
        let objects = self.objects_mut();
        for obj in objects.iter_mut() {
            if str_or(obj, "parent", "") == old {
                set_str(obj, "parent", trimmed);
            }
        }
        let obj = &mut self.objects_mut()[index];
        set_str(obj, "name", trimmed);
        Ok(())
    }

    pub fn camera(&self) -> CameraFields {
        let fallback = json!({});
        let cam = self.root.get("camera").unwrap_or(&fallback);
        CameraFields {
            position: vec3_or(cam, "position", [-6.7, 3.4, 0.0]),
            target: vec3_or(cam, "target", [-1.5, 1.15, 0.0]),
            fov_y_deg: num_or(cam, "fov_y_deg", 52.0),
        }
    }

    pub fn set_camera(&mut self, cam: &CameraFields) {
        let obj = ensure_object(&mut self.root, "camera");
        set_vec3(obj, "position", cam.position);
        set_vec3(obj, "target", cam.target);
        set_num(obj, "fov_y_deg", cam.fov_y_deg);
        self.dirty = true;
    }

    pub fn assets(&self) -> &[Value] {
        self.root
            .get("assets")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn assets_mut(&mut self) -> &mut Vec<Value> {
        self.dirty = true;
        ensure_array(&mut self.root, "assets")
    }

    pub fn asset_events(&self, asset_index: usize) -> Vec<AnimEventRow> {
        let Some(asset) = self.assets().get(asset_index) else {
            return Vec::new();
        };
        let Some(events) = asset
            .get("anim")
            .and_then(|anim| anim.get("events"))
            .and_then(Value::as_array)
        else {
            return Vec::new();
        };
        events
            .iter()
            .map(|e| AnimEventRow {
                clip: str_or(e, "clip", ""),
                frame: int_or(e, "frame", 0).max(0) as u32,
                name: str_or(e, "name", ""),
                payload: e.get("payload").cloned(),
            })
            .collect()
    }

    pub fn set_asset_events(&mut self, asset_index: usize, rows: &[AnimEventRow]) {
        let arr: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut obj = json!({
                    "clip": row.clip,
                    "frame": row.frame,
                    "name": row.name,
                });
                if let Some(payload) = &row.payload {
                    obj["payload"] = payload.clone();
                }
                obj
            })
            .collect();
        let Some(asset) = self
            .root
            .get_mut("assets")
            .and_then(Value::as_array_mut)
            .and_then(|a| a.get_mut(asset_index))
        else {
            return;
        };
        let anim = ensure_object(asset, "anim");
        anim["events"] = Value::Array(arr);
        self.dirty = true;
    }

    /// 控制器保存时同步场景侧事实源：AIR 资产位置、`hero_prev`/`hero_ctrl` 出生点、
    /// `hero_cam` 相机初值。
    pub fn sync_controller(&mut self, origin: [f32; 3], cam: [f32; 3]) {
        if let Some(first) = self
            .root
            .get_mut("assets")
            .and_then(Value::as_array_mut)
            .and_then(|a| a.get_mut(0))
        {
            set_vec3(first, "position", origin);
        }
        let prev = self.find_object("hero_prev");
        let ctrl = self.find_object("hero_ctrl");
        let cam_idx = self.find_object("hero_cam");
        let objects = self.objects_mut();
        for idx in [prev, ctrl].into_iter().flatten() {
            if let Some(obj) = objects.get_mut(idx) {
                set_vec3(obj, "position", origin);
            }
        }
        if let Some(idx) = cam_idx {
            if let Some(obj) = objects.get_mut(idx) {
                set_vec3(obj, "position", cam);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn combat_verify() -> SceneDoc {
        let path = repo_root().join("scenes/combat_verify.r3e.json");
        SceneDoc::load(&path).expect("应能加载 combat_verify 场景")
    }

    #[test]
    fn scene_roundtrip_and_camera() {
        let mut doc = combat_verify();
        let cam = doc.camera();
        assert_eq!(cam.position, [-6.2, 2.85, 2.94]);
        let mut edited = cam.clone();
        edited.fov_y_deg = 60.0;
        edited.position[1] = 3.5;
        doc.set_camera(&edited);
        let reparsed = SceneDoc::from_text(&doc.path, &doc.to_json().unwrap()).unwrap();
        assert_eq!(reparsed.camera(), edited);
        assert!(doc.dirty);
    }

    #[test]
    fn object_add_rename_duplicate_remove() {
        let mut doc = combat_verify();
        let before = doc.objects().len();
        let idx = doc.add_object("probe");
        assert_eq!(doc.objects().len(), before + 1);
        assert_eq!(str_or(&doc.objects()[idx], "name", ""), "probe");
        // 重名自动加后缀
        let idx2 = doc.add_object("probe");
        assert_eq!(str_or(&doc.objects()[idx2], "name", ""), "probe_1");
        // 改名更新 parent 引用
        assert!(doc.rename_object(idx2, "parent_probe").is_ok());
        assert!(doc.rename_object(idx2, "probe").is_err());
        let child = doc.add_object("child");
        set_str(&mut doc.objects_mut()[child], "parent", "parent_probe");
        assert!(doc.rename_object(idx2, "renamed_probe").is_ok());
        assert_eq!(str_or(&doc.objects()[child], "parent", ""), "renamed_probe");
        let dup = doc.duplicate_object(idx).expect("可复制");
        assert_eq!(str_or(&doc.objects()[dup], "name", ""), "probe_copy");
        doc.remove_object(idx2);
        assert!(doc.find_object("renamed_probe").is_none());
    }

    #[test]
    fn events_edit_preserves_payload_and_roundtrips() {
        let mut doc = combat_verify();
        assert_eq!(doc.assets().len(), 1);
        let mut rows = doc.asset_events(0);
        assert!(
            rows.is_empty(),
            "notify 已迁入 AIR，场景不再重复声明 anim.events"
        );
        let before = rows.len();
        rows.push(AnimEventRow {
            clip: "GreatSword_Common_Idle".to_owned(),
            frame: 3,
            name: "aura_on".to_owned(),
            payload: Some(json!({"gain": 1.0})),
        });
        doc.set_asset_events(0, &rows);
        let reparsed = SceneDoc::from_text(&doc.path, &doc.to_json().unwrap()).unwrap();
        let back = reparsed.asset_events(0);
        assert_eq!(back.len(), before + 1);
        let added = back.last().unwrap();
        assert_eq!(added.name, "aura_on");
        assert_eq!(added.payload, Some(json!({"gain": 1.0})));
    }

    #[test]
    fn sync_controller_updates_scene_facts() {
        let mut doc = combat_verify();
        doc.sync_controller([-2.0, 0.0, 0.5], [-58.0, 17.0, 5.8]);
        let asset = &doc.assets()[0];
        assert_eq!(vec3_or(asset, "position", [0.0; 3]), [-2.0, 0.0, 0.5]);
        let cam_idx = doc.find_object("hero_cam").unwrap();
        assert_eq!(
            vec3_or(&doc.objects()[cam_idx], "position", [0.0; 3]),
            [-58.0, 17.0, 5.8]
        );
        let prev_idx = doc.find_object("hero_prev").unwrap();
        assert_eq!(
            vec3_or(&doc.objects()[prev_idx], "position", [0.0; 3]),
            [-2.0, 0.0, 0.5]
        );
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let mut doc = combat_verify();
        doc.add_object("tmp_save_probe");
        let dir = std::env::temp_dir().join(format!("r3e_editor_scene_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        doc.path = dir.join("roundtrip.r3e.json");
        doc.save().expect("应可保存");
        let back = SceneDoc::load(&doc.path).expect("应可重新加载");
        assert!(back.find_object("tmp_save_probe").is_some());
        let _ = std::fs::remove_file(&doc.path);
    }
}
