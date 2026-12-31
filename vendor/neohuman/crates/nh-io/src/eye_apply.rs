//! 眼球材质槽渲染的 GLB 落地（`nh-eye/1`）。
//!
//! # 为什么不是贴花
//!
//! 默认基座（`default_male_mote3_facefix.glb`）的眼球是**独立网格**：每只眼三个
//! prim，分别用 `lambert24/20/23`（眼白 / 虹膜 / 瞳孔），挂在 `face_eye_l/r` 骨上。
//! 这意味着"改瞳色"根本不需要把颜色烘进脸皮贴图（那会把颧骨也染上一圈），
//! 只要改这三张材质本身即可 —— 颜色天然被几何卡在眼球范围内。
//!
//! # 槽从哪来
//!
//! 槽位（材质下标 → 角色）由工作台按资产识别后**随配方传进来**，这一层不做识别：
//! 识别要用到顶点尺寸与贴图分组，那是 `nh-studio` 载入期已经算过的东西，
//! 在这里重算一遍等于维护两套真相。
//!
//! # 三种着色语义（写进 `extras.neohuman.material.eye.slots[].blend`）
//!
//! | 槽 | blend | 理由 |
//! | --- | --- | --- |
//! | 虹膜 | `multiply` | 虹膜贴图带放射纹理，`baseColorFactor` 乘上去保留细节 |
//! | 瞳孔 | `replace` | 瞳孔贴图接近纯黑，乘法乘不出亮色，只能整块替换 |
//! | 眼白 | `replace` | 只在用户显式开"整球染色"时写；眼白没有需要保留的纹理层次 |
//!
//! `multiply` / `replace` 不是装饰：宿主按这个字段决定要不要丢掉 `baseColorTexture`
//! 的颜色贡献，写错就是"导出是灰的、面板是蓝的"。

use serde_json::{json, Value};

/// 眼球材质段契约版本。
///
/// `/2` 相对 `/1` 新增 `pattern` 段（虹膜花纹 / 瞳孔形状 / 瞳孔大小）与 `pupil_follow`：
/// 这三项是"贴图空间里的解析式图案"，`baseColorFactor` 表达不了，只能以参数形式
/// 随材质一起写出去（视口用的 `EyePaint::shade_iris` 与这里的参数是同一份）。
pub const EYE_SCHEMA: &str = "nh-eye/2";

/// 眼球三槽的角色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EyeSlotRole {
    Sclera,
    Iris,
    Pupil,
}

impl EyeSlotRole {
    /// 契约里的角色名（`extras` 与 `appearance.json` 共用）。
    pub fn as_contract(self) -> &'static str {
        match self {
            Self::Sclera => "sclera",
            Self::Iris => "iris",
            Self::Pupil => "pupil",
        }
    }

    /// 该槽的着色语义，见模块注释的表格。
    pub fn blend(self) -> &'static str {
        match self {
            Self::Iris => "multiply",
            Self::Sclera | Self::Pupil => "replace",
        }
    }
}

/// 一个待染色的槽：glTF materials 下标 + 角色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EyeSlotTarget {
    pub material: usize,
    pub role: EyeSlotRole,
}

/// 一次眼球染色请求。
///
/// 颜色都是**线性**值：`nh-studio` 面板上是 sRGB 8 位，进这里之前已经转过，
/// 两边不换算会在暗部差出一眼可见的偏色。
#[derive(Clone, Debug, PartialEq)]
pub struct EyeTintSpec {
    pub iris: [f32; 3],
    pub pupil: [f32; 3],
    pub sclera: [f32; 3],
    /// 瞳孔染色强度（0 = 保持原瞳孔，1 = 完全用 `pupil`）。
    ///
    /// 三层颜色独立之后，工作台默认传 1.0（瞳孔就是 `pupil` 那个色）；
    /// 只在"瞳孔跟随虹膜"的旧配方里才会看到 0 —— 那种配方由 `pupil_follow` 表达。
    pub pupil_mix: f32,
    /// 眼白染色强度（0 = 不染眼白，链路默认值）
    pub sclera_mix: f32,
    /// 瞳孔是否跟随虹膜（旧行为；新配方默认 `false`，三层各管各的）
    pub pupil_follow: bool,
    /// 虹膜花纹。
    pub weave: nh_customize::IrisWeave,
    /// 花纹强度 0–1。
    pub weave_strength: f32,
    /// 瞳孔形状。
    pub form: nh_customize::PupilForm,
    /// 瞳孔大小倍率。
    pub pupil_scale: f32,
    /// 虹膜高光点强度（细节层 `iris.highlight`；0 = 关闭）。
    pub highlight: f32,
    pub slots: Vec<EyeSlotTarget>,
}

impl EyeTintSpec {
    /// 图案参数（花纹 / 瞳孔形状 / 瞳孔大小）。
    ///
    /// 单独成结构而不是散在 `EyeTintSpec` 里到处取：这份参数只对**虹膜贴图空间**有意义
    /// （瞳孔形状也是画在虹膜 UV 上的），写进 `extras` 时只挂在虹膜槽那一个材质上。
    pub fn pattern_json(&self) -> Value {
        json!({
            "weave": self.weave.as_str(),
            "strength": round6(self.weave_strength),
            "form": self.form.as_str(),
            "pupil_scale": round6(self.pupil_scale),
        })
    }
}

/// 单个槽的落地记录。
#[derive(Clone, Debug, PartialEq)]
pub struct EyeSlotWrite {
    pub material: usize,
    pub name: String,
    pub role: EyeSlotRole,
    pub blend: &'static str,
    pub color: [f32; 3],
}

/// 眼球染色落地报告（进 `extras.neohuman.eye` 与命令行回执）。
#[derive(Clone, Debug, Default)]
pub struct EyeTintReport {
    pub slots: Vec<EyeSlotWrite>,
    /// 找不到的角色：资产没有对应槽（比如这版资产瞳孔并进虹膜贴图）
    pub missing: Vec<&'static str>,
}

impl EyeTintReport {
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "schema": EYE_SCHEMA,
            "slots": self
                .slots
                .iter()
                .map(|w| {
                    json!({
                        "material": w.material,
                        "name": w.name,
                        "role": w.role.as_contract(),
                        "blend": w.blend,
                        "color": [
                            round6(w.color[0]),
                            round6(w.color[1]),
                            round6(w.color[2]),
                        ],
                    })
                })
                .collect::<Vec<_>>(),
            "missing": &self.missing,
            "note": "multiply 槽的 baseColorFactor 乘在贴图上；replace 槽宿主应丢掉贴图颜色直接取色；pattern 只在虹膜槽",
        })
    }
}

fn round6(v: f32) -> f64 {
    (f64::from(v) * 1_000_000.0).round() / 1_000_000.0
}

fn clamp3(c: [f32; 3]) -> [f32; 3] {
    [
        c[0].clamp(0.0, 1.0),
        c[1].clamp(0.0, 1.0),
        c[2].clamp(0.0, 1.0),
    ]
}

/// 眼白贴图的近似基色。`replace` 槽要写"最终绝对色"，就得知道底色：
/// 这三个槽的贴图色是既定的（眼白近白、瞳孔近黑），用常量近似足够，
/// 不必为了 1/255 的差距去解码贴图 —— 那会让导出多依赖一个 BIN 解析步骤。
const SCLERA_BASE: [f32; 3] = [1.0, 1.0, 1.0];
/// 瞳孔贴图近似基色（近黑）。
const PUPIL_BASE: [f32; 3] = [0.0, 0.0, 0.0];

fn lerp3(from: [f32; 3], to: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        from[0] + (to[0] - from[0]) * t,
        from[1] + (to[1] - from[1]) * t,
        from[2] + (to[2] - from[2]) * t,
    ]
}

impl EyeTintSpec {
    /// 转成视口那份着色参数。
    ///
    /// 贴图回写（[`crate::eye_bake`]）要用它：回写必须调**视口同一个**
    /// `shade_iris` / `shade_sclera`，输入也得是同一份 `EyePaint` —— 在这里
    /// 另写一遍字段映射，迟早会和视口漂移成两种颜色。
    ///
    /// `pupil_mix` 是 `/1` 契约的遗留（瞳孔整块替换的强度）；三层独立之后
    /// 视口不再用它，只有 `pupil_follow = false` 的旧配方还靠它表达"淡一点"。
    pub fn paint(&self) -> nh_customize::EyePaint {
        let pupil = if self.pupil_mix > 0.0 {
            lerp3(PUPIL_BASE, self.pupil, self.pupil_mix)
        } else {
            PUPIL_BASE
        };
        nh_customize::EyePaint {
            iris: glam::Vec3::from(clamp3(self.iris)),
            pupil: glam::Vec3::from(clamp3(pupil)),
            sclera: glam::Vec3::from(clamp3(self.sclera)),
            sclera_mix: self.sclera_mix.clamp(0.0, 1.0),
            pupil_follow: self.pupil_follow,
            weave: self.weave,
            weave_strength: self.weave_strength.clamp(0.0, 1.0),
            form: self.form,
            pupil_scale: self.pupil_scale,
            highlight: self.highlight.clamp(0.0, 1.0),
        }
    }

    /// 某角色在导出里应该落成什么颜色。眼白 / 瞳孔没开染色时返回 `None` ——
    /// 不写就是"原色直出"，写个白色因子上去反而让宿主以为被改过。
    ///
    /// 三种槽的取值口算规则必须与视口一致，否则"面板看着淡淡的、导出整块通红"：
    /// * 虹膜是乘子，直接给 `iris`；
    /// * 瞳孔 / 眼白是替换色，按视口的 `base.lerp(target, mix)` 先算出**最终色**
    ///   （`mix` 是强度，不是透明度），再整块替换。
    pub fn color_of(&self, role: EyeSlotRole) -> Option<[f32; 3]> {
        match role {
            EyeSlotRole::Iris => Some(clamp3(self.iris)),
            EyeSlotRole::Pupil => {
                if self.pupil_mix > 0.0 {
                    Some(clamp3(lerp3(PUPIL_BASE, self.pupil, self.pupil_mix)))
                } else {
                    None
                }
            }
            EyeSlotRole::Sclera => {
                if self.sclera_mix > 0.0 {
                    Some(clamp3(lerp3(SCLERA_BASE, self.sclera, self.sclera_mix)))
                } else {
                    None
                }
            }
        }
    }
}

/// 把眼球染色写进 glTF 文档。`spec` 为空槽或颜色全不需要时返回空报告（不改文档）。
///
/// 幂等：每个槽只做绝对覆盖，同一份请求写一次与写十次逐字节相同 ——
/// 这与 `material_apply` 的口径一致，`emit` 的"同配方两次产出完全一致"依赖它。
pub fn apply_eye_tint(json: &mut Value, spec: &EyeTintSpec) -> EyeTintReport {
    let mut report = EyeTintReport::default();
    if spec.slots.is_empty() {
        return report;
    }
    let material_count = json["materials"].as_array().map_or(0, |a| a.len());
    for target in &spec.slots {
        if target.material >= material_count {
            report.missing.push(target.role.as_contract());
            continue;
        }
        let Some(color) = spec.color_of(target.role) else {
            continue;
        };
        let name = json["materials"][target.material]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mat = &mut json["materials"][target.material];
        if !mat["pbrMetallicRoughness"].is_object() {
            mat["pbrMetallicRoughness"] = json!({});
        }
        mat["pbrMetallicRoughness"]["baseColorFactor"] =
            json!([round6(color[0]), round6(color[1]), round6(color[2]), 1.0]);
        // 槽角色 + 语义写在材质自己身上：引擎遍历材质就能找到"这颗是虹膜"，
        // 不必回去解析根 extras 的那张大表。
        let mut eye = json!({
            "schema": EYE_SCHEMA,
            "role": target.role.as_contract(),
            "blend": target.role.blend(),
            "pupil_follow": spec.pupil_follow,
        });
        // 花纹与瞳孔形状都画在虹膜贴图空间，只有虹膜槽需要带这份参数；
        // 三个槽都写一遍会让人误以为瞳孔槽自己也能画花纹。
        if target.role == EyeSlotRole::Iris {
            eye["pattern"] = spec.pattern_json();
        }
        mat["extras"]["neohuman"]["eye"] = eye;
        report.slots.push(EyeSlotWrite {
            material: target.material,
            name,
            role: target.role,
            blend: target.role.blend(),
            color,
        });
    }
    // 没被染的角色如实记成 missing：静默空着会让下游以为"染了但没效果"。
    for role in [EyeSlotRole::Iris, EyeSlotRole::Pupil, EyeSlotRole::Sclera] {
        let wrote = report.slots.iter().any(|w| w.role == role);
        let wanted = spec.color_of(role).is_some();
        if wanted && !wrote && !report.missing.contains(&role.as_contract()) {
            report.missing.push(role.as_contract());
        }
    }
    report
}

#[cfg(test)]
#[path = "eye_apply_tests.rs"]
mod eye_apply_tests;
