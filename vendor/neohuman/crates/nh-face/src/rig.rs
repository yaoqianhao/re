use crate::mixer::FaceState;
use glam::{Quat, Vec3};
use nh_anim::Pose;
use nh_core::{BoneIndex, Error, Result, Transform};
use nh_skeleton::Skeleton;

/// 面部骨骼定义表。全部挂在 `head` 之下，`face_` 前缀可被 `BoneKind::Face` 识别。
/// 偏移单位为米，按 1.75m 标准身高给出，安装时按 `scale` 缩放。
#[derive(Clone, Copy, Debug)]
pub struct FaceBoneDef {
    pub name: &'static str,
    /// "head" 表示挂到骨架的 head 骨骼上。
    pub parent: &'static str,
    pub offset: Vec3,
    /// 主驱动通道；None 表示纯结构骨（舌头第二节、耳朵等）。
    pub channel: Option<&'static str>,
    pub axis: Vec3,
    pub max_deg: f32,
    /// 附属驱动通道：(通道名, 旋转轴, 相对主通道最大角度的比例)。
    /// 一根骨骼可同时被多条 ARKit 曲线驱动，这样 23 根骨就能覆盖全部 52 条曲线。
    pub aux: &'static [(&'static str, Vec3, f32)],
}

macro_rules! bone {
    ($name:literal, $parent:literal, $off:expr, $ch:expr, $axis:expr, $deg:expr) => {
        bone!($name, $parent, $off, $ch, $axis, $deg, &[])
    };
    ($name:literal, $parent:literal, $off:expr, $ch:expr, $axis:expr, $deg:expr, $aux:expr) => {
        FaceBoneDef {
            name: $name,
            parent: $parent,
            offset: Vec3::new($off.0, $off.1, $off.2),
            channel: $ch,
            axis: $axis,
            max_deg: $deg,
            aux: $aux,
        }
    };
}

/// 一根 `face_*` 骨在表情管线里的角色（判据见 `docs/p3-face-bone-design.md`）。
///
/// 这张表是**对外承诺的边界**：`Expression` 骨承诺"骨驱动表情可用"，
/// `Carrier` 骨只承诺"可烘出 morph"，`Customize` 骨与表情无关。
/// 之前 23 根骨是照 UE Mannequin 抄的起点，没人逐条审过该不该用骨，
/// 于是出现"骨在、权重不在"（A 版下眼睑 0 支配顶点）这种名义自由度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoneRole {
    /// 锚点：只提供空间基准与缩放锚，本身不驱动表情。
    Anchor,
    /// 真骨：三道闸门（解剖自由度 / 位移阈值 / 不要求保体积）全过，
    /// 是表情的主驱动，也是无 morph 目标引擎里的唯一通道。
    Expression,
    /// 载体骨：G2 勉强达标或 G3 不达标，只作 morph 烘焙的空间源，
    /// 运行时由 morph 直接表达，不承诺骨驱动可用。
    Carrier,
    /// 捏脸骨：服务静态骨相调整（耳位 / 耳大小 / 耳外翻），
    /// 人类无自主耳动，因此不进表情通路。
    Customize,
}

/// 23 根面骨的角色归属。必须与 [`FACE_BONES`] 一一对应（有测试守）。
pub const FACE_BONE_ROLES: &[(&str, BoneRole)] = &[
    ("face_root", BoneRole::Anchor),
    ("face_jaw", BoneRole::Expression),
    ("face_eye_l", BoneRole::Expression),
    ("face_eye_r", BoneRole::Expression),
    ("face_lid_upper_l", BoneRole::Expression),
    ("face_lid_upper_r", BoneRole::Expression),
    ("face_brow_l", BoneRole::Expression),
    ("face_brow_r", BoneRole::Expression),
    ("face_lid_lower_l", BoneRole::Carrier),
    ("face_lid_lower_r", BoneRole::Carrier),
    ("face_cheek_l", BoneRole::Carrier),
    ("face_cheek_r", BoneRole::Carrier),
    ("face_nose", BoneRole::Carrier),
    ("face_lip_upper_l", BoneRole::Carrier),
    ("face_lip_upper_r", BoneRole::Carrier),
    ("face_lip_lower_l", BoneRole::Carrier),
    ("face_lip_lower_r", BoneRole::Carrier),
    ("face_lip_corner_l", BoneRole::Carrier),
    ("face_lip_corner_r", BoneRole::Carrier),
    ("face_tongue_01", BoneRole::Carrier),
    ("face_tongue_02", BoneRole::Carrier),
    ("face_ear_l", BoneRole::Customize),
    ("face_ear_r", BoneRole::Customize),
];

impl FaceBoneDef {
    /// 本骨在表情管线里的角色；表里查不到按 `Carrier` 兜底（保守：不承诺骨驱动可用）。
    pub fn role(&self) -> BoneRole {
        FACE_BONE_ROLES
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(self.name))
            .map(|(_, r)| *r)
            .unwrap_or(BoneRole::Carrier)
    }
}

/// glTF / UE 空间约定：+X 右、+Y 上、+Z 前（角色朝前）。
/// 轴含义：X = pitch（俯仰），Y = yaw（水平偏转），Z = roll（侧倾）。
///
/// **面骨的 Z 分量按「脸部在 +Z 侧」标定**：`face_root` 挂在 head 中心上移 80mm 处，
/// 其余面骨的 `offset.z` 为正，整棵面骨子树落在头部前半侧；只有 `face_tongue_*`
/// 相对 `face_jaw` 取负值（舌头在口腔内，本该比颏骨更远离脸面）。
/// 标定口径：该骨所在 `(x, y)` 处的头部皮肤表面 z 减去 10~30mm 深度，
/// 基准是 91 骨交付资产 `Bow_Attack_Seq_face.glb` 的实测皮肤面。
///
/// 历史 BUG：旧表 22 根骨的 `offset.z` 全为负（-0.005 ~ -0.058），等于把整张脸
/// 挂到后脑侧，面骨朝向反置。改动须与 `nh-skeleton::mannequin` 的 `face_*` 局部平移
/// 同步（由 `R_head_world⁻¹ · offset` 生成），否则预设骨架与安装结果会分叉。
pub const FACE_BONES: &[FaceBoneDef] = &[
    bone!("face_root", "head", (0.0, 0.08, 0.0), None, Vec3::X, 0.0),
    bone!(
        "face_jaw",
        "face_root",
        (0.0, -0.025, 0.1231),
        Some("jawOpen"),
        Vec3::X,
        28.0,
        &[
            ("jawForward", Vec3::X, 0.30),
            ("mouthClose", Vec3::X, -0.45),
            ("jawLeft", Vec3::Z, 0.45),
            ("jawRight", Vec3::Z, -0.45),
        ]
    ),
    bone!(
        "face_brow_l",
        "face_root",
        (-0.0349999988, -0.0281596804, 0.1172892032),
        Some("browInnerUp"),
        Vec3::X,
        12.0,
        &[
            ("browOuterUpLeft", Vec3::X, 0.55),
            ("browDownLeft", Vec3::X, -0.85)
        ]
    ),
    bone!(
        "face_brow_r",
        "face_root",
        (0.0350000012, -0.0281596804, 0.1172892032),
        Some("browInnerUp"),
        Vec3::X,
        12.0,
        &[
            ("browOuterUpRight", Vec3::X, 0.55),
            ("browDownRight", Vec3::X, -0.85),
        ]
    ),
    bone!(
        "face_eye_l",
        "face_root",
        (-0.032, 0.032, 0.1033),
        Some("eyeLookUpLeft"),
        Vec3::X,
        30.0,
        &[
            ("eyeLookDownLeft", Vec3::X, -1.0),
            ("eyeLookOutLeft", Vec3::Y, -1.35),
            ("eyeLookInLeft", Vec3::Y, 1.35),
        ]
    ),
    bone!(
        "face_eye_r",
        "face_root",
        (0.032, 0.032, 0.1033),
        Some("eyeLookUpRight"),
        Vec3::X,
        30.0,
        &[
            ("eyeLookDownRight", Vec3::X, -1.0),
            ("eyeLookOutRight", Vec3::Y, 1.35),
            ("eyeLookInRight", Vec3::Y, -1.35),
        ]
    ),
    bone!(
        "face_lid_upper_l",
        "face_eye_l",
        (0.0, 0.011, 0.0210),
        Some("eyeBlinkLeft"),
        Vec3::X,
        24.0,
        &[("eyeWideLeft", Vec3::X, -0.70)]
    ),
    bone!(
        "face_lid_upper_r",
        "face_eye_r",
        (0.0, 0.011, 0.0210),
        Some("eyeBlinkRight"),
        Vec3::X,
        24.0,
        &[("eyeWideRight", Vec3::X, -0.70)]
    ),
    bone!(
        "face_lid_lower_l",
        "face_eye_l",
        (0.0, -0.010, 0.0160),
        Some("eyeSquintLeft"),
        Vec3::X,
        10.0
    ),
    bone!(
        "face_lid_lower_r",
        "face_eye_r",
        (0.0, -0.010, 0.0160),
        Some("eyeSquintRight"),
        Vec3::X,
        10.0
    ),
    bone!(
        "face_cheek_l",
        "face_root",
        (-0.046, 0.004, 0.1077),
        Some("cheekSquintLeft"),
        Vec3::X,
        10.0,
        &[("cheekPuff", Vec3::X, 0.60)]
    ),
    bone!(
        "face_cheek_r",
        "face_root",
        (0.046, 0.004, 0.1077),
        Some("cheekSquintRight"),
        Vec3::X,
        10.0,
        &[("cheekPuff", Vec3::X, 0.60)]
    ),
    bone!(
        "face_nose",
        "face_root",
        (0.0, 0.020, 0.1153),
        Some("noseSneerLeft"),
        Vec3::X,
        8.0,
        &[("noseSneerRight", Vec3::X, 1.0)]
    ),
    bone!(
        "face_lip_upper_l",
        "face_root",
        (-0.014, -0.040, 0.1271),
        Some("mouthUpperUpLeft"),
        Vec3::X,
        12.0,
        &[
            ("mouthShrugUpper", Vec3::X, 0.50),
            ("mouthRollUpper", Vec3::X, -0.35),
            ("mouthPressLeft", Vec3::X, -0.30),
        ]
    ),
    bone!(
        "face_lip_upper_r",
        "face_root",
        (0.014, -0.040, 0.1271),
        Some("mouthUpperUpRight"),
        Vec3::X,
        12.0,
        &[
            ("mouthShrugUpper", Vec3::X, 0.50),
            ("mouthRollUpper", Vec3::X, -0.35),
            ("mouthPressRight", Vec3::X, -0.30),
        ]
    ),
    bone!(
        "face_lip_lower_l",
        "face_root",
        (-0.014, -0.062, 0.1272),
        Some("mouthLowerDownLeft"),
        Vec3::X,
        12.0,
        &[
            ("mouthShrugLower", Vec3::X, 0.50),
            ("mouthRollLower", Vec3::X, -0.35),
            ("mouthPressLeft", Vec3::X, -0.30),
        ]
    ),
    bone!(
        "face_lip_lower_r",
        "face_root",
        (0.014, -0.062, 0.1272),
        Some("mouthLowerDownRight"),
        Vec3::X,
        12.0,
        &[
            ("mouthShrugLower", Vec3::X, 0.50),
            ("mouthRollLower", Vec3::X, -0.35),
            ("mouthPressRight", Vec3::X, -0.30),
        ]
    ),
    bone!(
        "face_lip_corner_l",
        "face_root",
        (-0.026, -0.048, 0.1260),
        Some("mouthSmileLeft"),
        Vec3::X,
        18.0,
        &[
            ("mouthFrownLeft", Vec3::X, -1.00),
            ("mouthStretchLeft", Vec3::Z, 0.70),
            ("mouthDimpleLeft", Vec3::X, 0.35),
            ("mouthPucker", Vec3::Y, -0.60),
            ("mouthFunnel", Vec3::Y, -0.50),
            ("mouthLeft", Vec3::Y, 0.60),
            ("mouthRight", Vec3::Y, -0.60),
        ]
    ),
    bone!(
        "face_lip_corner_r",
        "face_root",
        (0.026, -0.048, 0.1260),
        Some("mouthSmileRight"),
        Vec3::X,
        18.0,
        &[
            ("mouthFrownRight", Vec3::X, -1.00),
            ("mouthStretchRight", Vec3::Z, 0.70),
            ("mouthDimpleRight", Vec3::X, 0.35),
            ("mouthPucker", Vec3::Y, 0.60),
            ("mouthFunnel", Vec3::Y, 0.50),
            ("mouthLeft", Vec3::Y, 0.60),
            ("mouthRight", Vec3::Y, -0.60),
        ]
    ),
    bone!(
        "face_tongue_01",
        "face_jaw",
        (0.0, -0.030, -0.0330),
        Some("tongueOut"),
        Vec3::X,
        25.0
    ),
    bone!(
        "face_tongue_02",
        "face_tongue_01",
        (0.0, -0.018, -0.0430),
        None,
        Vec3::X,
        0.0
    ),
    bone!(
        "face_ear_l",
        "face_root",
        (-0.082, 0.015, 0.004),
        None,
        Vec3::X,
        0.0
    ),
    bone!(
        "face_ear_r",
        "face_root",
        (0.082, 0.015, 0.004),
        None,
        Vec3::X,
        0.0
    ),
];

/// 一条附属驱动的运行期描述。
#[derive(Clone, Copy, Debug)]
pub struct FaceChannelDrive {
    pub channel: crate::channel::FaceChannel,
    pub axis: Vec3,
    /// 相对主通道最大角度的比例；负值表示反向。
    pub weight: f32,
}

/// 单根面部骨骼的通道绑定。
#[derive(Clone, Debug)]
pub struct FaceBoneBinding {
    pub name: String,
    pub bone: BoneIndex,
    pub channel: Option<crate::channel::FaceChannel>,
    pub axis: Vec3,
    pub max_angle_rad: f32,
    /// 反向驱动（如 `browDown` 复用 brow 骨骼时置反）。
    pub invert: bool,
    pub aux: Vec<FaceChannelDrive>,
    pub rest: Transform,
}

impl FaceBoneBinding {
    /// 该骨骼负责的全部通道（主通道在前）。
    pub fn channels(&self) -> Vec<crate::channel::FaceChannel> {
        let mut v: Vec<_> = self.channel.into_iter().collect();
        v.extend(self.aux.iter().map(|d| d.channel));
        v
    }
}

/// 安装在骨架上的面部装置。
#[derive(Clone, Debug)]
pub struct FaceRig {
    pub head: BoneIndex,
    pub face_root: BoneIndex,
    pub scale: f32,
    pub bindings: Vec<FaceBoneBinding>,
    /// 宿主骨骼（`head`）自身的可驱动绑定。
    ///
    /// `bindings` 只装 `face_*` 面骨：它们不参与自动权重（`nh-mesh/src/auto_rig.rs`
    /// 的 `面部骨不应参与自动权重` 断言），所以真正带面部顶点的是 `head`。捏脸里
    /// 要做「整头宽度 / 高度」这类骨相级调整，唯一有效通道就是驱动 `head`。
    ///
    /// 把它单独放一个字段而不是塞进 `bindings`，是为了保住三个既有不变式：
    /// ① `bone_names().len() == FACE_BONES.len()`；② `mapped_channels()` 只统计 ARKit
    /// 通道；③ 表情层 `apply()` / `mask()` 的子树语义（`head` 在面骨子树之外，
    /// 表情不得整头旋转）。
    pub anchor: Option<FaceBoneBinding>,
    /// 本资产上被剪除的面骨名（零覆盖：权重烘焙后一根顶点都没绑上）。
    ///
    /// `FACE_BONES` 是**跨资产的标准表**，`face_tongue_*` 这类骨在无口腔几何的资产上
    /// 永远绑不上顶点。留在骨架里只有坏处：GUI 面板多两项永远拖不动、导出 GLB 多两根
    /// 空骨、回执里"23 根面骨全命中"变成假象。安装后由
    /// [`crate::prune_dead_face_bones`] 填这里，`nh-io` 的注入/权重补丁按它跳过。
    ///
    /// 注意：这是**资产级**结果，不是把骨从 `FACE_BONES` 标准表里删掉 —— 有口腔几何的
    /// 资产仍应拿到完整的 23 根。
    pub pruned: Vec<String>,
    /// 本资产的 `face_*_l/r` 命名是否与项目约定**镜像**。
    ///
    /// 项目约定（男性基座、`face_bare` 标准表）里 `face_eye_l` 在头部 −X 侧；
    /// Tifa 原生骨架把 `_l` 摆在 +X 侧。命名镜像时，捏脸参数表里按「l 骨」写的
    /// 偏移会落到解剖学对侧，`eye_tilt` 这类左右反向的通道就会朝反方向转。
    /// 安装时按 `face_eye_l` 相对 head 的 x 符号判定，`apply_offsets` 据此交换 `_l/_r`。
    pub mirrored: bool,
}

/// 命名镜像时交换 `face_*_l` / `face_*_r` 后缀（其他名字原样返回）。
fn mirror_face_name(name: &str) -> String {
    if !name.starts_with("face_") {
        return name.to_string();
    }
    if let Some(stem) = name.strip_suffix("_l") {
        format!("{stem}_r")
    } else if let Some(stem) = name.strip_suffix("_r") {
        format!("{stem}_l")
    } else {
        name.to_string()
    }
}

fn make_binding(def: &FaceBoneDef, bone: BoneIndex, rest: Transform) -> FaceBoneBinding {
    use crate::channel::FaceChannel;
    FaceBoneBinding {
        name: def.name.to_string(),
        bone,
        channel: def.channel.and_then(FaceChannel::from_name),
        axis: def.axis,
        max_angle_rad: def.max_deg.to_radians(),
        invert: false,
        aux: def
            .aux
            .iter()
            .filter_map(|(name, axis, weight)| {
                FaceChannel::from_name(name).map(|channel| FaceChannelDrive {
                    channel,
                    axis: *axis,
                    weight: *weight,
                })
            })
            .collect(),
        rest,
    }
}

impl FaceRig {
    /// 空装置：给完全没有骨骼的静态网格用。
    ///
    /// `bindings` 为空，所以任何骨骼类参数（jaw/mouth/eye…）都不会驱动任何东西，
    /// 而 shape key（morph）那一半照旧由 `FaceState` 直接算——这在"先捏脸、后绑骨"
    /// 的流程里是必要的：静态资产也得能载入、能调参数、能出预览。
    pub fn empty() -> FaceRig {
        FaceRig {
            head: 0,
            face_root: 0,
            scale: 1.0,
            bindings: Vec::new(),
            anchor: None,
            pruned: Vec::new(),
            mirrored: false,
        }
    }

    /// 是否真的挂上了 `face_*` 子树（静态资产返回 false）。
    pub fn is_installed(&self) -> bool {
        !self.bindings.is_empty()
    }

    /// 原地给骨架挂上 `face_*` 子树。幂等：已存在的同名骨骼会跳过。
    pub fn install(skeleton: &mut Skeleton, head_name: &str, scale: f32) -> Result<FaceRig> {
        let head = skeleton.find(head_name).ok_or_else(|| {
            Error::Skeleton(format!("face rig: head bone `{head_name}` not found"))
        })?;
        let mut bindings = Vec::new();
        let mut face_root: Option<BoneIndex> = None;

        // 面部骨骼的 offset 一律按「模型空间」声明；父骨（尤其是 UE 导出的 head）可能带旋转，
        // 必须把世界方向偏移逆旋转回父骨局部空间，否则整张脸会跟着 head 的静止旋转歪掉。
        let head_world = skeleton.rest_global_of(head);
        let mut world_of: std::collections::HashMap<String, Transform> =
            std::collections::HashMap::new();
        world_of.insert(head_name.to_string(), head_world);
        world_of.insert("head".to_string(), head_world);

        for def in FACE_BONES {
            if let Some(existing) = skeleton.find(def.name) {
                if let Some(b) = skeleton.bone_by_name(def.name) {
                    let rest = b.rest_local;
                    if def.name == "face_root" {
                        face_root = Some(existing);
                    }
                    bindings.push(make_binding(def, existing, rest));
                }
                continue;
            }

            let parent = if def.parent == "head" || def.parent == head_name {
                head
            } else {
                skeleton.find(def.parent).ok_or_else(|| {
                    Error::Skeleton(format!(
                        "face rig: parent `{}` of `{}` not found",
                        def.parent, def.name
                    ))
                })?
            };
            let parent_world = *world_of.get(def.parent).unwrap_or(&head_world);
            let offset_world = def.offset * scale;
            let local_t = parent_world.rotation.inverse() * offset_world;
            let rest = Transform::from_translation(local_t);
            let bone = skeleton.add_bone(def.name, Some(parent), rest)?;
            world_of.insert(
                def.name.to_string(),
                Transform {
                    translation: parent_world.translation + offset_world,
                    rotation: parent_world.rotation,
                    scale: parent_world.scale,
                },
            );
            if def.name == "face_root" {
                face_root = Some(bone);
            }
            bindings.push(make_binding(def, bone, rest));
        }

        let face_root =
            face_root.ok_or_else(|| Error::Skeleton("face rig: face_root missing".into()))?;
        // 宿主骨绑定：rest 取 head 自己的局部静止变换，捏脸偏移按 `rest ∘ off` 叠加。
        let head_rest = skeleton
            .bone_by_name(head_name)
            .map(|b| b.rest_local)
            .unwrap_or(Transform::IDENTITY);
        let anchor = Some(FaceBoneBinding {
            name: head_name.to_string(),
            bone: head,
            channel: None,
            axis: Vec3::Y,
            max_angle_rad: 0.0,
            invert: false,
            aux: Vec::new(),
            rest: head_rest,
        });
        // 命名镜像判定：项目约定 `face_eye_l` 在 head 的 −X 侧；Tifa 原生骨架在 +X 侧。
        // 按相对 head 的 x 符号判，避免资产整体平移/缩放影响判定。
        let mirrored = match (skeleton.find("face_eye_l"), skeleton.find("face_eye_r")) {
            (Some(left), Some(right)) => {
                let left_x = skeleton.rest_global_of(left).translation.x - head_world.translation.x;
                let right_x =
                    skeleton.rest_global_of(right).translation.x - head_world.translation.x;
                left_x > right_x
            }
            _ => false,
        };
        Ok(FaceRig {
            head,
            face_root,
            scale,
            bindings,
            anchor,
            pruned: Vec::new(),
            mirrored,
        })
    }

    /// 在副本上安装，返回新骨架；原骨架保持不变（用于「标准资产 + 面部扩展」双份输出）。
    pub fn augment(base: &Skeleton, head_name: &str, scale: f32) -> Result<(Skeleton, FaceRig)> {
        let mut skel = base.clone();
        let rig = FaceRig::install(&mut skel, head_name, scale)?;
        Ok((skel, rig))
    }

    pub fn bone(&self, name: &str) -> Option<BoneIndex> {
        self.bindings
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name))
            .map(|b| b.bone)
    }

    pub fn binding(&self, name: &str) -> Option<&FaceBoneBinding> {
        self.bindings
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                // 宿主骨接受「安装时传进来的 head 名」和通用别名 `head` 两种写法：
                // 参数表统一写 `head`，而 UE 导出资产里的骨骼名可能是 `Head` / `Bip01 Head`。
                self.anchor.as_ref().filter(|a| {
                    a.name.eq_ignore_ascii_case(name) || name.eq_ignore_ascii_case("head")
                })
            })
    }

    pub fn bone_names(&self) -> Vec<&str> {
        self.bindings.iter().map(|b| b.name.as_str()).collect()
    }

    /// 已被骨骼实际驱动到的 ARKit 通道集合（去重、按索引排序）。
    pub fn mapped_channels(&self) -> Vec<crate::channel::FaceChannel> {
        let mut v: Vec<_> = self.bindings.iter().flat_map(|b| b.channels()).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// 尚未被任何骨骼驱动的通道（用于资产标定阶段定位缺口）。
    pub fn unmapped_channels(&self) -> Vec<crate::channel::FaceChannel> {
        use crate::channel::{FaceChannel, FACE_CHANNEL_COUNT};
        let mapped = self.mapped_channels();
        (0..FACE_CHANNEL_COUNT as u16)
            .map(FaceChannel)
            .filter(|c| !mapped.contains(c))
            .collect()
    }

    /// 微调某根骨骼的驱动轴 / 角度上限（不同美术资产朝向不同，需要按资产标定）。
    pub fn set_binding(&mut self, name: &str, axis: Vec3, max_deg: f32) -> Result<()> {
        let b = self
            .bindings
            .iter_mut()
            .find(|b| b.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| Error::Skeleton(format!("face rig: no binding `{name}`")))?;
        b.axis = axis.normalize_or_zero();
        b.max_angle_rad = max_deg.to_radians();
        Ok(())
    }

    /// 把 `FaceState` 的 52 条曲线写入姿态（局部旋转），不改其他骨骼。
    /// 主通道与附属通道的旋转按骨骼局部空间依次相乘。
    pub fn apply(&self, state: &FaceState, pose: &mut Pose) {
        for b in &self.bindings {
            let i = b.bone as usize;
            if i >= pose.locals.len() {
                continue;
            }
            let mut rot = b.rest.rotation;
            let mut touched = false;

            let sign = if b.invert { -1.0 } else { 1.0 };
            if let Some(ch) = b.channel {
                let v = state.get(ch);
                if v.abs() > 1e-6 && b.max_angle_rad.abs() > 1e-9 {
                    let q = Quat::from_axis_angle(
                        b.axis.normalize_or_zero(),
                        b.max_angle_rad * v * sign,
                    );
                    rot *= q;
                    touched = true;
                }
            }
            for d in &b.aux {
                let v = state.get(d.channel);
                if v.abs() < 1e-6 || b.max_angle_rad.abs() < 1e-9 {
                    continue;
                }
                let q = Quat::from_axis_angle(
                    d.axis.normalize_or_zero(),
                    b.max_angle_rad * d.weight * v * sign,
                );
                rot *= q;
                touched = true;
            }

            if touched {
                pose.locals[i] = Transform {
                    translation: b.rest.translation,
                    rotation: rot.normalize(),
                    scale: b.rest.scale,
                };
            }
        }
    }

    /// 叠加任意命名骨骼的偏移（捏脸 / 骨骼级调整用）。偏移作用于静止姿态之上。
    ///
    /// 命名镜像的资产（`self.mirrored`）会把 `face_*_l/r` 换边后再找绑定：捏脸参数表
    /// 是按项目约定（`_l` 在 −X）写的，Tifa 的 `_l` 在 +X，不换边 `eye_tilt` 这类
    /// 左右反相的通道就会朝反方向转、眼球与眼皮看起来各朝一边。
    pub fn apply_offsets(&self, offsets: &[(String, Transform)], pose: &mut Pose) {
        for (name, off) in offsets {
            let mirrored_name = if self.mirrored {
                mirror_face_name(name)
            } else {
                name.clone()
            };
            let Some(b) = self.binding(&mirrored_name) else {
                continue;
            };
            let i = b.bone as usize;
            if i >= pose.locals.len() {
                continue;
            }
            pose.locals[i] = b.rest.composed(off);
        }
    }

    /// 分层混合掩码：只有面部子树为 1，用于 `Pose::blend_layered`。
    pub fn mask(&self, skeleton: &Skeleton) -> Vec<f32> {
        skeleton.subtree_mask(self.face_root)
    }

    /// 一步到位：在 base 姿态上叠加表情，返回新姿态。
    pub fn layer_onto(&self, skeleton: &Skeleton, base: &Pose, state: &FaceState) -> Pose {
        let mut face = base.clone();
        self.apply(state, &mut face);
        let mask = self.mask(skeleton);
        Pose::blend_layered(base, &face, &mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::FaceChannel;
    use nh_core::Transform;

    fn base_skeleton() -> Skeleton {
        let mut s = Skeleton::new("SK_Mannequin");
        s.add_bone("root", None, Transform::IDENTITY).unwrap();
        s.add_bone(
            "head",
            Some(0),
            Transform::from_translation(Vec3::new(0.0, 1.6, 0.0)),
        )
        .unwrap();
        s.add_bone(
            "hand_r",
            Some(0),
            Transform::from_translation(Vec3::new(0.5, 1.2, 0.0)),
        )
        .unwrap();
        s
    }

    #[test]
    fn brow_offsets_match_preset_table() {
        // `FACE_BONES.offset` 是「相对父骨 `face_root` 的世界方向偏移」，而 `nh-skeleton` 的
        // 预设表存的是父骨局部平移（`R_head_world⁻¹` 转过一道）。两张表必须描述同一组世界坐标，
        // 否则注入路径（新建面骨）与预设骨架会分叉。
        let skeleton = nh_skeleton::mannequin_91();
        let face_root = skeleton
            .rest_global_of(skeleton.find("face_root").unwrap())
            .translation;
        for (name, x) in [("face_brow_l", -0.0350f32), ("face_brow_r", 0.0350f32)] {
            let def = FACE_BONES
                .iter()
                .find(|d| d.name == name)
                .unwrap_or_else(|| panic!("FACE_BONES 缺 {name}"));
            let idx = skeleton
                .find(name)
                .unwrap_or_else(|| panic!("预设骨架缺 {name}"));
            let world = skeleton.rest_global_of(idx).translation;
            let delta = world - face_root;
            assert!(
                (delta - def.offset).length() < 1e-5,
                "{name}: 预设世界 {world:?} 与 FACE_BONES.offset {:?} 不一致（父骨 {face_root:?}）",
                def.offset
            );
            // 基准资产（assets/default_male_mote3_facefix.glb，2026-11-13 版本）实测值，两侧同守。
            assert!(
                (world.x - x).abs() < 1e-5
                    && (world.y - 1.7070).abs() < 1e-5
                    && (world.z - 0.0775).abs() < 1e-5,
                "{name} 世界坐标 {world:?} 与基准资产不一致"
            );
        }
    }

    #[test]
    fn installs_face_subtree_under_head() {
        let mut s = base_skeleton();
        let rig = FaceRig::install(&mut s, "head", 1.0).unwrap();
        assert_eq!(s.len(), 3 + FACE_BONES.len());
        for def in FACE_BONES {
            let idx = s.find(def.name).unwrap();
            assert!(s.is_in_subtree(rig.face_root, idx));
        }
        // 原有骨骼索引不变（UE 重定向依赖这个不变式）
        assert_eq!(s.find("hand_r"), Some(2));
    }

    #[test]
    fn install_is_idempotent() {
        let mut s = base_skeleton();
        FaceRig::install(&mut s, "head", 1.0).unwrap();
        let n = s.len();
        FaceRig::install(&mut s, "head", 1.0).unwrap();
        assert_eq!(s.len(), n);
    }

    #[test]
    fn covers_all_arkit_channels() {
        let mut s = base_skeleton();
        let rig = FaceRig::install(&mut s, "head", 1.0).unwrap();
        let missing: Vec<&str> = rig
            .unmapped_channels()
            .into_iter()
            .map(|c| c.name())
            .collect();
        assert!(missing.is_empty(), "未映射通道: {missing:?}");
        assert_eq!(
            rig.mapped_channels().len(),
            crate::channel::FACE_CHANNEL_COUNT
        );
    }

    #[test]
    fn jaw_open_rotates_jaw_bone() {
        let mut s = base_skeleton();
        let rig = FaceRig::install(&mut s, "head", 1.0).unwrap();
        let mut pose = Pose::rest(&s);
        let mut state = FaceState::neutral();
        state.set(FaceChannel::from_name("jawOpen").unwrap(), 1.0);
        rig.apply(&state, &mut pose);
        let idx = rig.bone("face_jaw").unwrap() as usize;
        assert!(pose.locals[idx].rotation.to_axis_angle().1 > 0.3);
    }

    #[test]
    fn aux_channel_drives_same_bone() {
        let mut s = base_skeleton();
        let rig = FaceRig::install(&mut s, "head", 1.0).unwrap();
        let mut pose = Pose::rest(&s);
        let mut state = FaceState::neutral();
        state.set(FaceChannel::from_name("mouthFrownLeft").unwrap(), 1.0);
        rig.apply(&state, &mut pose);
        let idx = rig.bone("face_lip_corner_l").unwrap() as usize;
        // 皱眉与微笑共骨反向，旋转角应为负向
        let (axis, angle) = pose.locals[idx].rotation.to_axis_angle();
        assert!(angle > 0.1);
        assert!(axis.dot(Vec3::X) < 0.0);
    }

    #[test]
    fn mask_excludes_body_bones() {
        let mut s = base_skeleton();
        let rig = FaceRig::install(&mut s, "head", 1.0).unwrap();
        let mask = rig.mask(&s);
        assert_eq!(mask[rig.face_root as usize], 1.0);
        assert_eq!(mask[s.find("hand_r").unwrap() as usize], 0.0);
        assert_eq!(mask[rig.head as usize], 0.0);
    }

    #[test]
    fn bone_roles_cover_every_face_bone_exactly_once() {
        assert_eq!(
            FACE_BONE_ROLES.len(),
            FACE_BONES.len(),
            "角色表与 FACE_BONES 数量不一致"
        );
        for def in FACE_BONES {
            let hits = FACE_BONE_ROLES
                .iter()
                .filter(|(n, _)| n.eq_ignore_ascii_case(def.name))
                .count();
            assert_eq!(hits, 1, "`{}` 在角色表里出现 {hits} 次", def.name);
        }
        for (name, _) in FACE_BONE_ROLES {
            assert!(
                FACE_BONES.iter().any(|d| d.name.eq_ignore_ascii_case(name)),
                "角色表里的 `{name}` 不在 FACE_BONES 中"
            );
        }
    }

    #[test]
    fn mirrored_naming_swaps_face_side_offsets() {
        // 项目约定：face_eye_l 在 head 的 −X 侧。这里造一个「Tifa 式」镜像骨架：
        // _l 在 +X、_r 在 −X，安装后 mirrored 应为 true，且给 _l 的偏移应落到 _r 骨上。
        let mut skeleton = Skeleton::new("SK_Mirror");
        skeleton
            .add_bone("root", None, Transform::IDENTITY)
            .unwrap();
        skeleton
            .add_bone(
                "head",
                Some(0),
                Transform::from_translation(Vec3::new(0.0, 1.6, 0.0)),
            )
            .unwrap();
        skeleton
            .add_bone(
                "face_eye_l",
                Some(1),
                Transform::from_translation(Vec3::new(0.033, 0.0, 0.1)),
            )
            .unwrap();
        skeleton
            .add_bone(
                "face_eye_r",
                Some(1),
                Transform::from_translation(Vec3::new(-0.033, 0.0, 0.1)),
            )
            .unwrap();
        let rig = FaceRig::install(&mut skeleton, "head", 1.0).expect("install");
        assert!(rig.mirrored, "l 在 +X 侧应判为镜像命名");
        let eye_l = skeleton.find("face_eye_l").expect("l");
        let eye_r = skeleton.find("face_eye_r").expect("r");
        let mut pose = Pose::rest(&skeleton);
        let offset = Transform::from_translation(Vec3::new(0.0, 0.01, 0.0));
        rig.apply_offsets(&[("face_eye_l".to_string(), offset)], &mut pose);
        assert_eq!(
            pose.locals[eye_r as usize].translation,
            skeleton.bones()[eye_r as usize].rest_local.translation + Vec3::new(0.0, 0.01, 0.0),
            "镜像命名下给 _l 的偏移必须落到 _r 骨"
        );
        assert_eq!(
            pose.locals[eye_l as usize].translation,
            skeleton.bones()[eye_l as usize].rest_local.translation,
            "同名 _l 骨不应被改"
        );
    }

    #[test]
    fn role_census_matches_design_doc() {
        let count = |role: BoneRole| FACE_BONE_ROLES.iter().filter(|(_, r)| *r == role).count();
        // docs/p3-face-bone-design.md §3.4 的汇总表，数字必须对得上。
        assert_eq!(count(BoneRole::Anchor), 1, "锚点应为 1 根（face_root）");
        assert_eq!(count(BoneRole::Expression), 7, "真骨应为 7 根");
        assert_eq!(count(BoneRole::Carrier), 13, "载体骨应为 13 根");
        assert_eq!(count(BoneRole::Customize), 2, "捏脸骨应为 2 根（耳）");
    }

    #[test]
    fn expression_bones_are_actually_drivable() {
        for def in FACE_BONES {
            if def.role() != BoneRole::Expression {
                continue;
            }
            assert!(
                def.channel.is_some(),
                "真骨 `{}` 必须有主驱动通道，否则承诺的骨驱动表情是空的",
                def.name
            );
            // G2 闸门：转角低于 10° 在头部特写下不可辨，不该冒称真骨。
            assert!(
                def.max_deg >= 10.0,
                "真骨 `{}` 转角上限 {}° 低于 G2 阈值 10°",
                def.name,
                def.max_deg
            );
        }
    }

    #[test]
    fn anchor_and_customize_bones_drive_no_expression_channel() {
        for def in FACE_BONES {
            if !matches!(def.role(), BoneRole::Anchor | BoneRole::Customize) {
                continue;
            }
            assert!(
                def.channel.is_none(),
                "`{}` 角色为 {:?}，不该挂表情主通道",
                def.name,
                def.role()
            );
            assert!(
                def.aux.is_empty(),
                "`{}` 角色为 {:?}，不该挂 aux 通道",
                def.name,
                def.role()
            );
        }
    }
}
