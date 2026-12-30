//! 体型参数表：22 个参数 / 四个组 / **两条通道**。
//!
//! 语义依据《neohuman 角色定制系统需求》第八节（动画零影响 P0 硬原则）：
//!
//! - **通道 A：根节点外部缩放**。只承载身高，不写任何骨骼字段；
//! - **通道 B：顶点形态键（rest pose 烘焙）**。承载腿长、小腿、躯干、颈、上臂、臂展、
//!   头身比、手长、脚长、肩斜，以及全部围度 / 体量参数。
//!
//! 因此本表的 22 个参数**没有任何一个**会写骨骼局部 TRS。`BodyRule` 里
//! `GlobalLength / Segments / LeafScale / Rotate` 四个骨骼型变体仍然保留，但只用于
//! 「回归检测」——参数表或外部配方一旦命中，[`BodyCatalog::violations`] 与
//! [`crate::solve::solve_body`] 会直接报错，绝不静默求值（M1.5）。
//!
//! 命名空间是硬约束：体型 morph 一律 `nh_body_` 前缀，既不以 `shape_` 开头（那是捏脸
//! 静态形态键的命名空间），也不与 ARKit 52 通道同名。冲突检测见
//! [`BodyCatalog::namespace_conflicts`]，由 `emit` 在真实资产上再跑一遍。

use nh_customize::{BoneDriver, BoneOffsetSpec, MorphDriver};

/// 体型子契约版本。
///
/// `nh-body/1` → `nh-body/2`：骨骼写入通道整体废弃（`bones` 恒为空），
/// 身高改由 `root_scale` 承载，长度 / 比例参数全部改为形态键。字段语义不兼容，故升版。
pub const BODY_SCHEMA: &str = "nh-body/2";

/// 体型 morph 统一前缀（与 face 的 `shape_*`、ARKit 52 通道隔离）。
pub const BODY_MORPH_PREFIX: &str = "nh_body_";

/// 方案里身高参数的标定基准（米）。
pub const REFERENCE_HEIGHT: f32 = 1.75;

/// 参数分组。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyGroup {
    /// 长度：腿长 / 小腿 / 躯干 / 颈 / 上臂 / 臂展（身高单列，走根缩放）。
    Length,
    /// 横向：围度 / 宽度，纯 morph。
    Width,
    /// 比例：头身比、手长、脚长、肩斜。
    Proportion,
    /// 体量：肌肉 / 脂肪 / 局部体块。
    Volume,
    /// 肌肉线条：锚在骨关节上的定域隆起 / 沟壑（胸肌、腹肌、背阔肌等）。
    /// 与 Volume 的区别是「有方向有块形」，不只加围度。
    Anatomy,
    /// 手臂腿：四肢的肌肉峰值与分割线（三角肌、二头肌、股四头肌、腓肠肌等）。
    /// 与 Anatomy 同一套解剖块算法，拆成独立分组只因界面上躯干与四肢要分页看。
    Limbs,
}

impl BodyGroup {
    pub fn label(self) -> &'static str {
        match self {
            BodyGroup::Length => "长度",
            BodyGroup::Width => "横向",
            BodyGroup::Proportion => "比例",
            BodyGroup::Volume => "体量",
            BodyGroup::Anatomy => "肌肉线条",
            BodyGroup::Limbs => "手臂腿",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            BodyGroup::Length => "length",
            BodyGroup::Width => "width",
            BodyGroup::Proportion => "proportion",
            BodyGroup::Volume => "volume",
            BodyGroup::Anatomy => "anatomy",
            BodyGroup::Limbs => "limbs",
        }
    }

    /// 面板分组顺序（长度 → 横向 → 比例 → 体量 → 肌肉线条 → 手臂腿）。
    ///
    /// 与参数在 `params` 里的物理顺序**解耦**：参数表是按「先长度后围度」的历史顺序
    /// 追加出来的，末两组恰好反着排，界面若跟着物理顺序走会把「比例」挤到最底下。
    pub const ALL: [BodyGroup; 6] = [
        BodyGroup::Length,
        BodyGroup::Width,
        BodyGroup::Proportion,
        BodyGroup::Volume,
        BodyGroup::Anatomy,
        BodyGroup::Limbs,
    ];

    /// 在面板里的排序位（未知分组排最后，保持稳定）。
    pub fn order(self) -> usize {
        Self::ALL
            .iter()
            .position(|group| *group == self)
            .unwrap_or(Self::ALL.len())
    }
}

/// 参数的驱动通道。M1 之后只允许这两种，且都不碰骨骼局部 TRS。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyChannel {
    /// 根节点外部缩放（只用于身高）。
    Root,
    /// 顶点形态键。
    Morph,
}

impl BodyChannel {
    pub fn key(self) -> &'static str {
        match self {
            BodyChannel::Root => "root",
            BodyChannel::Morph => "morph",
        }
    }
}

/// 参数的具体算法。
#[derive(Clone, Copy, Debug)]
pub enum BodyRule {
    /// **通道 A**：根节点外部缩放（脚底为 pivot）。只允许身高使用。
    RootScale,
    /// **通道 B**：纯形态键，无骨骼写入。权重符号由 [`BodyParam::signed`] 决定。
    MorphOnly,

    // ---- 以下四个是 `nh-body/1` 的骨骼型算法，已废弃 ----
    // 保留枚举变体仅为「检测到即报错」，不要在新参数里使用。
    /// 已废弃：缩放全部骨长锚点的 `translation`。
    GlobalLength,
    /// 已废弃：缩放指定锚点的 `translation`。
    Segments(&'static [&'static str]),
    /// 已废弃：叶端骨等向 `scale`。
    LeafScale(&'static [&'static str], f32),
    /// 已废弃：骨局部旋转。
    Rotate(&'static [(&'static str, [f32; 3], f32)]),
}

impl BodyRule {
    pub fn key(&self) -> &'static str {
        match self {
            BodyRule::RootScale => "root_scale",
            BodyRule::MorphOnly => "morph",
            BodyRule::GlobalLength => "global_length",
            BodyRule::Segments(_) => "segments",
            BodyRule::LeafScale(..) => "leaf_scale",
            BodyRule::Rotate(_) => "rotate",
        }
    }

    /// 是否会在骨骼上写局部 TRS。`true` 即违反第八节 P0 硬原则。
    pub fn is_skeleton_driven(&self) -> bool {
        matches!(
            self,
            BodyRule::GlobalLength
                | BodyRule::Segments(_)
                | BodyRule::LeafScale(..)
                | BodyRule::Rotate(_)
        )
    }
}

/// 历史骨长锚点（`nh-body/1` 时代 GlobalLength 改写的 20 根骨）。
///
/// M1 起**不再写入任何字节**，保留常量只为两件事：① 回归测试逐骨断言它们与基线相等；
/// ② 报告里列出「曾经被改写、现在必须保持不变」的骨清单。
pub const GLOBAL_LENGTH_ANCHORS: [&str; 20] = [
    "pelvis",
    "spine_01",
    "spine_02",
    "spine_03",
    "neck_01",
    "head",
    "clavicle_l",
    "clavicle_r",
    "upperarm_l",
    "upperarm_r",
    "lowerarm_l",
    "lowerarm_r",
    "hand_l",
    "hand_r",
    "thigh_l",
    "thigh_r",
    "calf_l",
    "calf_r",
    "foot_l",
    "foot_r",
];

/// 单个体型参数。
#[derive(Clone, Debug)]
pub struct BodyParam {
    pub id: &'static str,
    pub label: &'static str,
    pub group: BodyGroup,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub rule: BodyRule,
    /// 该参数驱动的形态键名（除身高外全部有）。
    pub morph: Option<&'static str>,
    /// morph 权重为 1 时写入的权重（几何幅度在烘焙时定，这里恒 1.0）。
    pub at_max: f32,
    /// 形态键权重是否**有符号**：`true` = 参数以 `default` 为中性点、
    /// 权重落 -1..1（缩小为负、放大为正）；`false` = 0..1 单向（围度 / 体量）。
    pub signed: bool,
}

impl BodyParam {
    pub fn channel(&self) -> BodyChannel {
        match self.rule {
            BodyRule::RootScale => BodyChannel::Root,
            _ => BodyChannel::Morph,
        }
    }

    pub fn clamp(&self, v: f32) -> f32 {
        v.clamp(self.min, self.max)
    }

    /// 参数归一化到 [-1, 1]：0 = 默认值，±1 = 两端。与捏脸 `blend_factor` 同口径。
    pub fn blend_factor(&self, v: f32) -> f32 {
        if v >= self.default {
            let span = self.max - self.default;
            if span.abs() < 1e-6 {
                0.0
            } else {
                ((v - self.default) / span).clamp(0.0, 1.0)
            }
        } else {
            let span = self.default - self.min;
            if span.abs() < 1e-6 {
                0.0
            } else {
                -((self.default - v) / span).clamp(0.0, 1.0)
            }
        }
    }

    /// 骨骼通道要写入的骨名。M1 之后恒为空；只有误用废弃变体时才会返回清单，
    /// 供报错信息点名「哪个参数想动哪根骨」。
    pub fn bone_targets(&self) -> Vec<&'static str> {
        match self.rule {
            BodyRule::GlobalLength => GLOBAL_LENGTH_ANCHORS.to_vec(),
            BodyRule::Segments(list) => list.to_vec(),
            BodyRule::LeafScale(list, _) => list.to_vec(),
            BodyRule::Rotate(list) => list.iter().map(|(b, _, _)| *b).collect(),
            BodyRule::RootScale | BodyRule::MorphOnly => Vec::new(),
        }
    }
}

/// 参数表被违规构造出来的一条记录（参数 id + 违规的骨骼型算法）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyViolation {
    pub param: String,
    pub rule: &'static str,
    pub bones: Vec<String>,
}

impl BodyViolation {
    pub fn message(&self) -> String {
        let bones = if self.bones.is_empty() {
            "（无骨清单）".to_string()
        } else {
            self.bones.join("、")
        };
        format!(
            "参数 `{}` 使用已废弃的骨骼型算法 `{}`，会写骨骼局部 TRS（{}），违反动画零影响硬原则",
            self.param, self.rule, bones
        )
    }
}

/// 体型参数表。
#[derive(Clone, Debug)]
pub struct BodyCatalog {
    pub params: Vec<BodyParam>,
}

impl Default for BodyCatalog {
    fn default() -> Self {
        Self::default_human()
    }
}

fn bone_driver(bone: &str) -> BoneDriver {
    BoneDriver::new(bone, BoneOffsetSpec::default(), BoneOffsetSpec::default())
}

impl BodyCatalog {
    /// 标准人形体型表（36 参数）。
    pub fn default_human() -> Self {
        // 围度 / 体量参数统一用 0..1 滑块：default = 0 表示「不启用该形态键」，
        // 这样单个 morph 就能覆盖整个参数域（不需要正/负两个键）。
        let mut params = Vec::with_capacity(28);
        params.push(BodyParam {
            id: "overall_height",
            label: "身高",
            group: BodyGroup::Length,
            min: 1.40,
            max: 2.10,
            default: REFERENCE_HEIGHT,
            rule: BodyRule::RootScale,
            morph: None,
            at_max: 0.0,
            signed: false,
        });
        // 长度类：6 个比例参数，全部迁到形态键（原 Segments 骨长平移）。
        // 形态键权重有符号：0.85 → -1，1.0 → 0，1.15 → +1。
        for (id, label, morph) in [
            ("leg_length", "腿长比例", "nh_body_leg_length"),
            ("calf_length", "小腿长度", "nh_body_calf_length"),
            ("torso_length", "躯干长度", "nh_body_torso_length"),
            ("neck_length", "颈长", "nh_body_neck_length"),
            ("upper_arm_length", "上臂长度", "nh_body_upper_arm_length"),
            ("arm_span", "臂展", "nh_body_arm_span"),
        ] {
            params.push(BodyParam {
                id,
                label,
                group: BodyGroup::Length,
                min: 0.85,
                max: 1.15,
                default: 1.0,
                rule: BodyRule::MorphOnly,
                morph: Some(morph),
                at_max: 1.0,
                signed: true,
            });
        }

        for (id, label, morph, group) in [
            (
                "shoulder_width",
                "肩宽",
                "nh_body_shoulder_width",
                BodyGroup::Width,
            ),
            (
                "chest_girth",
                "胸围",
                "nh_body_chest_girth",
                BodyGroup::Width,
            ),
            (
                "waist_girth",
                "腰围",
                "nh_body_waist_girth",
                BodyGroup::Width,
            ),
            ("hip_width", "臀宽", "nh_body_hip_width", BodyGroup::Width),
            (
                "thigh_girth",
                "大腿围",
                "nh_body_thigh_girth",
                BodyGroup::Width,
            ),
            (
                "calf_girth",
                "小腿围",
                "nh_body_calf_girth",
                BodyGroup::Width,
            ),
            (
                "muscle_mass",
                "肌肉量",
                "nh_body_muscle_mass",
                BodyGroup::Volume,
            ),
            ("body_fat", "体脂", "nh_body_body_fat", BodyGroup::Volume),
            ("abdomen", "腹部体块", "nh_body_abdomen", BodyGroup::Volume),
            ("hip_shape", "臀型", "nh_body_hip_shape", BodyGroup::Volume),
            (
                "chest_shape",
                "胸型",
                "nh_body_chest_shape",
                BodyGroup::Volume,
            ),
        ] {
            params.push(BodyParam {
                id,
                label,
                group,
                min: 0.0,
                max: 1.0,
                default: 0.0,
                rule: BodyRule::MorphOnly,
                morph: Some(morph),
                at_max: 1.0,
                signed: false,
            });
        }

        // ---- 躯干肌肉线条（P3）：6 参数，走 BodyShape::Anatomy 解剖块 ----
        // 全部 0..1 单键：default = 0 表示「没有这块线条」，拉满才显形。
        // 负向（沟壑）已写在对应 AnatomySpec::depth 的符号里，不需要第二个键。
        for (id, label, morph) in [
            ("pec_mass", "胸肌厚度", "nh_body_pec_mass"),
            ("pec_cleft", "胸肌中缝", "nh_body_pec_cleft"),
            ("abs_ridge", "腹肌块感", "nh_body_abs_ridge"),
            ("oblique_cut", "腹外斜肌线", "nh_body_oblique_cut"),
            ("lat_spread", "背阔肌外沿", "nh_body_lat_spread"),
            ("trap_mass", "斜方肌", "nh_body_trap_mass"),
        ] {
            params.push(BodyParam {
                id,
                label,
                group: BodyGroup::Anatomy,
                min: 0.0,
                max: 1.0,
                default: 0.0,
                rule: BodyRule::MorphOnly,
                morph: Some(morph),
                at_max: 1.0,
                signed: false,
            });
        }

        // ---- 手臂腿（P4）：8 参数，同样走 BodyShape::Anatomy 解剖块 ----
        // 锚点换成四肢骨（upperarm / lowerarm / thigh / calf），左右成对靠 pair 镜像。
        // 与躯干组分页展示，算法、默认值、量程完全一致。
        for (id, label, morph) in [
            ("delt_cap", "三角肌峰", "nh_body_delt_cap"),
            ("bicep_peak", "二头肌峰", "nh_body_bicep_peak"),
            ("tricep_line", "三头肌线", "nh_body_tricep_line"),
            ("forearm_ridge", "前臂棱线", "nh_body_forearm_ridge"),
            ("quad_cut", "股四头肌分割", "nh_body_quad_cut"),
            ("hamstring_curve", "腘绳肌弧", "nh_body_hamstring_curve"),
            ("calf_diamond", "小腿菱形", "nh_body_calf_diamond"),
            ("shin_line", "胫骨线", "nh_body_shin_line"),
        ] {
            params.push(BodyParam {
                id,
                label,
                group: BodyGroup::Limbs,
                min: 0.0,
                max: 1.0,
                default: 0.0,
                rule: BodyRule::MorphOnly,
                morph: Some(morph),
                at_max: 1.0,
                signed: false,
            });
        }

        // 比例类：原 LeafScale / Rotate 全部改形态键。
        params.push(BodyParam {
            id: "head_ratio",
            label: "头身比",
            group: BodyGroup::Proportion,
            min: 6.0,
            max: 9.0,
            default: 7.5,
            rule: BodyRule::MorphOnly,
            morph: Some("nh_body_head_ratio"),
            at_max: 1.0,
            signed: true,
        });
        params.push(BodyParam {
            id: "hand_length",
            label: "手长",
            group: BodyGroup::Proportion,
            min: 0.85,
            max: 1.15,
            default: 1.0,
            rule: BodyRule::MorphOnly,
            morph: Some("nh_body_hand_length"),
            at_max: 1.0,
            signed: true,
        });
        params.push(BodyParam {
            id: "foot_length",
            label: "脚长",
            group: BodyGroup::Proportion,
            min: 0.85,
            max: 1.15,
            default: 1.0,
            rule: BodyRule::MorphOnly,
            morph: Some("nh_body_foot_length"),
            at_max: 1.0,
            signed: true,
        });
        params.push(BodyParam {
            id: "shoulder_slope",
            label: "肩斜",
            group: BodyGroup::Proportion,
            min: -1.0,
            max: 1.0,
            default: 0.0,
            rule: BodyRule::MorphOnly,
            morph: Some("nh_body_shoulder_slope"),
            at_max: 1.0,
            signed: true,
        });

        debug_assert_eq!(params.len(), 36);
        debug_assert_eq!(
            params.iter().filter(|p| p.morph.is_some()).count(),
            35,
            "体型形态键应为 35 个（11 围度体量 + 10 长度比例 + 6 躯干解剖块 + 8 四肢解剖块）"
        );
        Self { params }
    }

    pub fn len(&self) -> usize {
        self.params.len()
    }

    pub fn is_empty(&self) -> bool {
        self.params.is_empty()
    }

    pub fn param(&self, id: &str) -> Option<&BodyParam> {
        self.params.iter().find(|p| p.id == id)
    }

    pub fn ids(&self) -> Vec<&'static str> {
        self.params.iter().map(|p| p.id).collect()
    }

    /// 按通道统计（`root` / `morph`）。
    pub fn channel_counts(&self) -> Vec<(&'static str, usize)> {
        [BodyChannel::Root, BodyChannel::Morph]
            .iter()
            .map(|c| {
                (
                    c.key(),
                    self.params.iter().filter(|p| p.channel() == *c).count(),
                )
            })
            .collect()
    }

    pub fn group_counts(&self) -> Vec<(&'static str, usize)> {
        // 遍历 ALL 而不写死四组：加组时忘了改这里，统计会静默漏掉新组
        BodyGroup::ALL
            .iter()
            .map(|g| {
                (
                    g.key(),
                    self.params.iter().filter(|p| p.group == *g).count(),
                )
            })
            .collect()
    }

    /// 全部体型 morph 名（顺序 = 参数表顺序，保证烘焙与写入顺序稳定）。
    pub fn morph_names(&self) -> Vec<&'static str> {
        self.params.iter().filter_map(|p| p.morph).collect()
    }

    /// 有符号权重的 morph（长度 / 比例类），供烘焙层决定是否需要正负双向几何。
    pub fn signed_morph_names(&self) -> Vec<&'static str> {
        self.params
            .iter()
            .filter(|p| p.morph.is_some() && p.signed)
            .filter_map(|p| p.morph)
            .collect()
    }

    /// 违规检测：表里任何参数使用骨骼型算法即返回记录（M1.5「检测到即报错」）。
    pub fn violations(&self) -> Vec<BodyViolation> {
        self.params
            .iter()
            .filter(|p| p.rule.is_skeleton_driven())
            .map(|p| BodyViolation {
                param: p.id.to_string(),
                rule: p.rule.key(),
                bones: p.bone_targets().into_iter().map(str::to_string).collect(),
            })
            .collect()
    }

    /// 骨骼通道用到的全部骨名。M1 之后恒为空（保留接口给回归断言）。
    pub fn bone_channels(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for p in &self.params {
            for b in p.bone_targets() {
                if !out.contains(&b) {
                    out.push(b);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// 命名空间体检：返回与既有命名空间冲突的体型 morph。
    ///
    /// `occupied` 传真实资产侧已占用的通道名（捏脸 [`nh_face::SHAPE_KEYS`] + ARKit 52）。
    pub fn namespace_conflicts<'a, I>(&self, occupied: I) -> Vec<(String, String)>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let occ: Vec<&'a str> = occupied.into_iter().collect();
        let mut out = Vec::new();
        for name in self.morph_names() {
            if !name.starts_with(BODY_MORPH_PREFIX) {
                out.push((
                    name.to_string(),
                    format!("缺少 `{BODY_MORPH_PREFIX}` 前缀，可能与 face 形态键混淆"),
                ));
            }
            if name.starts_with("shape_") {
                out.push((name.to_string(), "落在 face 的 `shape_*` 命名空间".into()));
            }
            if occ.contains(&name) {
                out.push((name.to_string(), "与已有 morph / ARKit 通道同名".into()));
            }
        }
        // 表内自撞也要报（同一个键被两个参数驱动会互相打架）
        let names = self.morph_names();
        for (i, a) in names.iter().enumerate() {
            if names[i + 1..].contains(a) {
                out.push((a.to_string(), "参数表内重复".into()));
            }
        }
        out
    }

    /// 把 `MorphDriver` 暴露给报告：每个 morph 参数的驱动对。
    pub fn morph_drivers(&self) -> Vec<MorphDriver> {
        self.params
            .iter()
            .filter_map(|p| {
                p.morph.map(|m| MorphDriver {
                    morph: m.to_string(),
                    at_max: p.at_max,
                })
            })
            .collect()
    }

    /// 兼容 `nh-customize` 的骨骼驱动视图。M1 之后恒为空（表内已无骨目标）。
    pub fn bone_drivers(&self) -> Vec<(String, BoneDriver)> {
        let mut out = Vec::new();
        for p in &self.params {
            for b in p.bone_targets() {
                out.push((p.id.to_string(), bone_driver(b)));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_face::shape_field::SHAPE_KEYS;
    use nh_face::ARKIT_52;

    #[test]
    fn catalog_has_36_params_in_six_groups() {
        let c = BodyCatalog::default_human();
        assert_eq!(c.len(), 36);
        let groups = c.group_counts();
        let total: usize = groups.iter().map(|(_, n)| *n).sum();
        assert_eq!(total, 36);
        assert_eq!(groups[0], ("length", 7));
        assert_eq!(groups[1], ("width", 6));
        assert_eq!(groups[2], ("proportion", 4));
        assert_eq!(groups[3], ("volume", 5));
        // P3：躯干肌肉线条独立成组，排在体量之后
        assert_eq!(groups[4], ("anatomy", 6));
        // P4：手臂腿独立成组，排在躯干肌肉线条之后
        assert_eq!(groups[5], ("limbs", 8));
        // 通道划分：1 根缩放 / 35 形态键，骨骼写入 0
        assert_eq!(c.channel_counts(), vec![("root", 1), ("morph", 35)]);
        assert_eq!(c.morph_names().len(), 35);
        assert!(c.bone_channels().is_empty(), "M1 之后不得有任何骨目标");
    }

    #[test]
    fn anatomy_params_are_all_zero_default_and_have_region() {
        let c = BodyCatalog::default_human();
        let anatomy: Vec<_> = c
            .params
            .iter()
            .filter(|p| p.group == BodyGroup::Anatomy || p.group == BodyGroup::Limbs)
            .collect();
        assert_eq!(
            anatomy
                .iter()
                .filter(|p| p.group == BodyGroup::Anatomy)
                .count(),
            6,
            "P3 躯干解剖块应为 6 参数"
        );
        assert_eq!(
            anatomy
                .iter()
                .filter(|p| p.group == BodyGroup::Limbs)
                .count(),
            8,
            "P4 四肢解剖块应为 8 参数"
        );
        for p in anatomy {
            assert_eq!(p.default, 0.0, "{} 默认值必须是 0（无线条）", p.id);
            assert_eq!((p.min, p.max), (0.0, 1.0), "{} 应为 0..1 滑块", p.id);
            let region = crate::field::region_of(p.id).expect(p.id);
            assert_eq!(region.shape, crate::field::BodyShape::Anatomy, "{}", p.id);
            let spec = region.anatomy.expect(p.id);
            assert!(
                spec.radius > 0.0 && spec.depth.abs() > 1e-4,
                "{} 的解剖块缺半径或位移",
                p.id
            );
        }
    }

    #[test]
    fn every_param_avoids_skeleton_writes() {
        let c = BodyCatalog::default_human();
        assert!(
            c.violations().is_empty(),
            "参数表仍含骨骼型算法: {:?}",
            c.violations()
        );
        for p in &c.params {
            assert!(
                !p.rule.is_skeleton_driven(),
                "{} 仍在写骨骼（{}）",
                p.id,
                p.rule.key()
            );
        }
    }

    #[test]
    fn height_is_the_only_root_scale_param() {
        let c = BodyCatalog::default_human();
        let roots: Vec<&str> = c
            .params
            .iter()
            .filter(|p| p.channel() == BodyChannel::Root)
            .map(|p| p.id)
            .collect();
        assert_eq!(roots, vec!["overall_height"]);
        assert!(c.param("overall_height").unwrap().morph.is_none());
    }

    #[test]
    fn length_and_proportion_keys_are_signed() {
        let c = BodyCatalog::default_human();
        let signed = c.signed_morph_names();
        assert_eq!(signed.len(), 10, "长度 6 + 比例 4 应有 10 个有符号键");
        for id in ["leg_length", "arm_span", "head_ratio", "shoulder_slope"] {
            assert!(c.param(id).unwrap().signed, "{id} 应为有符号形态键");
        }
        // 围度 / 体量保持单向 0..1
        assert!(!c.param("waist_girth").unwrap().signed);
        assert!(!c.param("body_fat").unwrap().signed);
    }

    #[test]
    fn morph_namespace_is_isolated_from_face_and_arkit() {
        let c = BodyCatalog::default_human();
        let mut occupied: Vec<&str> = SHAPE_KEYS.to_vec();
        occupied.extend(ARKIT_52.iter().copied());
        let conflicts = c.namespace_conflicts(occupied);
        assert!(
            conflicts.is_empty(),
            "体型 morph 命名空间冲突: {conflicts:?}"
        );
        for name in c.morph_names() {
            assert!(name.starts_with(BODY_MORPH_PREFIX), "{name} 缺前缀");
            assert!(!name.starts_with("shape_"), "{name} 侵入 face 命名空间");
        }
    }

    #[test]
    fn blend_factor_matches_face_semantics() {
        let c = BodyCatalog::default_human();
        let h = c.param("overall_height").unwrap();
        assert!((h.blend_factor(REFERENCE_HEIGHT)).abs() < 1e-6);
        assert!((h.blend_factor(2.10) - 1.0).abs() < 1e-6);
        assert!((h.blend_factor(1.40) + 1.0).abs() < 1e-6);
        let g = c.param("waist_girth").unwrap();
        assert!((g.blend_factor(0.0)).abs() < 1e-6);
        assert!((g.blend_factor(1.0) - 1.0).abs() < 1e-6);
        let leg = c.param("leg_length").unwrap();
        assert!((leg.blend_factor(1.0)).abs() < 1e-6);
        assert!((leg.blend_factor(1.15) - 1.0).abs() < 1e-6);
        assert!((leg.blend_factor(0.85) + 1.0).abs() < 1e-6);
    }

    #[test]
    fn legacy_skeleton_rules_are_reported_not_silent() {
        // 人为造一条违规表，确认能被抓住（M1.5）
        let mut c = BodyCatalog::default_human();
        c.params[1].rule = BodyRule::Segments(&["calf_l"]);
        let v = c.violations();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].param, "leg_length");
        assert_eq!(v[0].rule, "segments");
        assert!(v[0].message().contains("动画零影响"));
    }
}
