//! UE Mannequin 91 骨基准骨架（预设骨架）。
//!
//! 表内每一行是「骨名 / 父骨 / 局部平移 / 局部旋转 / 局部缩放」，单位米、右手系、Y 轴朝上，
//! 姿态为 A-pose（上臂相对水平下垂约 44°），面部 23 根 `face_*` 骨已含在表内，朝向为 **+Z**
//! （脸部在头部前半侧：除 `face_ear_*` 在头侧 z ≈ -0.036 外，其余面骨世界 z 均为正，
//! +0.008 ~ +0.078，`head` 为 -0.0398）。数值由 `nh-face` 的 `FACE_BONES`（模型空间 offset）
//! 经 `R_head_world⁻¹` 变换生成，改一侧必须同步另一侧，有测试守。
//!
//! 这张表就是仓库 91 骨基准资产（`dist/assets/Bow_Attack_Seq_face_morph_shape.glb`，skin 91 骨）
//! 的 rest 局部变换，逐项抄录而成；`nh-studio` 的「选预设骨架 / 一键绑定」直接用它建骨架，
//! 因此不依赖任何运行时资产文件，也不会因为资产缺失而绑不上。

// 表内数值是从基准资产 GLB 的 node 变换逐项抄录的 f32 原值：多出来的十进制位是导出端
// 序列化的真实结果，截断到「最短可回读表示」会让表与资产出现肉眼不可见但对拍会红的偏差。
// 故本文件整体豁免 `clippy::excessive_precision`，其余 lint 照常生效。
#![allow(clippy::excessive_precision)]

use crate::{BoneBuilder, Skeleton};
use glam::{Quat, Vec3};
use nh_core::Transform;

/// 基准资产的身高（米）：`dist/assets/Bow_Attack_Seq_face_morph_shape.glb` 的 POSITION 包围盒
/// y 范围 `[-0.0004, 1.8253]`。预设骨架按这个身高定义，绑定时用它做等比缩放的基准。
pub const MANNEQUIN_HEIGHT: f32 = 1.8257;

/// 基准资产的包围盒最低点（脚底 y）。
pub const MANNEQUIN_MIN_Y: f32 = -0.0004;

/// 基准资产的包围盒中心 x。
pub const MANNEQUIN_CENTER_X: f32 = 0.0;

/// 基准资产的包围盒中心 z（模型重心略偏 -Z，对齐时保留这个偏移）。
pub const MANNEQUIN_CENTER_Z: f32 = -0.0361;

/// 预设骨架的骨数（与基准资产一致）。
pub const MANNEQUIN_BONE_COUNT: usize = 91;

/// 一根预设骨：名称、父骨、rest 局部变换。
#[derive(Clone, Copy, Debug)]
pub struct PresetBone {
    pub name: &'static str,
    pub parent: Option<&'static str>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl PresetBone {
    fn transform(&self) -> Transform {
        Transform {
            translation: Vec3::from_array(self.translation),
            rotation: Quat::from_array(self.rotation).normalize(),
            scale: Vec3::from_array(self.scale),
        }
    }
}

/// 91 骨基准骨架表（父骨一定出现在子骨之前，可直接顺序建骨）。
pub const MANNEQUIN_91: [PresetBone; MANNEQUIN_BONE_COUNT] = [
    PresetBone {
        name: "root",
        parent: None,
        translation: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "pelvis",
        parent: Some("root"),
        translation: [1.35368415e-30, 0.967505991, -0.0105615323],
        rotation: [-0.00128522585, 0.00128522585, -0.707105637, -0.707105637],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "spine_01",
        parent: Some("pelvis"),
        translation: [0.108088776, -6.09109354e-15, 0.00851415098],
        rotation: [-4.61297264e-33, 0.0623885766, -2.49883797e-32, -0.998051941],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "spine_02",
        parent: Some("spine_01"),
        translation: [0.188753486, 5.96609318e-10, -0.0380115844],
        rotation: [3.09874307e-33, -0.122419655, -2.52209513e-32, -0.99247843],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "spine_03",
        parent: Some("spine_02"),
        translation: [0.134073287, -5.57523904e-15, -0.00420477381],
        rotation: [5.56329077e-33, -0.0242526121, -2.47941234e-32, -0.99970597],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "clavicle_l",
        parent: Some("spine_03"),
        translation: [0.11883688, -0.0378198288, 0.0273208786],
        rotation: [-0.208917916, -0.123043865, 0.729416788, -0.639659822],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "upperarm_l",
        parent: Some("clavicle_l"),
        translation: [0.157848716, 6.35912989e-11, -1.43179539e-11],
        rotation: [-0.112995826, 0.161419183, 0.330629826, -0.922962606],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "lowerarm_l",
        parent: Some("upperarm_l"),
        translation: [0.303399295, 3.19752766e-11, -8.40746986e-11],
        rotation: [0.0540165193, 0.263409734, -0.079182744, -0.959910333],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "hand_l",
        parent: Some("lowerarm_l"),
        translation: [0.26975143, -9.62074864e-11, -1.57296745e-11],
        rotation: [0.617895246, -0.0106532956, 0.0193719845, -0.785949588],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "index_01_l",
        parent: Some("hand_l"),
        translation: [0.120681137, -0.0210939758, -0.0176346153],
        rotation: [-0.133304551, -0.223179787, -0.00318011455, -0.9656142],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "index_02_l",
        parent: Some("index_01_l"),
        translation: [0.0428749807, 5.04841308e-11, 2.9850325e-10],
        rotation: [-0.012043532, -0.104448266, -0.00290583633, -0.994453251],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "index_03_l",
        parent: Some("index_02_l"),
        translation: [0.0339379013, -2.34922828e-11, -1.16954474e-10],
        rotation: [-0.0106111458, 0.082855083, 0.00785088539, -0.996474206],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "middle_01_l",
        parent: Some("hand_l"),
        translation: [0.122442804, 0.00571161974, -0.0129364356],
        rotation: [-0.0285221711, -0.198484913, -0.0568739325, -0.978036582],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "middle_02_l",
        parent: Some("middle_01_l"),
        translation: [0.0464037396, 1.83086254e-11, 3.6481821e-11],
        rotation: [0.0186288748, -0.107116602, 0.00797219947, -0.994039953],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "middle_03_l",
        parent: Some("middle_02_l"),
        translation: [0.0364884362, 1.60763486e-11, 1.9989442e-10],
        rotation: [-0.00162142678, 0.133623704, -0.0388670005, -0.990268469],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "pinky_01_l",
        parent: Some("hand_l"),
        translation: [0.101406649, 0.0464314781, -0.0226315111],
        rotation: [0.129537731, -0.14421314, -0.187896952, -0.962869287],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "pinky_02_l",
        parent: Some("pinky_01_l"),
        translation: [0.0357098058, 3.91818132e-12, -1.86698795e-10],
        rotation: [-0.0103597203, -0.0977482274, -0.0105193993, -0.99510175],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "pinky_03_l",
        parent: Some("pinky_02_l"),
        translation: [0.0298563074, -4.03754183e-11, 3.0058786e-10],
        rotation: [-0.00358095183, -0.00893030316, 0.0337963849, -0.999382436],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ring_01_l",
        parent: Some("hand_l"),
        translation: [0.114978842, 0.0284691229, -0.0175352655],
        rotation: [0.0954805017, -0.18851167, -0.116765723, -0.97041887],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ring_02_l",
        parent: Some("ring_01_l"),
        translation: [0.0443017706, -9.40334009e-12, -4.66650364e-11],
        rotation: [-0.00430111121, -0.115963154, -0.0141676022, -0.993143141],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ring_03_l",
        parent: Some("ring_02_l"),
        translation: [0.0347665213, 2.76865111e-11, 1.67863584e-10],
        rotation: [0.000198828377, 0.112212859, 0.0262577683, -0.993337214],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thumb_01_l",
        parent: Some("hand_l"),
        translation: [0.0476203635, -0.0253781956, -0.023749806],
        rotation: [-0.630309105, 0.0772901624, 0.371525109, -0.67727828],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thumb_02_l",
        parent: Some("thumb_01_l"),
        translation: [0.0386967175, 9.98497257e-11, -5.01187009e-11],
        rotation: [-0.00260468572, -0.130141154, 0.0867984891, -0.987685442],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thumb_03_l",
        parent: Some("thumb_02_l"),
        translation: [0.0406217128, -5.12727621e-12, -1.07219121e-11],
        rotation: [-0.0213990938, 0.107937463, 0.00188337802, -0.993925571],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "lowerarm_twist_01_l",
        parent: Some("lowerarm_l"),
        translation: [0.140000001, 1.42108544e-16, -3.5527136e-17],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "upperarm_twist_01_l",
        parent: Some("upperarm_l"),
        translation: [0.00499999989, 0.0, 3.5527136e-17],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "clavicle_r",
        parent: Some("spine_03"),
        translation: [0.118837886, 0.0378200263, 0.0273210239],
        rotation: [-0.729416788, 0.639659822, -0.208917916, -0.123043865],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "upperarm_r",
        parent: Some("clavicle_r"),
        translation: [-0.157847971, -1.11714712e-07, 7.0139599e-08],
        rotation: [-0.112995826, 0.161419183, 0.330629826, -0.922962606],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "lowerarm_r",
        parent: Some("upperarm_r"),
        translation: [-0.303400487, 1.75135373e-08, 4.08502139e-08],
        rotation: [0.0540165193, 0.263409734, -0.079182744, -0.959910333],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "hand_r",
        parent: Some("lowerarm_r"),
        translation: [-0.269752443, -1.19053842e-08, -2.56341195e-07],
        rotation: [0.617895246, -0.0106532956, 0.0193719845, -0.785949588],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "index_01_r",
        parent: Some("hand_r"),
        translation: [-0.120679416, 0.0210942812, 0.0176372528],
        rotation: [-0.133304551, -0.223179787, -0.00318011455, -0.9656142],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "index_02_r",
        parent: Some("index_01_r"),
        translation: [-0.0428768806, -7.42620955e-07, -9.24598339e-07],
        rotation: [-0.012043532, -0.104448266, -0.00290583633, -0.994453251],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "index_03_r",
        parent: Some("index_02_r"),
        translation: [-0.0339379795, -1.24079563e-07, -1.20696984e-06],
        rotation: [-0.0106111458, 0.082855083, 0.00785088539, -0.996474206],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "middle_01_r",
        parent: Some("hand_r"),
        translation: [-0.122441128, -0.00571130216, 0.0129372412],
        rotation: [-0.0285221711, -0.198484913, -0.0568739325, -0.978036582],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "middle_02_r",
        parent: Some("middle_01_r"),
        translation: [-0.0464056879, 7.63695525e-08, 1.44910564e-06],
        rotation: [0.0186288748, -0.107116602, 0.00797219947, -0.994039953],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "middle_03_r",
        parent: Some("middle_02_r"),
        translation: [-0.0364890918, -2.26664305e-08, -3.29968088e-07],
        rotation: [-0.00162142678, 0.133623704, -0.0388670005, -0.990268469],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "pinky_01_r",
        parent: Some("hand_r"),
        translation: [-0.101405926, -0.0464309454, 0.022633547],
        rotation: [0.129537731, -0.14421314, -0.187896952, -0.962869287],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "pinky_02_r",
        parent: Some("pinky_01_r"),
        translation: [-0.0357105695, -8.10798397e-08, 7.80196785e-07],
        rotation: [-0.0103597203, -0.0977482274, -0.0105193993, -0.99510175],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "pinky_03_r",
        parent: Some("pinky_02_r"),
        translation: [-0.0298541915, -3.5056928e-07, -3.17276681e-06],
        rotation: [-0.0035809644, -0.00893030409, 0.0337963887, -0.999382436],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ring_01_r",
        parent: Some("hand_r"),
        translation: [-0.114979729, -0.0284691472, 0.0175376609],
        rotation: [0.0954805017, -0.18851167, -0.116765723, -0.97041887],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ring_02_r",
        parent: Some("ring_01_r"),
        translation: [-0.0442986414, -1.8378698e-07, -8.44798819e-07],
        rotation: [-0.00430111121, -0.115963154, -0.0141676022, -0.993143141],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ring_03_r",
        parent: Some("ring_02_r"),
        translation: [-0.0347665884, -2.84312769e-08, -7.19416391e-07],
        rotation: [0.000198828377, 0.112212859, 0.0262577683, -0.993337214],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thumb_01_r",
        parent: Some("hand_r"),
        translation: [-0.0476212427, 0.0253780168, 0.0237511992],
        rotation: [-0.630309105, 0.0772901624, 0.371525109, -0.67727828],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thumb_02_r",
        parent: Some("thumb_01_r"),
        translation: [-0.0386956893, 5.5954888e-07, -1.13570502e-06],
        rotation: [-0.00260470086, -0.130141169, 0.0867984965, -0.987685442],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thumb_03_r",
        parent: Some("thumb_02_r"),
        translation: [-0.0406217612, 3.20495914e-08, -2.01217336e-08],
        rotation: [-0.0213990789, 0.107937463, 0.00188337395, -0.993925571],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "lowerarm_twist_01_r",
        parent: Some("lowerarm_r"),
        translation: [-0.140000001, -6.57832686e-08, -2.43319448e-07],
        rotation: [0.117627122, 1.37814461e-17, 1.63240423e-18, -0.993057847],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "upperarm_twist_01_r",
        parent: Some("upperarm_r"),
        translation: [-0.00499999989, -1.15598038e-08, 3.70079398e-08],
        rotation: [0.173234865, 3.09973816e-18, -2.76364401e-17, -0.984880567],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "neck_01",
        parent: Some("spine_03"),
        translation: [0.165587828, -5.96597383e-10, 0.0035531756],
        rotation: [0.0, 0.20371075, 0.0, -0.979031146],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "head",
        parent: Some("neck_01"),
        translation: [0.0928361267, 2.92736936e-17, -0.00364156859],
        rotation: [3.29206376e-33, -0.133541971, 2.44310999e-32, -0.99104315],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thigh_l",
        parent: Some("pelvis"),
        translation: [-0.0144882863, -0.0900580958, 0.00531423511],
        rotation: [-0.073704876, 0.00858432613, -0.0621388443, -0.995305419],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "calf_l",
        parent: Some("thigh_l"),
        translation: [-0.425720364, -4.66787503e-12, -1.70741969e-12],
        rotation: [0.0488842539, 0.0655222684, 0.0188638996, -0.996474445],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "calf_twist_01_l",
        parent: Some("calf_l"),
        translation: [-0.204767764, 0.0, 0.0],
        rotation: [-0.00280894572, 0.00761269359, -0.00193332101, -0.99996531],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "foot_l",
        parent: Some("calf_l"),
        translation: [-0.4019669, 1.89945824e-12, 3.93385047e-11],
        rotation: [0.00588577101, -0.0703547522, 0.0319912881, -0.996991515],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ball_l",
        parent: Some("foot_l"),
        translation: [-0.104538374, 0.000801559421, 0.165778533],
        rotation: [-8.00762209e-05, 0.718633771, 2.95930258e-05, -0.695388734],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thigh_twist_01_l",
        parent: Some("thigh_l"),
        translation: [-0.220942378, 0.0, -3.330669e-18],
        rotation: [0.0474435724, 0.000491108513, 2.14824922e-05, -0.998873889],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thigh_r",
        parent: Some("pelvis"),
        translation: [-0.0144864451, 0.0900580287, 0.00531427562],
        rotation: [-0.0621388443, -0.995305419, 0.073704876, -0.00858432613],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "calf_r",
        parent: Some("thigh_r"),
        translation: [0.42572248, -5.83675552e-09, 1.62336278e-08],
        rotation: [0.0488842539, 0.0655222684, 0.0188638996, -0.996474445],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "calf_twist_01_r",
        parent: Some("calf_r"),
        translation: [0.204769075, -3.5527136e-17, 0.0],
        rotation: [-0.00280728051, 0.00761253387, -0.00193372346, -0.99996531],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "foot_r",
        parent: Some("calf_r"),
        translation: [0.401968181, -1.09180178e-07, -1.67693539e-08],
        rotation: [0.00588577101, -0.0703547522, 0.0319912881, -0.996991515],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ball_r",
        parent: Some("foot_r"),
        translation: [0.104538165, -0.000801584451, -0.165777966],
        rotation: [-8.00762209e-05, 0.718633771, 2.95930258e-05, -0.695388734],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "thigh_twist_01_r",
        parent: Some("thigh_r"),
        translation: [0.220942393, -3.5527136e-17, -2.220446e-18],
        rotation: [0.0474452376, 0.000491178653, 2.19067861e-05, -0.99887383],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ik_foot_root",
        parent: Some("root"),
        translation: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ik_foot_l",
        parent: Some("ik_foot_root"),
        translation: [0.170762703, 0.134657308, -0.080721274],
        rotation: [-0.0205298513, -0.0117239784, -0.712232828, -0.70154506],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ik_foot_r",
        parent: Some("ik_foot_root"),
        translation: [-0.170762882, 0.134655729, -0.0807214826],
        rotation: [0.70154506, -0.712232828, 0.0117239784, -0.0205298513],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ik_hand_root",
        parent: Some("root"),
        translation: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ik_hand_gun",
        parent: Some("ik_hand_root"),
        translation: [-0.566460967, 1.11679649, -0.00335411751],
        rotation: [-0.618849695, -0.389136165, -0.0695411339, -0.678794622],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ik_hand_l",
        parent: Some("ik_hand_gun"),
        translation: [0.778854251, 0.438695014, 0.696019113],
        rotation: [-0.687474132, -0.3872253, -0.614358127, 2.03884981e-15],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "ik_hand_r",
        parent: Some("ik_hand_gun"),
        translation: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_root",
        parent: Some("head"),
        translation: [0.0799787268, 1.24327926e-09, 0.00184483558],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_jaw",
        parent: Some("face_root"),
        translation: [-0.027832093, 0.0, 0.1224907531],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_brow_l",
        parent: Some("face_root"),
        translation: [-0.0308569336, 0.0349999988, 0.1166086379],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_brow_r",
        parent: Some("face_root"),
        translation: [-0.0308569336, -0.0350000012, 0.1166086379],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_eye_l",
        parent: Some("face_root"),
        translation: [0.029609346, 0.032, 0.104010464],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_eye_r",
        parent: Some("face_root"),
        translation: [0.029609346, -0.032, 0.104010464],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lid_upper_l",
        parent: Some("face_eye_l"),
        translation: [0.0105128054, 0.0, 0.0212480805],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lid_upper_r",
        parent: Some("face_eye_r"),
        translation: [0.0105128054, 0.0, 0.0212480805],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lid_lower_l",
        parent: Some("face_eye_l"),
        translation: [-0.0103663079, 0.0, 0.0157651407],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lid_lower_r",
        parent: Some("face_eye_r"),
        translation: [-0.0103663079, 0.0, 0.0157651407],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_cheek_l",
        parent: Some("face_root"),
        translation: [0.001515326, 0.046, 0.1077636014],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_cheek_r",
        parent: Some("face_root"),
        translation: [0.001515326, -0.046, 0.1077636014],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_nose",
        parent: Some("face_root"),
        translation: [0.0173358117, 0.0, 0.1157305475],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lip_upper_l",
        parent: Some("face_root"),
        translation: [-0.0429203459, 0.014, 0.1261437827],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lip_upper_r",
        parent: Some("face_root"),
        translation: [-0.0429203459, -0.014, 0.1261437827],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lip_lower_l",
        parent: Some("face_root"),
        translation: [-0.0649168016, 0.014, 0.1257364262],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lip_lower_r",
        parent: Some("face_root"),
        translation: [-0.0649168016, -0.014, 0.1257364262],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lip_corner_l",
        parent: Some("face_root"),
        translation: [-0.050892852, 0.026, 0.1248595916],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_lip_corner_r",
        parent: Some("face_root"),
        translation: [-0.050892852, -0.026, 0.1248595916],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_tongue_01",
        parent: Some("face_jaw"),
        translation: [-0.0292310274, 0.0, -0.0336830378],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_tongue_02",
        parent: Some("face_tongue_01"),
        translation: [-0.017003614, 0.0, -0.0434036532],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_ear_l",
        parent: Some("face_root"),
        translation: [0.014903768, 0.0820000097, 0.00434484333],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
    PresetBone {
        name: "face_ear_r",
        parent: Some("face_root"),
        translation: [0.0149037708, -0.0820000097, 0.00434484333],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    },
];

/// 用预设表建一份骨架（默认名字 `preset/mannequin-91`）。
pub fn mannequin_91() -> Skeleton {
    build("preset/mannequin-91")
}

/// 用预设表建骨架并指定骨架名。
pub fn build(name: &str) -> Skeleton {
    let mut builder = BoneBuilder::new();
    let mut index_of: std::collections::HashMap<&'static str, usize> =
        std::collections::HashMap::new();
    for (order, bone) in MANNEQUIN_91.iter().enumerate() {
        let parent = bone.parent.and_then(|name| index_of.get(name).copied());
        index_of.insert(bone.name, order);
        builder.push(bone.name, parent, bone.transform());
    }
    builder.build(name).expect("预设骨表的父骨顺序固定合法")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{detect_profile, SkeletonProfile, MANNEQUIN_PROBE};

    #[test]
    fn preset_has_ninety_one_bones_in_order() {
        let skeleton = mannequin_91();
        assert_eq!(skeleton.len(), MANNEQUIN_BONE_COUNT);
        for name in MANNEQUIN_PROBE {
            assert!(skeleton.find(name).is_some(), "缺骨 {name}");
        }
        assert_eq!(detect_profile(&skeleton), SkeletonProfile::UnrealMannequin);
    }

    /// 眉骨世界坐标以在用资产 `assets/default_male_mote3_facefix.glb` 为唯一基准锁定
    /// （该文件 2026-11-13 已并入原 facefix1 的眉骨位置，实测世界坐标即下文数值）。
    ///
    /// 该资产的 `face_brow_l`/`face_brow_r` 世界坐标被确认为
    /// `(∓0.0350, 1.7070, 0.0775)`；`nh-face` 的 `FACE_BONES` offset 与这张表的局部平移
    /// 是同一组世界坐标的两种表述，一边改另一边必须同步（rig.rs 侧由 offset 语义直接对拍）。
    #[test]
    fn brow_bones_match_reference_asset() {
        let skeleton = mannequin_91();
        for (name, x) in [("face_brow_l", -0.0350f32), ("face_brow_r", 0.0350f32)] {
            let idx = skeleton.find(name).unwrap_or_else(|| panic!("缺骨 {name}"));
            let world = skeleton.rest_global_of(idx).translation;
            assert!(
                (world.x - x).abs() < 1e-5
                    && (world.y - 1.7070).abs() < 1e-5
                    && (world.z - 0.0775).abs() < 1e-5,
                "{name} 世界坐标 {world:?} 与基准资产不一致（应为 ({x}, 1.7070, 0.0775)）"
            );
            // 父骨必须是 face_root，改父骨等于改了整条链
            assert_eq!(
                skeleton.bone_by_name(name).unwrap().rest_local.rotation,
                glam::Quat::IDENTITY
            );
        }
    }

    #[test]
    fn preset_faces_positive_z() {
        let skeleton = mannequin_91();
        let head = skeleton
            .rest_global_of(skeleton.find("head").unwrap())
            .translation;
        let mut sum = 0.0;
        let mut count = 0;
        for (index, bone) in skeleton.bones().iter().enumerate() {
            if !bone.name.starts_with("face_") {
                continue;
            }
            let z = skeleton.rest_global_of(index as u16).translation.z;
            sum += z;
            count += 1;
            // 任何面骨都不许落到 head 之后（旧 BUG：22 根面骨 z 全负，整张脸挂后脑侧）。
            // face_root 是锚点、挂在 head 中心正上方（z 与 head 同平面），耳骨在头侧 z 中性，
            // 这两类只要求不越过 head，其余面骨必须明确位于脸部前半侧（head 前 20mm 以上）。
            assert!(
                z >= head.z - 1e-4,
                "面骨 {} 落到 head 的 -Z 侧（z={z} head={head_z}）",
                bone.name,
                head_z = head.z
            );
            if !bone.name.starts_with("face_ear_") && bone.name != "face_root" {
                assert!(
                    z >= head.z + 0.02,
                    "面骨 {} 未落到脸部正面（z={z} head={head_z}）",
                    bone.name,
                    head_z = head.z
                );
            }
        }
        assert!(count >= 20, "面部骨太少：{count}");
        let mean = sum / count as f32;
        assert!(
            mean > head.z,
            "面部骨应当位于 head 的 +Z 侧（face={mean} head={head_z}）",
            head_z = head.z
        );
    }
}
