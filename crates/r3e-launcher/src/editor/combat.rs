//! 战斗模板（`assets/combat/*.json`）的编辑器视图：hitbox / hurtbox / fx_profiles /
//! 响应默认值。合法性校验直接复用 `r3e_runtime::CombatTemplateRegistry`，
//! 保证编辑器写出的 JSON 与加载期规则完全一致。

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::json_util::*;

/// hitbox.fx 允许的四类触发键（与 `r3e-combat` 校验一致）。
pub const FX_TRIGGERS: [&str; 4] = ["hit", "crit", "block", "guard_break"];

#[derive(Clone, Debug)]
pub struct CombatDoc {
    pub path: PathBuf,
    pub value: Value,
    pub dirty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Sphere,
    Capsule,
    Box,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 3] = [ShapeKind::Sphere, ShapeKind::Capsule, ShapeKind::Box];

    pub fn label(self) -> &'static str {
        match self {
            ShapeKind::Sphere => "sphere（球）",
            ShapeKind::Capsule => "capsule（胶囊）",
            ShapeKind::Box => "box（盒）",
        }
    }

    pub fn from_str(text: &str) -> Self {
        match text {
            "capsule" => ShapeKind::Capsule,
            "box" => ShapeKind::Box,
            _ => ShapeKind::Sphere,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeFields {
    pub kind: ShapeKind,
    pub radius: f32,
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub half_extents: [f32; 3],
}

pub fn read_shape(volume: &Value) -> ShapeFields {
    let fallback = json!({});
    let shape = volume.get("shape").unwrap_or(&fallback);
    let kind = ShapeKind::from_str(&str_or(shape, "kind", "sphere"));
    ShapeFields {
        kind,
        radius: num_or(shape, "radius", 0.5),
        a: vec3_or(shape, "a", [0.0, -0.6, 0.0]),
        b: vec3_or(shape, "b", [0.0, 0.6, 0.0]),
        half_extents: vec3_or(shape, "half_extents", [0.4, 0.4, 0.4]),
    }
}

pub fn write_shape(volume: &mut Value, shape: &ShapeFields) {
    let obj = ensure_object(volume, "shape");
    let shape_value = match shape.kind {
        ShapeKind::Sphere => json!({"kind": "sphere", "radius": shape.radius}),
        ShapeKind::Capsule => json!({
            "kind": "capsule",
            "a": shape.a,
            "b": shape.b,
            "radius": shape.radius,
        }),
        ShapeKind::Box => json!({"kind": "box", "half_extents": shape.half_extents}),
    };
    *obj = shape_value;
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResponseFields {
    pub hitstun: f32,
    pub blockstun: f32,
    pub hitstop: f32,
    pub block_hitstop: f32,
    pub knockback_speed: f32,
    pub guard_damage: f32,
    pub chip_ratio: f32,
    pub blockable: bool,
    pub hitstop_scope: String,
}

impl Default for ResponseFields {
    fn default() -> Self {
        Self {
            hitstun: 0.0,
            blockstun: 0.0,
            hitstop: 0.0,
            block_hitstop: 0.0,
            knockback_speed: 0.0,
            guard_damage: 0.0,
            chip_ratio: 0.0,
            blockable: true,
            hitstop_scope: "target".to_owned(),
        }
    }
}

fn unique_id(existing: &[Value], base: &str) -> String {
    let taken = |candidate: &str| existing.iter().any(|v| str_or(v, "id", "") == candidate);
    if !taken(base) {
        return base.to_owned();
    }
    let mut i = 2usize;
    loop {
        let candidate = format!("{base}_{i}");
        if !taken(&candidate) {
            return candidate;
        }
        i += 1;
    }
}

impl CombatDoc {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("读取模板失败 {}：{e}", path.display()))?;
        Self::from_text(path, &text)
    }

    pub fn from_text(path: &Path, text: &str) -> Result<Self, String> {
        let value: Value =
            serde_json::from_str(text).map_err(|e| format!("模板 JSON 解析失败：{e}"))?;
        if !value.is_object() {
            return Err("模板根必须是 JSON 对象".to_owned());
        }
        Ok(Self {
            path: path.to_path_buf(),
            value,
            dirty: false,
        })
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(&self.value).map_err(|e| format!("模板序列化失败：{e}"))
    }

    /// 用加载期同一套校验器验证当前值。
    pub fn validate(&self) -> Result<(), String> {
        let text =
            serde_json::to_string(&self.value).map_err(|e| format!("模板序列化失败：{e}"))?;
        let mut registry = r3e_runtime::CombatTemplateRegistry::new();
        if registry.insert_json(&text) {
            return Ok(());
        }
        let errors = registry.errors().join("；");
        Err(if errors.is_empty() {
            "模板校验失败（未知原因）".to_owned()
        } else {
            errors
        })
    }

    /// 保存前必须校验通过，且 `id` 与文件名一致（否则运行期 `load_dir` 会跳过）。
    pub fn save(&self) -> Result<(), String> {
        self.validate()?;
        let id = self.id();
        if let Some(stem) = self.path.file_stem().and_then(|s| s.to_str()) {
            if !id.is_empty() && stem != id {
                return Err(format!(
                    "模板 id（{id}）必须与文件名（{stem}.json）一致，否则加载期会被跳过"
                ));
            }
        }
        let text = self.to_json()?;
        std::fs::write(&self.path, text)
            .map_err(|e| format!("写入模板失败 {}：{e}", self.path.display()))
    }

    pub fn id(&self) -> String {
        str_or(&self.value, "id", "")
    }

    pub fn combo_window_sec(&self) -> f32 {
        num_or(&self.value, "combo_window_sec", 0.0)
    }

    pub fn set_combo_window_sec(&mut self, value: f32) {
        set_num(&mut self.value, "combo_window_sec", value);
        self.dirty = true;
    }

    pub fn response(&self) -> ResponseFields {
        let fallback = json!({});
        let raw = self.value.get("response").unwrap_or(&fallback);
        let defaults = ResponseFields::default();
        ResponseFields {
            hitstun: num_or(raw, "hitstun", defaults.hitstun),
            blockstun: num_or(raw, "blockstun", defaults.blockstun),
            hitstop: num_or(raw, "hitstop", defaults.hitstop),
            block_hitstop: num_or(raw, "block_hitstop", defaults.block_hitstop),
            knockback_speed: num_or(raw, "knockback_speed", defaults.knockback_speed),
            guard_damage: num_or(raw, "guard_damage", defaults.guard_damage),
            chip_ratio: num_or(raw, "chip_ratio", defaults.chip_ratio),
            blockable: bool_or(raw, "blockable", defaults.blockable),
            hitstop_scope: str_or(raw, "hitstop_scope", &defaults.hitstop_scope),
        }
    }

    pub fn set_response(&mut self, response: &ResponseFields) {
        let obj = ensure_object(&mut self.value, "response");
        set_num(obj, "hitstun", response.hitstun);
        set_num(obj, "blockstun", response.blockstun);
        set_num(obj, "hitstop", response.hitstop);
        set_num(obj, "block_hitstop", response.block_hitstop);
        set_num(obj, "knockback_speed", response.knockback_speed);
        set_num(obj, "guard_damage", response.guard_damage);
        set_num(obj, "chip_ratio", response.chip_ratio);
        set_bool(obj, "blockable", response.blockable);
        set_str(obj, "hitstop_scope", &response.hitstop_scope);
        self.dirty = true;
    }

    pub fn hitboxes(&self) -> &[Value] {
        self.value
            .get("hitboxes")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn hitboxes_mut(&mut self) -> &mut Vec<Value> {
        self.dirty = true;
        ensure_array(&mut self.value, "hitboxes")
    }

    pub fn hurtboxes(&self) -> &[Value] {
        self.value
            .get("hurtboxes")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn hurtboxes_mut(&mut self) -> &mut Vec<Value> {
        self.dirty = true;
        ensure_array(&mut self.value, "hurtboxes")
    }

    pub fn add_hitbox(&mut self) -> usize {
        let id = unique_id(self.hitboxes(), "hitbox");
        let obj = json!({
            "id": id,
            "action": "combo_01",
            "window": [0.28, 0.58],
            "shape": {"kind": "sphere", "radius": 0.5},
            "offset": [0.0, 1.0, 0.0],
            "base_damage": 10.0,
            "fx": {},
        });
        let list = self.hitboxes_mut();
        list.push(obj);
        list.len() - 1
    }

    pub fn remove_hitbox(&mut self, index: usize) {
        let list = self.hitboxes_mut();
        if index < list.len() {
            list.remove(index);
        }
    }

    pub fn add_hurtbox(&mut self) -> usize {
        let id = unique_id(self.hurtboxes(), "hurtbox");
        let obj = json!({
            "id": id,
            "shape": {
                "kind": "capsule",
                "a": [0.0, -0.6, 0.0],
                "b": [0.0, 0.6, 0.0],
                "radius": 0.42,
            },
            "offset": [0.0, 0.0, 0.0],
            "priority": 1,
        });
        let list = self.hurtboxes_mut();
        list.push(obj);
        list.len() - 1
    }

    pub fn remove_hurtbox(&mut self, index: usize) {
        let list = self.hurtboxes_mut();
        if index < list.len() {
            list.remove(index);
        }
    }

    pub fn fx_profile_ids(&self) -> Vec<String> {
        self.value
            .get("fx_profiles")
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn fx_profiles_mut(&mut self) -> &mut serde_json::Map<String, Value> {
        self.dirty = true;
        ensure_object(&mut self.value, "fx_profiles")
            .as_object_mut()
            .expect("fx_profiles 必为对象")
    }

    /// 新增一个默认命中表现档（默认带一块粒子，便于立刻绑定）。
    pub fn add_fx_profile(&mut self, effect: &str) -> String {
        let existing = self.fx_profile_ids();
        let mut name = "new_fx".to_owned();
        let mut i = 2usize;
        while existing.iter().any(|n| n == &name) {
            name = format!("new_fx_{i}");
            i += 1;
        }
        let profile = json!({
            "vfx": {
                "effect": effect,
                "backend": "cpu",
                "ttl_sec": 0.22,
                "max_active": 4,
                "scale": 1.0,
            }
        });
        let profiles = self.fx_profiles_mut();
        profiles.insert(name.clone(), profile);
        name
    }

    /// 删除表现档，并清理所有 hitbox.fx 对它的引用。
    pub fn remove_fx_profile(&mut self, name: &str) {
        self.fx_profiles_mut().remove(name);
        let mut dirty_refs = Vec::new();
        for (index, hitbox) in self.hitboxes().iter().enumerate() {
            let Some(fx) = hitbox.get("fx").and_then(Value::as_object) else {
                continue;
            };
            if fx.values().any(|v| v.as_str() == Some(name)) {
                dirty_refs.push(index);
            }
        }
        if dirty_refs.is_empty() {
            return;
        }
        let list = self.hitboxes_mut();
        for index in dirty_refs {
            if let Some(fx) = list[index].get_mut("fx").and_then(Value::as_object_mut) {
                fx.retain(|_, v| v.as_str() != Some(name));
                if fx.is_empty() {
                    remove_key(&mut list[index], "fx");
                }
            }
        }
    }
}

/// 取 hitbox 某类触发对应的表现档名；未绑定返回空串。
pub fn hitbox_fx_get(hitbox: &Value, trigger: &str) -> String {
    hitbox
        .get("fx")
        .and_then(|fx| fx.get(trigger))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// 绑定/解绑 hitbox 的某类触发表现（空串 = 解绑）。
pub fn hitbox_fx_set(hitbox: &mut Value, trigger: &str, profile: &str) {
    let fx = ensure_object(hitbox, "fx");
    if profile.is_empty() {
        remove_key(fx, trigger);
    } else {
        set_str(fx, trigger, profile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn template(name: &str) -> CombatDoc {
        let path = repo_root().join("assets/combat").join(name);
        CombatDoc::load(&path).expect("应能加载模板")
    }

    #[test]
    fn existing_templates_validate_and_roundtrip() {
        for name in ["greatsword_hero.json", "sword_qi.json", "dummy_phase.json"] {
            let doc = template(name);
            doc.validate()
                .unwrap_or_else(|e| panic!("{name} 校验失败：{e}"));
            let back = CombatDoc::from_text(&doc.path, &doc.to_json().unwrap()).unwrap();
            assert_eq!(back.id(), doc.id());
            assert_eq!(back.hitboxes().len(), doc.hitboxes().len());
            assert_eq!(back.hurtboxes().len(), doc.hurtboxes().len());
        }
    }

    #[test]
    fn shape_switch_and_roundtrip() {
        let doc = template("sword_qi.json");
        let mut hitbox = doc.hitboxes()[0].clone();
        let shape = read_shape(&hitbox);
        assert_eq!(shape.kind, ShapeKind::Box);
        assert_eq!(shape.half_extents, [0.72, 1.18, 0.16]);
        let mut capsule = shape.clone();
        capsule.kind = ShapeKind::Capsule;
        capsule.radius = 0.33;
        capsule.a = [0.0, 0.0, 0.0];
        capsule.b = [0.0, 0.9, 0.0];
        write_shape(&mut hitbox, &capsule);
        let back = read_shape(&hitbox);
        assert_eq!(back.kind, ShapeKind::Capsule);
        assert_eq!(back.radius, 0.33);
        assert_eq!(back.b, [0.0, 0.9, 0.0]);
        let mut sphere = capsule.clone();
        sphere.kind = ShapeKind::Sphere;
        sphere.radius = 0.25;
        write_shape(&mut hitbox, &sphere);
        assert_eq!(read_shape(&hitbox).radius, 0.25);
    }

    #[test]
    fn add_hitbox_hurtbox_and_validate() {
        let mut doc = template("sword_qi.json");
        let hb = doc.add_hitbox();
        {
            let hitbox = &mut doc.hitboxes_mut()[hb];
            set_str(hitbox, "id", "editor_probe");
            set_num(hitbox, "base_damage", 12.0);
            set_vec3(hitbox, "offset", [0.0, 1.1, 0.5]);
            let mut shape = read_shape(hitbox);
            shape.kind = ShapeKind::Capsule;
            shape.radius = 0.28;
            write_shape(hitbox, &shape);
            hitbox_fx_set(hitbox, "hit", "qi_hit");
            assert_eq!(hitbox_fx_get(hitbox, "hit"), "qi_hit");
        }
        let ub = doc.add_hurtbox();
        {
            let hurtbox = &mut doc.hurtboxes_mut()[ub];
            set_str(hurtbox, "id", "editor_hurt_probe");
            set_int(hurtbox, "priority", 7);
            let mut shape = read_shape(hurtbox);
            shape.kind = ShapeKind::Box;
            shape.half_extents = [0.3, 0.5, 0.3];
            write_shape(hurtbox, &shape);
        }
        doc.set_response(&ResponseFields {
            hitstun: 0.4,
            hitstop: 0.08,
            ..ResponseFields::default()
        });
        doc.validate().expect("新增体积后仍应合法");
        let back = CombatDoc::from_text(&doc.path, &doc.to_json().unwrap()).unwrap();
        assert_eq!(back.hitboxes().len(), doc.hitboxes().len());
        assert_eq!(back.hurtboxes().len(), doc.hurtboxes().len());
        assert_eq!(back.response().hitstop, 0.08);
        assert!(back.response().blockable);
    }

    #[test]
    fn fx_profile_add_bind_delete_cleans_refs() {
        let mut doc = template("greatsword_hero.json");
        let name = doc.add_fx_profile("assets/combat/fx/hit_spark.ron");
        let hb = doc.add_hitbox();
        hitbox_fx_set(&mut doc.hitboxes_mut()[hb], "hit", &name);
        doc.validate().expect("绑定新档后应合法");
        // 换一个非法的 vfx 路径长度以外的错（缺 effect）应被校验拒绝
        if let Some(profile) = doc.fx_profiles_mut().get_mut(&name) {
            profile["vfx"] =
                json!({"backend": "cpu", "ttl_sec": 0.2, "max_active": 4, "scale": 1.0});
        }
        assert!(doc.validate().is_err(), "缺 effect 应校验失败");
        doc.remove_fx_profile(&name);
        assert!(!doc.fx_profile_ids().iter().any(|n| n == &name));
        assert_eq!(hitbox_fx_get(&doc.hitboxes()[hb], "hit"), "");
        doc.remove_hitbox(hb);
        doc.validate().expect("清理后应重新合法");
    }

    #[test]
    fn save_checks_id_and_file_stem() {
        let mut doc = template("sword_qi.json");
        let dir = std::env::temp_dir().join(format!("r3e_editor_combat_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        doc.path = dir.join("renamed.json");
        doc.dirty = true;
        assert!(doc.save().is_err(), "id 与文件名不一致应拒绝保存");
        doc.path = dir.join("sword_qi.json");
        doc.save().expect("校验通过应可保存");
        let back = CombatDoc::load(&doc.path).expect("可重新加载");
        assert_eq!(back.id(), "sword_qi");
        let _ = std::fs::remove_file(&doc.path);
    }
}
