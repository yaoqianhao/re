//! VRM 1.0 出口：在既有 GLB 的 JSON 树上注入 `VRMC_vrm` 扩展。
//!
//! 与 [`crate::skeleton_glb`] 一样是「零重建」思路：网格、骨骼、蒙皮、材质、贴图的
//! accessor / bufferView / BIN 块**一个字节都不动**，只在 JSON 层补 VRM 扩展所需的三块
//! 声明（humanoid 骨映射、expression 绑定、meta 权限位）以及 `extras.neohuman` 的捏脸快照。
//!
//! 三条落地口径（详见 `docs/vrm-export-spec.md`）：
//! 1. **humanoid 只认骨名不认索引**：映射表按 neohuman 规范骨名查找，缺骨不报错而是记进
//!    `report.missing`——半身资产、无手指资产都能出 VRM，运行时按缺失降级。
//! 2. **expression 走 morphTargetBind**：ARKit 52 通道组合成 VRM1 的 18 个 preset；
//!    `shape_*` 捏脸键转成 custom expression（VRM 没有滑杆概念，逐键 0/1 切换）。
//!    VRM1 的 expression **不能驱动骨骼**，因此骨驱动式捏脸只能留在 `extras.neohuman`。
//! 3. **动画要摘掉**：VRM 规范不带 `animations`，只删引用、BIN 原样保留（不做 accessor 重排）。

use glam::{Mat4, Quat, Vec3};
use nh_core::{Error, Result};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::Path;

use crate::glb::GlbFile;
use crate::glb_write;

/// `extras.neohuman.nh_schema` 的 VRM 出口标记。
pub const VRM_SCHEMA: &str = "nh-vrm/1";
/// glTF 扩展名。
pub const VRMC_VRM: &str = "VRMC_vrm";
/// VRM 规范版本。
pub const VRM_SPEC_VERSION: &str = "1.0";
/// 官方许可页（`meta.licenseUrl` 默认值）。
pub const DEFAULT_LICENSE_URL: &str = "https://vrm.dev/licenses/1.0/";
/// 捏脸形态键前缀（与 `nh-face` 程序化烘焙同名）。
pub const SHAPE_PREFIX: &str = "shape_";

/// 实测兜底：`face_eye_l/r` 中点在 head 局部空间为 `(0, 0, -0.0404)`（glTF 前向 -Z），
/// VRM 约定前向 +Z，故 `offsetFromHeadBone` 取 `+0.0404`。
/// 只在资产缺眼骨、算不出实测值时使用。
pub const DEFAULT_LOOK_AT_OFFSET: [f32; 3] = [0.0, 0.0, 0.0404];

/// VRM1 的 18 个 preset expression 名（规范固定集合）。
pub const PRESET_EXPRESSIONS: [&str; 18] = [
    "happy",
    "angry",
    "sad",
    "relaxed",
    "surprised",
    "aa",
    "ih",
    "ou",
    "ee",
    "oh",
    "blink",
    "blinkLeft",
    "blinkRight",
    "lookUp",
    "lookDown",
    "lookLeft",
    "lookRight",
    "neutral",
];

/// `avatarPermission` 合法值。
pub const AVATAR_PERMISSIONS: [&str; 3] =
    ["onlyAuthorized", "onlySeparatelyLicensedPerson", "everyone"];
/// `commercialUsage` 合法值。
pub const COMMERCIAL_USAGES: [&str; 3] = ["personalNonProfit", "personalProfit", "corporation"];
/// `modification` 合法值。
pub const MODIFICATIONS: [&str; 3] = [
    "prohibited",
    "allowModification",
    "allowModificationRedistribution",
];
/// `creditNotation` 合法值。
pub const CREDIT_NOTATIONS: [&str; 2] = ["required", "unnecessary"];

/// VRM1 humanBones 名 → neohuman 规范骨名（91 骨里的 55 根）。
///
/// 顺序按 VRM 规范正文（核心 → 眼颌 → 臂 → 肩 → 腿 → 手指），便于人工核对。
pub const HUMANOID_BONES: &[(&str, &str)] = &[
    // 躯干与头
    ("hips", "pelvis"),
    ("spine", "spine_01"),
    ("chest", "spine_02"),
    ("upperChest", "spine_03"),
    ("neck", "neck_01"),
    ("head", "head"),
    // 眼与颌（VRM1 lookAt 走 bone 模式时必需）
    ("leftEye", "face_eye_l"),
    ("rightEye", "face_eye_r"),
    ("jaw", "face_jaw"),
    // 左上肢
    ("leftUpperArm", "upperarm_l"),
    ("leftLowerArm", "lowerarm_l"),
    ("leftHand", "hand_l"),
    ("leftShoulder", "clavicle_l"),
    // 右上肢
    ("rightUpperArm", "upperarm_r"),
    ("rightLowerArm", "lowerarm_r"),
    ("rightHand", "hand_r"),
    ("rightShoulder", "clavicle_r"),
    // 左下肢
    ("leftUpperLeg", "thigh_l"),
    ("leftLowerLeg", "calf_l"),
    ("leftFoot", "foot_l"),
    ("leftToes", "ball_l"),
    // 右下肢
    ("rightUpperLeg", "thigh_r"),
    ("rightLowerLeg", "calf_r"),
    ("rightFoot", "foot_r"),
    ("rightToes", "ball_r"),
    // 左手指：UE 01/02/03 → Proximal/Intermediate/Distal
    ("leftThumbMetacarpal", "thumb_01_l"),
    ("leftThumbProximal", "thumb_02_l"),
    ("leftThumbDistal", "thumb_03_l"),
    ("leftIndexProximal", "index_01_l"),
    ("leftIndexIntermediate", "index_02_l"),
    ("leftIndexDistal", "index_03_l"),
    ("leftMiddleProximal", "middle_01_l"),
    ("leftMiddleIntermediate", "middle_02_l"),
    ("leftMiddleDistal", "middle_03_l"),
    ("leftRingProximal", "ring_01_l"),
    ("leftRingIntermediate", "ring_02_l"),
    ("leftRingDistal", "ring_03_l"),
    ("leftLittleProximal", "pinky_01_l"),
    ("leftLittleIntermediate", "pinky_02_l"),
    ("leftLittleDistal", "pinky_03_l"),
    // 右手指
    ("rightThumbMetacarpal", "thumb_01_r"),
    ("rightThumbProximal", "thumb_02_r"),
    ("rightThumbDistal", "thumb_03_r"),
    ("rightIndexProximal", "index_01_r"),
    ("rightIndexIntermediate", "index_02_r"),
    ("rightIndexDistal", "index_03_r"),
    ("rightMiddleProximal", "middle_01_r"),
    ("rightMiddleIntermediate", "middle_02_r"),
    ("rightMiddleDistal", "middle_03_r"),
    ("rightRingProximal", "ring_01_r"),
    ("rightRingIntermediate", "ring_02_r"),
    ("rightRingDistal", "ring_03_r"),
    ("rightLittleProximal", "pinky_01_r"),
    ("rightLittleIntermediate", "pinky_02_r"),
    ("rightLittleDistal", "pinky_03_r"),
];

/// VRM1 preset expression 的组成表：preset 名 → (ARKit52 通道, 权重)。
///
/// 只做**线性组合**：VRM1 一个 expression 可绑多个 morphTargetBind，各自带权重，
/// 因此不需要额外合成 morph，直接复用资产里已有的 ARKit52 通道。
/// `lookUp/lookDown/lookLeft/lookRight` 与 `neutral` 故意留空：前者由 lookAt 驱动骨骼，
/// 后者表示「全部归零」。
pub fn preset_channel_spec() -> &'static [(&'static str, &'static [(&'static str, f32)])] {
    &[
        (
            "happy",
            &[
                ("mouthSmileLeft", 0.7),
                ("mouthSmileRight", 0.7),
                ("cheekSquintLeft", 0.5),
                ("cheekSquintRight", 0.5),
                ("eyeSquintLeft", 0.2),
                ("eyeSquintRight", 0.2),
            ],
        ),
        (
            "angry",
            &[
                ("browDownLeft", 0.8),
                ("browDownRight", 0.8),
                ("noseSneerLeft", 0.4),
                ("noseSneerRight", 0.4),
                ("mouthPressLeft", 0.5),
                ("mouthPressRight", 0.5),
            ],
        ),
        (
            "sad",
            &[
                ("browInnerUp", 0.7),
                ("mouthFrownLeft", 0.6),
                ("mouthFrownRight", 0.6),
                ("mouthShrugLower", 0.3),
            ],
        ),
        (
            "relaxed",
            &[
                ("mouthSmileLeft", 0.25),
                ("mouthSmileRight", 0.25),
                ("eyeSquintLeft", 0.15),
                ("eyeSquintRight", 0.15),
            ],
        ),
        (
            "surprised",
            &[
                ("jawOpen", 0.35),
                ("browOuterUpLeft", 0.8),
                ("browOuterUpRight", 0.8),
                ("eyeWideLeft", 0.8),
                ("eyeWideRight", 0.8),
            ],
        ),
        ("aa", &[("jawOpen", 1.0)]),
        (
            "ih",
            &[
                ("jawOpen", 0.25),
                ("mouthStretchLeft", 0.5),
                ("mouthStretchRight", 0.5),
            ],
        ),
        (
            "ou",
            &[("jawOpen", 0.3), ("mouthPucker", 0.9), ("mouthFunnel", 0.3)],
        ),
        (
            "ee",
            &[
                ("jawOpen", 0.2),
                ("mouthStretchLeft", 0.8),
                ("mouthStretchRight", 0.8),
            ],
        ),
        ("oh", &[("jawOpen", 0.7), ("mouthFunnel", 0.7)]),
        ("blink", &[("eyeBlinkLeft", 1.0), ("eyeBlinkRight", 1.0)]),
        ("blinkLeft", &[("eyeBlinkLeft", 1.0)]),
        ("blinkRight", &[("eyeBlinkRight", 1.0)]),
        ("lookUp", &[]),
        ("lookDown", &[]),
        ("lookLeft", &[]),
        ("lookRight", &[]),
        ("neutral", &[]),
    ]
}

/// VRM `meta` 段（VRM1 里唯一塞「权利声明」的地方，缺哪个字段阅读器就可能提示不完整）。
#[derive(Clone, Debug)]
pub struct VrmMeta {
    pub name: String,
    pub version: String,
    pub authors: Vec<String>,
    pub copyright_information: String,
    pub contact_information: String,
    pub references: Vec<String>,
    pub third_party_licenses: String,
    pub license_url: String,
    /// 缩略图 `images[i]` 下标（可选）。
    pub thumbnail_image: Option<usize>,
    pub avatar_permission: String,
    pub allow_excessively_violent_usage: bool,
    pub allow_excessively_sexual_usage: bool,
    pub commercial_usage: String,
    pub allow_political_or_religious_usage: bool,
    pub allow_antisocial_or_hate_usage: bool,
    pub credit_notation: String,
    pub allow_redistribution: bool,
    pub modification: String,
}

impl Default for VrmMeta {
    fn default() -> Self {
        Self {
            name: "neohuman avatar".into(),
            version: "1.0".into(),
            authors: vec!["neohuman".into()],
            copyright_information: String::new(),
            contact_information: String::new(),
            references: Vec::new(),
            third_party_licenses: String::new(),
            license_url: DEFAULT_LICENSE_URL.into(),
            thumbnail_image: None,
            avatar_permission: "everyone".into(),
            allow_excessively_violent_usage: false,
            allow_excessively_sexual_usage: false,
            commercial_usage: "personalNonProfit".into(),
            allow_political_or_religious_usage: false,
            allow_antisocial_or_hate_usage: false,
            credit_notation: "unnecessary".into(),
            allow_redistribution: true,
            modification: "allowModification".into(),
        }
    }
}

impl VrmMeta {
    /// 枚举位校验：VRM 阅读器遇到未知枚举会直接判 `meta` 非法，这里先挡住。
    pub fn validate(&self) -> Result<()> {
        let check = |field: &str, value: &str, allowed: &[&str]| -> Result<()> {
            if allowed.contains(&value) {
                Ok(())
            } else {
                Err(Error::Gltf(format!(
                    "VRM meta.{field} 非法值 `{value}`，合法值：{}",
                    allowed.join(" / ")
                )))
            }
        };
        if self.name.trim().is_empty() {
            return Err(Error::Gltf("VRM meta.name 不能为空".into()));
        }
        check(
            "avatarPermission",
            &self.avatar_permission,
            &AVATAR_PERMISSIONS,
        )?;
        check(
            "commercialUsage",
            &self.commercial_usage,
            &COMMERCIAL_USAGES,
        )?;
        check("modification", &self.modification, &MODIFICATIONS)?;
        check("creditNotation", &self.credit_notation, &CREDIT_NOTATIONS)?;
        Ok(())
    }

    fn to_json(&self) -> Value {
        let mut meta = json!({
            "name": self.name,
            "version": self.version,
            "authors": self.authors,
            "copyrightInformation": self.copyright_information,
            "contactInformation": self.contact_information,
            "references": self.references,
            "thirdPartyLicenses": self.third_party_licenses,
            "avatarPermission": self.avatar_permission,
            "allowExcessivelyViolentUsage": self.allow_excessively_violent_usage,
            "allowExcessivelySexualUsage": self.allow_excessively_sexual_usage,
            "commercialUsage": self.commercial_usage,
            "allowPoliticalOrReligiousUsage": self.allow_political_or_religious_usage,
            "allowAntisocialOrHateUsage": self.allow_antisocial_or_hate_usage,
            "creditNotation": self.credit_notation,
            "allowRedistribution": self.allow_redistribution,
            "modification": self.modification,
        });
        if !self.license_url.is_empty() {
            meta["licenseUrl"] = json!(self.license_url);
        }
        if let Some(i) = self.thumbnail_image {
            meta["thumbnailImage"] = json!(i);
        }
        meta
    }
}

/// 一次 VRM 导出的核对结果（CLI 直接打印，测试用来断言）。
#[derive(Clone, Debug, Default)]
pub struct VrmReport {
    /// 成功映射的 humanBones 条数。
    pub human_bones: usize,
    /// 资产里缺的 neohuman 骨名（VRM 允许缺，运行时降级）。
    pub missing_bones: Vec<String>,
    /// 写入的 preset expression 条数（恒 18）。
    pub preset_expressions: usize,
    /// 由 `shape_*` 转出的 custom expression 条数。
    pub custom_expressions: usize,
    /// preset 因资产缺同名 morph 而丢掉的通道名（去重）。
    pub missing_morphs: Vec<String>,
    /// 资产里的 ARKit 通道 morph 数。
    pub arkit_morphs: usize,
    /// 资产里的捏脸 `shape_*` morph 数。
    pub shape_morphs: usize,
    /// 关节数。
    pub joints: usize,
    /// 被摘掉的动画条数（VRM 规范不带动画）。
    pub animations_removed: usize,
    /// 写进 `lookAt.offsetFromHeadBone` 的值。
    pub look_at_offset: [f32; 3],
    /// 是否用了兜底偏移（资产无眼骨 / 逆矩阵退化）。
    pub look_at_fallback: bool,
}

/// 资产里所有「带 mesh 的节点」→ 其 mesh 下标。
fn mesh_nodes(json: &Value) -> Vec<(usize, usize)> {
    json["nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| n["mesh"].as_u64().map(|m| (i, m as usize)))
                .collect()
        })
        .unwrap_or_default()
}

fn node_name_map(json: &Value) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    if let Some(nodes) = json["nodes"].as_array() {
        for (i, n) in nodes.iter().enumerate() {
            if let Some(name) = n["name"].as_str() {
                map.entry(name.to_string()).or_insert(i);
            }
        }
    }
    map
}

fn parent_map(json: &Value) -> HashMap<usize, usize> {
    let mut map = HashMap::new();
    if let Some(nodes) = json["nodes"].as_array() {
        for (i, n) in nodes.iter().enumerate() {
            if let Some(children) = n["children"].as_array() {
                for c in children.iter().filter_map(Value::as_u64) {
                    map.insert(c as usize, i);
                }
            }
        }
    }
    map
}

fn vec3_of(node: &Value, key: &str, default: [f32; 3]) -> Vec3 {
    node[key]
        .as_array()
        .filter(|a| a.len() == 3)
        .map(|a| {
            Vec3::new(
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
            )
        })
        .unwrap_or(Vec3::from(default))
}

fn local_matrix(node: &Value) -> Mat4 {
    if let Some(m) = node["matrix"].as_array().filter(|a| a.len() == 16) {
        let mut v = [0f32; 16];
        for (i, f) in m.iter().enumerate() {
            v[i] = f.as_f64().unwrap_or(0.0) as f32;
        }
        return Mat4::from_cols_array(&v);
    }
    let t = vec3_of(node, "translation", [0.0; 3]);
    let r = node["rotation"]
        .as_array()
        .filter(|a| a.len() == 4)
        .map(|a| {
            Quat::from_xyzw(
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
                a[3].as_f64().unwrap_or(1.0) as f32,
            )
            .normalize()
        })
        .unwrap_or(Quat::IDENTITY);
    let s = vec3_of(node, "scale", [1.0; 3]);
    Mat4::from_scale_rotation_translation(s, r, t)
}

fn global_matrix(json: &Value, node: usize, parents: &HashMap<usize, usize>) -> Mat4 {
    let nodes = json["nodes"].as_array();
    let mut chain = vec![node];
    let mut cur = node;
    while let Some(p) = parents.get(&cur) {
        chain.push(*p);
        cur = *p;
        if chain.len() > 256 {
            break; // 防御环
        }
    }
    let mut m = Mat4::IDENTITY;
    for i in chain.iter().rev() {
        if let Some(n) = nodes.and_then(|a| a.get(*i)) {
            m *= local_matrix(n);
        }
    }
    m
}

/// 由数据实测 `lookAt.offsetFromHeadBone`：head 局部空间里两眼骨的中点，Z 轴取反。
///
/// `(None, true)` 表示走了兜底常量（资产无眼骨、或无 head 骨、或 head 全局变换退化）。
pub fn look_at_offset(json: &Value) -> ([f32; 3], bool) {
    let map = node_name_map(json);
    let (Some(&head), Some(&l), Some(&r)) = (
        map.get("head"),
        map.get("face_eye_l"),
        map.get("face_eye_r"),
    ) else {
        return (DEFAULT_LOOK_AT_OFFSET, true);
    };
    let parents = parent_map(json);
    let head_global = global_matrix(json, head, &parents);
    if head_global.determinant().abs() < 1e-12 {
        return (DEFAULT_LOOK_AT_OFFSET, true);
    }
    let inv = head_global.inverse();
    let mid = (global_matrix(json, l, &parents).transform_point3(Vec3::ZERO)
        + global_matrix(json, r, &parents).transform_point3(Vec3::ZERO))
        * 0.5;
    let p = inv.transform_point3(mid);
    if p.length() < 1e-6 {
        return (DEFAULT_LOOK_AT_OFFSET, true);
    }
    ([p.x, p.y, -p.z], false)
}

/// custom expression 名净化：VRM1 只允许 ASCII 字母数字下划线、不得与 preset 重名。
///
/// 捏脸参数 id 带 `shape_` 前缀且部分含中文/连字符，直接透传会被阅读器判非法。
pub fn sanitize_expression_name(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if s.is_empty() {
        s = "shape".into();
    }
    if s.starts_with(|c: char| c.is_ascii_digit()) {
        s = format!("s_{s}");
    }
    if PRESET_EXPRESSIONS.contains(&s.as_str()) {
        s = format!("shape_{s}");
    }
    s
}

fn binds_for_target(target: &str, names: &[(usize, Vec<String>)], weight: f32) -> Vec<Value> {
    let mut out = Vec::new();
    for (node, targets) in names {
        if let Some(index) = targets.iter().position(|t| t == target) {
            out.push(json!({ "node": node, "index": index, "weight": weight }));
        }
    }
    out
}

/// 在 `file` 的 JSON 树上注入 `VRMC_vrm`，返回新文件与核对报告（BIN 块原样搬移）。
///
/// `recipe` 为 `nh-recipe/1` 快照：给了就写进 `extras.neohuman.recipe`，为 `None`
/// 时保留源文件里已有的那份（`nh shape-apply` 打过的快照不该被抹掉）。
pub fn build_vrm(
    file: &GlbFile,
    meta: &VrmMeta,
    recipe: Option<Value>,
) -> Result<(GlbFile, VrmReport)> {
    meta.validate()?;
    let mesh_refs = mesh_nodes(&file.json);
    if mesh_refs.is_empty() {
        return Err(Error::Gltf(
            "VRM 导出需要网格：该 GLB 没有任何带 mesh 的节点（纯骨架请走 export-skeleton）".into(),
        ));
    }

    // 每个带 mesh 节点的 targetNames：服装/配饰也可能带同名 morph，全部纳入绑定
    let names: Vec<(usize, Vec<String>)> = mesh_refs
        .iter()
        .map(|(node, mesh)| (*node, glb_write::read_mesh_target_names(file, *mesh)))
        .collect();

    let mut report = VrmReport {
        preset_expressions: PRESET_EXPRESSIONS.len(),
        joints: file.json["skins"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|s| s["joints"].as_array())
            .map_or(0, Vec::len),
        animations_removed: file.json["animations"].as_array().map_or(0, Vec::len),
        ..VrmReport::default()
    };

    // ---- humanoid ----
    let by_name = node_name_map(&file.json);
    let mut human_bones = Map::new();
    for (vrm_name, neo_name) in HUMANOID_BONES {
        match by_name.get(*neo_name) {
            Some(&idx) => {
                human_bones.insert((*vrm_name).to_string(), json!({ "node": idx }));
                report.human_bones += 1;
            }
            None => report.missing_bones.push((*neo_name).to_string()),
        }
    }

    // ---- preset expressions ----
    let mut preset = Map::new();
    let mut missing_morphs: Vec<String> = Vec::new();
    for (preset_name, channels) in preset_channel_spec() {
        let mut binds: Vec<Value> = Vec::new();
        for (channel, weight) in *channels {
            let b = binds_for_target(channel, &names, *weight);
            if b.is_empty() && !missing_morphs.iter().any(|m| m == channel) {
                missing_morphs.push((*channel).to_string());
            }
            binds.extend(b);
        }
        preset.insert(
            (*preset_name).to_string(),
            json!({ "morphTargetBinds": binds, "isBinary": false }),
        );
    }
    report.missing_morphs = missing_morphs;

    // ---- custom expressions（捏脸 shape_* → 逐键 0/1）----
    let mesh_node = glb_write::find_body_node(file).unwrap_or(mesh_refs[0].0);
    let mut custom = Map::new();
    let mut shape_keys: Vec<String> = Vec::new();
    for (_, targets) in &names {
        for target in targets {
            let Some(raw) = target.strip_prefix(SHAPE_PREFIX) else {
                continue;
            };
            if shape_keys.iter().any(|k| k == target) {
                continue;
            }
            shape_keys.push(target.clone());
            custom.insert(
                sanitize_expression_name(raw),
                json!({
                    "morphTargetBinds": binds_for_target(target, &names, 1.0),
                    "isBinary": false,
                }),
            );
        }
    }
    report.custom_expressions = custom.len();
    report.shape_morphs = shape_keys.len();
    let all_targets = glb_write::read_all_target_names(file);
    report.arkit_morphs = all_targets
        .iter()
        .filter(|t| !t.starts_with(SHAPE_PREFIX))
        .count();

    // ---- lookAt ----
    let (offset, fallback) = look_at_offset(&file.json);
    report.look_at_offset = offset;
    report.look_at_fallback = fallback;

    // ---- 组装 VRMC_vrm ----
    let mut mesh_annotations = Vec::new();
    for (node, _) in &mesh_refs {
        mesh_annotations.push(json!({ "node": node, "type": "auto" }));
    }
    let vrm = json!({
        "specVersion": VRM_SPEC_VERSION,
        "meta": meta.to_json(),
        "humanoid": { "humanBones": Value::Object(human_bones) },
        "firstPerson": { "meshAnnotations": mesh_annotations },
        "lookAt": {
            "type": "bone",
            "offsetFromHeadBone": offset,
            "rangeMapHorizontalInner": { "inputMaxValue": 90.0, "outputScale": 10.0 },
            "rangeMapHorizontalOuter": { "inputMaxValue": 90.0, "outputScale": 10.0 },
            "rangeMapVerticalDown": { "inputMaxValue": 90.0, "outputScale": 10.0 },
            "rangeMapVerticalUp": { "inputMaxValue": 90.0, "outputScale": 10.0 },
        },
        "expressions": { "preset": Value::Object(preset), "custom": Value::Object(custom) },
    });

    // ---- 写回 JSON 树 ----
    let mut json = file.json.clone();
    {
        let obj = json
            .as_object_mut()
            .ok_or_else(|| Error::Gltf("glTF 根节点不是对象".into()))?;

        let used = obj
            .entry("extensionsUsed")
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(arr) = used.as_array_mut() {
            if !arr.iter().any(|v| v.as_str() == Some(VRMC_VRM)) {
                arr.push(json!(VRMC_VRM));
            }
        }
        obj.entry("extensions")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| Error::Gltf("glTF extensions 不是对象".into()))?
            .insert(VRMC_VRM.to_string(), vrm);

        if let Some(asset) = obj.get_mut("asset").and_then(Value::as_object_mut) {
            asset.insert("generator".into(), json!("neohuman nh-vrm/1"));
        }

        // VRM 规范不带动画：只删引用，BIN 与 accessor 保持原样
        obj.remove("animations");

        let nh = obj
            .entry("extras")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| Error::Gltf("glTF extras 不是对象".into()))?
            .entry("neohuman")
            .or_insert_with(|| Value::Object(Map::new()));
        let nh = nh
            .as_object_mut()
            .ok_or_else(|| Error::Gltf("extras.neohuman 不是对象".into()))?;
        nh.insert("nh_schema".into(), json!(VRM_SCHEMA));
        nh.insert("vrm_spec_version".into(), json!(VRM_SPEC_VERSION));
        nh.insert("humanoid_bones".into(), json!(report.human_bones));
        nh.insert("body_node".into(), json!(mesh_node));
        nh.insert("face_shape_morph_keys".into(), json!(shape_keys));
        nh.insert("arkit_morph_count".into(), json!(report.arkit_morphs));
        nh.insert("joint_count".into(), json!(report.joints));
        nh.insert("generator".into(), json!("neohuman nh-vrm/1"));
        if let Some(r) = recipe {
            nh.insert("recipe_schema".into(), r["schema"].clone());
            nh.insert("recipe".into(), r);
        }
    }

    Ok((
        GlbFile {
            json,
            bin: file.bin.clone(),
            version: file.version,
        },
        report,
    ))
}

/// 全量内存版本（插件进程内传递 / 单元测试用）。落盘请走 [`save_vrm`]。
pub fn to_vrm_bytes(file: &GlbFile, meta: &VrmMeta, recipe: Option<Value>) -> Result<Vec<u8>> {
    let (vrm, _) = build_vrm(file, meta, recipe)?;
    glb_write::to_bytes(&vrm.json, &vrm.bin)
}

/// 读 GLB → 注入 VRM → 流式落盘（峰值内存只有 JSON 文本 + 写缓冲）。
pub fn save_vrm(
    src: impl AsRef<Path>,
    dst: impl AsRef<Path>,
    meta: &VrmMeta,
    recipe: Option<Value>,
) -> Result<VrmReport> {
    let file = GlbFile::from_path(src)?;
    let (vrm, report) = build_vrm(&file, meta, recipe)?;
    glb_write::save(&vrm, dst)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 最小 GLB：head 树 + 两眼骨 + 一个带 morph 的 body 节点 + 一条动画。
    fn tiny_vrm_glb() -> GlbFile {
        let json = json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [
                { "name": "root", "children": [1, 2] },
                { "name": "pelvis", "translation": [0.0, 0.9, 0.0], "children": [3] },
                { "name": "body", "mesh": 0, "skin": 0 },
                { "name": "head", "translation": [0.0, 0.7, 0.0], "children": [4, 5] },
                { "name": "face_eye_l", "translation": [-0.03, 0.0, -0.0404] },
                { "name": "face_eye_r", "translation": [0.03, 0.0, -0.0404] },
                { "name": "hand_l", "translation": [0.2, 0.0, 0.0] }
            ],
            "meshes": [{
                "primitives": [{ "attributes": { "POSITION": 0 } }],
                "extras": { "targetNames": ["jawOpen", "eyeBlinkLeft", "shape_eye_width", "shape_jaw_open"] }
            }],
            "skins": [{ "joints": [0, 1, 3] }],
            "animations": [{ "channels": [], "samplers": [] }],
        });
        GlbFile {
            json,
            bin: vec![0u8; 8],
            version: 2,
        }
    }

    #[test]
    fn humanoid_map_is_55_unique_and_in_mannequin() {
        assert_eq!(HUMANOID_BONES.len(), 55, "VRM1 定义 55 根可选人体骨");
        let mut vrm_names: Vec<&str> = HUMANOID_BONES.iter().map(|(v, _)| *v).collect();
        vrm_names.sort_unstable();
        vrm_names.dedup();
        assert_eq!(vrm_names.len(), 55, "humanBones 名不可重复");

        let skel = nh_skeleton::mannequin_91();
        for (vrm_name, neo_name) in HUMANOID_BONES {
            assert!(
                skel.find(neo_name).is_some(),
                "映射里的 `{neo_name}`（{vrm_name}）不在 91 骨规范里"
            );
        }
    }

    #[test]
    fn preset_spec_covers_all_18_and_channels_are_arkit() {
        let spec = preset_channel_spec();
        assert_eq!(spec.len(), PRESET_EXPRESSIONS.len());
        let names: Vec<&str> = spec.iter().map(|(n, _)| *n).collect();
        for p in PRESET_EXPRESSIONS {
            assert!(names.contains(&p), "缺 preset `{p}`");
        }
        for (preset, channels) in spec {
            for (channel, weight) in *channels {
                assert!(
                    nh_face::ARKIT_52.contains(channel),
                    "`{preset}` 引用了非 ARKit52 通道 `{channel}`"
                );
                assert!((0.0..=1.0).contains(weight), "权重越界：{channel}={weight}");
            }
        }
    }

    #[test]
    fn injection_writes_extension_and_strips_animations() {
        let (vrm, report) = build_vrm(&tiny_vrm_glb(), &VrmMeta::default(), None).unwrap();
        assert!(vrm.json["extensionsUsed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == VRMC_VRM));
        let ext = &vrm.json["extensions"][VRMC_VRM];
        assert_eq!(ext["specVersion"], VRM_SPEC_VERSION);
        assert_eq!(ext["meta"]["avatarPermission"], "everyone");
        assert!(vrm.json["animations"].is_null(), "VRM 不带动画");
        assert_eq!(report.animations_removed, 1);
        // humanoid：tiny 资产只有 pelvis/head/两眼/hand_l
        assert_eq!(ext["humanoid"]["humanBones"]["hips"]["node"], 1);
        assert_eq!(ext["humanoid"]["humanBones"]["head"]["node"], 3);
        assert_eq!(ext["humanoid"]["humanBones"]["leftEye"]["node"], 4);
        assert!(ext["humanoid"]["humanBones"]["leftFoot"].is_null());
        assert!(report.missing_bones.contains(&"foot_l".to_string()));
        assert_eq!(report.joints, 3);
        // custom：shape_eye_width / shape_jaw_open（后者与 preset 重名 → 加前缀）
        let custom = &ext["expressions"]["custom"];
        assert_eq!(custom["eye_width"]["morphTargetBinds"][0]["index"], 2);
        assert_eq!(custom["eye_width"]["morphTargetBinds"][0]["node"], 2);
        assert_eq!(custom["jaw_open"]["morphTargetBinds"][0]["index"], 3);
        assert_eq!(report.custom_expressions, 2);
        assert_eq!(report.shape_morphs, 2);
        // preset：aa 绑到 jawOpen(0)
        assert_eq!(
            ext["expressions"]["preset"]["aa"]["morphTargetBinds"][0]["index"],
            0
        );
        // 资产缺的通道应进 report（而不是写成空 bind）
        assert!(report
            .missing_morphs
            .contains(&"mouthStretchLeft".to_string()));
        assert!(ext["expressions"]["preset"]["lookUp"]["morphTargetBinds"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn look_at_offset_is_measured_from_eye_bones() {
        let (off, fallback) = look_at_offset(&tiny_vrm_glb().json);
        assert!(!fallback);
        // 眼骨是 head 的子节点，相对 head 的平移就是 local translation
        assert!((off[0]).abs() < 1e-5);
        assert!((off[1]).abs() < 1e-5);
        assert!((off[2] - 0.0404).abs() < 1e-5, "Z 轴取反后应为 +0.0404");
    }

    #[test]
    fn look_at_offset_falls_back_without_eyes() {
        let mut json = tiny_vrm_glb().json;
        json["nodes"].as_array_mut().unwrap().remove(5); // 拔掉 face_eye_r
        let (off, fallback) = look_at_offset(&json);
        assert!(fallback);
        assert_eq!(off, DEFAULT_LOOK_AT_OFFSET);
    }

    #[test]
    fn sanitize_name_guards_preset_and_digits() {
        assert_eq!(sanitize_expression_name("eye_width"), "eye_width");
        // 非 ASCII / 连字符一律折成下划线：眼 宽 - 三个字符 → "___"
        assert_eq!(sanitize_expression_name("眼宽-v2"), "___v2");
        assert_eq!(sanitize_expression_name("jaw_open"), "jaw_open");
        assert_eq!(sanitize_expression_name("blink"), "shape_blink");
        assert_eq!(sanitize_expression_name("2d_fix"), "s_2d_fix");
    }

    #[test]
    fn recipe_snapshot_is_written_and_preserved() {
        let src = tiny_vrm_glb();
        let recipe = json!({ "schema": "nh-recipe/1", "face_shape": { "eye_width": 1.2 } });
        let (with, _) = build_vrm(&src, &VrmMeta::default(), Some(recipe.clone())).unwrap();
        assert_eq!(
            with.json["extras"]["neohuman"]["recipe"]["schema"],
            "nh-recipe/1"
        );
        assert_eq!(with.json["extras"]["neohuman"]["nh_schema"], VRM_SCHEMA);
        // 二次导出不给 recipe：源文件里的快照必须保留
        let (again, _) = build_vrm(&with, &VrmMeta::default(), None).unwrap();
        assert_eq!(
            again.json["extras"]["neohuman"]["recipe"]["face_shape"]["eye_width"],
            1.2
        );
    }

    #[test]
    fn meta_enum_is_validated() {
        let bad_avatar = VrmMeta {
            avatar_permission: "everyoneButMe".into(),
            ..VrmMeta::default()
        };
        let err = build_vrm(&tiny_vrm_glb(), &bad_avatar, None).unwrap_err();
        assert!(format!("{err}").contains("avatarPermission"));

        let bad_commercial = VrmMeta {
            commercial_usage: "personal".into(),
            ..VrmMeta::default()
        };
        assert!(build_vrm(&tiny_vrm_glb(), &bad_commercial, None).is_err());
    }

    #[test]
    fn bytes_roundtrip_keeps_bin() {
        let src = tiny_vrm_glb();
        let bytes = to_vrm_bytes(&src, &VrmMeta::default(), None).unwrap();
        let back = GlbFile::from_bytes(&bytes).unwrap();
        assert_eq!(back.bin.len(), src.bin.len());
        assert_eq!(back.json["extensions"][VRMC_VRM]["specVersion"], "1.0");
    }
}
