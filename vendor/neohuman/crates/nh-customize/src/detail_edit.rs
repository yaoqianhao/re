//! 细节层双向读写：`契约 ⇄ 规格 ⇄ 配方`，以及面板 / 命令共用的字段登记。
//!
//! D1 只做「配方 → 契约」的单向下发；本模块补上反向那一半，让六类细节能被**读回**
//! 并与配方 JSON **双向一致**：
//!
//! - `spec_from_contract`：从 GLB 里的 `appearance.detail` 契约段还原 [`DetailSpec`]；
//! - `spec_to_recipe`：把 [`DetailSpec`] 写成**规范配方**（每层字段显式给全，含默认值），
//!   保证「读回 → 再解析」不会因为省略默认值而产生漂移；
//! - [`roundtrip`]：契约 → 配方 → 契约 → 配方，两趟配方逐字段比对，给出差异路径；
//! - 字段登记表 [`fields`]：面板控件与命令共用同一份口径（谁也不能多出一张嘴）。
//!
//! 这里不碰 GLB 字节、不碰宿主：纯数据进出，便于单测。

use serde_json::{json, Map, Value};

use crate::detail::{
    parse_detail, resolve_detail, BrowShape, DetailRegion, DetailSpec, EyelinerStyle,
    EyeshadowShape, FaceMarkPreset, IrisPattern, IrisSpec, LashSpec, LashStyle, MoleAnchor,
    MoleSide, ResolvedDetail, ScarPreset, TattooPreset,
};

/// 十二层的键 + 中文名（面板分组标题、命令回执、文档共用同一份）。
///
/// 排序即**分层渲染序**：前七层是 D1/D2 的既有层，随后四层（伤痕 / 眼影 / 眼线 /
/// 眉毛）是 P0 对齐 VRoid 新增的，一律叠在前七层之上——伤痕要盖住腮红，眼线要压在
/// 眼影之上，眉毛要在擦除底眉之后再画。
///
/// `tattoo` 之所以仍在中间而不排最后：它是**唯一需要独立 UV 的贴花层**
/// （`TEXCOORD_1`），面板单占一页，与渲染序无关。
pub const LAYERS: [(&str, &str); 13] = [
    ("skin_texture", "皮肤纹理"),
    ("freckles", "雀斑"),
    ("mole", "泪痣"),
    ("lip_lines", "唇纹"),
    ("blush", "腮红"),
    ("face_mark", "面纹"),
    ("tattoo", "纹身"),
    ("scar", "伤痕"),
    ("eyeshadow", "眼影"),
    ("eyeliner", "眼线"),
    ("brow", "眉毛"),
    ("iris", "虹膜"),
    ("lashes", "睫毛"),
];

/// 层的中文名（未知层返回 `None`，调用方据此报「不认识的细节层」）。
pub fn layer_label(key: &str) -> Option<&'static str> {
    LAYERS.iter().find(|(k, _)| *k == key).map(|(_, l)| *l)
}

/// 字段类型：决定面板用哪个控件、命令怎么取值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FieldKind {
    /// `[0,1]` 标量（强度 / 密度 / 尺寸 / 不对称度 / 透明度）。
    Unit {
        /// 面板步进按钮的步长。
        step: f32,
    },
    /// 正标量（皮肤纹理平铺尺度）。
    Scale {
        /// 下界。
        min: f32,
        /// 上界。
        max: f32,
        /// 步长。
        step: f32,
    },
    /// 枚举（调用方按 `options` 做选择与循环）。
    Enum {
        /// 可选值（与契约字符串同源）。
        options: &'static [&'static str],
    },
    /// sRGB 十六进制色（`#rrggbb`）；`null` = 用宿主默认色。
    Color,
    /// 区域集合（`DetailRegion` 子集，输出按枚举序去重）。
    Regions,
    /// 文本（面纹自定义贴图路径）；`null` = 不给贴图。
    Text,
}

/// 一个可编辑字段的登记项。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Field {
    /// 所属层（`appearance.detail` 下的键）。
    pub layer: &'static str,
    /// 层内字段名。
    pub field: &'static str,
    /// 面板显示名。
    pub label: &'static str,
    /// 取值口径。
    pub kind: FieldKind,
    /// 是否是「层开关字段」：调到关闭值即整层省略。
    pub opens: bool,
}

const SIDES: [&str; 3] = ["left", "right", "both"];
const ANCHORS: [&str; 4] = ["under_eye", "cheek", "lip_corner", "brow_tail"];
const PRESETS: [&str; 4] = ["none", "tribal", "flame", "custom"];
/// 纹身预设（与 `TattooPreset` 的契约字符串同源；`custom` 才看 `texture`）。
const TATTOO_PRESETS: [&str; 5] = ["none", "tribal", "sleeve", "script", "custom"];
/// 伤痕预设（与 `ScarPreset` 同源；`custom` 才看 `texture`）。
const SCAR_PRESETS: [&str; 6] = ["none", "cut", "burn", "slash", "cross", "custom"];
/// 眼影形状（与 `EyeshadowShape` 同源）。
const EYESHADOW_SHAPES: [&str; 5] = ["none", "round", "long", "wing", "all_around"];
/// 眼线样式（与 `EyelinerStyle` 同源）。
const EYELINER_STYLES: [&str; 5] = ["none", "line", "long_tail", "cat_eye", "double"];
/// 眉毛形状（与 `BrowShape` 同源）。
const BROW_SHAPES: [&str; 10] = [
    "none",
    "straight",
    "arch",
    "gentle_arch",
    "round",
    "angled",
    "flat",
    "willow",
    "sword",
    "crescent",
];
/// 虹膜花纹（与 `IrisPattern` 同源；`custom` 才看 `texture`）。
const IRIS_PATTERNS: [&str; 6] = ["none", "ring", "radial", "starburst", "cat", "custom"];
/// 睫毛风格（与 `LashStyle` 同源；几何层，非 `none` 即生长卡片）。
const LASH_STYLES: [&str; 6] = ["none", "natural", "long", "curl", "doll", "anime"];

/// 眉层的层键（`appearance.detail.brow`）：P2 补齐 6 参后这层的落地口径与其他层不同，
/// 同时喂贴图与独立网格，所以下面两条判定要认它。
const BROW_LAYER: &str = "brow";

/// 该字段的取值是否会改变**底色贴图**（改了就得重烘头域贴图，4 MB 级）。
///
/// 眉毛层里有五个参数只在**独立眉网格**上成立：密度（贴图画的是等宽实心块，
/// 加不了发丝）、峰位（网格按幂扭曲把峰值往前/后挪）、眉距、上下偏移、前后偏移。
/// 面板拖这五项时贴图一个像素都不会变，重烘纯属白烧时间——这条判定就是给
/// `looks::set_param` 的 `rebake` 用的：宁可少烘，也不要在一条滑块上卡 300 ms。
pub fn affects_base_texture(layer: &str, field: &str) -> bool {
    !(layer == BROW_LAYER && matches!(field, "density" | "peak" | "gap" | "off_y" | "off_z"))
}

/// 该字段是否属于**眉部几何**参数（改了必须让独立眉网格重算）。
///
/// 形状/粗细/长度/高度/倾斜既画贴图也长网格，密度与四个 P2 参数只长网格；
/// 颜色（`tint`）与贴图路径只换材质，不进几何。眉距这类参数即使贴图不变，
/// 视口里的 `nh_brow` 卡片也得跟着挪，否则"拖了没反应"。
pub fn is_brow_geometry(layer: &str, field: &str) -> bool {
    layer == BROW_LAYER
        && matches!(
            field,
            "shape"
                | "thickness"
                | "length"
                | "height"
                | "tilt"
                | "density"
                | "peak"
                | "gap"
                | "off_y"
                | "off_z"
        )
}

/// 全部字段（58 项，十三层各至少一项；顺序即面板渲染顺序）。
///
/// 眉毛（`brow`）在 P2 补齐 6 参后单独占 13 项：形状 / 粗细 / 长度 / 高度 /
/// 倾斜 / 密度 / 峰位 / 眉距 / 上下偏移 / 前后偏移 / 擦除 / 颜色 / 贴图，
/// 其中 10 项是滑块（`Unit`）——细节页面板的眉毛块因此从 4 项长到 10 项。
pub const FIELDS: [Field; 58] = [
    Field {
        layer: "skin_texture",
        field: "intensity",
        label: "强度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: true,
    },
    Field {
        layer: "skin_texture",
        field: "scale",
        label: "平铺尺度",
        kind: FieldKind::Scale {
            min: 0.01,
            max: 100.0,
            step: 1.0,
        },
        opens: false,
    },
    Field {
        layer: "freckles",
        field: "density",
        label: "密度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: true,
    },
    Field {
        layer: "freckles",
        field: "size",
        label: "斑点尺寸",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "freckles",
        field: "asymmetry",
        label: "左右不对称",
        kind: FieldKind::Unit { step: 0.1 },
        opens: false,
    },
    Field {
        layer: "freckles",
        field: "tint",
        label: "颜色",
        kind: FieldKind::Color,
        opens: false,
    },
    Field {
        layer: "freckles",
        field: "regions",
        label: "区域",
        kind: FieldKind::Regions,
        opens: false,
    },
    Field {
        layer: "mole",
        field: "side",
        label: "侧别",
        kind: FieldKind::Enum { options: &SIDES },
        opens: true,
    },
    Field {
        layer: "mole",
        field: "anchor",
        label: "锚点",
        kind: FieldKind::Enum { options: &ANCHORS },
        opens: false,
    },
    Field {
        layer: "mole",
        field: "size",
        label: "尺寸",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "mole",
        field: "tint",
        label: "颜色",
        kind: FieldKind::Color,
        opens: false,
    },
    Field {
        layer: "lip_lines",
        field: "intensity",
        label: "强度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: true,
    },
    Field {
        layer: "lip_lines",
        field: "tint",
        label: "颜色",
        kind: FieldKind::Color,
        opens: false,
    },
    Field {
        layer: "blush",
        field: "intensity",
        label: "强度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: true,
    },
    Field {
        layer: "blush",
        field: "tint",
        label: "颜色",
        kind: FieldKind::Color,
        opens: false,
    },
    Field {
        layer: "blush",
        field: "regions",
        label: "区域",
        kind: FieldKind::Regions,
        opens: false,
    },
    Field {
        layer: "face_mark",
        field: "preset",
        label: "预设",
        kind: FieldKind::Enum { options: &PRESETS },
        opens: true,
    },
    Field {
        layer: "face_mark",
        field: "texture",
        label: "贴图",
        kind: FieldKind::Text,
        opens: false,
    },
    Field {
        layer: "face_mark",
        field: "opacity",
        label: "不透明度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "tattoo",
        field: "preset",
        label: "图案",
        kind: FieldKind::Enum {
            options: &TATTOO_PRESETS,
        },
        opens: true,
    },
    Field {
        layer: "tattoo",
        field: "opacity",
        label: "不透明度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "tattoo",
        field: "coverage",
        label: "覆盖率",
        kind: FieldKind::Unit { step: 0.1 },
        opens: false,
    },
    Field {
        layer: "scar",
        field: "preset",
        label: "图案",
        kind: FieldKind::Enum {
            options: &SCAR_PRESETS,
        },
        opens: true,
    },
    Field {
        layer: "scar",
        field: "opacity",
        label: "不透明度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "scar",
        field: "tint",
        label: "颜色",
        kind: FieldKind::Color,
        opens: false,
    },
    Field {
        layer: "scar",
        field: "regions",
        label: "区域",
        kind: FieldKind::Regions,
        opens: false,
    },
    Field {
        layer: "scar",
        field: "texture",
        label: "贴图",
        kind: FieldKind::Text,
        opens: false,
    },
    Field {
        layer: "eyeshadow",
        field: "shape",
        label: "形状",
        kind: FieldKind::Enum {
            options: &EYESHADOW_SHAPES,
        },
        opens: true,
    },
    Field {
        layer: "eyeshadow",
        field: "intensity",
        label: "强度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "eyeshadow",
        field: "tint",
        label: "颜色",
        kind: FieldKind::Color,
        opens: false,
    },
    Field {
        layer: "eyeshadow",
        field: "regions",
        label: "区域",
        kind: FieldKind::Regions,
        opens: false,
    },
    Field {
        layer: "eyeliner",
        field: "style",
        label: "样式",
        kind: FieldKind::Enum {
            options: &EYELINER_STYLES,
        },
        opens: true,
    },
    Field {
        layer: "eyeliner",
        field: "intensity",
        label: "强度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "eyeliner",
        field: "length",
        label: "长度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "eyeliner",
        field: "tint",
        label: "颜色",
        kind: FieldKind::Color,
        opens: false,
    },
    Field {
        layer: "brow",
        field: "shape",
        label: "形状",
        kind: FieldKind::Enum {
            options: &BROW_SHAPES,
        },
        opens: true,
    },
    Field {
        layer: "brow",
        field: "thickness",
        label: "粗细",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "length",
        label: "长度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "height",
        label: "高度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "tilt",
        label: "倾斜",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "density",
        label: "密度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "peak",
        label: "峰位",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "gap",
        label: "眉距",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "off_y",
        label: "上下偏移",
        kind: FieldKind::Unit { step: 0.02 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "off_z",
        label: "前后偏移",
        kind: FieldKind::Unit { step: 0.02 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "erase_base",
        label: "擦除底眉",
        kind: FieldKind::Unit { step: 0.1 },
        opens: false,
    },
    Field {
        layer: "brow",
        field: "tint",
        label: "颜色",
        kind: FieldKind::Color,
        opens: false,
    },
    Field {
        layer: "brow",
        field: "texture",
        label: "贴图",
        kind: FieldKind::Text,
        opens: false,
    },
    Field {
        layer: "iris",
        field: "pattern",
        label: "花纹",
        kind: FieldKind::Enum {
            options: &IRIS_PATTERNS,
        },
        opens: true,
    },
    Field {
        layer: "iris",
        field: "color",
        label: "瞳色",
        kind: FieldKind::Color,
        opens: false,
    },
    Field {
        layer: "iris",
        field: "highlight",
        label: "高光",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "iris",
        field: "size",
        label: "大小",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "lashes",
        field: "style",
        label: "风格",
        kind: FieldKind::Enum {
            options: &LASH_STYLES,
        },
        opens: true,
    },
    Field {
        layer: "lashes",
        field: "length",
        label: "长度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "lashes",
        field: "density",
        label: "密度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "lashes",
        field: "curl",
        label: "翘度",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "lashes",
        field: "thickness",
        label: "粗细",
        kind: FieldKind::Unit { step: 0.05 },
        opens: false,
    },
    Field {
        layer: "lashes",
        field: "color",
        label: "颜色",
        kind: FieldKind::Color,
        opens: false,
    },
];

/// 全部字段。
pub fn fields() -> &'static [Field] {
    &FIELDS
}

/// 某一层的字段（面板按层分组渲染）。
pub fn layer_fields(layer: &str) -> impl Iterator<Item = &'static Field> + '_ {
    FIELDS.iter().filter(move |f| f.layer == layer)
}

/// 按「层.字段」定位登记项。
pub fn field(layer: &str, name: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| f.layer == layer && f.field == name)
}

/// 该层的开关字段名（`None` = 不认识的层）。
pub fn opening_field(layer: &str) -> Option<&'static str> {
    FIELDS
        .iter()
        .find(|f| f.layer == layer && f.opens)
        .map(|f| f.field)
}

// ---------------------------------------------------------------------------
// 规格 → 配方
// ---------------------------------------------------------------------------

/// 色值转 `#rrggbb`（小写，与契约 `tint.hex` 同口径）。
pub fn hex_of(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

/// 解析 `#rgb` / `#rrggbb`；空串与 `null` 由调用方先拦掉。
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let t = text.trim();
    let body = t.strip_prefix('#')?;
    match body.len() {
        3 => {
            let mut out = [0u8; 3];
            for (i, ch) in body.chars().enumerate() {
                let v = ch.to_digit(16)?;
                out[i] = (v * 17) as u8;
            }
            Some(out)
        }
        6 => {
            let mut out = [0u8; 3];
            for i in 0..3 {
                out[i] = u8::from_str_radix(&body[i * 2..i * 2 + 2], 16).ok()?;
            }
            Some(out)
        }
        _ => None,
    }
}

/// 区域集合：去重 + 按 `DetailRegion::ALL` 枚举序（与契约口径一致）。
pub fn normalize_regions(regions: &[DetailRegion]) -> Vec<DetailRegion> {
    DetailRegion::ALL
        .into_iter()
        .filter(|r| regions.contains(r))
        .collect()
}

/// 规格 → **规范配方**（每层字段显式给全，含默认值；关闭的层整层省略）。
///
/// 之所以显式带默认值：`parse_detail` 对缺省字段会填各自的默认值，若配方里省略，
/// 「读回 → 再写」虽然值相同，但文本不同，双向一致性就没法用逐字段比对来证明。
pub fn spec_to_recipe(spec: &DetailSpec) -> Value {
    let mut out = Map::new();
    if let Some(s) = &spec.skin_texture {
        out.insert(
            "skin_texture".into(),
            json!({ "intensity": round6(s.intensity), "scale": round6(s.scale) }),
        );
    }
    if let Some(f) = &spec.freckles {
        let mut body = json!({
            "density": round6(f.density),
            "size": round6(f.size),
            "asymmetry": round6(f.asymmetry),
            "regions": f.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
        });
        if let Some(t) = f.tint {
            body["tint"] = json!(hex_of(t));
        }
        out.insert("freckles".into(), body);
    }
    if let Some(m) = &spec.mole {
        let mut body = json!({
            "side": m.side.as_str(),
            "anchor": m.anchor.as_str(),
            "size": round6(m.size),
        });
        if let Some(t) = m.tint {
            body["tint"] = json!(hex_of(t));
        }
        out.insert("mole".into(), body);
    }
    if let Some(l) = &spec.lip_lines {
        let mut body = json!({ "intensity": round6(l.intensity) });
        if let Some(t) = l.tint {
            body["tint"] = json!(hex_of(t));
        }
        out.insert("lip_lines".into(), body);
    }
    if let Some(b) = &spec.blush {
        let mut body = json!({
            "intensity": round6(b.intensity),
            "regions": b.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
        });
        if let Some(t) = b.tint {
            body["tint"] = json!(hex_of(t));
        }
        out.insert("blush".into(), body);
    }
    if let Some(fm) = &spec.face_mark {
        let mut body = json!({
            "preset": fm.preset.as_str(),
            "opacity": round6(fm.opacity),
        });
        if let Some(t) = &fm.texture {
            body["texture"] = json!(t);
        }
        out.insert("face_mark".into(), body);
    }
    if let Some(t) = &spec.tattoo {
        let mut body = json!({
            "preset": t.preset.as_str(),
            "opacity": round6(t.opacity),
            "coverage": round6(t.coverage),
        });
        if let Some(tex) = &t.texture {
            body["texture"] = json!(tex);
        }
        out.insert("tattoo".into(), body);
    }
    if let Some(s) = &spec.scar {
        let mut body = json!({
            "preset": s.preset.as_str(),
            "opacity": round6(s.opacity),
            "regions": s.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
        });
        if let Some(t) = s.tint {
            body["tint"] = json!(hex_of(t));
        }
        if let Some(tex) = &s.texture {
            body["texture"] = json!(tex);
        }
        out.insert("scar".into(), body);
    }
    if let Some(e) = &spec.eyeshadow {
        let mut body = json!({
            "shape": e.shape.as_str(),
            "intensity": round6(e.intensity),
            "regions": e.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
        });
        if let Some(t) = e.tint {
            body["tint"] = json!(hex_of(t));
        }
        out.insert("eyeshadow".into(), body);
    }
    if let Some(l) = &spec.eyeliner {
        let mut body = json!({
            "style": l.style.as_str(),
            "intensity": round6(l.intensity),
            "length": round6(l.length),
        });
        if let Some(t) = l.tint {
            body["tint"] = json!(hex_of(t));
        }
        out.insert("eyeliner".into(), body);
    }
    if let Some(b) = &spec.brow {
        let mut body = json!({
            "shape": b.shape.as_str(),
            "thickness": round6(b.thickness),
            "length": round6(b.length),
            "height": round6(b.height),
            "tilt": round6(b.tilt),
            "density": round6(b.density),
            "peak": round6(b.peak),
            "gap": round6(b.gap),
            "off_y": round6(b.off_y),
            "off_z": round6(b.off_z),
            "erase_base": round6(b.erase_base),
        });
        if let Some(t) = b.tint {
            body["tint"] = json!(hex_of(t));
        }
        if let Some(tex) = &b.texture {
            body["texture"] = json!(tex);
        }
        out.insert("brow".into(), body);
    }
    if let Some(i) = &spec.iris {
        let mut body = json!({
            "pattern": i.pattern.as_str(),
            "highlight": round6(i.highlight),
            "size": round6(i.size),
        });
        if let Some(t) = i.tint {
            body["color"] = json!(hex_of(t));
        }
        if let Some(tex) = &i.texture {
            body["texture"] = json!(tex);
        }
        out.insert("iris".into(), body);
    }
    if let Some(l) = &spec.lashes {
        let mut body = json!({
            "style": l.style.as_str(),
            "length": round6(l.length),
            "density": round6(l.density),
            "curl": round6(l.curl),
            "thickness": round6(l.thickness),
        });
        if let Some(t) = l.tint {
            body["color"] = json!(hex_of(t));
        }
        out.insert("lashes".into(), body);
    }
    Value::Object(out)
}

/// 规格 → 契约段（`None` = 十二层全关，调用方不写 `detail` 键）。
pub fn spec_to_contract(spec: &DetailSpec) -> Option<Value> {
    resolve_detail(spec, &[]).map(|d| d.to_json())
}

// ---------------------------------------------------------------------------
// 契约 → 规格（读回）
// ---------------------------------------------------------------------------

/// 读回结果：规格 + 过程中的说明（契约里没有层、有未知层、`applied:false` 等）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetailReadback {
    /// 还原出的规格。
    pub spec: DetailSpec,
    /// 已下发的层数（契约 `resolved` 的键数，含 `applied:false`）。
    pub layers: usize,
    /// 仍需 decal 的层数（契约 `summary.decal_pending`，缺省时按层自算）。
    pub pending: usize,
    /// 读回说明（面板「读回」页直接展示）。
    pub notes: Vec<String>,
}

impl DetailReadback {
    /// 七层是否全关。
    pub fn is_empty(&self) -> bool {
        self.spec.is_empty()
    }
}

fn num_of(body: &Value, key: &str, fallback: f32) -> f32 {
    body.get(key)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(fallback)
}

fn tint_of_contract(body: &Value) -> Option<[u8; 3]> {
    let tint = body.get("tint")?;
    match tint {
        Value::String(s) => parse_hex(s),
        Value::Object(m) => m.get("hex").and_then(Value::as_str).and_then(parse_hex),
        Value::Array(items) => {
            let mut out = [0u8; 3];
            for (i, item) in items.iter().take(3).enumerate() {
                out[i] = item.as_u64().unwrap_or(0).min(255) as u8;
            }
            Some(out)
        }
        _ => None,
    }
}

fn regions_of_contract(body: &Value) -> Vec<DetailRegion> {
    regions_of_contract_of(body, DetailRegion::Cheek)
}

/// 同上，但可指定「契约没写 regions」时的默认值。
///
/// 眼影的默认必须是 `eye`：契约若因任何原因漏写 regions，读回按腮红口径落成
/// `cheek` 会让「读回 → 再写」把眼影搬到大腿上，属于静默错位。
fn regions_of_contract_of(body: &Value, default: DetailRegion) -> Vec<DetailRegion> {
    let listed: Vec<DetailRegion> = body
        .get("regions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .filter_map(DetailRegion::parse)
                .collect()
        })
        .unwrap_or_default();
    if listed.is_empty() {
        // 契约没写 regions：按 `parse_detail` 的默认口径还原，保证「读回 → 再写」不漂。
        if default == DetailRegion::Cheek {
            vec![DetailRegion::Cheek, DetailRegion::Nose]
        } else {
            vec![default]
        }
    } else {
        normalize_regions(&listed)
    }
}

/// 从契约的 `appearance.detail` 段还原规格。
///
/// 宽容口径与 `parse_detail` 相反：契约是我们自己写出去的，读回时**不因为一层怪值
/// 就拒绝整份资产**——能读的照读，读不了的记进 `notes` 并跳过该字段。
pub fn spec_from_contract(contract: &Value) -> DetailReadback {
    let mut out = DetailReadback::default();
    let resolved = match contract.get("resolved").and_then(Value::as_object) {
        Some(map) => map,
        None => {
            out.notes
                .push("契约里没有 detail.resolved：十二层视为全关（等价不写 detail 键）".into());
            return out;
        }
    };
    out.layers = resolved.len();
    out.pending = contract
        .get("summary")
        .and_then(|s| s.get("decal_pending"))
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(0);

    let mut spec = DetailSpec::default();
    for (key, body) in resolved {
        let applied = body.get("applied").and_then(Value::as_bool).unwrap_or(true);
        match key.as_str() {
            "skin_texture" => {
                let intensity = num_of(body, "intensity", 0.0);
                let scale = num_of(body, "scale", 1.0);
                if intensity > 0.0 {
                    spec.skin_texture = Some(crate::detail::SkinTextureSpec { intensity, scale });
                } else {
                    out.notes.push(
                        "skin_texture.intensity=0：契约把它写成「关闭」，读回视为未开启".into(),
                    );
                }
            }
            "freckles" => {
                let density = num_of(body, "density", 0.0);
                if density > 0.0 {
                    spec.freckles = Some(crate::detail::FrecklesSpec {
                        density,
                        size: num_of(body, "size", 0.5),
                        tint: tint_of_contract(body),
                        regions: regions_of_contract(body),
                        asymmetry: num_of(body, "asymmetry", 0.0),
                    });
                } else {
                    out.notes
                        .push("freckles.density=0：契约把它写成「关闭」，读回视为未开启".into());
                }
            }
            "mole" => {
                let side = body
                    .get("side")
                    .and_then(Value::as_str)
                    .and_then(MoleSide::parse)
                    .unwrap_or(MoleSide::Left);
                let anchor = body
                    .get("anchor")
                    .and_then(Value::as_str)
                    .and_then(MoleAnchor::parse)
                    .unwrap_or(MoleAnchor::UnderEye);
                spec.mole = Some(crate::detail::MoleSpec {
                    side,
                    anchor,
                    size: num_of(body, "size", 0.4),
                    tint: tint_of_contract(body),
                });
            }
            "lip_lines" => {
                let intensity = num_of(body, "intensity", 0.0);
                if intensity > 0.0 {
                    spec.lip_lines = Some(crate::detail::LipLinesSpec {
                        intensity,
                        tint: tint_of_contract(body),
                    });
                }
            }
            "blush" => {
                let intensity = num_of(body, "intensity", 0.0);
                if intensity > 0.0 {
                    spec.blush = Some(crate::detail::BlushSpec {
                        intensity,
                        tint: tint_of_contract(body),
                        regions: regions_of_contract(body),
                    });
                }
            }
            "face_mark" => {
                let preset = body
                    .get("preset")
                    .and_then(Value::as_str)
                    .and_then(FaceMarkPreset::parse)
                    .unwrap_or(FaceMarkPreset::None);
                if preset != FaceMarkPreset::None {
                    if !applied {
                        out.notes.push(format!(
                            "face_mark.applied=false（{}）：参数保留可编辑，宿主侧仍需 decal 才能看到图案",
                            body.get("reason")
                                .and_then(|r| r.get("code"))
                                .and_then(Value::as_str)
                                .unwrap_or("无 reason")
                        ));
                    }
                    spec.face_mark = Some(crate::detail::FaceMarkSpec {
                        preset,
                        texture: body
                            .get("texture")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .filter(|s| !s.trim().is_empty()),
                        opacity: num_of(body, "opacity", 0.85),
                    });
                }
            }
            "tattoo" => {
                let preset = body
                    .get("preset")
                    .and_then(Value::as_str)
                    .and_then(TattooPreset::parse)
                    .unwrap_or(TattooPreset::None);
                // 旧路径塞进 detail.tattoo 却没有 preset、只给贴图的（迁移期产物）
                // 按 `custom` 认，否则读回会静默丢图。
                let has_texture = body
                    .get("texture")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                let preset = if preset == TattooPreset::None && has_texture {
                    TattooPreset::Custom
                } else {
                    preset
                };
                if preset != TattooPreset::None {
                    if !applied {
                        out.notes.push(format!(
                            "tattoo.applied=false（{}）：参数保留可编辑，宿主侧仍需贴花才能看到图案",
                            body.get("reason")
                                .and_then(|r| r.get("code"))
                                .and_then(Value::as_str)
                                .unwrap_or("无 reason")
                        ));
                    }
                    spec.tattoo = Some(crate::detail::TattooSpec {
                        preset,
                        texture: body
                            .get("texture")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .filter(|s| !s.trim().is_empty()),
                        opacity: num_of(body, "opacity", 0.9),
                        coverage: num_of(body, "coverage", 0.5),
                    });
                }
            }
            "scar" => {
                let preset = body
                    .get("preset")
                    .and_then(Value::as_str)
                    .and_then(ScarPreset::parse)
                    .unwrap_or(ScarPreset::None);
                // 与 tattoo 同口径：只给贴图不给 preset 的历史产物按 `custom` 认，
                // 否则读回会静默丢图。
                let has_texture = body
                    .get("texture")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                let preset = if preset == ScarPreset::None && has_texture {
                    ScarPreset::Custom
                } else {
                    preset
                };
                if preset != ScarPreset::None {
                    if !applied {
                        out.notes.push(format!(
                            "scar.applied=false（{}）：参数保留可编辑，宿主侧仍需贴花才能看到伤疤",
                            body.get("reason")
                                .and_then(|r| r.get("code"))
                                .and_then(Value::as_str)
                                .unwrap_or("无 reason")
                        ));
                    }
                    spec.scar = Some(crate::detail::ScarSpec {
                        preset,
                        texture: body
                            .get("texture")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .filter(|s| !s.trim().is_empty()),
                        opacity: num_of(body, "opacity", 0.85),
                        tint: tint_of_contract(body),
                        regions: regions_of_contract(body),
                    });
                }
            }
            "eyeshadow" => {
                let shape = body
                    .get("shape")
                    .and_then(Value::as_str)
                    .and_then(EyeshadowShape::parse)
                    .unwrap_or(EyeshadowShape::None);
                let intensity = num_of(body, "intensity", 0.0);
                if shape != EyeshadowShape::None && intensity > 0.0 {
                    spec.eyeshadow = Some(crate::detail::EyeshadowSpec {
                        shape,
                        intensity,
                        tint: tint_of_contract(body),
                        regions: regions_of_contract_of(body, DetailRegion::Eye),
                    });
                }
            }
            "eyeliner" => {
                let style = body
                    .get("style")
                    .and_then(Value::as_str)
                    .and_then(EyelinerStyle::parse)
                    .unwrap_or(EyelinerStyle::None);
                let intensity = num_of(body, "intensity", 0.0);
                if style != EyelinerStyle::None && intensity > 0.0 {
                    spec.eyeliner = Some(crate::detail::EyelinerSpec {
                        style,
                        intensity,
                        tint: tint_of_contract(body),
                        length: num_of(body, "length", 0.5),
                    });
                }
            }
            "brow" => {
                let shape = body
                    .get("shape")
                    .and_then(Value::as_str)
                    .and_then(BrowShape::parse)
                    .unwrap_or(BrowShape::None);
                let erase_base = body
                    .get("erase_base")
                    .and_then(Value::as_f64)
                    .map(|v| v as f32)
                    .or_else(|| {
                        body.get("erase")
                            .and_then(|e| e.get("strength"))
                            .and_then(Value::as_f64)
                            .map(|v| v as f32)
                    })
                    .unwrap_or(0.0);
                // 与 `parse_detail` 同口径：`shape=none` 但 `erase_base>0` 是有效状态
                // （只擦底图不画新眉），不能当关闭丢掉，否则「擦掉画死眉毛」永远读不回来。
                if shape != BrowShape::None || erase_base > 0.0 {
                    if !applied {
                        out.notes.push(format!(
                            "brow.applied=false（{}）：参数保留可编辑，需头部子域 UV 才能落图",
                            body.get("reason")
                                .and_then(|r| r.get("code"))
                                .and_then(Value::as_str)
                                .unwrap_or("无 reason")
                        ));
                    }
                    spec.brow = Some(crate::detail::BrowSpec {
                        shape,
                        thickness: num_of(body, "thickness", 0.5),
                        length: num_of(body, "length", 0.5),
                        height: num_of(body, "height", 0.5),
                        tilt: num_of(body, "tilt", 0.5),
                        density: num_of(body, "density", 0.5),
                        peak: num_of(body, "peak", 0.5),
                        gap: num_of(body, "gap", 0.5),
                        off_y: num_of(body, "off_y", 0.5),
                        off_z: num_of(body, "off_z", 0.5),
                        tint: tint_of_contract(body),
                        erase_base,
                        texture: body
                            .get("texture")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .filter(|s| !s.trim().is_empty()),
                    });
                }
            }
            "iris" => {
                let pattern = body
                    .get("pattern")
                    .and_then(Value::as_str)
                    .and_then(IrisPattern::parse)
                    .unwrap_or(IrisPattern::None);
                if pattern != IrisPattern::None {
                    if !applied {
                        out.notes.push(format!(
                            "iris.applied=false（{}）：花纹参数保留可编辑，需头部子域 UV 才能落图",
                            body.get("reason")
                                .and_then(|r| r.get("code"))
                                .and_then(Value::as_str)
                                .unwrap_or("无 reason")
                        ));
                    }
                    spec.iris = Some(IrisSpec {
                        pattern,
                        texture: body
                            .get("texture")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .filter(|s| !s.trim().is_empty()),
                        // 契约里瞳色写在 `color`（同时也会落一份 `tint` 对象）；
                        // `tint_of_contract` 只认 `tint`，所以这里兜底读 `color` 字符串。
                        tint: tint_of_contract(body).or_else(|| {
                            body.get("color")
                                .and_then(Value::as_str)
                                .and_then(parse_hex)
                        }),
                        highlight: num_of(body, "highlight", 0.35),
                        size: num_of(body, "size", 0.5),
                    });
                }
            }
            "lashes" => {
                let style = body
                    .get("style")
                    .and_then(Value::as_str)
                    .and_then(LashStyle::parse)
                    .unwrap_or(LashStyle::None);
                if style != LashStyle::None {
                    spec.lashes = Some(LashSpec {
                        style,
                        length: num_of(body, "length", 0.5),
                        density: num_of(body, "density", 0.5),
                        curl: num_of(body, "curl", 0.5),
                        thickness: num_of(body, "thickness", 0.5),
                        tint: tint_of_contract(body).or_else(|| {
                            body.get("color")
                                .and_then(Value::as_str)
                                .and_then(parse_hex)
                        }),
                    });
                }
            }
            other => out.notes.push(format!(
                "契约里有未识别的细节层 `{other}`，已跳过（本仓只认十三类）"
            )),
        }
    }
    out.spec = spec;
    out
}

// ---------------------------------------------------------------------------
// 双向一致：契约 → 配方 → 契约 → 配方
// ---------------------------------------------------------------------------

/// 一次往返体检的结果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoundTrip {
    /// 两趟配方逐字段一致。
    pub consistent: bool,
    /// 从契约读出的规范配方（可直接当 `apply_recipe` 的 `appearance.detail` 用）。
    pub recipe: Value,
    /// 差异路径（`freckles.density` 这种；一致时为空）。
    pub diffs: Vec<String>,
    /// 读回说明。
    pub notes: Vec<String>,
}

/// 契约 ⇄ 配方往返：`契约 → 规格 → 配方 → 规格 → 契约 → 规格 → 配方`，比对两趟配方。
///
/// 只比对配方而不比对契约字节是有意的：契约里带 `reason.detail` 人读文案与
/// `clamped[]`（依赖当次解析时传入的夹取记录），拿字节比对会把这些「叙述性字段」
/// 也算成不一致；配方才是「这份资产到底要什么」的唯一事实。
pub fn roundtrip(contract: &Value) -> RoundTrip {
    let read = spec_from_contract(contract);
    let mut out = RoundTrip {
        recipe: spec_to_recipe(&read.spec),
        notes: read.notes.clone(),
        ..Default::default()
    };

    // 空配方是合法终点（七层全关）：`resolve_detail` 对空规格返回 `None`，
    // 那不是「回读失败」，只是没有层可写。
    if out.recipe.as_object().is_some_and(|m| m.is_empty()) {
        out.consistent = true;
        return out;
    }

    let parsed = match parse_detail(&out.recipe, &|_| true) {
        Ok(p) => p,
        Err(err) => {
            out.diffs.push(format!("配方回读失败：{err}"));
            return out;
        }
    };
    for (path, why) in &parsed.unknown {
        out.notes.push(format!("回读时未识别 `{path}`：{why}"));
    }
    let reparsed = match resolve_detail(&parsed.spec, &[]) {
        Some(detail) => detail,
        None => {
            out.diffs.push("配方回读后七层全空（应为空配方）".into());
            return out;
        }
    };
    let again = spec_from_contract(&reparsed.to_json());
    let recipe2 = spec_to_recipe(&again.spec);
    diff_value("", &out.recipe, &recipe2, &mut out.diffs);
    out.diffs.truncate(20);
    out.consistent = out.diffs.is_empty();
    out
}

fn diff_value(path: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                match y.get(k) {
                    Some(w) => diff_value(&p, v, w, out),
                    None => out.push(format!("{p}：回读后缺失")),
                }
            }
            for k in y.keys() {
                if !x.contains_key(k) {
                    let p = if path.is_empty() {
                        k.clone()
                    } else {
                        format!("{path}.{k}")
                    };
                    out.push(format!("{p}：回读后多出"));
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                out.push(format!("{path}：数组长度 {} ≠ {}", x.len(), y.len()));
                return;
            }
            for (i, (v, w)) in x.iter().zip(y.iter()).enumerate() {
                diff_value(&format!("{path}[{i}]"), v, w, out);
            }
        }
        _ => {
            if a != b {
                out.push(format!("{path}：{} ≠ {}", brief(a), brief(b)));
            }
        }
    }
}

fn brief(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// 字段读写（面板控件与命令共用）
// ---------------------------------------------------------------------------

/// 一次字段写入的结果。
#[derive(Clone, Debug, PartialEq)]
pub struct SetOutcome {
    /// 值是否真的变了。
    pub changed: bool,
    /// 写入后该层是否被关闭（整层省略）。
    pub closed: bool,
    /// 人读说明（夹取、层开启、层关闭等都记在这里）。
    pub note: String,
    /// 写入后的值（层被关闭时为 `null`）。
    pub value: Value,
}

fn unit_in(name: &str, v: f32) -> (f32, Option<String>) {
    if !v.is_finite() {
        return (0.0, Some(format!("`{name}` 收到非有限数，按 0 处理")));
    }
    if v < 0.0 {
        (0.0, Some(format!("`{name}`={v} 低于下界 0，已夹取")))
    } else if v > 1.0 {
        (1.0, Some(format!("`{name}`={v} 超过上界 1，已夹取")))
    } else {
        (v, None)
    }
}

fn scale_in(name: &str, v: f32) -> (f32, Option<String>) {
    if !v.is_finite() || v <= 0.0 {
        (0.01, Some(format!("`{name}`={v} 必须 > 0，按 0.01 处理")))
    } else if v > 100.0 {
        (100.0, Some(format!("`{name}`={v} 超过上界 100，已夹取")))
    } else {
        (v, None)
    }
}

fn regions_in(v: &Value) -> Result<Vec<DetailRegion>, String> {
    let listed: Vec<DetailRegion> = match v {
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                let s = item.as_str().ok_or_else(|| {
                    "`regions` 数组元素必须是字符串（cheek / nose / forehead / full_face / eye）"
                        .to_string()
                })?;
                out.push(DetailRegion::parse(s).ok_or_else(|| {
                    format!(
                        "`regions` 里的 `{s}` 非法；可选：cheek / nose / forehead / full_face / eye"
                    )
                })?);
            }
            out
        }
        Value::String(s) => {
            let mut out = Vec::new();
            for part in s
                .split([',', '|', '/', ' '])
                .filter(|p| !p.trim().is_empty())
            {
                out.push(DetailRegion::parse(part).ok_or_else(|| {
                    format!(
                        "`regions` 里的 `{part}` 非法；可选：cheek / nose / forehead / full_face / eye"
                    )
                })?);
            }
            out
        }
        _ => return Err("`regions` 必须是数组或逗号分隔字符串".into()),
    };
    if listed.is_empty() {
        return Err("`regions` 不能为空：至少给一个区域".into());
    }
    Ok(normalize_regions(&listed))
}

/// 读一个字段（层未开启时返回 `None`）。
pub fn get(spec: &DetailSpec, layer: &str, name: &str) -> Option<Value> {
    match (layer, name) {
        ("skin_texture", "intensity") => spec
            .skin_texture
            .as_ref()
            .map(|s| json!(round6(s.intensity))),
        ("skin_texture", "scale") => spec.skin_texture.as_ref().map(|s| json!(round6(s.scale))),
        ("freckles", "density") => spec.freckles.as_ref().map(|f| json!(round6(f.density))),
        ("freckles", "size") => spec.freckles.as_ref().map(|f| json!(round6(f.size))),
        ("freckles", "asymmetry") => spec.freckles.as_ref().map(|f| json!(round6(f.asymmetry))),
        ("freckles", "tint") => spec
            .freckles
            .as_ref()
            .map(|f| f.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        ("freckles", "regions") => spec
            .freckles
            .as_ref()
            .map(|f| json!(f.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>())),
        ("mole", "side") => spec.mole.as_ref().map(|m| json!(m.side.as_str())),
        ("mole", "anchor") => spec.mole.as_ref().map(|m| json!(m.anchor.as_str())),
        ("mole", "size") => spec.mole.as_ref().map(|m| json!(round6(m.size))),
        ("mole", "tint") => spec
            .mole
            .as_ref()
            .map(|m| m.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        ("lip_lines", "intensity") => spec.lip_lines.as_ref().map(|l| json!(round6(l.intensity))),
        ("lip_lines", "tint") => spec
            .lip_lines
            .as_ref()
            .map(|l| l.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        ("blush", "intensity") => spec.blush.as_ref().map(|b| json!(round6(b.intensity))),
        ("blush", "tint") => spec
            .blush
            .as_ref()
            .map(|b| b.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        ("blush", "regions") => spec
            .blush
            .as_ref()
            .map(|b| json!(b.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>())),
        ("face_mark", "preset") => spec.face_mark.as_ref().map(|f| json!(f.preset.as_str())),
        ("face_mark", "texture") => spec
            .face_mark
            .as_ref()
            .map(|f| f.texture.clone().map(|t| json!(t)).unwrap_or(Value::Null)),
        ("face_mark", "opacity") => spec.face_mark.as_ref().map(|f| json!(round6(f.opacity))),
        ("tattoo", "preset") => spec.tattoo.as_ref().map(|t| json!(t.preset.as_str())),
        ("tattoo", "opacity") => spec.tattoo.as_ref().map(|t| json!(round6(t.opacity))),
        ("tattoo", "coverage") => spec.tattoo.as_ref().map(|t| json!(round6(t.coverage))),
        ("scar", "preset") => spec.scar.as_ref().map(|s| json!(s.preset.as_str())),
        ("scar", "opacity") => spec.scar.as_ref().map(|s| json!(round6(s.opacity))),
        ("scar", "tint") => spec
            .scar
            .as_ref()
            .map(|s| s.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        ("scar", "regions") => spec
            .scar
            .as_ref()
            .map(|s| json!(s.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>())),
        ("scar", "texture") => spec
            .scar
            .as_ref()
            .map(|s| s.texture.clone().map(|t| json!(t)).unwrap_or(Value::Null)),
        ("eyeshadow", "shape") => spec.eyeshadow.as_ref().map(|e| json!(e.shape.as_str())),
        ("eyeshadow", "intensity") => spec.eyeshadow.as_ref().map(|e| json!(round6(e.intensity))),
        ("eyeshadow", "tint") => spec
            .eyeshadow
            .as_ref()
            .map(|e| e.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        ("eyeshadow", "regions") => spec
            .eyeshadow
            .as_ref()
            .map(|e| json!(e.regions.iter().map(|r| r.as_str()).collect::<Vec<_>>())),
        ("eyeliner", "style") => spec.eyeliner.as_ref().map(|l| json!(l.style.as_str())),
        ("eyeliner", "intensity") => spec.eyeliner.as_ref().map(|l| json!(round6(l.intensity))),
        ("eyeliner", "length") => spec.eyeliner.as_ref().map(|l| json!(round6(l.length))),
        ("eyeliner", "tint") => spec
            .eyeliner
            .as_ref()
            .map(|l| l.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        ("brow", "shape") => spec.brow.as_ref().map(|b| json!(b.shape.as_str())),
        ("brow", "thickness") => spec.brow.as_ref().map(|b| json!(round6(b.thickness))),
        ("brow", "length") => spec.brow.as_ref().map(|b| json!(round6(b.length))),
        ("brow", "height") => spec.brow.as_ref().map(|b| json!(round6(b.height))),
        ("brow", "tilt") => spec.brow.as_ref().map(|b| json!(round6(b.tilt))),
        ("brow", "density") => spec.brow.as_ref().map(|b| json!(round6(b.density))),
        ("brow", "peak") => spec.brow.as_ref().map(|b| json!(round6(b.peak))),
        ("brow", "gap") => spec.brow.as_ref().map(|b| json!(round6(b.gap))),
        ("brow", "off_y") => spec.brow.as_ref().map(|b| json!(round6(b.off_y))),
        ("brow", "off_z") => spec.brow.as_ref().map(|b| json!(round6(b.off_z))),
        ("brow", "erase_base") => spec.brow.as_ref().map(|b| json!(round6(b.erase_base))),
        ("brow", "tint") => spec
            .brow
            .as_ref()
            .map(|b| b.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        ("brow", "texture") => spec
            .brow
            .as_ref()
            .map(|b| b.texture.clone().map(|t| json!(t)).unwrap_or(Value::Null)),
        ("iris", "pattern") => spec.iris.as_ref().map(|i| json!(i.pattern.as_str())),
        ("iris", "color") => spec
            .iris
            .as_ref()
            .map(|i| i.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        ("iris", "highlight") => spec.iris.as_ref().map(|i| json!(round6(i.highlight))),
        ("iris", "size") => spec.iris.as_ref().map(|i| json!(round6(i.size))),
        ("lashes", "style") => spec.lashes.as_ref().map(|l| json!(l.style.as_str())),
        ("lashes", "length") => spec.lashes.as_ref().map(|l| json!(round6(l.length))),
        ("lashes", "density") => spec.lashes.as_ref().map(|l| json!(round6(l.density))),
        ("lashes", "curl") => spec.lashes.as_ref().map(|l| json!(round6(l.curl))),
        ("lashes", "thickness") => spec.lashes.as_ref().map(|l| json!(round6(l.thickness))),
        ("lashes", "color") => spec
            .lashes
            .as_ref()
            .map(|l| l.tint.map(|t| json!(hex_of(t))).unwrap_or(Value::Null)),
        _ => None,
    }
}

/// 关掉一整层（返回该层此前是否开启）。
pub fn close(spec: &mut DetailSpec, layer: &str) -> bool {
    match layer {
        "skin_texture" => spec.skin_texture.take().is_some(),
        "freckles" => spec.freckles.take().is_some(),
        "mole" => spec.mole.take().is_some(),
        "lip_lines" => spec.lip_lines.take().is_some(),
        "blush" => spec.blush.take().is_some(),
        "face_mark" => spec.face_mark.take().is_some(),
        "tattoo" => spec.tattoo.take().is_some(),
        "scar" => spec.scar.take().is_some(),
        "eyeshadow" => spec.eyeshadow.take().is_some(),
        "eyeliner" => spec.eyeliner.take().is_some(),
        "brow" => spec.brow.take().is_some(),
        "iris" => spec.iris.take().is_some(),
        "lashes" => spec.lashes.take().is_some(),
        _ => false,
    }
}

/// 写一个字段。
///
/// 语义约定（与契约同口径）：
/// - 开关字段（`intensity` / `density` / `mole.side` / `face_mark.preset`）调到关闭值
///   （0 / `none`）即**整层省略**，而不是下发一个 0；
/// - 非开关字段在层未开启时：`mole` / `face_mark` 允许「先给参数」并自动带默认开启，
///   其余四层必须先开强度，否则报错（否则用户以为写了、宿主却看不到）。
pub fn set(
    spec: &mut DetailSpec,
    layer: &str,
    name: &str,
    value: &Value,
) -> Result<SetOutcome, String> {
    let meta = field(layer, name).ok_or_else(|| {
        format!(
            "不认识的细节字段 `{layer}.{name}`；可用：{}",
            FIELDS
                .iter()
                .filter(|f| f.layer == layer)
                .map(|f| f.field)
                .collect::<Vec<_>>()
                .join(" / ")
        )
    })?;

    // 层未开启时，非开关字段的落地规则。
    let mut reopened = String::new();
    let layer_open = get(spec, layer, opening_field(layer).unwrap_or(name)).is_some();
    if !layer_open && !meta.opens {
        match layer {
            "mole" => {
                spec.mole = Some(crate::detail::MoleSpec {
                    side: MoleSide::Left,
                    anchor: MoleAnchor::UnderEye,
                    size: 0.4,
                    tint: None,
                });
                reopened =
                    "（泪痣层原本未开启，已按默认 side=left / anchor=under_eye 开启）".into();
            }
            "face_mark" => {
                spec.face_mark = Some(crate::detail::FaceMarkSpec {
                    preset: FaceMarkPreset::Tribal,
                    texture: None,
                    opacity: 0.85,
                });
                reopened =
                    "（面纹层原本未开启，已按默认 preset=tribal / opacity=0.85 开启）".into();
            }
            "tattoo" => {
                spec.tattoo = Some(crate::detail::TattooSpec {
                    preset: TattooPreset::Tribal,
                    texture: None,
                    opacity: 0.9,
                    coverage: 0.5,
                });
                reopened = "（纹身层原本未开启，已按默认 preset=tribal / opacity=0.9 / coverage=0.5 开启）"
                    .into();
            }
            "scar" => {
                spec.scar = Some(crate::detail::ScarSpec {
                    preset: ScarPreset::Cut,
                    texture: None,
                    opacity: 0.85,
                    tint: None,
                    regions: vec![DetailRegion::Cheek],
                });
                reopened =
                    "（伤痕层原本未开启，已按默认 preset=cut / opacity=0.85 / regions=cheek 开启）"
                        .into();
            }
            "eyeshadow" => {
                spec.eyeshadow = Some(crate::detail::EyeshadowSpec {
                    shape: EyeshadowShape::Round,
                    intensity: 0.5,
                    tint: None,
                    regions: vec![DetailRegion::Eye],
                });
                reopened =
                    "（眼影层原本未开启，已按默认 shape=round / intensity=0.5 / regions=eye 开启）"
                        .into();
            }
            "eyeliner" => {
                spec.eyeliner = Some(crate::detail::EyelinerSpec {
                    style: EyelinerStyle::Line,
                    intensity: 0.6,
                    tint: None,
                    length: 0.5,
                });
                reopened =
                    "（眼线层原本未开启，已按默认 style=line / intensity=0.6 / length=0.5 开启）"
                        .into();
            }
            "brow" => {
                spec.brow = Some(crate::detail::BrowSpec {
                    erase_base: 1.0,
                    ..Default::default()
                });
                reopened =
                    "（眉毛层原本未开启，已按默认 shape=gentle_arch / 各项 0.5 / 擦除底眉 1.0 开启）"
                        .into();
            }
            "iris" => {
                spec.iris = Some(crate::detail::IrisSpec {
                    pattern: IrisPattern::Ring,
                    texture: None,
                    tint: None,
                    highlight: 0.35,
                    size: 0.5,
                });
                reopened =
                    "（虹膜层原本未开启，已按默认 pattern=ring / highlight=0.35 / size=0.5 开启）"
                        .into();
            }
            "lashes" => {
                spec.lashes = Some(crate::detail::LashSpec {
                    style: LashStyle::Natural,
                    length: 0.5,
                    density: 0.5,
                    curl: 0.5,
                    thickness: 0.5,
                    tint: None,
                });
                reopened =
                    "（睫毛层原本未开启，已按默认 style=natural / 长度·密度·翘度·粗细 0.5 开启）"
                        .into();
            }
            _ => {
                return Err(format!(
                    "{layer} 层还没开启：先把 `{layer}.{}` 调到 > 0，再改 `{name}`",
                    opening_field(layer).unwrap_or("intensity")
                ))
            }
        }
    }

    let before = get(spec, layer, name);
    let mut closed = false;
    let mut note = String::new();

    match (layer, name, &meta.kind) {
        ("skin_texture", "intensity", _) => {
            let (v, n) = unit_in("skin_texture.intensity", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if v <= 0.0 {
                closed = close(spec, "skin_texture");
                note.push_str("强度=0：整层省略（等价关闭）");
            } else {
                let scale = spec.skin_texture.as_ref().map(|s| s.scale).unwrap_or(1.0);
                spec.skin_texture = Some(crate::detail::SkinTextureSpec {
                    intensity: v,
                    scale,
                });
            }
        }
        ("skin_texture", "scale", _) => {
            let (v, n) = scale_in("skin_texture.scale", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(s) = spec.skin_texture.as_mut() {
                s.scale = v;
            }
        }
        ("freckles", "density", _) => {
            let (v, n) = unit_in("freckles.density", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if v <= 0.0 {
                closed = close(spec, "freckles");
                note.push_str("密度=0：整层省略（等价关闭）");
            } else {
                let cur = spec
                    .freckles
                    .clone()
                    .unwrap_or(crate::detail::FrecklesSpec {
                        density: v,
                        size: 0.5,
                        tint: None,
                        regions: vec![DetailRegion::Cheek, DetailRegion::Nose],
                        asymmetry: 0.0,
                    });
                spec.freckles = Some(crate::detail::FrecklesSpec { density: v, ..cur });
            }
        }
        ("freckles", "size", _) | ("freckles", "asymmetry", _) => {
            let (v, n) = unit_in(&format!("freckles.{name}"), as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(f) = spec.freckles.as_mut() {
                if name == "size" {
                    f.size = v;
                } else {
                    f.asymmetry = v;
                }
            }
        }
        ("freckles", "tint", _)
        | ("mole", "tint", _)
        | ("lip_lines", "tint", _)
        | ("blush", "tint", _)
        | ("scar", "tint", _)
        | ("eyeshadow", "tint", _)
        | ("eyeliner", "tint", _)
        | ("brow", "tint", _) => {
            let rgb = if value.is_null() {
                None
            } else {
                let text = value
                    .as_str()
                    .ok_or_else(|| format!("`{layer}.tint` 必须是 `#rrggbb` 字符串或 null"))?;
                if text.trim().is_empty() {
                    None
                } else {
                    Some(parse_hex(text).ok_or_else(|| {
                        format!("`{layer}.tint`=`{text}` 不是合法色值；要 `#RRGGBB` 或 `#RGB`")
                    })?)
                }
            };
            match layer {
                "freckles" => {
                    if let Some(f) = spec.freckles.as_mut() {
                        f.tint = rgb;
                    }
                }
                "mole" => {
                    if let Some(m) = spec.mole.as_mut() {
                        m.tint = rgb;
                    }
                }
                "lip_lines" => {
                    if let Some(l) = spec.lip_lines.as_mut() {
                        l.tint = rgb;
                    }
                }
                "blush" => {
                    if let Some(b) = spec.blush.as_mut() {
                        b.tint = rgb;
                    }
                }
                "scar" => {
                    if let Some(s) = spec.scar.as_mut() {
                        s.tint = rgb;
                    }
                }
                "eyeshadow" => {
                    if let Some(e) = spec.eyeshadow.as_mut() {
                        e.tint = rgb;
                    }
                }
                "eyeliner" => {
                    if let Some(l) = spec.eyeliner.as_mut() {
                        l.tint = rgb;
                    }
                }
                _ => {
                    if let Some(b) = spec.brow.as_mut() {
                        b.tint = rgb;
                    }
                }
            }
            if rgb.is_none() {
                note.push_str("色值置空：回到宿主默认色");
            }
        }
        ("freckles", "regions", _)
        | ("blush", "regions", _)
        | ("scar", "regions", _)
        | ("eyeshadow", "regions", _) => {
            let regions = regions_in(value)?;
            match layer {
                "freckles" => {
                    if let Some(f) = spec.freckles.as_mut() {
                        f.regions = regions;
                    }
                }
                "blush" => {
                    if let Some(b) = spec.blush.as_mut() {
                        b.regions = regions;
                    }
                }
                "scar" => {
                    if let Some(s) = spec.scar.as_mut() {
                        s.regions = regions;
                    }
                }
                _ => {
                    if let Some(e) = spec.eyeshadow.as_mut() {
                        e.regions = regions;
                    }
                }
            }
        }
        ("mole", "side", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`mole.side` 必须是字符串（left / right / both）".to_string())?;
            let side = MoleSide::parse(raw)
                .ok_or_else(|| format!("`mole.side`=`{raw}` 非法；可选：{}", SIDES.join(" / ")))?;
            let cur = spec.mole.unwrap_or(crate::detail::MoleSpec {
                side,
                anchor: MoleAnchor::UnderEye,
                size: 0.4,
                tint: None,
            });
            spec.mole = Some(crate::detail::MoleSpec { side, ..cur });
        }
        ("mole", "anchor", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`mole.anchor` 必须是字符串".to_string())?;
            let anchor = MoleAnchor::parse(raw).ok_or_else(|| {
                format!("`mole.anchor`=`{raw}` 非法；可选：{}", ANCHORS.join(" / "))
            })?;
            if let Some(m) = spec.mole.as_mut() {
                m.anchor = anchor;
            }
        }
        ("mole", "size", _) => {
            let (v, n) = unit_in("mole.size", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(m) = spec.mole.as_mut() {
                m.size = v;
            }
        }
        ("lip_lines", "intensity", _) => {
            let (v, n) = unit_in("lip_lines.intensity", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if v <= 0.0 {
                closed = close(spec, "lip_lines");
                note.push_str("强度=0：整层省略（等价关闭）");
            } else {
                let tint = spec.lip_lines.as_ref().and_then(|l| l.tint);
                spec.lip_lines = Some(crate::detail::LipLinesSpec { intensity: v, tint });
            }
        }
        ("blush", "intensity", _) => {
            let (v, n) = unit_in("blush.intensity", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if v <= 0.0 {
                closed = close(spec, "blush");
                note.push_str("强度=0：整层省略（等价关闭）");
            } else {
                let cur = spec.blush.clone().unwrap_or(crate::detail::BlushSpec {
                    intensity: v,
                    tint: None,
                    regions: vec![DetailRegion::Cheek],
                });
                spec.blush = Some(crate::detail::BlushSpec {
                    intensity: v,
                    ..cur
                });
            }
        }
        ("face_mark", "preset", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`face_mark.preset` 必须是字符串".to_string())?;
            let preset = FaceMarkPreset::parse(raw).ok_or_else(|| {
                format!(
                    "`face_mark.preset`=`{raw}` 非法；可选：{}",
                    PRESETS.join(" / ")
                )
            })?;
            if preset == FaceMarkPreset::None {
                closed = close(spec, "face_mark");
                note.push_str("preset=none：整层省略（等价关闭）");
            } else {
                let cur = spec
                    .face_mark
                    .clone()
                    .unwrap_or(crate::detail::FaceMarkSpec {
                        preset,
                        texture: None,
                        opacity: 0.85,
                    });
                spec.face_mark = Some(crate::detail::FaceMarkSpec { preset, ..cur });
            }
        }
        ("face_mark", "texture", _) => {
            let texture = match value {
                Value::Null => None,
                Value::String(s) if s.trim().is_empty() => None,
                Value::String(s) => Some(s.trim().to_string()),
                _ => return Err("`face_mark.texture` 必须是字符串路径或 null".into()),
            };
            if let Some(f) = spec.face_mark.as_mut() {
                f.texture = texture;
            }
        }
        ("face_mark", "opacity", _) => {
            let (v, n) = unit_in("face_mark.opacity", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(f) = spec.face_mark.as_mut() {
                f.opacity = v;
            }
        }
        ("tattoo", "preset", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`tattoo.preset` 必须是字符串".to_string())?;
            let preset = TattooPreset::parse(raw).ok_or_else(|| {
                format!(
                    "`tattoo.preset`=`{raw}` 非法；可选：{}",
                    TATTOO_PRESETS.join(" / ")
                )
            })?;
            if preset == TattooPreset::None {
                closed = close(spec, "tattoo");
                note.push_str("preset=none：整层省略（等价关闭）");
            } else {
                let cur = spec.tattoo.clone().unwrap_or(crate::detail::TattooSpec {
                    preset,
                    texture: None,
                    opacity: 0.9,
                    coverage: 0.5,
                });
                // `custom` 之外的预设不认贴图：留着会让宿主按旧图合成，与面板显示的图案不符。
                let texture = if preset == TattooPreset::Custom {
                    cur.texture
                } else {
                    None
                };
                spec.tattoo = Some(crate::detail::TattooSpec {
                    preset,
                    texture,
                    ..cur
                });
            }
        }
        ("tattoo", "opacity", _) | ("tattoo", "coverage", _) => {
            let (v, n) = unit_in(&format!("tattoo.{name}"), as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(t) = spec.tattoo.as_mut() {
                if name == "opacity" {
                    t.opacity = v;
                } else {
                    t.coverage = v;
                }
            }
        }
        ("scar", "preset", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`scar.preset` 必须是字符串".to_string())?;
            let preset = ScarPreset::parse(raw).ok_or_else(|| {
                format!(
                    "`scar.preset`=`{raw}` 非法；可选：{}",
                    SCAR_PRESETS.join(" / ")
                )
            })?;
            if preset == ScarPreset::None {
                closed = close(spec, "scar");
                note.push_str("preset=none：整层省略（等价关闭）");
            } else {
                let cur = spec.scar.clone().unwrap_or(crate::detail::ScarSpec {
                    preset,
                    texture: None,
                    opacity: 0.85,
                    tint: None,
                    regions: vec![DetailRegion::Cheek],
                });
                // 与纹身同口径：非 `custom` 不认贴图，否则宿主会按旧图合成。
                let texture = if preset == ScarPreset::Custom {
                    cur.texture
                } else {
                    None
                };
                spec.scar = Some(crate::detail::ScarSpec {
                    preset,
                    texture,
                    ..cur
                });
            }
        }
        ("scar", "opacity", _) => {
            let (v, n) = unit_in("scar.opacity", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(s) = spec.scar.as_mut() {
                s.opacity = v;
            }
        }
        ("scar", "texture", _) | ("brow", "texture", _) => {
            let texture = match value {
                Value::Null => None,
                Value::String(s) if s.trim().is_empty() => None,
                Value::String(s) => Some(s.trim().to_string()),
                _ => return Err(format!("`{layer}.texture` 必须是字符串路径或 null")),
            };
            if layer == "scar" {
                if let Some(s) = spec.scar.as_mut() {
                    s.texture = texture;
                }
            } else if let Some(b) = spec.brow.as_mut() {
                b.texture = texture;
            }
        }
        ("eyeshadow", "shape", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`eyeshadow.shape` 必须是字符串".to_string())?;
            let shape = EyeshadowShape::parse(raw).ok_or_else(|| {
                format!(
                    "`eyeshadow.shape`=`{raw}` 非法；可选：{}",
                    EYESHADOW_SHAPES.join(" / ")
                )
            })?;
            if shape == EyeshadowShape::None {
                closed = close(spec, "eyeshadow");
                note.push_str("shape=none：整层省略（等价关闭）");
            } else {
                let cur = spec
                    .eyeshadow
                    .clone()
                    .unwrap_or(crate::detail::EyeshadowSpec {
                        shape,
                        intensity: 0.5,
                        tint: None,
                        regions: vec![DetailRegion::Eye],
                    });
                spec.eyeshadow = Some(crate::detail::EyeshadowSpec { shape, ..cur });
            }
        }
        ("eyeshadow", "intensity", _) => {
            let (v, n) = unit_in("eyeshadow.intensity", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if v <= 0.0 {
                closed = close(spec, "eyeshadow");
                note.push_str("强度=0：整层省略（等价关闭）");
            } else {
                let cur = spec
                    .eyeshadow
                    .clone()
                    .unwrap_or(crate::detail::EyeshadowSpec {
                        shape: EyeshadowShape::Round,
                        intensity: v,
                        tint: None,
                        regions: vec![DetailRegion::Eye],
                    });
                spec.eyeshadow = Some(crate::detail::EyeshadowSpec {
                    intensity: v,
                    ..cur
                });
            }
        }
        ("eyeliner", "style", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`eyeliner.style` 必须是字符串".to_string())?;
            let style = EyelinerStyle::parse(raw).ok_or_else(|| {
                format!(
                    "`eyeliner.style`=`{raw}` 非法；可选：{}",
                    EYELINER_STYLES.join(" / ")
                )
            })?;
            if style == EyelinerStyle::None {
                closed = close(spec, "eyeliner");
                note.push_str("style=none：整层省略（等价关闭）");
            } else {
                let cur = spec
                    .eyeliner
                    .clone()
                    .unwrap_or(crate::detail::EyelinerSpec {
                        style,
                        intensity: 0.6,
                        tint: None,
                        length: 0.5,
                    });
                spec.eyeliner = Some(crate::detail::EyelinerSpec { style, ..cur });
            }
        }
        ("eyeliner", "intensity", _) => {
            let (v, n) = unit_in("eyeliner.intensity", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if v <= 0.0 {
                closed = close(spec, "eyeliner");
                note.push_str("强度=0：整层省略（等价关闭）");
            } else {
                let cur = spec
                    .eyeliner
                    .clone()
                    .unwrap_or(crate::detail::EyelinerSpec {
                        style: EyelinerStyle::Line,
                        intensity: v,
                        tint: None,
                        length: 0.5,
                    });
                spec.eyeliner = Some(crate::detail::EyelinerSpec {
                    intensity: v,
                    ..cur
                });
            }
        }
        ("eyeliner", "length", _) => {
            let (v, n) = unit_in("eyeliner.length", as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(l) = spec.eyeliner.as_mut() {
                l.length = v;
            }
        }
        ("brow", "shape", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`brow.shape` 必须是字符串".to_string())?;
            let shape = BrowShape::parse(raw).ok_or_else(|| {
                format!(
                    "`brow.shape`=`{raw}` 非法；可选：{}",
                    BROW_SHAPES.join(" / ")
                )
            })?;
            // `shape=none` 不一定关层：若用户还要擦底图眉毛（`erase_base>0`），
            // 层必须留着，否则 `erase_base` 无处寄存。
            let keep_erase = spec
                .brow
                .as_ref()
                .map(|b| b.erase_base > 0.0)
                .unwrap_or(false);
            if shape == BrowShape::None && !keep_erase {
                closed = close(spec, "brow");
                note.push_str("shape=none：整层省略（保留底图眉毛，等价关闭）");
            } else {
                // 新建眉层默认满覆盖擦除（`erase_base=1.0`）：底图把眉画死在贴图上，
                // 留一点没擦干净就是双层眉——这层存在的理由就是把它擦掉，所以开层
                // 即 100%，不是 0.5 那种半吊子默认。
                let cur = spec.brow.clone().unwrap_or(crate::detail::BrowSpec {
                    shape,
                    erase_base: 1.0,
                    ..Default::default()
                });
                spec.brow = Some(crate::detail::BrowSpec { shape, ..cur });
            }
        }
        ("brow", "thickness", _)
        | ("brow", "length", _)
        | ("brow", "height", _)
        | ("brow", "tilt", _)
        | ("brow", "density", _)
        | ("brow", "peak", _)
        | ("brow", "gap", _)
        | ("brow", "off_y", _)
        | ("brow", "off_z", _)
        | ("brow", "erase_base", _) => {
            let (v, n) = unit_in(&format!("brow.{name}"), as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(b) = spec.brow.as_mut() {
                match name {
                    "thickness" => b.thickness = v,
                    "length" => b.length = v,
                    "height" => b.height = v,
                    "tilt" => b.tilt = v,
                    "density" => b.density = v,
                    "peak" => b.peak = v,
                    "gap" => b.gap = v,
                    "off_y" => b.off_y = v,
                    "off_z" => b.off_z = v,
                    _ => b.erase_base = v,
                }
            }
        }
        ("iris", "pattern", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`iris.pattern` 必须是字符串".to_string())?;
            let pattern = IrisPattern::parse(raw).ok_or_else(|| {
                format!(
                    "`iris.pattern`=`{raw}` 非法；可选：{}",
                    IRIS_PATTERNS.join(" / ")
                )
            })?;
            if pattern == IrisPattern::None {
                closed = close(spec, "iris");
                note.push_str("pattern=none：整层省略（保留宿主原生瞳色，等价关闭）");
            } else {
                let cur = spec.iris.clone().unwrap_or(crate::detail::IrisSpec {
                    pattern,
                    texture: None,
                    tint: None,
                    highlight: 0.35,
                    size: 0.5,
                });
                spec.iris = Some(crate::detail::IrisSpec { pattern, ..cur });
            }
        }
        ("iris", "color", _) => {
            let rgb = if value.is_null() {
                None
            } else {
                let text = value
                    .as_str()
                    .ok_or_else(|| "`iris.color` 必须是 `#rrggbb` 字符串或 null".to_string())?;
                if text.trim().is_empty() {
                    None
                } else {
                    Some(parse_hex(text).ok_or_else(|| {
                        format!("`iris.color`=`{text}` 不是合法色值；要 `#RRGGBB` 或 `#RGB`")
                    })?)
                }
            };
            if let Some(i) = spec.iris.as_mut() {
                i.tint = rgb;
            }
            if rgb.is_none() {
                note.push_str("瞳色置空：回到宿主默认瞳色");
            }
        }
        ("iris", "highlight", _) | ("iris", "size", _) => {
            let (v, n) = unit_in(&format!("iris.{name}"), as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(i) = spec.iris.as_mut() {
                if name == "highlight" {
                    i.highlight = v;
                } else {
                    i.size = v;
                }
            }
        }
        ("lashes", "style", _) => {
            let raw = value
                .as_str()
                .ok_or_else(|| "`lashes.style` 必须是字符串".to_string())?;
            let style = LashStyle::parse(raw).ok_or_else(|| {
                format!(
                    "`lashes.style`=`{raw}` 非法；可选：{}",
                    LASH_STYLES.join(" / ")
                )
            })?;
            if style == LashStyle::None {
                closed = close(spec, "lashes");
                note.push_str("style=none：不生长睫毛几何（等价关闭）");
            } else {
                let cur = spec.lashes.clone().unwrap_or(crate::detail::LashSpec {
                    style,
                    length: 0.5,
                    density: 0.5,
                    curl: 0.5,
                    thickness: 0.5,
                    tint: None,
                });
                spec.lashes = Some(crate::detail::LashSpec { style, ..cur });
            }
        }
        ("lashes", "color", _) => {
            let rgb = match value {
                Value::Null => None,
                Value::String(text) => Some(parse_hex(text).ok_or_else(|| {
                    format!("`lashes.color`=`{text}` 不是合法色值；要 `#RRGGBB` 或 `#RGB`")
                })?),
                _ => {
                    return Err("`lashes.color` 必须是 `#rrggbb` 字符串或 null".to_string());
                }
            };
            if let Some(l) = spec.lashes.as_mut() {
                l.tint = rgb;
            }
            if rgb.is_none() {
                note.push_str("睫毛色置空：回到宿主默认近黑色");
            }
        }
        ("lashes", "length", _)
        | ("lashes", "density", _)
        | ("lashes", "curl", _)
        | ("lashes", "thickness", _) => {
            let (v, n) = unit_in(&format!("lashes.{name}"), as_f32(value)?);
            note.push_str(n.unwrap_or_default().as_str());
            if let Some(l) = spec.lashes.as_mut() {
                match name {
                    "length" => l.length = v,
                    "density" => l.density = v,
                    "curl" => l.curl = v,
                    _ => l.thickness = v,
                }
            }
        }
        _ => {
            return Err(format!(
                "字段 `{layer}.{name}` 暂无写入路径（登记表与实现不同步）"
            ))
        }
    }

    if !reopened.is_empty() {
        note.push_str(&reopened);
    }
    let after = get(spec, layer, name);
    let changed = before != after || (closed && before.is_some());
    if changed && note.is_empty() {
        note.push_str(&format!("{layer}.{name} 已写入"));
    }
    Ok(SetOutcome {
        changed,
        closed,
        note,
        value: after.unwrap_or(Value::Null),
    })
}

/// 色值控件的候选盘（面板「换色」按此顺序循环；`#rrggbb` 小写，与契约同口径）。
///
/// 只给四个常用肤色系，不做任意取色：面板是「点一下看效果」的粗调，精调仍走
/// `detail_edit --set freckles.tint=#...`。候选盘固定，面板按钮才能无状态（不记上一次）。
pub const TINT_CHOICES: [&str; 4] = ["#d9a08a", "#c88b7a", "#8a5a4a", "#e5c4b3"];

/// 枚举字段循环到下一个值（面板「切换」按钮用）。
pub fn cycle(spec: &mut DetailSpec, layer: &str, name: &str) -> Result<SetOutcome, String> {
    cycle_dir(spec, layer, name, true)
}

/// 枚举字段按方向循环（`forward=false` 取上一个）。
pub fn cycle_dir(
    spec: &mut DetailSpec,
    layer: &str,
    name: &str,
    forward: bool,
) -> Result<SetOutcome, String> {
    let meta = field(layer, name)
        .ok_or_else(|| format!("不认识的细节字段 `{layer}.{name}`；只有枚举字段支持循环"))?;
    let options = match meta.kind {
        FieldKind::Enum { options } => options,
        _ => return Err(format!("`{layer}.{name}` 不是枚举字段，不支持循环")),
    };
    let current = get(spec, layer, name)
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| options[0].to_string());
    let index = options.iter().position(|o| *o == current).unwrap_or(0);
    let len = options.len();
    let next = if forward {
        options[(index + 1) % len]
    } else {
        options[(index + len - 1) % len]
    };
    set(spec, layer, name, &json!(next))
}

/// **控件步进**：把某字段朝一个方向推一格并写回 spec（面板滑杆/加减按钮的唯一入口）。
///
/// 与 [`set`] 的分工：`set` 是「我说一个确切值」，`step` 是「再大/再小一点」——
/// 面板不持有数值输入框，只知道点的是哪个字段、朝哪边，所以必须由这里把
/// 「当前值 + 方向」翻译成确切值，再走同一条 `set` 写入（含单位夹取与重开层）。
///
/// 三种取值口径的处理：
/// - `Unit` / `Scale`：在当前值上加减登记表里的 `step`（`Scale` 夹到 `[min,max]`，
///   `Unit` 夹到 `[0,1]` 由 `set` 兜底）；层未开启时以 `Scale::min` 或 `0` 起算，
///   因此**点一下就开层**（`intensity=0.05` 这类首值不会等于关闭值）。
/// - `Enum`：转 [`cycle_dir`]。
/// - `Color`：按 [`TINT_CHOICES`] 循环（当前不是候选盘里的值时取第一个）。
/// - `Regions` / `Text`：不出按钮（多选集合与路径没有「一格」的语义），如实报错。
pub fn step(
    spec: &mut DetailSpec,
    layer: &str,
    name: &str,
    forward: bool,
) -> Result<SetOutcome, String> {
    let meta = field(layer, name).ok_or_else(|| format!("不认识的细节字段 `{layer}.{name}`"))?;
    match meta.kind {
        FieldKind::Enum { .. } => cycle_dir(spec, layer, name, forward),
        FieldKind::Color => {
            let current = get(spec, layer, name).and_then(|v| v.as_str().map(str::to_string));
            let index = current
                .as_ref()
                .and_then(|c| TINT_CHOICES.iter().position(|o| *o == c.as_str()));
            let next = match (index, forward) {
                (Some(i), true) => TINT_CHOICES[(i + 1) % TINT_CHOICES.len()],
                (Some(i), false) => TINT_CHOICES[(i + TINT_CHOICES.len() - 1) % TINT_CHOICES.len()],
                // 未开启（null）或不在候选盘里：正向从第一个起，反向从最后一个起。
                (None, true) => TINT_CHOICES[0],
                (None, false) => TINT_CHOICES[TINT_CHOICES.len() - 1],
            };
            set(spec, layer, name, &json!(next))
        }
        FieldKind::Unit { step } => {
            let base = get(spec, layer, name)
                .and_then(|v| v.as_f64())
                .map(|v| v as f32)
                .unwrap_or(0.0);
            let next = if forward { base + step } else { base - step };
            set(spec, layer, name, &json!(round6(next.clamp(0.0, 1.0))))
        }
        FieldKind::Scale { min, max, step } => {
            let base = get(spec, layer, name)
                .and_then(|v| v.as_f64())
                .map(|v| v as f32)
                .unwrap_or(min);
            let next = if forward { base + step } else { base - step };
            set(spec, layer, name, &json!(round6(next.clamp(min, max))))
        }
        FieldKind::Regions | FieldKind::Text => Err(format!(
            "`{layer}.{name}` 没有「一格」语义（{}），面板不出步进按钮，请用 set 给确切值",
            if meta.kind == FieldKind::Regions {
                "区域集合"
            } else {
                "贴图路径"
            }
        )),
    }
}

/// 面板用途：拿一份**配方**，算出「该字段点一下之后的新配方」。
///
/// 面板不持有 `DetailSpec`（它只从磁盘读契约/配方 JSON），所以这里做
/// 「配方 → 规格 → 步进 → 配方」一进一出：返回的配方可直接当 `detail_edit` 命令的
/// `recipe` 参数用，写盘与校验仍由命令侧唯一的那条路径完成。
pub fn stepped_recipe(
    recipe: &Value,
    layer: &str,
    name: &str,
    forward: bool,
) -> Result<Value, String> {
    let mut spec = parse_detail(recipe, &|_| true)
        .map_err(|err| format!("配方解析失败，无法步进：{err}"))?
        .spec;
    step(&mut spec, layer, name, forward)?;
    Ok(spec_to_recipe(&spec))
}

fn as_f32(value: &Value) -> Result<f32, String> {
    match value {
        Value::Number(n) => n
            .as_f64()
            .map(|v| v as f32)
            .ok_or_else(|| "数值无法转换".to_string()),
        Value::String(s) => s
            .trim()
            .parse::<f32>()
            .map_err(|_| format!("`{s}` 不是数值")),
        Value::Bool(_) => Err("该字段不接受布尔值".into()),
        _ => Err("该字段需要数值".into()),
    }
}

fn round6(v: f32) -> f64 {
    ((v as f64) * 1_000_000.0).round() / 1_000_000.0
}

/// 便捷：把一批 `(层, 字段, 值)` 依次写入，首个失败即返回。
pub fn set_many(
    spec: &mut DetailSpec,
    edits: &[(String, String, Value)],
) -> Result<Vec<SetOutcome>, String> {
    let mut out = Vec::with_capacity(edits.len());
    for (layer, name, value) in edits {
        out.push(set(spec, layer, name, value)?);
    }
    Ok(out)
}

/// 规格里已开启的层数（面板「十二层开启数」）。
pub fn open_layers(spec: &DetailSpec) -> usize {
    // 从注册表派生：新增层只登记 `LAYERS` + 开关字段，这里不用再改（P0 曾因硬编码漏层）。
    LAYERS
        .iter()
        .filter(|(key, _)| get(spec, key, opening_field(key).unwrap_or("intensity")).is_some())
        .count()
}

/// 契约段 → 预览摘要（面板一行一项：层 / 开关 / 关键参数）。
pub fn summarize(contract: &Value) -> Vec<(String, String, String)> {
    let read = spec_from_contract(contract);
    let mut rows = Vec::new();
    for (key, label) in LAYERS {
        let on = get(&read.spec, key, opening_field(key).unwrap_or("intensity")).is_some()
            || (key == "mole" && read.spec.mole.is_some())
            || (key == "face_mark" && read.spec.face_mark.is_some());
        let detail = layer_fields(key)
            .filter_map(|f| {
                get(&read.spec, key, f.field)
                    .filter(|v| !v.is_null())
                    .map(|v| format!("{}={}", f.field, brief(&v)))
            })
            .collect::<Vec<_>>()
            .join("，");
        rows.push((
            key.to_string(),
            label.to_string(),
            if on {
                detail
            } else {
                "关闭（契约里不写该层）".to_string()
            },
        ));
    }
    rows
}

/// 规格 → 契约段（`None` 时返回空对象的占位，供调用方直接写 `detail` 键判空）。
pub fn contract_or_empty(spec: &DetailSpec) -> Value {
    spec_to_contract(spec).unwrap_or_else(|| Value::Object(Map::new()))
}

/// 契约 → 已解析结果（读回后要看 `reason` / `needs_decal` 时用）。
pub fn resolved_of(contract: &Value) -> Option<ResolvedDetail> {
    let read = spec_from_contract(contract);
    resolve_detail(&read.spec, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detail::{detail_section, DetailSpec};

    fn exists(_: &str) -> bool {
        true
    }

    /// 十三层全开的规范配方（与 D2 端到端测试同一份口径）。
    fn full_recipe() -> Value {
        json!({
            "skin_texture": { "intensity": 0.6, "scale": 1.5 },
            "freckles": { "density": 0.35, "size": 0.5, "tint": "#8a5a44",
                          "regions": ["cheek", "nose"], "asymmetry": 0.2 },
            "mole": { "side": "left", "anchor": "under_eye", "size": 0.4, "tint": "#4a3226" },
            "lip_lines": { "intensity": 0.5, "tint": "#7a3f3f" },
            "blush": { "intensity": 0.4, "tint": "#c96f6f", "regions": ["cheek"] },
            "face_mark": { "preset": "tribal", "opacity": 0.85 },
            "tattoo": { "preset": "tribal", "opacity": 0.8, "coverage": 0.6 },
            "scar": { "preset": "cut", "opacity": 0.8, "tint": "#8a3a3a", "regions": ["cheek"] },
            "eyeshadow": { "shape": "wing", "intensity": 0.5, "tint": "#6a4a8a",
                           "regions": ["eye"] },
            "eyeliner": { "style": "cat_eye", "intensity": 0.7, "tint": "#2a1a1a", "length": 0.6 },
            "brow": { "shape": "arch", "thickness": 0.6, "length": 0.5, "height": 0.5,
                      "tilt": 0.55, "tint": "#3a2a20", "erase_base": 0.9 },
            "iris": { "pattern": "radial", "color": "#6a4a2a", "highlight": 0.6, "size": 0.55 },
            "lashes": { "style": "long", "length": 0.7, "density": 0.45, "curl": 0.6,
                        "thickness": 0.4, "color": "#1a1414" },
        })
    }

    fn contract_of(recipe: &Value) -> Value {
        detail_section(recipe, &exists)
            .expect("配方应合法")
            .0
            .expect("应有契约段")
    }

    #[test]
    fn roundtrip_of_every_layer_is_consistent() {
        let contract = contract_of(&full_recipe());
        let trip = roundtrip(&contract);
        assert!(trip.consistent, "全部层往返应一致，差异：{:?}", trip.diffs);
        assert!(trip.diffs.is_empty());
        let layers = trip.recipe.as_object().unwrap();
        for (key, _) in LAYERS {
            assert!(layers.contains_key(key), "规范配方缺层 {key}");
        }
        // 读回的配方必须能直接再喂给 emit 的解析路径，且产出同一份契约。
        assert_eq!(
            contract_of(&trip.recipe),
            contract,
            "读回配方应能重建原契约"
        );
    }

    #[test]
    fn roundtrip_of_absent_detail_is_empty_and_consistent() {
        for contract in [json!(null), json!({}), json!({ "schema": "nh-detail/1" })] {
            let trip = roundtrip(&contract);
            assert!(trip.consistent, "{contract} 应视为一致的空往返");
            assert_eq!(trip.recipe, json!({}), "空契约应读成空配方");
            assert!(!trip.notes.is_empty(), "空契约要留下说明");
        }
    }

    #[test]
    fn set_opens_layer_and_zero_closes_it() {
        let mut spec = DetailSpec::default();
        assert_eq!(open_layers(&spec), 0);
        let out = set(&mut spec, "freckles", "density", &json!(0.4)).unwrap();
        assert!(out.changed);
        assert!(!out.closed);
        assert_eq!(out.value, json!(0.4));
        assert_eq!(open_layers(&spec), 1);
        // 默认字段随层开启补齐（size / regions / asymmetry），保证契约可直接下发。
        assert_eq!(get(&spec, "freckles", "size"), Some(json!(0.5)));
        assert_eq!(
            get(&spec, "freckles", "regions"),
            Some(json!(["cheek", "nose"]))
        );

        let out = set(&mut spec, "freckles", "density", &json!(0.0)).unwrap();
        assert!(out.closed);
        assert_eq!(open_layers(&spec), 0, "密度归零应整层省略");
        assert_eq!(get(&spec, "freckles", "density"), None);
    }

    #[test]
    fn out_of_domain_is_clamped_with_note() {
        let mut spec = DetailSpec::default();
        let out = set(&mut spec, "blush", "intensity", &json!(1.7)).unwrap();
        assert_eq!(out.value, json!(1.0));
        assert!(out.note.contains("夹取"), "{}", out.note);
        let out = set(&mut spec, "blush", "intensity", &json!(-0.2)).unwrap();
        assert!(out.closed);
        assert!(out.note.contains("整层省略"));
        let out = set(&mut spec, "skin_texture", "intensity", &json!("0.3")).unwrap();
        assert_eq!(out.value, json!(0.3), "字符串数值也应接受");
        let out = set(&mut spec, "skin_texture", "scale", &json!(0.0)).unwrap();
        assert_eq!(out.value, json!(0.01), "尺度必须 > 0");
    }

    #[test]
    fn mole_side_creates_layer_with_defaults() {
        let mut spec = DetailSpec::default();
        let out = set(&mut spec, "mole", "side", &json!("right")).unwrap();
        assert!(out.changed);
        assert_eq!(out.value, json!("right"));
        assert_eq!(get(&spec, "mole", "anchor"), Some(json!("under_eye")));
        assert_eq!(get(&spec, "mole", "size"), Some(json!(0.4)));
        // 非开关字段在未开启的层上改侧别以外字段也应带动层开启
        let mut spec2 = DetailSpec::default();
        set(&mut spec2, "mole", "size", &json!(0.2)).unwrap();
        assert_eq!(get(&spec2, "mole", "side"), Some(json!("left")));
        assert!(open_layers(&spec2) == 1);
    }

    #[test]
    fn non_opening_field_on_closed_layer_is_rejected() {
        let mut spec = DetailSpec::default();
        let err = set(&mut spec, "freckles", "size", &json!(0.3)).unwrap_err();
        assert!(err.contains("还没开启"), "{err}");
        let err = set(&mut spec, "skin_texture", "scale", &json!(2.0)).unwrap_err();
        assert!(err.contains("intensity"), "错误要给出开启方式：{err}");
    }

    #[test]
    fn face_mark_none_closes_layer() {
        let mut spec = DetailSpec::default();
        set(&mut spec, "face_mark", "preset", &json!("flame")).unwrap();
        assert_eq!(get(&spec, "face_mark", "preset"), Some(json!("flame")));
        let out = set(&mut spec, "face_mark", "preset", &json!("none")).unwrap();
        assert!(out.closed);
        assert_eq!(get(&spec, "face_mark", "preset"), None);
        let mut spec2 = DetailSpec::default();
        set(&mut spec2, "face_mark", "texture", &json!("tex/aura.png")).unwrap();
        assert_eq!(get(&spec2, "face_mark", "preset"), Some(json!("tribal")));
        assert_eq!(
            get(&spec2, "face_mark", "texture"),
            Some(json!("tex/aura.png"))
        );
    }

    #[test]
    fn illegal_field_and_value_are_rejected_with_choices() {
        let mut spec = DetailSpec::default();
        let err = set(&mut spec, "freckles", "nope", &json!(1)).unwrap_err();
        assert!(err.contains("density"), "错误要列出可用字段：{err}");
        let err = set(&mut spec, "tattoo", "intensity", &json!(1)).unwrap_err();
        assert!(err.contains("不认识的细节字段"), "{err}");
        let err = set(&mut spec, "mole", "side", &json!("middle")).unwrap_err();
        assert!(err.contains("left / right / both"), "{err}");
        let err = set(&mut spec, "blush", "intensity", &json!(0.3)).unwrap();
        assert!(err.changed);
        let err = set(&mut spec, "blush", "tint", &json!("#12")).unwrap_err();
        assert!(err.contains("#RRGGBB"), "{err}");
        let err = set(&mut spec, "blush", "regions", &json!([])).unwrap_err();
        assert!(err.contains("不能为空"), "{err}");
        let err = set(&mut spec, "blush", "regions", &json!(["ear"])).unwrap_err();
        assert!(err.contains("cheek"), "{err}");
    }

    #[test]
    fn tint_and_regions_are_normalized() {
        let mut spec = DetailSpec::default();
        set(&mut spec, "blush", "intensity", &json!(0.5)).unwrap();
        set(&mut spec, "blush", "tint", &json!("#C96F6F")).unwrap();
        assert_eq!(get(&spec, "blush", "tint"), Some(json!("#c96f6f")));
        set(&mut spec, "blush", "regions", &json!("nose,cheek,nose")).unwrap();
        assert_eq!(
            get(&spec, "blush", "regions"),
            Some(json!(["cheek", "nose"])),
            "区域要按枚举序去重"
        );
        // 置空色值 → 回到宿主默认
        set(&mut spec, "blush", "tint", &Value::Null).unwrap();
        assert_eq!(get(&spec, "blush", "tint"), Some(Value::Null));
        let recipe = spec_to_recipe(&spec);
        assert!(
            recipe["blush"].get("tint").is_none(),
            "默认色在配方里应省略：{recipe}"
        );
        assert_eq!(parse_hex("#abc"), Some([170, 187, 204]));
        assert_eq!(hex_of([170, 187, 204]), "#aabbcc");
    }

    #[test]
    fn field_registry_covers_all_layers() {
        // 58 = 肤色纹理 2 + 雀斑 5 + 痣 4 + 唇纹 2 + 腮红 3 + 脸记 3 + 纹身 3 + 疤 5
        //      + 眼影 4 + 眼线 4 + 眉毛 13（P2 补齐 length/tilt/peak/gap/off_y/off_z 之后）
        //      + 虹膜 4 + 睫毛 6。
        // 写死总数是故意留的岗：少一项就是"面板上有滑块但配方里没字段"。
        assert_eq!(fields().len(), 58);
        for (key, _) in LAYERS {
            let list: Vec<_> = layer_fields(key).collect();
            assert!(!list.is_empty(), "{key} 必须有可编辑字段");
            assert!(opening_field(key).is_some(), "{key} 必须有开关字段");
            for f in list {
                assert_eq!(field(f.layer, f.field).map(|x| x.label), Some(f.label));
            }
        }
        assert!(field("mole", "nope").is_none());
        assert_eq!(layer_label("blush"), Some("腮红"));
        assert_eq!(layer_label("tattoo"), Some("纹身"));
    }

    #[test]
    fn cycle_wraps_enum_and_rejects_scalars() {
        let mut spec = DetailSpec::default();
        set(&mut spec, "mole", "side", &json!("left")).unwrap();
        assert_eq!(
            cycle(&mut spec, "mole", "side").unwrap().value,
            json!("right")
        );
        assert_eq!(
            cycle(&mut spec, "mole", "side").unwrap().value,
            json!("both")
        );
        assert_eq!(
            cycle(&mut spec, "mole", "side").unwrap().value,
            json!("left")
        );
        let err = cycle(&mut spec, "mole", "size").unwrap_err();
        assert!(err.contains("不是枚举"), "{err}");
    }

    #[test]
    fn contract_and_recipe_agree_on_defaults() {
        // 只给强度：契约下发的默认值与读回配方必须一致（否则「读回 → 写」会漂）。
        let recipe = json!({ "lip_lines": { "intensity": 0.3 } });
        let contract = contract_of(&recipe);
        let read = spec_from_contract(&contract);
        let trip = roundtrip(&contract);
        assert!(trip.consistent, "{:?}", trip.diffs);
        assert_eq!(trip.recipe, json!({ "lip_lines": { "intensity": 0.3 } }));
        assert_eq!(read.layers, 1);
        assert_eq!(read.spec.lip_lines.unwrap().tint, None);
        assert_eq!(spec_to_contract(&read.spec), Some(contract));
    }

    #[test]
    fn readback_reports_face_mark_limits_and_unknown_layers() {
        let mut contract = contract_of(&json!({ "face_mark": { "preset": "tribal" } }));
        contract["resolved"]["tattoo_beta"] = json!({ "applied": true });
        let read = spec_from_contract(&contract);
        assert!(
            read.notes
                .iter()
                .any(|n| n.contains("face_mark.applied=false")),
            "面纹 D1 不下发必须披露：{:?}",
            read.notes
        );
        assert!(
            read.notes
                .iter()
                .any(|n| n.contains("未知") || n.contains("未识别")),
            "未识别层要留痕：{:?}",
            read.notes
        );
        assert_eq!(read.layers, 2);
        let rows = summarize(&contract);
        assert_eq!(rows.len(), 13);
        assert!(rows[5].2.contains("preset=tribal"), "{:?}", rows[5]);
        assert!(
            rows[6].2.contains("关闭"),
            "纹身层没写就该显示关闭：{:?}",
            rows[6]
        );
        assert!(rows[0].2.contains("关闭"), "{:?}", rows[0]);
    }

    #[test]
    fn set_many_and_close_are_transactional_per_field() {
        let mut spec = DetailSpec::default();
        let edits = vec![
            ("freckles".to_string(), "density".to_string(), json!(0.2)),
            ("freckles".to_string(), "size".to_string(), json!(0.3)),
            ("mole".to_string(), "side".to_string(), json!("both")),
        ];
        let out = set_many(&mut spec, &edits).unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(open_layers(&spec), 2);
        assert!(close(&mut spec, "mole"));
        assert!(!close(&mut spec, "mole"), "重复关闭应返回 false");
        assert_eq!(open_layers(&spec), 1);
        assert_eq!(
            resolved_of(&contract_or_empty(&spec)).unwrap().layers.len(),
            1
        );
    }

    #[test]
    fn new_layers_registry_covers_all_layers() {
        assert_eq!(LAYERS.len(), 13, "P0 四层 + P1 虹膜层 + P2 睫毛层");
        assert_eq!(
            FIELDS.len(),
            58,
            "登记表与层数要同步（眉毛 P2 补齐峰位/眉距/上下偏移/前后偏移四档）"
        );
        for (layer, _) in LAYERS {
            let n = FIELDS.iter().filter(|f| f.layer == layer).count();
            assert!(n > 0, "层 {layer} 没有任何登记字段，面板会显示空分组");
        }
        // 每层必须有且仅有一个开层字段，否则 `set` 无法从「层未开启」状态恢复。
        for (layer, _) in LAYERS {
            let opens = FIELDS
                .iter()
                .filter(|f| f.layer == layer && f.opens)
                .count();
            assert_eq!(opens, 1, "层 {layer} 的开层字段数应为 1，实际 {opens}");
        }
        // 登记表里的枚举选项必须能被契约解析器认得，避免面板给出「点了报错」的值。
        for f in FIELDS.iter() {
            if let FieldKind::Enum { options } = f.kind {
                for o in options {
                    match (f.layer, f.field) {
                        ("scar", "preset") => assert!(ScarPreset::parse(o).is_some(), "{o}"),
                        ("eyeshadow", "shape") => {
                            assert!(EyeshadowShape::parse(o).is_some(), "{o}")
                        }
                        ("eyeliner", "style") => assert!(EyelinerStyle::parse(o).is_some(), "{o}"),
                        ("brow", "shape") => assert!(BrowShape::parse(o).is_some(), "{o}"),
                        _ => {}
                    }
                }
            }
        }
    }

    #[test]
    fn set_opens_new_layers_with_defaults() {
        let mut spec = DetailSpec::default();
        assert_eq!(open_layers(&spec), 0);

        // 每层都用「非开层字段」去开：走 `reopened` 兜底路径。
        let out = set(&mut spec, "scar", "opacity", &json!(0.7)).unwrap();
        assert!(out.changed && !out.closed);
        assert_eq!(get(&spec, "scar", "preset"), Some(json!("cut")));
        assert_eq!(get(&spec, "scar", "opacity"), Some(json!(0.7)));
        assert_eq!(get(&spec, "scar", "regions"), Some(json!(["cheek"])));

        let out = set(&mut spec, "eyeshadow", "intensity", &json!(0.4)).unwrap();
        assert!(out.changed && !out.closed);
        assert_eq!(get(&spec, "eyeshadow", "shape"), Some(json!("round")));
        // 眼影的默认区域必须是 eye，不能落到腮红的 cheek。
        assert_eq!(get(&spec, "eyeshadow", "regions"), Some(json!(["eye"])));

        let out = set(&mut spec, "eyeliner", "length", &json!(0.8)).unwrap();
        assert!(out.changed && !out.closed);
        assert_eq!(get(&spec, "eyeliner", "style"), Some(json!("line")));

        let out = set(&mut spec, "brow", "thickness", &json!(0.7)).unwrap();
        assert!(out.changed && !out.closed);
        assert_eq!(get(&spec, "brow", "shape"), Some(json!("gentle_arch")));
        assert_eq!(open_layers(&spec), 4);
    }

    #[test]
    fn closing_new_layers_by_none_or_zero() {
        let mut spec = spec_from_contract(&contract_of(&full_recipe())).spec;
        assert_eq!(open_layers(&spec), 13);

        let out = set(&mut spec, "scar", "preset", &json!("none")).unwrap();
        assert!(out.closed);
        assert_eq!(get(&spec, "scar", "preset"), None);
        let out = set(&mut spec, "eyeshadow", "intensity", &json!(0.0)).unwrap();
        assert!(out.closed);
        let out = set(&mut spec, "eyeliner", "style", &json!("none")).unwrap();
        assert!(out.closed);
        // 睫毛是几何层，关闭语义与眼线一致：`style=none` 即不生长任何卡片。
        let out = set(&mut spec, "lashes", "style", &json!("none")).unwrap();
        assert!(out.closed);
        assert!(spec.lashes.is_none(), "style=none 必须整层省略");
        assert_eq!(open_layers(&spec), 9);
    }

    #[test]
    fn brow_erase_without_shape_survives_roundtrip() {
        // 只擦底图眉毛、不画新眉：`shape=none` + `erase_base>0` 必须能存下来。
        let mut spec = DetailSpec::default();
        set(&mut spec, "brow", "shape", &json!("gentle_arch")).unwrap();
        set(&mut spec, "brow", "erase_base", &json!(1.0)).unwrap();
        let out = set(&mut spec, "brow", "shape", &json!("none")).unwrap();
        assert!(!out.closed, "还有 erase_base>0，不该整层省略");
        assert_eq!(get(&spec, "brow", "erase_base"), Some(json!(1.0)));

        let recipe = spec_to_recipe(&spec);
        let contract = contract_of(&recipe);
        let trip = roundtrip(&contract);
        assert!(trip.consistent, "差异：{:?}", trip.diffs);
        assert_eq!(
            trip.recipe["brow"]["erase_base"],
            json!(1.0),
            "擦除强度不能在往返里丢"
        );
    }

    #[test]
    fn eyeshadow_missing_regions_reads_back_as_eye() {
        // 契约漏写 regions 时不能按 cheek 兜底，否则读回会把眼影搬到脸颊。
        let contract = contract_of(&json!({
            "eyeshadow": { "shape": "long", "intensity": 0.5 },
        }));
        let trip = roundtrip(&contract);
        assert_eq!(
            trip.recipe["eyeshadow"]["regions"],
            json!(["eye"]),
            "眼影默认区域应为 eye"
        );
    }
}
