//! 脸型预设模板（里程碑 6.4）。
//!
//! 预设不是「另存一份完整配方」，而是**在性别默认配方之上打的一组偏置补丁**：
//! 只有真正决定风格的十来个参数被写值，其余全部继承性别默认。这样做的好处是
//! 参数表一旦调整（加参数、改区间、改默认），预设自动跟着走，不会变成八份会腐烂的
//! 硬编码快照；坏处是预设的绝对长相会随默认值漂移，因此本模块把「两两之间差异
//! 可辨」写成契约测试（见 `crates/nh-cli/tests/preset_face_contract.rs`），
//! 谁把预设调得和另一套撞脸，测试会直接失败。
//!
//! 每个补丁值都按参数区间收敛（[`FaceShapeParam::clamp`]），因此表里的数字
//! 即使略带夸张也不会把脸推到越界值上。

use crate::face_shape::{FaceSex, FaceShapeCatalog, FaceShapeRecipe};

/// 预设清单的 schema 标识，写进 `--json` 输出的头部，供宿主判断字段语义。
pub const PRESET_SCHEMA: &str = "nh-face-preset/1";

/// 一套脸型预设。
#[derive(Clone, Copy, Debug)]
pub struct FacePreset {
    /// 稳定 id（落盘、脸码、宿主配置里都用它引用，一经发布不再改）。
    pub id: &'static str,
    /// 展示名。
    pub label: &'static str,
    /// 默认性别域；配方仍可在异性资产上求值（男女同拓扑），只是起点不同。
    pub sex: FaceSex,
    /// 风格分组（中文短语，宿主可直接当筛选项）。
    pub style: &'static str,
    /// 相对性别默认值的绝对补丁：`(参数 id, 目标值)`。
    pub tweaks: &'static [(&'static str, f32)],
}

impl FacePreset {
    /// 生成配方：性别默认值打底，再逐项套补丁（越界值收敛到区间内）。
    ///
    /// 补丁里出现参数表不存在的 id 会被忽略而不是报错——预设表与参数表是两处维护的，
    /// 参数被废弃时应当「少一项偏置」而不是「整套预设崩掉」。
    pub fn recipe(&self, catalog: &FaceShapeCatalog) -> FaceShapeRecipe {
        let mut r = catalog.default_recipe_for(self.sex);
        for (id, v) in self.tweaks {
            if let Some(p) = catalog.params().iter().find(|p| p.id == *id) {
                r.set(id, p.clamp(*v));
            }
        }
        r
    }

    /// JSON 形态（不含求解结果，只描述预设本身）。
    pub fn to_json(&self) -> String {
        let tweaks: Vec<String> = self
            .tweaks
            .iter()
            .map(|(id, v)| format!("{{\"id\":{},\"value\":{:.4}}}", jstr(id), v))
            .collect();
        format!(
            "{{\"id\":{},\"label\":{},\"sex\":{},\"style\":{},\"tweaks\":[{}]}}",
            jstr(self.id),
            jstr(self.label),
            jstr(sex_str(self.sex)),
            jstr(self.style),
            tweaks.join(",")
        )
    }
}

fn sex_str(sex: FaceSex) -> &'static str {
    match sex {
        FaceSex::Male => "male",
        FaceSex::Female => "female",
        FaceSex::Unisex => "unisex",
    }
}

fn jstr(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 八套内置预设：男四套、女四套。
///
/// 取值思路（不是随手给的数字）：
/// - 男性四套沿「骨量 × 年龄感」两个轴铺开：硬朗=大骨量+方下颌、清秀=小骨量+大眼裂、
///   厚重=大骨量+满颊、少年=小骨量+高眼位；
/// - 女性四套沿「锐度 × 甜度」两个轴铺开：清冷=高眼尾+薄唇、甜美=大眼+上扬嘴角、
///   英气=方下颌+粗眉、温婉=圆颊+柔和眼尾；
/// - 材质项只调唇色与眉密度（这两项直接决定观感气质），肤色留中立——肤色属于
///   美术基线，不该被"风格"顺手改掉。
pub const FACE_PRESETS: &[FacePreset] = &[
    FacePreset {
        id: "male-hard",
        label: "男性·硬朗",
        sex: FaceSex::Male,
        style: "硬朗",
        tweaks: &[
            ("face_width", 1.05),
            ("jaw_width", 1.14),
            ("jaw_angle", 1.15),
            ("chin_protrude", 1.10),
            ("cheekbone_height", 1.12),
            ("forehead_slope", 1.10),
            ("eye_size", 0.94),
            ("eye_tilt", 0.94),
            ("nose_width", 1.10),
            ("lip_thickness", 0.90),
            ("brow_density", 0.72),
        ],
    },
    FacePreset {
        id: "male-lean",
        label: "男性·清秀",
        sex: FaceSex::Male,
        style: "清秀",
        tweaks: &[
            ("face_width", 0.95),
            ("jaw_width", 0.92),
            ("chin_point", 1.05),
            ("cheekbone_height", 0.97),
            ("eye_size", 1.04),
            ("eye_depth", 0.97),
            ("nose_width", 0.95),
            ("lip_thickness", 1.05),
            ("brow_density", 0.45),
        ],
    },
    FacePreset {
        id: "male-heavy",
        label: "男性·厚重",
        sex: FaceSex::Male,
        style: "厚重",
        tweaks: &[
            ("face_fullness", 1.14),
            ("jaw_width", 1.16),
            ("forehead_width", 1.10),
            ("chin_protrude", 1.12),
            ("mouth_width", 1.06),
            ("nose_tip_size", 1.10),
            ("eye_depth", 1.08),
            ("lip_thickness", 1.06),
        ],
    },
    FacePreset {
        id: "male-youth",
        label: "男性·少年",
        sex: FaceSex::Male,
        style: "少年",
        tweaks: &[
            ("face_length", 0.97),
            ("jaw_width", 0.95),
            ("jaw_angle", 0.94),
            ("cheekbone_height", 1.06),
            ("eye_position", 1.06),
            ("eye_size", 1.10),
            ("eye_height", 1.06),
            ("nose_tip_up", 1.05),
            ("lip_thickness", 1.02),
        ],
    },
    FacePreset {
        id: "female-cool",
        label: "女性·清冷",
        sex: FaceSex::Female,
        style: "清冷",
        tweaks: &[
            ("jaw_width", 0.95),
            ("cheekbone_height", 1.03),
            ("eye_tilt", 1.08),
            ("eye_size", 0.98),
            ("eye_height", 0.98),
            ("nose_bridge_depth", 1.06),
            ("lip_thickness", 0.92),
            ("lip_color", 0.35),
            ("brow_density", 0.62),
        ],
    },
    FacePreset {
        id: "female-sweet",
        label: "女性·甜美",
        sex: FaceSex::Female,
        style: "甜美",
        tweaks: &[
            ("face_fullness", 1.08),
            ("jaw_width", 0.94),
            ("chin_protrude", 0.95),
            ("eye_size", 1.12),
            ("eye_height", 1.05),
            ("mouth_corner_up", 1.10),
            ("lip_thickness", 1.08),
            ("lip_color", 0.74),
            ("nose_tip_size", 0.94),
        ],
    },
    FacePreset {
        id: "female-valiant",
        label: "女性·英气",
        sex: FaceSex::Female,
        style: "英气",
        tweaks: &[
            ("face_width", 1.02),
            ("jaw_width", 1.06),
            ("jaw_angle", 1.10),
            ("chin_protrude", 1.08),
            ("cheekbone_height", 1.08),
            ("eye_size", 1.02),
            ("eye_tilt", 1.06),
            ("lip_thickness", 0.92),
            ("brow_density", 0.76),
        ],
    },
    FacePreset {
        id: "female-gentle",
        label: "女性·温婉",
        sex: FaceSex::Female,
        style: "温婉",
        tweaks: &[
            ("face_fullness", 1.05),
            ("jaw_width", 0.93),
            ("cheekbone_height", 0.96),
            ("eye_size", 1.05),
            ("eye_tilt", 0.97),
            ("mouth_corner_up", 1.05),
            ("lip_thickness", 1.04),
            ("lip_color", 0.60),
            ("nose_width", 0.94),
        ],
    },
];

/// 全部内置预设。
pub fn presets() -> &'static [FacePreset] {
    FACE_PRESETS
}

/// 按 id 查预设。
pub fn preset(id: &str) -> Option<&'static FacePreset> {
    FACE_PRESETS.iter().find(|p| p.id == id)
}

/// 按性别域筛选（`Unisex` 返回全集，因为男女同拓扑、任意配方都能在两边求值）。
pub fn presets_for(sex: FaceSex) -> Vec<&'static FacePreset> {
    FACE_PRESETS
        .iter()
        .filter(|p| sex == FaceSex::Unisex || p.sex == sex)
        .collect()
}
