//! 人种与年龄维度层（M6.5）：在「性别默认配方 + 风格预设」这两层之上，再叠两条正交维度。
//!
//! 为什么单独一层而不是把预设从 8 套扩到 40 套：人种与年龄是**跨风格**的维度，与风格不是
//! 并列关系而是正交关系——「亚洲脸 + 硬汉」和「欧洲脸 + 硬汉」都得存在，靠枚举预设相乘会
//! 把 8 套撑成 8×2×4=64 套，每套都要独立调参、独立评审、独立回归。本层把三条轴分开落地：
//!
//! ```text
//! 性别默认配方（基线，default_recipe_for）
//!   → 风格偏置（preset.tweaks，见 preset.rs）
//!   → 年龄档位（本文件的 AGE_AXIS）
//!   → 人种（本文件的 ETHNIC_AXIS，优先级最高）
//! ```
//!
//! **轴优先级 ethnic > age > style**，只在**同一参数冲突**时生效，不冲突的参数全部生效。
//! 理由：人种签名参数（鼻梁高度 / 眼窝深度 / 双眼皮 / 肤色）是人脸第一眼最强的分类信号，
//! 风格只该在人种骨架上做微调，不允许把人种特征抹平（例如 `male-hard` 把鼻翼撑到 1.10，
//! 欧洲脸必须仍能把它压回 1.06×0.93≈0.99，否则「欧洲脸 + 硬汉」看着还是亚洲脸）。
//!
//! 补丁语义（与需求文档 §3 一致）：
//! - `mul`：乘在**性别默认值**上（不是乘在风格值上）——乘在风格值上会把两种偏置复合放大，
//!   出现「风格越极端、人种偏移越夸张」的串扰；乘在基线上则各层互不干扰。
//! - `add`：加在性别默认值上，用于肤色 / 粗糙度 / 眉密度这类 0..1 标量。
//! - `set`：绝对赋值，只用于 `double_eyelid`（默认 0，乘性对它恒为 0，加性又说不清表型）。
//!
//! 本层**不新增捏脸参数**（参数表仍 40 项、`nh-recipe/1` 与脸码格式零改动），
//! 只做「已有参数的组合裁决」——这是能同时满足需求、又不破坏任何现有存档/契约的路线。

use crate::face_shape::{FaceSex, FaceShapeCatalog, FaceShapeRecipe};
use crate::preset::{FacePreset, PRESET_SCHEMA};
use serde_json::{json, Value};
use std::fmt;

/// 维度层 schema：`nh face-dimensions --json` 的顶层版本号。
pub const DIMENSION_SCHEMA: &str = "nh-face-dimension/1";
/// 预设 JSON 的增量版本：在 `nh-face-preset/1` 之上追加 `dimensions` 与 `patch_trace`。
pub const PRESET_SCHEMA_V2: &str = "nh-face-preset/2";

/// 轴优先级（从高到低）。`style` 不在轴表里，它是缺省的基线层。
pub const AXIS_PRIORITY: &[&str] = &["ethnic", "age", "style"];

/// 补丁运算。语义见模块文档。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchOp {
    /// 乘性：`base × value`，`value` 是相对性别默认值的倍率。
    Mul,
    /// 加性：`base + value`，`value` 是绝对位移（0..1 标量用）。
    Add,
    /// 绝对赋值：`value` 就是目标值（表型开关类用）。
    Set,
}

impl PatchOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mul => "mul",
            Self::Add => "add",
            Self::Set => "set",
        }
    }

    fn apply(self, base: f32, value: f32) -> f32 {
        match self {
            Self::Mul => base * value,
            Self::Add => base + value,
            Self::Set => value,
        }
    }
}

/// 一条补丁：改哪个参数、怎么改、改成多少。
#[derive(Clone, Copy, Debug)]
pub struct PatchEntry {
    pub id: &'static str,
    pub op: PatchOp,
    pub value: f32,
}

const fn mul(id: &'static str, value: f32) -> PatchEntry {
    PatchEntry {
        id,
        op: PatchOp::Mul,
        value,
    }
}

const fn add(id: &'static str, value: f32) -> PatchEntry {
    PatchEntry {
        id,
        op: PatchOp::Add,
        value,
    }
}

const fn set(id: &'static str, value: f32) -> PatchEntry {
    PatchEntry {
        id,
        op: PatchOp::Set,
        value,
    }
}

/// 轴上的一个取值（人种：亚洲脸 / 欧洲脸；年龄：幼 / 少 / 中 / 老）。
#[derive(Clone, Copy, Debug)]
pub struct AxisItem {
    pub id: &'static str,
    pub label: &'static str,
    /// 该取值写哪些参数。顺序无意义，冲突由轴优先级裁决。
    pub params: &'static [PatchEntry],
}

impl AxisItem {
    pub fn patch(&self, id: &str) -> Option<&'static PatchEntry> {
        self.params.iter().find(|p| p.id == id)
    }
}

/// 一条维度轴。`priority` 越大越优先，与 [`AXIS_PRIORITY`] 顺序严格一致。
#[derive(Clone, Copy, Debug)]
pub struct DimensionAxis {
    pub axis: &'static str,
    pub label: &'static str,
    pub priority: u8,
    pub items: &'static [AxisItem],
}

impl DimensionAxis {
    pub fn item(&self, id: &str) -> Option<&'static AxisItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn ids(&self) -> Vec<&'static str> {
        self.items.iter().map(|i| i.id).collect()
    }
}

/// 人种签名参数（12 项）：评审时「换人种到底动了什么」只看这张表。
///
/// 选参原则：只取**人类学上有共识、且在现有参数表里**有真实几何/材质效果**的项。
/// 眉弓/鼻梁/眼窝/眼裂这套「五官」信号之外，E2 追加 `face_width` 一项
/// **轮廓骨架**信号——五官差异受 morph 量程限制（毫米级），而脸宽已改走 `head`
/// 骨骼缩放，是唯一能稳定跨越可见阈值的通道。
///
/// **不含 `jaw_width`（E2 实测剔除）**：该参数驱动 `face_jaw`，但本资产的面骨
/// 零权重（实测 23274 顶点里面部骨主导者 **0** 个，见 `docs/p2-ethnic-age-plan.md`
/// §6.5），所以它的取值变化不产生任何顶点位移。放在签名表里会让评审以为
/// 「下颌宽也调了人种」，属于无效信号，故移出；下颌轮廓需 E3 的局部权重或 morph 资产。
pub const ETHNIC_SIGNATURE: &[&str] = &[
    "nose_height",
    "nose_bridge_depth",
    "nose_width",
    "alar_width",
    "eye_depth",
    "eye_tilt",
    "eye_width",
    "eye_height",
    "double_eyelid",
    "cheekbone_height",
    "face_width",
    "skin_tone",
];

/// 衰老参数（10 项）：随年龄**单调变化**且有解剖学依据的项。
///
/// 选参原则：不写「随机皱纹」这类靠贴图的项（它们属于细节层 decal，见
/// `docs/p1-detail-layer-plan.md`），只取骨骼/morph/材质能真实表达的量：
/// 面颊脂肪流失（肉感↓）、皮肤粗糙度↑、眉毛变稀、唇变薄、下颌角变钝、
/// 人中拉长、鼻尖下垂、眼位下沉、颅面拉长。
pub const AGING: &[&str] = &[
    "face_fullness",
    "skin_roughness",
    "brow_density",
    "lip_thickness",
    "lip_lower_thick",
    "jaw_angle",
    "philtrum_length",
    "nose_tip_up",
    "eye_position",
    "face_length",
];

// ---------- 人种轴（priority 3） ----------

const ASIAN_PARAMS: &[PatchEntry] = &[
    mul("alar_width", 1.08),
    mul("cheekbone_height", 0.98),
    set("double_eyelid", 0.35),
    mul("eye_depth", 0.90),
    mul("eye_height", 0.95),
    mul("eye_tilt", 1.08),
    mul("eye_width", 0.96),
    // E2-a：轮廓骨架走骨骼 scale（face_width → head 局部 Y，实测头宽 +5.0%）。
    // 系数取到端点附近：0.85..1.15 值域下端点只有 ±5%，系数给小了会被值域压成毫米级。
    mul("face_width", 1.13),
    mul("nose_bridge_depth", 0.92),
    mul("nose_height", 0.90),
    mul("nose_width", 1.08),
    // E2-b：肤色在 ethnic 轴**直给绝对值**（不再相对基线做 add），避免被基线 0.5 摊薄。
    // 映射方向：0 = 冷/深，0.5 = 中性，1 = 暖/浅。
    //
    // 取值依据 `nh-io/src/material_apply.rs` 的分段线性映射实测反推：
    //   0.85 → baseColorFactor (1.000, 0.930, 0.874)，R−B = 0.126
    //   0.50 → (1.000, 1.000, 1.000)，R−B = 0.000
    // 两者 Δ(R−B) = 0.126 ≥ 0.12（E2-b 判据）。注意该轴**两端都偏暖**（0 端是冷深棕
    // R−B=0.22、1 端暖浅 R−B=0.18），所以"靠两端取值拉 R−B 差"是无效路径——实测
    // 0.74 vs 0.38 只能拿到 Δ(R−B)=0.013。必须"一端暖浅 + 一端中性白"才能过判据。
    set("skin_tone", 0.85),
];

const EUROPEAN_PARAMS: &[PatchEntry] = &[
    mul("alar_width", 0.94),
    mul("cheekbone_height", 1.08),
    set("double_eyelid", 0.72),
    mul("eye_depth", 1.12),
    mul("eye_height", 1.06),
    mul("eye_tilt", 0.95),
    mul("eye_width", 1.05),
    mul("face_width", 0.87),
    mul("nose_bridge_depth", 1.08),
    mul("nose_height", 1.10),
    mul("nose_width", 0.93),
    // 欧洲脸：中性白（映射中点）直给绝对值——相对亚洲脸的暖浅是"更亮、无黄调"，
    // 与 §1.4「该轴只表达明度+暖度、不表达色相」的诚实边界一致（冷白/粉调需细节层）。
    set("skin_tone", 0.50),
];

const ETHNIC_ITEMS: &[AxisItem] = &[
    AxisItem {
        id: "asian",
        label: "亚洲脸",
        params: ASIAN_PARAMS,
    },
    AxisItem {
        id: "european",
        label: "欧洲脸",
        params: EUROPEAN_PARAMS,
    },
];

pub const ETHNIC_AXIS: DimensionAxis = DimensionAxis {
    axis: "ethnic",
    label: "人种",
    priority: 3,
    items: ETHNIC_ITEMS,
};

// ---------- 年龄轴（priority 2） ----------
//
// 4 档：幼 (14–18) / 少 (19–25) / 中 (26–35) / 老 (46+)，与主控台滑杆一一对应。
// 连续控制留给后续把档位做插值，本层只保证「档位之间单调、且相邻档并排看得出」。
//
// E2-a 量级：`face_length` 走 head 局部 X（世界高度），值域 0.94..1.06 全用满，
// 四档取 0.94/0.98/1.02/1.06 → 实测相邻档头高差 **10.2 mm（4.4% 头高）**。
// `jaw_angle` 的倍数保持 E1 原值：该参数转 `face_jaw`，而面骨零权重（见 §6.5），
// 放大角度不会产生顶点位移，故不做无意义放大。

const AGE_YOUTH: &[PatchEntry] = &[
    add("brow_density", 0.35),
    mul("eye_position", 1.06),
    mul("face_fullness", 1.14),
    mul("face_length", 0.94),
    mul("jaw_angle", 0.94),
    mul("lip_lower_thick", 1.05),
    mul("lip_thickness", 1.06),
    mul("nose_tip_up", 1.05),
    mul("philtrum_length", 0.97),
    add("skin_roughness", -0.20),
];

const AGE_YOUNG: &[PatchEntry] = &[
    add("brow_density", 0.22),
    mul("eye_position", 1.02),
    mul("face_fullness", 1.05),
    mul("face_length", 0.98),
    mul("jaw_angle", 1.00),
    mul("lip_lower_thick", 1.00),
    mul("lip_thickness", 1.00),
    mul("nose_tip_up", 1.00),
    mul("philtrum_length", 1.00),
    add("skin_roughness", -0.08),
];

const AGE_ADULT: &[PatchEntry] = &[
    add("brow_density", 0.12),
    mul("eye_position", 0.98),
    mul("face_fullness", 0.99),
    mul("face_length", 1.02),
    mul("jaw_angle", 1.06),
    mul("lip_lower_thick", 0.96),
    mul("lip_thickness", 0.95),
    mul("nose_tip_up", 0.96),
    mul("philtrum_length", 1.04),
    add("skin_roughness", 0.08),
];

const AGE_MATURE: &[PatchEntry] = &[
    add("brow_density", -0.02),
    mul("eye_position", 0.95),
    mul("face_fullness", 0.92),
    mul("face_length", 1.06),
    mul("jaw_angle", 1.08),
    mul("lip_lower_thick", 0.90),
    mul("lip_thickness", 0.88),
    mul("nose_tip_up", 0.92),
    mul("philtrum_length", 1.10),
    add("skin_roughness", 0.28),
];

const AGE_ITEMS: &[AxisItem] = &[
    AxisItem {
        id: "youth",
        label: "少年（14-18）",
        params: AGE_YOUTH,
    },
    AxisItem {
        id: "young",
        label: "青年（19-25）",
        params: AGE_YOUNG,
    },
    AxisItem {
        id: "adult",
        label: "成年（26-45）",
        params: AGE_ADULT,
    },
    AxisItem {
        id: "mature",
        label: "中老年（46+）",
        params: AGE_MATURE,
    },
];

pub const AGE_AXIS: DimensionAxis = DimensionAxis {
    axis: "age",
    label: "年龄",
    priority: 2,
    items: AGE_ITEMS,
};

// ---------- 连续年龄（岁） ----------
//
// 四档只够"分档"，不够"这个人 34 岁"。E2 目检的结论是相邻档要并排细看才分得出，
// 而实际用法是给一个年龄数字（角色设定 27 岁、52 岁），档位只是它的锚点。
// 这里把「岁」插值到相邻两档的补丁值上：档位锚点处与离散档位**逐值相等**
// （`layered_recipe` 走同一条实现），中间线性过渡，越界夹到端点。

/// 连续年龄的可输入范围（岁）：低于 14 按 14、高于 70 按 70。
///
/// 下限取 14 而不是 0：基座是成人骨架，做不出儿童的头身比；上限 70 之后再老
/// 需要皱纹/松弛 morph 资产（E3），现有参数只会把脸拉长到失真。
pub const AGE_YEARS_RANGE: (f32, f32) = (14.0, 70.0);

/// 四个档位的代表年龄（岁）：档位之间以它们为支点线性插值。
///
/// 取区间中位而不是端点：端点会把 18/19 岁画成两档的突变（相邻档本来就是连续的生理过程）。
pub const AGE_ANCHORS: [(&str, f32); 4] = [
    ("youth", 16.0),
    ("young", 22.0),
    ("adult", 35.0),
    ("mature", 58.0),
];

/// 档位 id → 代表年龄。
pub fn age_anchor_years(id: &str) -> Option<f32> {
    AGE_ANCHORS
        .iter()
        .find(|(bucket, _)| *bucket == id)
        .map(|(_, years)| *years)
}

/// 夹取到 [`AGE_YEARS_RANGE`]；非有限值直接报错（猜一个年龄比报错更糟）。
fn clamp_age_years(years: f32) -> Result<f32, DimensionError> {
    if !years.is_finite() {
        return Err(DimensionError::new(
            "bad-age-years",
            "age",
            &years.to_string(),
        ));
    }
    Ok(years.clamp(AGE_YEARS_RANGE.0, AGE_YEARS_RANGE.1))
}

/// 岁 → `(夹取后的岁, 低档下标, 高档下标, 插值权重 t)`。
///
/// 正好落在锚点上时高低档取同一档、`t = 0`，于是结果与离散档位逐值相等。
pub fn age_bracket(years: f32) -> Result<(f32, usize, usize, f32), DimensionError> {
    let years = clamp_age_years(years)?;
    let anchors = AGE_ANCHORS;
    if years <= anchors[0].1 {
        return Ok((years, 0, 0, 0.0));
    }
    let last = anchors.len() - 1;
    if years >= anchors[last].1 {
        return Ok((years, last, last, 0.0));
    }
    // 正好落在锚点上：高低档取同一档，`t = 0`（保证与离散档位逐值相等）。
    for (index, (_, anchor)) in anchors.iter().enumerate() {
        if (years - anchor).abs() < 1e-6 {
            return Ok((years, index, index, 0.0));
        }
    }
    for index in 0..last {
        let (low, high) = (anchors[index].1, anchors[index + 1].1);
        if years < high {
            let t = (years - low) / (high - low);
            return Ok((years, index, index + 1, t.clamp(0.0, 1.0)));
        }
    }
    Ok((years, last, last, 0.0))
}

/// 岁的档位 id（取最近锚点）——`dimensions.age` 字段仍按档位输出。
pub fn nearest_age_id(years: f32) -> &'static str {
    let (_, low, high, t) = age_bracket(years).unwrap_or((AGE_ANCHORS[0].1, 0, 0, 0.0));
    let index = if t >= 0.5 { high } else { low };
    AGE_ITEMS
        .get(index)
        .map(|item| item.id)
        .unwrap_or(AGE_ITEMS[0].id)
}

/// 岁的档位中文名（取最近锚点，用于面板回执）。
pub fn age_label_at(years: f32) -> &'static str {
    let (_, low, high, t) = age_bracket(years).unwrap_or((AGE_ANCHORS[0].1, 0, 0, 0.0));
    let index = if t >= 0.5 { high } else { low };
    AGE_ITEMS
        .get(index)
        .map(|item| item.label)
        .unwrap_or(AGE_ITEMS[0].label)
}

/// 岁 → 每个年龄参数的插值补丁 `(id, op, value)`。
///
/// 只遍历 [`AGING`]：年龄轴的补丁表必须覆盖同一组参数、同一套 op（测试钉死），
/// 缺项按中性值补齐（`mul → 1.0` / `add → 0.0`），这样某档漏写一项也不会把值拉成 0。
fn age_patch_map(years: f32) -> Result<Vec<(&'static str, PatchOp, f32)>, DimensionError> {
    let (_, low, high, t) = age_bracket(years)?;
    let lo_item = AGE_ITEMS
        .get(low)
        .ok_or_else(|| DimensionError::new("unknown-age", "age", &years.to_string()))?;
    let hi_item = AGE_ITEMS.get(high).unwrap_or(lo_item);

    let neutral = |op: PatchOp| match op {
        PatchOp::Mul => 1.0,
        PatchOp::Add | PatchOp::Set => 0.0,
    };
    let mut out = Vec::with_capacity(AGING.len());
    for &id in AGING {
        let lo = lo_item.patch(id);
        let hi = hi_item.patch(id);
        let Some(op) = lo.map(|e| e.op).or_else(|| hi.map(|e| e.op)) else {
            continue;
        };
        let lo_val = lo.map(|e| e.value).unwrap_or_else(|| neutral(op));
        let hi_val = hi.map(|e| e.value).unwrap_or_else(|| neutral(op));
        let value = lo_val + (hi_val - lo_val) * t;
        out.push((id, op, value));
    }
    Ok(out)
}

/// 全部维度轴，按 priority 降序。
pub const AXES: &[DimensionAxis] = &[ETHNIC_AXIS, AGE_AXIS];

/// 某参数属于哪条轴：`ethnic` / `age` / `style`（三条轴的全集覆盖，含测试参数）。
pub fn axis_of(id: &str) -> &'static str {
    if ETHNIC_SIGNATURE.contains(&id) {
        "ethnic"
    } else if AGING.contains(&id) {
        "age"
    } else {
        "style"
    }
}

/// 轴 id → 轴定义。
pub fn axis(id: &str) -> Option<&'static DimensionAxis> {
    AXES.iter().find(|a| a.axis == id)
}

/// 人种取值查询。
pub fn ethnic_item(id: &str) -> Option<&'static AxisItem> {
    ETHNIC_AXIS.item(id)
}

/// 年龄档位查询。
pub fn age_item(id: &str) -> Option<&'static AxisItem> {
    AGE_AXIS.item(id)
}

/// 维度层错误。失败码与 `docs/p2-ethnic-age-plan.md` §4.5 一一对应，CLI 直接打印。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DimensionError {
    pub code: &'static str,
    pub axis: &'static str,
    pub input: String,
}

impl DimensionError {
    pub fn new(code: &'static str, axis: &'static str, input: &str) -> Self {
        Self {
            code,
            axis,
            input: input.to_string(),
        }
    }
}

impl fmt::Display for DimensionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hint = axis(self.axis)
            .map(|a| a.ids().join(" / "))
            .unwrap_or_default();
        write!(
            f,
            "{}：未知的 {} 取值 `{}`（可用 {}）",
            self.code, self.axis, self.input, hint
        )
    }
}

impl std::error::Error for DimensionError {}

/// 单参数的逐层求值轨迹。只有**被非基线层写过**的参数才出现在轨迹里。
#[derive(Clone, Debug)]
pub struct TraceRow {
    pub id: String,
    /// 性别默认值（基线的绝对值，用于评审核对「乘性偏置是乘在谁身上」）。
    pub base: f32,
    pub style: Option<f32>,
    pub age: Option<f32>,
    pub ethnic: Option<f32>,
    pub final_value: f32,
    /// 最终生效的层：`ethnic` / `age` / `style`。
    pub axis: &'static str,
    /// 被本层覆盖掉的低优先级层（按优先级升序）。
    pub overridden: Vec<&'static str>,
}

/// 分层求值结果：配方 + 轨迹 + 各轴的显式选择。
#[derive(Clone, Debug)]
pub struct LayeredRecipe {
    pub recipe: FaceShapeRecipe,
    pub trace: Vec<TraceRow>,
    pub ethnic: Option<&'static str>,
    /// 年龄档位（取最近锚点）：`dimensions.age` 字段与回执用它。
    pub age: Option<&'static str>,
    /// 连续年龄（岁，已夹到 [`AGE_YEARS_RANGE`]）：`None` = 年龄轴不参与。
    ///
    /// 离散档位（[`layered_recipe`]）也会把它写成档位锚点，这样宿主/回执不必再换算。
    pub age_years: Option<f32>,
    /// P4 M2：维度层映射到形态键库的补丁（`(库键 id, 0…1)`）。
    ///
    /// 34 项捏脸参数是骨驱动/材质，做不出「颊部下垂」「眼袋」这类软组织量；
    /// 库里的 `shape_peri_cheek_sag_down` / `shape_feat_under_eye_bag_*` 才是落点。
    /// 只写非零项；消费方（工作台 / `nh face-presets`）负责套用。
    pub morphs: Vec<(&'static str, f32)>,
}

/// 维度轴 → 形态键库的映射（P4 M2）。
///
/// 只挑「语义对得上、程序化场烘得出」的键：每个轴 2–5 条，避免把维度层变成
/// 第二张 300 条参数表。`age_years` 按 22→35→58 三段线性插值；族裔/性别是阶跃补丁。
pub fn morph_patches(
    ethnic: Option<&str>,
    age_years: Option<f32>,
    sex: FaceSex,
    include_sex: bool,
) -> Vec<(&'static str, f32)> {
    let mut out: Vec<(&'static str, f32)> = Vec::new();
    if let Some(years) = age_years {
        let young = ((22.0 - years) / 6.0).clamp(0.0, 1.0);
        let old = ((years - 35.0) / 23.0).clamp(0.0, 1.0);
        let mut push = |id, value: f32| {
            if value > 0.001 {
                out.push((id, value.clamp(0.0, 1.0)));
            }
        };
        push("shape_peri_cheek_fullness_up", 0.30 * young);
        push("shape_peri_buccal_up", 0.20 * young);
        push("shape_feat_upper_lip_volume_l", 0.20 * young);
        push("shape_feat_upper_lip_volume_r", 0.20 * young);
        push("shape_peri_cheek_sag_down", 0.45 * old);
        push("shape_feat_under_eye_bag_l", 0.40 * old);
        push("shape_feat_under_eye_bag_r", 0.40 * old);
        push("shape_feat_tear_trough_l", 0.30 * old);
        push("shape_feat_tear_trough_r", 0.30 * old);
        push("shape_peri_jaw_angle_down", 0.20 * old);
    }
    match ethnic {
        Some("asian") => {
            out.push(("shape_global_face_width_up", 0.20));
            out.push(("shape_peri_cheek_bone_wide", 0.20));
            out.push(("shape_feat_eye_epicanthus_l", 0.35));
            out.push(("shape_feat_eye_epicanthus_r", 0.35));
        }
        Some("european") => {
            out.push(("shape_feat_nose_bridge_depth_up", 0.35));
            out.push(("shape_feat_eye_depth_l", 0.30));
            out.push(("shape_feat_eye_depth_r", 0.30));
            out.push(("shape_peri_cheek_bone_fwd", 0.30));
        }
        _ => {}
    }
    // 性别：男性下颌更宽、女性下颌更收；只在真的叠了维度时加，避免「无维度」的
    // 预设 JSON 凭空多出库键（那会破坏 `/1` 的零回归）。
    if include_sex {
        match sex {
            FaceSex::Male => out.push(("shape_peri_jaw_width_up", 0.20)),
            FaceSex::Female => out.push(("shape_peri_jaw_taper", 0.20)),
            FaceSex::Unisex => {}
        }
    }
    out.retain(|(_, value)| *value > 0.0);
    out.sort_by(|a, b| a.0.cmp(b.0));
    out
}

impl LayeredRecipe {
    pub fn value(&self, id: &str) -> Option<f32> {
        self.recipe.get(id)
    }

    /// 被某条轴覆盖（`overridden` 含该层）的参数条数——评审关心「风格被压掉多少」时看这个。
    pub fn overridden_count(&self, layer: &str) -> usize {
        self.trace
            .iter()
            .filter(|r| r.overridden.contains(&layer))
            .count()
    }

    /// `patch_trace` 的 JSON 形态（`nh-face-preset/2` 的 `patch_trace` 字段）。
    pub fn trace_json(&self) -> Value {
        Value::Array(
            self.trace
                .iter()
                .map(|r| {
                    json!({
                        "param": r.id,
                        "base": round4(r.base),
                        "style": r.style.map(round4),
                        "age": r.age.map(round4),
                        "ethnic": r.ethnic.map(round4),
                        "final": round4(r.final_value),
                        "axis": r.axis,
                        "overridden": r.overridden,
                    })
                })
                .collect(),
        )
    }
}

/// 把 f32 收敛到 4 位小数再序列化，避免 `0.30000001` 这类浮点噪声污染契约输出。
fn round4(v: f32) -> f64 {
    (v as f64 * 10_000.0).round() / 10_000.0
}

/// 分层求值：性别默认 → 风格 → 年龄（档位）→ 人种。
///
/// `ethnic` / `age` 传 `None` 表示该轴不参与，此时结果与 [`FacePreset::recipe`] 逐项相同
/// （这是本层「零回归」的判据，`tests/face_dimension_contract.rs` 钉死）。
///
/// 档位求值走的是**同一条插值实现**（锚点处 `t = 0`），所以离散档位与
/// [`layered_recipe_at_age`] 在该锚点岁数上逐值相等——两条入口不会各算一套。
pub fn layered_recipe(
    catalog: &FaceShapeCatalog,
    sex: FaceSex,
    ethnic: Option<&str>,
    age: Option<&str>,
    preset: &FacePreset,
) -> Result<LayeredRecipe, DimensionError> {
    let age_years = match age {
        Some(id) => {
            let item = age_item(id).ok_or_else(|| DimensionError::new("unknown-age", "age", id))?;
            Some(age_anchor_years(item.id).unwrap_or(AGE_ANCHORS[0].1))
        }
        None => None,
    };
    layered_impl(catalog, sex, ethnic, age_years, preset)
}

/// 分层求值（连续年龄）：与 [`layered_recipe`] 同一套实现，只是年龄按「岁」插值。
///
/// 给的是 `Option<f32>`：`None` = 年龄轴不参与（与离散入口的 `None` 同义）。
/// 岁数越界按 [`AGE_YEARS_RANGE`] 夹取，非有限值报 `bad-age-years`。
pub fn layered_recipe_at_age(
    catalog: &FaceShapeCatalog,
    sex: FaceSex,
    ethnic: Option<&str>,
    age_years: Option<f32>,
    preset: &FacePreset,
) -> Result<LayeredRecipe, DimensionError> {
    let years = match age_years {
        Some(years) => Some(clamp_age_years(years)?),
        None => None,
    };
    layered_impl(catalog, sex, ethnic, years, preset)
}

/// [`layered_recipe`] / [`layered_recipe_at_age`] 的共同实现。
fn layered_impl(
    catalog: &FaceShapeCatalog,
    sex: FaceSex,
    ethnic: Option<&str>,
    age_years: Option<f32>,
    preset: &FacePreset,
) -> Result<LayeredRecipe, DimensionError> {
    let ethnic_sel = match ethnic {
        Some(s) => {
            Some(ethnic_item(s).ok_or_else(|| DimensionError::new("unknown-ethnic", "ethnic", s))?)
        }
        None => None,
    };
    let age_id = age_years.map(nearest_age_id);
    let age_patches = match age_years {
        Some(years) => Some(age_patch_map(years)?),
        None => None,
    };

    let base = catalog.default_recipe_for(sex);
    let mut recipe = base.clone();
    let mut trace: Vec<TraceRow> = Vec::new();

    for p in catalog.params() {
        let id = p.id.as_str();
        let base_val = base.get(id).unwrap_or(p.default);

        // 三层都相对**基线**计算，互不复合：风格值本就覆盖基线，年龄/人种则各自独立换算。
        let style_val = preset
            .tweaks
            .iter()
            .find(|(tid, _)| *tid == id)
            .map(|(_, v)| p.clamp(*v));
        let age_val = age_patches
            .as_ref()
            .and_then(|table| table.iter().find(|(pid, _, _)| *pid == id))
            .map(|(_, op, value)| p.clamp(op.apply(base_val, *value)));
        let ethnic_val = ethnic_sel
            .and_then(|it| it.patch(id))
            .map(|e| p.clamp(e.op.apply(base_val, e.value)));

        // 按优先级升序压栈，最后入栈的生效。
        let mut layers: Vec<(&'static str, f32)> = Vec::new();
        if let Some(v) = style_val {
            layers.push(("style", v));
        }
        if let Some(v) = age_val {
            layers.push(("age", v));
        }
        if let Some(v) = ethnic_val {
            layers.push(("ethnic", v));
        }
        let (axis, raw) = match layers.last() {
            // 三层都没碰这个参数：保持基线值，不入轨迹（轨迹只记录「被改过」的项）。
            None => continue,
            Some(last) => *last,
        };
        let final_value = p.clamp(raw);
        recipe.set(id, final_value);
        trace.push(TraceRow {
            id: id.to_string(),
            base: base_val,
            style: style_val,
            age: age_val,
            ethnic: ethnic_val,
            final_value,
            axis,
            overridden: layers[..layers.len() - 1].iter().map(|(a, _)| *a).collect(),
        });
    }

    trace.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(LayeredRecipe {
        recipe,
        trace,
        ethnic: ethnic_sel.map(|i| i.id),
        age: age_id,
        age_years,
        morphs: morph_patches(
            ethnic_sel.map(|i| i.id),
            age_years,
            sex,
            ethnic_sel.is_some() || age_years.is_some(),
        ),
    })
}

/// 维度层契约 JSON（`nh face-dimensions --json`）。
pub fn dimension_json() -> Value {
    json!({
        "schema": DIMENSION_SCHEMA,
        "axes_priority": AXIS_PRIORITY,
        "axes": AXES
            .iter()
            .map(|a| {
                json!({
                    "axis": a.axis,
                    "label": a.label,
                    "priority": a.priority,
                    "items": a
                        .items
                        .iter()
                        .map(|i| {
                            // 参数按 id 排序：契约输出要能直接 diff，手写表序会带来无意义噪音。
                            let mut ps: Vec<&PatchEntry> = i.params.iter().collect();
                            ps.sort_by(|x, y| x.id.cmp(y.id));
                            json!({
                                "id": i.id,
                                "label": i.label,
                                "patch_count": i.params.len(),
                                "params": ps
                                    .iter()
                                    .map(|p| json!({"id": p.id, "op": p.op.as_str(), "value": round4(p.value)}))
                                    .collect::<Vec<_>>(),
                            })
                        })
                        .collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>(),
        "signature": {
            "ethnic": ETHNIC_SIGNATURE,
            "age": AGING,
        },
        // 连续年龄：`--age` 是档位，`--age-years` 是岁数；两者共用同一张补丁表，
        // 档位锚点处逐值相等。宿主做年龄滑杆时读这一段就够，不必内置锚点表。
        "age_years": {
            "range": [AGE_YEARS_RANGE.0, AGE_YEARS_RANGE.1],
            "anchors": AGE_ANCHORS
                .iter()
                .map(|(id, years)| json!({ "id": id, "years": round4(*years) }))
                .collect::<Vec<_>>(),
            "note": "档位之间按锚点线性插值；越界夹到 range；非有限值报 bad-age-years",
        },
        "op_semantics": {
            "mul": "base × value（base 为性别默认值，不是风格值）",
            "add": "base + value",
            "set": "value（绝对赋值）",
        },
    })
}

/// 预设 + 维度层的 JSON（`nh-face-preset/2`）。
///
/// 与 `nh-face-preset/1` 的差别只有两处新增字段（`dimensions` / `patch_trace`），
/// `id` / `label` / `sex` / `style` / `tweaks` 完全保留，旧消费方按 v1 读仍可用。
pub fn preset_json(
    preset: &FacePreset,
    sex: FaceSex,
    layered: &LayeredRecipe,
    with_trace: bool,
) -> Value {
    let tweaks: Vec<Value> = preset
        .tweaks
        .iter()
        .map(|(id, v)| json!({"param": id, "value": round4(*v)}))
        .collect();
    // 不给维度时**退回 `/1`**：老宿主遇到未知 schema 会拒收，而「今天怎么用还怎么用」
    // 是这条契约唯一不可退让的部分，所以版本号由「是否真的叠了维度」决定，而不是由本层存在决定。
    let has_dim = layered.ethnic.is_some() || layered.age.is_some();
    let has_morphs = !layered.morphs.is_empty();
    let mut out = json!({
        "schema": if has_dim || has_morphs { PRESET_SCHEMA_V2 } else { PRESET_SCHEMA },
        "id": preset.id,
        "label": preset.label,
        "sex": sex.as_str(),
        "preset_sex": preset.sex.as_str(),
        "style": preset.style,
        "tweaks": tweaks,
    });
    if has_morphs {
        if let Some(obj) = out.as_object_mut() {
            let map: serde_json::Map<String, Value> = layered
                .morphs
                .iter()
                .map(|(id, value)| ((*id).to_string(), json!(round4(*value))))
                .collect();
            obj.insert("morphs".into(), Value::Object(map));
        }
    }
    if has_dim {
        if let Some(obj) = out.as_object_mut() {
            obj.insert(
                "dimensions".into(),
                json!({
                    "ethnic": layered.ethnic,
                    "age": layered.age,
                    // 连续年龄：给了岁数就一起输出，宿主/回执不必从档位反推。
                    "age_years": layered.age_years.map(round4),
                    "axes_priority": AXIS_PRIORITY,
                }),
            );
            // trace 只在真叠了维度时才有意义：没有维度时轨迹等价于「风格覆盖基线」，
            // 那是既有 `recipe()` 早就表达过的东西，塞进契约只会制造无意义 diff。
            if with_trace {
                obj.insert("patch_trace".into(), layered.trace_json());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset::presets;

    fn catalog() -> FaceShapeCatalog {
        FaceShapeCatalog::default_human()
    }

    /// 四个档位都必须有锚点，且锚点恰好落在单档上（`t = 0`）——否则「档位 ↔ 岁数」对不上。
    #[test]
    fn anchors_line_up_with_discrete_bands() {
        for item in AGE_ITEMS {
            let anchor = age_anchor_years(item.id).expect("每档都要有代表年龄");
            let (years, low, high, t) = age_bracket(anchor).unwrap();
            assert_eq!(years, anchor);
            assert_eq!(low, high, "锚点必须落在单档上：{}", item.id);
            assert_eq!(t, 0.0);
            assert_eq!(nearest_age_id(anchor), item.id);
            assert_eq!(age_label_at(anchor), item.label);
        }
    }

    /// 连续入口在档位锚点处必须与离散档位**逐值相等**：两条入口不能各算一套。
    #[test]
    fn continuous_and_discrete_agree_at_anchors() {
        let c = catalog();
        for preset in presets() {
            for item in AGE_ITEMS {
                let anchor = age_anchor_years(item.id).unwrap();
                let discrete = layered_recipe(&c, preset.sex, None, Some(item.id), preset).unwrap();
                let continuous =
                    layered_recipe_at_age(&c, preset.sex, None, Some(anchor), preset).unwrap();
                assert_eq!(discrete.age_years, Some(anchor), "离散入口也要写回岁数");
                assert_eq!(continuous.age, Some(item.id));
                for id in AGING {
                    let a = discrete.recipe.get(id).unwrap_or(f32::NAN);
                    let b = continuous.recipe.get(id).unwrap_or(f32::NAN);
                    assert!(
                        (a - b).abs() < 1e-6,
                        "{} 在 {} 岁时：离散 {a} vs 连续 {b}",
                        id,
                        anchor
                    );
                }
            }
        }
    }

    /// 档位之间必须单调过渡：脸长随年龄增、面部饱满度随年龄减（跨全部锚点）。
    #[test]
    fn continuous_age_is_monotonic_between_anchors() {
        let c = catalog();
        let preset = presets().first().expect("至少有一套预设");
        let mut previous_length = f32::NEG_INFINITY;
        let mut previous_fullness = f32::INFINITY;
        for step in 0..=56 {
            let years = AGE_YEARS_RANGE.0 + step as f32 * 1.0; // 14..70
            let lr = layered_recipe_at_age(&c, preset.sex, None, Some(years), preset).unwrap();
            let length = lr.recipe.get("face_length").unwrap();
            let fullness = lr.recipe.get("face_fullness").unwrap();
            assert!(
                length >= previous_length - 1e-6,
                "{years} 岁的脸长 {length} 比上一岁还短"
            );
            assert!(
                fullness <= previous_fullness + 1e-6,
                "{years} 岁的饱满度 {fullness} 反而变大"
            );
            previous_length = length;
            previous_fullness = fullness;
        }
    }

    /// 越界夹到端点、非有限值报错——不猜一个年龄。
    #[test]
    fn age_years_clamp_and_reject_non_finite() {
        let c = catalog();
        let preset = presets().first().unwrap();
        let low = layered_recipe_at_age(&c, preset.sex, None, Some(-5.0), preset).unwrap();
        let at_min =
            layered_recipe_at_age(&c, preset.sex, None, Some(AGE_YEARS_RANGE.0), preset).unwrap();
        assert_eq!(low.age_years, Some(AGE_YEARS_RANGE.0));
        assert_eq!(
            low.recipe.get("face_length"),
            at_min.recipe.get("face_length")
        );

        let high = layered_recipe_at_age(&c, preset.sex, None, Some(999.0), preset).unwrap();
        assert_eq!(high.age_years, Some(AGE_YEARS_RANGE.1));

        let err = layered_recipe_at_age(&c, preset.sex, None, Some(f32::NAN), preset).unwrap_err();
        assert_eq!(err.code, "bad-age-years");
        assert_eq!(err.axis, "age");
    }

    /// 四档补丁表必须覆盖同一组参数、同一套 op：否则插值会把缺失项按中性值拉偏。
    #[test]
    fn age_patch_tables_share_params_and_ops() {
        let reference = AGE_ITEMS[0];
        for item in AGE_ITEMS {
            assert_eq!(
                item.params.len(),
                reference.params.len(),
                "{} 的补丁项数与首档不一致",
                item.id
            );
            for id in AGING {
                let a = reference.patch(id).map(|e| e.op);
                let b = item.patch(id).map(|e| e.op);
                assert_eq!(a, b, "{} 的 {id} 运算符与首档不一致", item.id);
            }
        }
    }

    /// 维度契约 JSON 要带上连续年龄的范围与锚点：宿主据此做滑杆。
    #[test]
    fn dimension_json_carries_age_years_metadata() {
        let value = dimension_json();
        assert_eq!(value["age_years"]["range"][0], json!(14.0));
        assert_eq!(value["age_years"]["range"][1], json!(70.0));
        let anchors = value["age_years"]["anchors"].as_array().unwrap();
        assert_eq!(anchors.len(), AGE_ITEMS.len());
        assert_eq!(anchors[0]["id"], json!("youth"));
        assert_eq!(anchors[0]["years"], json!(16.0));
    }
}
