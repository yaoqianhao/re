//! 实时捏脸求值：把 [`FaceShapeCatalog`] 的求值结果在内存里叠到**一帧** `Pose` 上。
//!
//! 定位：滑杆拖动时每帧都要重算，因此本模块**只读不写盘、不改入参 `base`**，
//! 每次 [`LiveShape::evaluate`] 都从 `base` 克隆后重新施加，天然幂等 —— 同一配方
//! 无论以什么顺序、拖动多少次设置进去，得到的 `Pose` 都与一次性设值逐位一致。
//!
//! 与既有能力的接缝：
//! - 骨骼偏移沿用 [`crate::rig::FaceRig::apply_offsets`]（`rest.composed(off)`），语义与表情层完全一致；
//! - morph 权重按 `SkeletalMesh::morph_index` 映射到 `Pose::morph` 索引，未建资产的 morph
//!   只计入 `stats`，绝不 panic（美术没做 key 时滑杆照拖不崩）；
//! - 材质标量（肤色 / 粗糙度 / 唇色等）不参与几何，原样透出到 `stats.materials`。
//!
//! 典型用法（拖杆逐帧预览）：
//! ```ignore
//! let mut live = LiveShape::new(FaceShapeCatalog::default_human());
//! live.set("jaw_width", 1.12)?;          // 拖动过程中反复调用
//! let preview = live.evaluate(&rig, &mesh, &base_pose);
//! // preview.pose 直接喂渲染 / 蒙皮；preview.stats 用于滑杆旁的缺失提示
//! let json = live.recipe_json();          // 松手落盘
//! ```

use std::fmt;

use nh_anim::Pose;
use nh_core::Transform;
use nh_customize::{FaceShapeCatalog, FaceShapeRecipe};
use nh_mesh::SkeletalMesh;

use crate::rig::FaceRig;

/// 实时求值错误。未知参数 id 一律显式报错，不做静默丢弃。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveShapeError {
    /// 参数 id 不在参数表里（typo / 旧版本存档 / 跨角色复用）。
    UnknownParam(String),
    /// 数值为 NaN / 无穷，无法参与求值。
    InvalidValue { id: String },
    /// 配方 JSON 解析失败。
    BadRecipeJson(String),
}

impl fmt::Display for LiveShapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownParam(id) => write!(f, "unknown face shape param `{id}`"),
            Self::InvalidValue { id } => write!(f, "face shape param `{id}` is not finite"),
            Self::BadRecipeJson(msg) => write!(f, "bad face shape recipe json: {msg}"),
        }
    }
}

impl std::error::Error for LiveShapeError {}

/// 单帧求值统计。滑杆面板据此展示「哪些驱动没落地」，全部为只读信息。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreviewStats {
    /// 本次参与求值的参数个数（配方里显式设置的条数）。
    pub params_applied: usize,
    /// 成功施加到 `Pose` 上的骨骼偏移条数。
    pub bones_applied: usize,
    /// 未能施加的骨骼名：rig 未绑定，或目标骨骼索引超出 `Pose` 长度。
    pub bones_unbound: Vec<String>,
    /// 成功写进 `Pose::morph` 的 morph 条数。
    pub morphs_applied: usize,
    /// 网格上找不到同名 morph target 的 morph 名（美术未建 key）。
    pub morphs_missing: Vec<String>,
    /// 材质标量，原样透出（`FaceShapeCatalog::evaluate` 的 `materials` 桶）。
    pub materials: Vec<(String, f32)>,
}

impl PreviewStats {
    /// 是否存在「拖了但没反应」的驱动，供 UI 高亮提示。
    pub fn has_gaps(&self) -> bool {
        !self.bones_unbound.is_empty() || !self.morphs_missing.is_empty()
    }
}

/// 一帧预览结果：新姿态 + 统计。`pose` 是 `base` 的克隆后代，`base` 本身不变。
#[derive(Clone, Debug)]
pub struct PreviewPose {
    pub pose: Pose,
    pub stats: PreviewStats,
}

/// 内存内实时捏脸状态：参数表 + 当前配方。
#[derive(Clone, Debug)]
pub struct LiveShape {
    catalog: FaceShapeCatalog,
    recipe: FaceShapeRecipe,
    /// `load_recipe_json` 时被跳过的未知 id（错误不致命，但要能回显给用户）。
    ignored: Vec<String>,
}

impl LiveShape {
    pub fn new(catalog: FaceShapeCatalog) -> Self {
        Self {
            catalog,
            recipe: FaceShapeRecipe::new(),
            ignored: Vec::new(),
        }
    }

    /// 用参数表默认值起始（等价于「未动过任何滑杆」的角色）。
    pub fn with_defaults(catalog: FaceShapeCatalog) -> Self {
        let recipe = catalog.default_recipe();
        Self {
            catalog,
            recipe,
            ignored: Vec::new(),
        }
    }

    pub fn catalog(&self) -> &FaceShapeCatalog {
        &self.catalog
    }

    /// 上一次 `load_recipe_json` 跳过的未知 id（清空后返回空表）。
    pub fn ignored(&self) -> &[String] {
        &self.ignored
    }

    /// 设置一个参数。值按参数表 `[min, max]` 限幅后写入，返回实际生效值。
    pub fn set(&mut self, id: &str, value: f32) -> Result<f32, LiveShapeError> {
        let param = self
            .catalog
            .get(id)
            .ok_or_else(|| LiveShapeError::UnknownParam(id.to_string()))?;
        if !value.is_finite() {
            return Err(LiveShapeError::InvalidValue { id: id.to_string() });
        }
        let v = param.clamp(value);
        self.recipe.set(id, v);
        Ok(v)
    }

    /// 读取当前值：未显式设置过时回落到参数表默认值（与 `evaluate` 口径一致）。
    pub fn get(&self, id: &str) -> Option<f32> {
        let param = self.catalog.get(id)?;
        Some(self.recipe.get(id).unwrap_or(param.default))
    }

    /// 把某个参数恢复成默认值（等价于从配方里删掉该条）。
    pub fn reset(&mut self, id: &str) -> Result<f32, LiveShapeError> {
        let param = self
            .catalog
            .get(id)
            .ok_or_else(|| LiveShapeError::UnknownParam(id.to_string()))?;
        self.recipe.values.remove(id);
        Ok(param.default)
    }

    /// 当前全局幅度倍率（1.0 = 骨骼偏移按标定常量原值落地）。
    pub fn amplitude(&self) -> f32 {
        self.recipe.amplitude
    }

    /// 设置全局幅度倍率。越界收敛到 `[AMPLITUDE_MIN, AMPLITUDE_MAX]` 并返回生效值；
    /// 非法值（NaN/∞）回落 1.0，不报错——滑块和管道都不该被一个脏值卡死。
    pub fn set_amplitude(&mut self, value: f32) -> f32 {
        self.recipe.set_amplitude(value)
    }

    /// 当前配方快照（可直接落盘 / 跨角色迁移）。
    pub fn recipe(&self) -> FaceShapeRecipe {
        self.recipe.clone()
    }

    pub fn recipe_json(&self) -> String {
        self.recipe.to_json()
    }

    /// 加载配方 JSON：覆盖当前配方。未知 id 进 `ignored` 清单并在返回值里报出，
    /// 但**不中断**加载（旧存档遇到新版本删掉的参数仍能读进来）。
    pub fn load_recipe_json(&mut self, s: &str) -> Result<Vec<String>, LiveShapeError> {
        let parsed = FaceShapeRecipe::from_json(s)
            .map_err(|e| LiveShapeError::BadRecipeJson(e.to_string()))?;
        let mut ignored = Vec::new();
        let mut recipe = FaceShapeRecipe::new();
        // 倍率是配方的一部分：载入存档必须连它一起恢复，否则同一个配方换台机器幅度就变了。
        recipe.set_amplitude(parsed.amplitude);
        // BTreeMap 迭代有序，忽略清单按 id 字典序输出，便于比对。
        for (id, raw) in parsed.entries() {
            match self.catalog.get(id) {
                Some(param) => {
                    let v = if raw.is_finite() { raw } else { param.default };
                    recipe.set(id, param.clamp(v));
                }
                None => ignored.push(id.to_string()),
            }
        }
        self.recipe = recipe;
        self.ignored = ignored.clone();
        Ok(ignored)
    }

    /// 帧内求值：克隆 `base`，叠加骨骼偏移与 morph 权重，返回新姿态与统计。
    ///
    /// `base` 不会被修改；同一个 `LiveShape` 对同一个 `base` 反复调用结果逐位一致。
    pub fn evaluate(&self, rig: &FaceRig, mesh: &SkeletalMesh, base: &Pose) -> PreviewPose {
        let out = self.catalog.evaluate(&self.recipe);

        let mut pose = base.clone();
        let mut stats = PreviewStats {
            params_applied: self.recipe.len(),
            materials: out.materials.clone(),
            ..PreviewStats::default()
        };

        // 骨骼：先筛出真正能落地的偏移，再整批交给 FaceRig，语义与表情层完全一致。
        let mut bound: Vec<(String, Transform)> = Vec::with_capacity(out.bones.len());
        for (name, off) in &out.bones {
            match rig.binding(name) {
                Some(b) if (b.bone as usize) < pose.locals.len() => {
                    bound.push((name.clone(), *off))
                }
                _ => stats.bones_unbound.push(name.clone()),
            }
        }
        stats.bones_applied = bound.len();
        rig.apply_offsets(&bound, &mut pose);

        // morph：按名字映射到 Pose::morph 索引；没建 key 的只记账。
        for (name, weight) in &out.morphs {
            match mesh.morph_index(name) {
                Some(index) => {
                    pose.set_morph(index, *weight);
                    stats.morphs_applied += 1;
                }
                None => stats.morphs_missing.push(name.clone()),
            }
        }

        PreviewPose { pose, stats }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::FACE_BONES;
    use glam::Vec3;
    use nh_mesh::{MeshLod, MorphTarget, SkeletalMesh};
    use nh_skeleton::Skeleton;

    fn rigged() -> (Skeleton, FaceRig) {
        let mut s = Skeleton::new("SK_Test");
        s.add_bone("root", None, Transform::IDENTITY).unwrap();
        s.add_bone(
            "head",
            Some(0),
            Transform::from_translation(Vec3::new(0.0, 1.6, 0.0)),
        )
        .unwrap();
        let rig = FaceRig::install(&mut s, "head", 1.0).unwrap();
        assert_eq!(rig.bone_names().len(), FACE_BONES.len());
        (s, rig)
    }

    /// 只建部分 shape_* morph，用来验证「缺资产不 panic」。
    fn mesh_with_some_morphs() -> SkeletalMesh {
        let mut mesh = SkeletalMesh::new("SKM_Test", "SK_Test");
        let mut lod = MeshLod::new();
        lod.morph_targets
            .push(MorphTarget::new("shape_face_width", 0));
        lod.morph_targets
            .push(MorphTarget::new("shape_nose_tip", 0));
        mesh.lods[0] = lod;
        mesh
    }

    fn catalog() -> FaceShapeCatalog {
        FaceShapeCatalog::default_human()
    }

    fn bits(pose: &Pose) -> Vec<u64> {
        pose.locals
            .iter()
            .flat_map(|t| {
                let (x, y, z) = t.translation.into();
                let (rx, ry, rz, rw) = t.rotation.into();
                let (sx, sy, sz) = t.scale.into();
                [x, y, z, rx, ry, rz, rw, sx, sy, sz].map(|v| f32::to_bits(v) as u64)
            })
            .collect()
    }

    #[test]
    fn evaluate_is_idempotent_across_orders() {
        let (s, rig) = rigged();
        let mesh = mesh_with_some_morphs();
        let base = Pose::rest_with_morphs(&s, 2);

        let steps = [
            ("face_width", 1.12),
            ("jaw_width", 0.86),
            ("nose_tip_size", 1.18),
            ("skin_tone", 0.32),
            ("face_width", 1.05),
            ("eye_size", 1.2),
        ];

        let mut a = LiveShape::new(catalog());
        for (id, v) in steps {
            a.set(id, v).unwrap();
        }
        // 反复拖到同一值 + 反向顺序重设，模拟滑杆来回抖动
        for (id, v) in steps.iter().rev() {
            a.set(id, *v).unwrap();
        }
        for (id, v) in steps {
            a.set(id, v).unwrap();
            a.set(id, v).unwrap();
        }

        let mut b = LiveShape::new(catalog());
        b.set("eye_size", 1.2).unwrap();
        b.set("skin_tone", 0.32).unwrap();
        b.set("nose_tip_size", 1.18).unwrap();
        b.set("face_width", 1.05).unwrap();
        b.set("jaw_width", 0.86).unwrap();

        let pa = a.evaluate(&rig, &mesh, &base);
        let pb = b.evaluate(&rig, &mesh, &base);
        assert_eq!(bits(&pa.pose), bits(&pb.pose));

        // 再跑一遍同一个 LiveShape：无漂移
        let pa2 = a.evaluate(&rig, &mesh, &base);
        assert_eq!(bits(&pa.pose), bits(&pa2.pose));
    }

    #[test]
    fn base_pose_is_not_mutated() {
        let (s, rig) = rigged();
        let mesh = mesh_with_some_morphs();
        let base = Pose::rest_with_morphs(&s, 2);
        let before = bits(&base);
        let before_morph = base.morph.clone();

        let mut live = LiveShape::new(catalog());
        live.set("face_width", 1.15).unwrap();
        live.set("nose_tip_size", 1.2).unwrap();
        let preview = live.evaluate(&rig, &mesh, &base);

        assert_eq!(bits(&base), before);
        assert_eq!(base.morph, before_morph);
        assert_ne!(bits(&preview.pose), before, "预览应当真的产生形变");
    }

    #[test]
    fn unbound_bone_and_missing_morph_only_counted() {
        let (s, rig) = rigged();
        // 只保留 root + head 两根骨的「短 Pose」，模拟 base 与 rig 版本不一致：
        // 面部骨索引全部越界，应只计入 stats 而不是 panic。
        // 注意宿主骨 head（索引 1）仍在范围内，它是 E2-a 起脸宽/脸高的真实驱动骨，
        // 所以「可落地」的恰好只有 head 这一条，不是零条。
        let short = Pose {
            locals: s.bones()[..2].iter().map(|b| b.rest_local).collect(),
            morph: Vec::new(),
        };

        let mesh = mesh_with_some_morphs();
        let mut live = LiveShape::new(catalog());
        live.set("face_width", 1.1).unwrap(); // 驱动 face_cheek_l/r → 超出短 Pose
        live.set("nose_tip_size", 1.2).unwrap(); // 网格有 shape_nose_tip
        live.set("double_eyelid", 1.0).unwrap(); // 网格没有 shape_double_eyelid
        live.set("lip_color", 0.8).unwrap(); // 材质桶

        let preview = live.evaluate(&rig, &mesh, &short);
        // 短 Pose 里只有 head 在范围内 → 仅 1 条落地（且必须是 head，不能是面骨）
        assert_eq!(
            preview.stats.bones_applied, 1,
            "短 Pose 下只有宿主骨 head 能落地: unbound={:?}",
            preview.stats.bones_unbound
        );
        assert!(
            !preview.stats.bones_unbound.iter().any(|n| n == "head"),
            "宿主骨 head 不应被计为未绑定"
        );
        for name in ["face_cheek_l", "face_cheek_r"] {
            assert!(
                preview.stats.bones_unbound.iter().any(|n| n == name),
                "短 Pose 应把越界骨骼计入 unbound: {:?}",
                preview.stats.bones_unbound
            );
        }
        assert_eq!(preview.stats.morphs_applied, 2);
        assert!(
            preview
                .stats
                .morphs_missing
                .iter()
                .any(|n| n == "shape_double_eyelid"),
            "缺 key 的 morph 应进 missing: {:?}",
            preview.stats.morphs_missing
        );
        assert!(preview.stats.has_gaps());
        // 正常长度的 Pose 下骨骼全部落地、无缺口骨骼
        let full = Pose::rest_with_morphs(&s, 2);
        let ok = live.evaluate(&rig, &mesh, &full);
        assert!(ok.stats.bones_applied > 0);
        assert!(
            ok.stats.bones_unbound.is_empty(),
            "全量 Pose 不应有未绑定骨骼: {:?}",
            ok.stats.bones_unbound
        );
    }

    #[test]
    fn materials_pass_through() {
        let (s, rig) = rigged();
        let mesh = mesh_with_some_morphs();
        let base = Pose::rest_with_morphs(&s, 2);

        let mut live = LiveShape::new(catalog());
        live.set("skin_tone", 0.25).unwrap();
        live.set("lip_color", 0.75).unwrap();
        let preview = live.evaluate(&rig, &mesh, &base);

        let expected = catalog().evaluate(&live.recipe());
        assert_eq!(preview.stats.materials, expected.materials);
        let tone = preview
            .stats
            .materials
            .iter()
            .find(|(n, _)| n == "mat_skin_tone")
            .map(|(_, v)| *v);
        assert!((tone.unwrap_or(-1.0) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn unknown_param_is_rejected_not_dropped() {
        let mut live = LiveShape::new(catalog());
        let err = live.set("no_such_slider", 1.0).unwrap_err();
        assert_eq!(err, LiveShapeError::UnknownParam("no_such_slider".into()));
        assert_eq!(live.recipe().len(), 0);

        live.set("face_width", 1.05).unwrap();
        let err = live.set("face_width", f32::NAN).unwrap_err();
        assert!(matches!(err, LiveShapeError::InvalidValue { .. }));
        // 报错不影响已有值
        assert!((live.get("face_width").unwrap() - 1.05).abs() < 1e-6);
    }

    #[test]
    fn load_recipe_json_lists_unknown_ids() {
        let mut live = LiveShape::new(catalog());
        let json = r#"{"values":{"face_width":1.10,"gone_param":0.5,"nose_height":0.95}}"#;
        let ignored = live.load_recipe_json(json).unwrap();
        assert_eq!(ignored, vec!["gone_param".to_string()]);
        assert_eq!(live.ignored(), &["gone_param".to_string()]);
        assert_eq!(live.recipe().len(), 2);
        assert!((live.get("face_width").unwrap() - 1.10).abs() < 1e-6);

        // 往返稳定：导出再导入，结果逐位一致（幂等落盘）
        let round = live.recipe_json();
        let mut again = LiveShape::new(catalog());
        assert!(again.load_recipe_json(&round).unwrap().is_empty());
        let (s, rig) = rigged();
        let mesh = mesh_with_some_morphs();
        let base = Pose::rest_with_morphs(&s, 2);
        assert_eq!(
            bits(&live.evaluate(&rig, &mesh, &base).pose),
            bits(&again.evaluate(&rig, &mesh, &base).pose)
        );

        assert!(live.load_recipe_json("not json").is_err());
    }

    #[test]
    fn values_are_clamped_to_param_range() {
        let mut live = LiveShape::new(catalog());
        let v = live.set("eye_size", 99.0).unwrap();
        assert!((v - 1.25).abs() < 1e-6, "eye_size 上限 1.25，实际 {v}");
        let v = live.set("eye_size", -5.0).unwrap();
        assert!((v - 0.75).abs() < 1e-6, "eye_size 下限 0.75，实际 {v}");
    }

    #[test]
    fn amplitude_round_trips_through_recipe_json() {
        let mut live = LiveShape::new(catalog());
        assert!((live.amplitude() - 1.0).abs() < 1e-6, "默认必须是 1.0");
        let applied = live.set_amplitude(2.5);
        assert!((applied - 2.5).abs() < 1e-6);
        live.set("face_width", 1.10).unwrap();

        // 存档里必须带倍率，换一台机器读回来幅度不能变
        let json = live.recipe_json();
        let mut again = LiveShape::new(catalog());
        assert!(again.load_recipe_json(&json).unwrap().is_empty());
        assert!((again.amplitude() - 2.5).abs() < 1e-6);

        let (s, rig) = rigged();
        let mesh = mesh_with_some_morphs();
        let base = Pose::rest_with_morphs(&s, 2);
        assert_eq!(
            bits(&live.evaluate(&rig, &mesh, &base).pose),
            bits(&again.evaluate(&rig, &mesh, &base).pose)
        );
    }

    #[test]
    fn amplitude_is_clamped_and_junk_falls_back_to_one() {
        let mut live = LiveShape::new(catalog());
        assert!((live.set_amplitude(-3.0) - 0.0).abs() < 1e-6);
        assert!((live.set_amplitude(99.0) - 5.0).abs() < 1e-6);
        assert!((live.set_amplitude(f32::NAN) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn default_human_catalog_has_expected_size() {
        // 39 是 M3 补口后的数；P2 的眼型细化 + 唇形细化各加 4 项，落到 47；
        // P5 的耳形细化再加 5 项（耳尖/耳长/耳廓外张/耳垂/耳轮），落到 52；
        // P6 的指甲 5 项（底色/花纹/花纹色/尺度/光泽）收尾，落到 57。
        assert_eq!(catalog().params().len(), 57);
    }
}
