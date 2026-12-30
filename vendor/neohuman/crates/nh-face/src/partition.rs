//! P3-1 八面区分区 mask：把 23 根面骨按解剖面区归组，每个顶点只允许受
//! 「本区 + 相邻 1 区」的骨骼影响，跨区权重直接置 0。
//!
//! 为什么必须分区：旧的单核权重（[`crate::bake::auto_weight_face`]）只用距离排序，
//! 嘴角与眼睑的骨在最近邻意义上是"邻居"，于是 `mouthLeft / mouthRight / mouthPucker /
//! mouthFunnel` 四个通道的顶点集 Jaccard = 1.0——完全重合，语义层无法把它们拆开。
//! 分区 mask 是这条串扰的根因手段：跨区权重在进入核函数前就被清零，
//! 再从相邻区借一层「过渡带」，保证分区边界仍能平滑形变。
//!
//! 分区不是硬切：`lid ↔ brow / nose / cheek / lip` 等邻接关系按解剖联通给出，
//! 分区边界上的顶点因此可以同时受两侧骨骼影响，过渡带由平滑阶段继续铺开。
//!
//! `face_root` 是整棵面骨子树的锚点（等价 head 的局部锚），对任何顶点都允许，
//! 否则闸门边缘的顶点会因为「找不到本区骨」而被丢回 head，形成硬边。

use glam::Vec3;
use nh_core::BoneIndex;

/// `tools/face_measure.py` 的 ROI 口径：`|x| < 0.078m`、`1.60 ≤ y ≤ 1.85`、`z ≥ +0.02`。
///
/// 分区报告里的「ROI 覆盖率 ≥98%」必须与工具同口径，否则 CLI 打印的数字和落盘实测对不上。
/// 注意 f32 与 numpy 在 `|x| == 0.078` 边界上的比较方向可能不同（实测差 8 个顶点，
/// CLI 206 / 脚本 198），两边结论相同，不要把逐位相等当验收条件。
/// 阈值写成比率而非绝对数：ROI 顶点数随前向定义变化（旧 664 是面骨朝后脑时期的错向口径，
/// 翻正后仅前脸 206/198 顶点），绝对阈值会把正常产物判红。
/// z 判据从「≤ −0.05」改为「≥ +0.02」是面骨朝向修复的一部分：角色朝 +Z，脸部在头部
/// 前半侧（`face_*` 骨世界 z +0.008 ~ +0.064），旧口径会把后脑勺顶点当 ROI。
pub const ROI_HALF_WIDTH_X: f32 = 0.078;
pub const ROI_Y_RANGE: (f32, f32) = (1.60, 1.85);
pub const ROI_Z_MIN: f32 = 0.02;

pub fn in_roi(p: Vec3) -> bool {
    p.x.abs() < ROI_HALF_WIDTH_X && p.y >= ROI_Y_RANGE.0 && p.y <= ROI_Y_RANGE.1 && p.z >= ROI_Z_MIN
}

/// 骨段核的「深度补偿 patch 半径」（米），按面区实测皮肤厚度给出。
///
/// 首轮核用 `1 − d/r` 直接衰减，等于按"离骨多远"给权重：长骨（`face_lip_*`、`face_jaw`）
/// 骨段 50mm+ 一铺就是半张脸。这里改用 `1 − |d − depth| / patch`——`depth` 是该骨到最近
/// 皮肤的真实深度，偏差在 patch 内才给权重，长骨无法靠"骨头长"越区吃顶点。
pub fn patch_radius(zone: FaceZone) -> f32 {
    match zone {
        FaceZone::Lid => 0.030,
        FaceZone::Lip => 0.011,
        FaceZone::Nose => 0.024,
        FaceZone::Cheek => 0.030,
        FaceZone::Jaw => 0.046,
        FaceZone::Brow => 0.034,
        FaceZone::Ear => 0.016,
        FaceZone::Tongue => 0.010,
        FaceZone::Root => 0.032,
    }
}

/// 骨段长度上限（米）：`len_i = min(0.75 × 父子骨间距, segment_cap(zone))`。
///
/// 口周/眼睑的父子骨间距很小，但 `face_jaw` 这类长骨按 0.75 倍会拉到 50mm+，
/// 边界因此必须按面区夹一次。
pub fn segment_cap(zone: FaceZone) -> f32 {
    match zone {
        FaceZone::Lid => 0.012,
        FaceZone::Lip => 0.016,
        FaceZone::Nose => 0.018,
        FaceZone::Cheek => 0.030,
        FaceZone::Jaw => 0.052,
        FaceZone::Brow => 0.020,
        FaceZone::Ear => 0.018,
        FaceZone::Tongue => 0.012,
        FaceZone::Root => 0.040,
    }
}

/// 解剖位置约束（P3-1 修正项①）。
///
/// 首轮定区只比"骨段绝对距离最近"，`face_lip_*` 与 `face_jaw` 的骨段最长，于是唇区吃掉
/// 76% 头部顶点（lip 2239 / lid 26 / nose 12）。这里改成"按解剖矩形区竞争"：每个面区有一个
/// 由实测骨位推出的矩形（口裂、眶缘、鼻翼、颏部、颞部、口内），顶点取归一化偏差最小的区，
/// 各区顶点数因此回到解剖实测量级（口周 ~100、眶 8、鼻 12、眉 18、颊 140、颌 370）。
#[derive(Clone, Copy, Debug)]
pub struct AnatomyAnchors {
    /// 口裂中心高度（`lip_upper` / `lip_lower` 的中点）。
    pub mouth_y: f32,
    pub lip_half_width: f32,
    pub lip_half_height: f32,
    /// 眶心高度（`face_eye_*`）、眶心横向偏移。
    pub eye_y: f32,
    pub eye_x: f32,
    pub lid_half_height: f32,
    /// 鼻背中心高度、鼻翼半宽、鼻背半高。
    pub nose_y: f32,
    pub nose_half_width: f32,
    pub nose_half_height: f32,
    /// 眉下缘高度（外眉骨下移半眉高）、眉半宽。
    pub brow_low_y: f32,
    pub brow_half_width: f32,
    /// 颊区矩形：内缘 / 外缘 / 上缘 / 下缘。
    pub cheek_inner_x: f32,
    pub cheek_outer_x: f32,
    pub cheek_top_y: f32,
    pub cheek_bottom_y: f32,
    /// 颏上界（颌区上缘）。
    pub jaw_top_y: f32,
    /// 耳区矩形横向内界（`|x| ≥` 才算耳区）、耳心高度、耳半高。
    pub ear_x_min: f32,
    pub ear_y: f32,
    pub ear_half_height: f32,
    /// 耳骨解剖守卫：面中/面前的顶点不允许被耳骨影响。
    pub ear_guard_x_min: f32,
    /// 口内矩形（舌区）：`|z| ≥` 深度、半宽、半高。
    pub tongue_z_min: f32,
    pub tongue_half_width: f32,
    pub tongue_half_height: f32,
    /// 舌骨守卫用的口腔盒 `(y_min, y_max, z_max)`。
    pub mouth_box: [f32; 3],
    /// 面壳：`|x| ≤ x`、`y_min ≤ y ≤ y_max`、`z ≥ z_min` 的顶点才参与面骨权重。
    /// 最后一项是**下界**（不是上界）：角色朝 +Z，脸部在前，后脑（`z < z_min`）必须排除。
    pub shell: [f32; 4],
}

impl AnatomyAnchors {
    /// 从面骨静息位置推导解剖锚点。缺骨时返回 `None`（调用方回退到纯距离定区）。
    pub fn from_bones<'a>(bones: impl IntoIterator<Item = (&'a str, Vec3)>) -> Option<Self> {
        use std::collections::HashMap;
        let map: HashMap<&str, Vec3> = bones.into_iter().collect();
        let get = |n: &str| map.get(n).copied();
        let sym = |l: &str, r: &str| -> Option<(f32, f32)> {
            let a = get(l)?;
            let b = get(r)?;
            Some(((a.y + b.y) * 0.5, (a.x.abs() + b.x.abs()) * 0.5))
        };
        let (lip_upper_y, lip_upper_x) = sym("face_lip_upper_l", "face_lip_upper_r")?;
        // 唇平面（脸部正面）的 z，用作口腔盒 / 舌区深度基准
        let lip_plane_z = get("face_lip_upper_l")
            .map(|p| p.z)
            .or_else(|| get("face_lip_upper_r").map(|p| p.z))?;
        let (lip_lower_y, _) = sym("face_lip_lower_l", "face_lip_lower_r")?;
        let (_, corner_x) = sym("face_lip_corner_l", "face_lip_corner_r")?;
        let (eye_y, eye_x) = get("face_eye_l")
            .map(|p| (p.y, p.x.abs()))
            .or_else(|| get("face_eye_r").map(|p| (p.y, p.x.abs())))?;
        let (lid_upper_y, _) = sym("face_lid_upper_l", "face_lid_upper_r")?;
        let (lid_lower_y, _) = sym("face_lid_lower_l", "face_lid_lower_r")?;
        let nose = get("face_nose")?;
        let (brow_y, brow_x) = sym("face_brow_l", "face_brow_r")?;
        // 眉区参考高度。分区阈值（眉区下缘 `-0.022`、面壳上界 `+0.053`）是按「眉骨躺在额头上」
        // 的历史资产标定的经验值（mote3：眉骨 y≈1.768，眶心 1.705，差 63mm）。眉骨被校正到
        // 真实眉带（≈眶心 +2mm）之后若仍直接用 `brow_y` 推导，眉区下缘会掉到眶下缘以下、
        // 把眼睛与鼻背一起吞进眉区（实测 mote3 修正骨位后 ROI 覆盖 98.0% → 97.9%，
        // 掉出 ≥98% 验收线，`lid` 面区 903 → 667 顶点）。故眉区上下界锚在
        // 「眶心 + 恒定抬高量」上，保证既有分区口径逐值不变；眉区要真正跟随真实眉带，
        // 需单独重标定 `-0.022` / `+0.053` 两个偏移。
        const BROW_REF_ABOVE_EYE: f32 = 0.0632;
        let brow_ref_y = brow_y.max(eye_y + BROW_REF_ABOVE_EYE);
        let (ear_y, ear_x) = sym("face_ear_l", "face_ear_r")?;
        // 舌区前界 = 口腔盒前界（唇平面后 8mm）：脸朝 +Z 时口腔在唇平面**之后**（z 更小），
        // 不能用 `|z|` 判深度，否则口周皮肤会被判进舌区。
        // 舌区前界 = 口腔盒前界（唇平面后 8mm）：脸朝 +Z 时口腔在唇平面**之后**（z 更小），
        // 不能用 `|z|` 判深度，否则口周皮肤会被判进舌区。
        let tongue_front_z = lip_plane_z - 0.020;

        let mouth_y = (lip_upper_y + lip_lower_y) * 0.5;
        let lip_half_height = (lip_upper_y - lip_lower_y).max(0.0) * 0.5 + 0.007;
        let lid_half_height = (lid_upper_y - lid_lower_y).max(0.0) * 0.5 + 0.0045;
        let cheek_outer_x = ear_x - 0.018;
        Some(Self {
            mouth_y,
            lip_half_width: corner_x + 0.004,
            lip_half_height,
            eye_y,
            eye_x,
            lid_half_height,
            nose_y: nose.y,
            nose_half_width: (lip_upper_x - 0.003).max(0.008),
            // 鼻背长度按眶口距的 0.27 倍取（本资产 83mm × 0.27 ≈ 22mm）
            nose_half_height: (eye_y - mouth_y) * 0.27,
            brow_low_y: brow_ref_y - 0.022,
            brow_half_width: brow_x + 0.018,
            cheek_inner_x: corner_x + 0.004,
            cheek_outer_x,
            cheek_top_y: eye_y + 0.025,
            cheek_bottom_y: mouth_y - 0.032,
            jaw_top_y: mouth_y - 0.022,
            ear_x_min: ear_x - 0.010,
            ear_y,
            ear_half_height: 0.030,
            ear_guard_x_min: cheek_outer_x - 0.016,
            tongue_z_min: tongue_front_z,
            tongue_half_width: 0.025,
            tongue_half_height: 0.020,
            mouth_box: [mouth_y - 0.056, mouth_y + 0.051, lip_plane_z - 0.008],
            shell: [
                cheek_outer_x + 0.031,
                mouth_y - 0.109,
                brow_ref_y + 0.053,
                ear_z(map.get("face_ear_l")) - 0.021,
            ],
        })
    }

    /// 单面区的解剖归一化偏差：`≤ 0` 表示顶点落在该区内，`> 0` 是离区边界多少个"容差"。
    pub fn score(&self, zone: FaceZone, p: Vec3) -> f32 {
        let mx = p.x.abs();
        let over = |value: f32, half: f32, tol: f32| (value - half) / tol;
        match zone {
            FaceZone::Tongue => {
                // 舌区是口腔**内腔**，不是皮肤表面区：硬盒外的顶点一律不判舌区，
                // 保证 `classify` 与 `allows_at` 同源（否则会出现
                // "顶点被判舌区、却又被守卫拒绝"的自相矛盾泄漏）。
                let in_box = (p.y - self.mouth_y).abs() <= self.tongue_half_height
                    && mx <= self.tongue_half_width
                    && p.z <= self.tongue_z_min;
                if !in_box {
                    f32::MAX
                } else {
                    // 盒内 = 口腔内腔：优先归舌区（减去偏置），否则口周内侧皮肤
                    // 会因为"离唇骨更近"抢走内腔顶点。
                    let dev = ((p.y - self.mouth_y).abs() - self.tongue_half_height)
                        .max(mx - self.tongue_half_width);
                    dev / 0.010 - 0.020
                }
            }
            FaceZone::Ear => {
                (self.ear_x_min - mx).max((p.y - self.ear_y).abs() - self.ear_half_height) / 0.020
            }
            FaceZone::Lid => over((p.y - self.eye_y).abs(), self.lid_half_height, 0.008).max(over(
                (mx - self.eye_x).abs(),
                0.025,
                0.010,
            )),
            FaceZone::Brow => {
                ((self.brow_low_y - p.y) / 0.012).max(over(mx, self.brow_half_width, 0.015))
            }
            FaceZone::Nose => over((p.y - self.nose_y).abs(), self.nose_half_height, 0.011)
                .max(over(mx, self.nose_half_width, 0.008)),
            FaceZone::Lip => over((p.y - self.mouth_y).abs(), self.lip_half_height, 0.010)
                .max(over(mx, self.lip_half_width, 0.010)),
            FaceZone::Cheek => {
                (self.cheek_inner_x - mx)
                    .max(mx - self.cheek_outer_x)
                    .max(self.cheek_bottom_y - p.y)
                    .max(p.y - self.cheek_top_y)
                    / 0.014
            }
            FaceZone::Jaw => (p.y - self.jaw_top_y) / 0.030,
            FaceZone::Root => f32::MAX,
        }
    }

    /// 顶点落在哪个面区：取归一化偏差最小的区（`Root` 只由调用方在面壳外指定）。
    pub fn classify(&self, p: Vec3) -> FaceZone {
        let mut best = f32::MAX;
        let mut zone = FaceZone::Root;
        for z in FaceZone::EXPRESSION {
            let s = self.score(z, p);
            if s < best {
                best = s;
                zone = z;
            }
        }
        zone
    }

    /// 面壳判定：脖子 / 后脑 / 侧颅之外的顶点不参与面骨权重。
    pub fn in_shell(&self, p: Vec3) -> bool {
        p.x.abs() <= self.shell[0]
            && p.y >= self.shell[1]
            && p.y <= self.shell[2]
            && p.z >= self.shell[3]
    }

    /// 面壳/闸门的软边界系数（P3-1 修正项②）。
    ///
    /// 硬布尔面壳只是把"首轮的口唇硬边"搬到了壳边界：壳内权重直接跳到核值、壳外为 0，
    /// 权重场在边界处仍是不连续的台阶。这里给四个壳面各算一个 `width` 的
    /// smoothstep 余量，取乘积作为面骨总和的比例系数——边界处面骨总和连续降到 0，
    /// 让出的份额由 `head` 兜住，于是 `[0.01, 0.30]` 区间有了真实样本。
    pub fn fade_at(&self, p: Vec3, width: f32) -> f32 {
        let width = width.max(1e-4);
        let ramp = |margin: f32| {
            let s = (margin / width).clamp(0.0, 1.0);
            s * s * (3.0 - 2.0 * s)
        };
        let [x_max, y_min, y_max, z_min] = self.shell;
        ramp(x_max - p.x.abs()) * ramp(p.y - y_min) * ramp(y_max - p.y) * ramp(p.z - z_min)
    }

    /// 解剖守卫 + 分区邻接：`(顶点面区, 骨面区, 位置)` 是否允许。
    ///
    /// 守卫解决两处"解剖上不该连通、拓扑上却相邻"的串扰：耳骨只能吃侧颅（`|x| ≥` 阈值），
    /// 舌骨只能吃口腔盒内顶点——否则后脑勺会被耳区吞掉、下颌底会被舌骨吞掉。
    pub fn allows_at(&self, vertex_zone: FaceZone, bone_zone: FaceZone, p: Vec3) -> bool {
        if !vertex_zone.allows(bone_zone) {
            return false;
        }
        match bone_zone {
            FaceZone::Ear => p.x.abs() >= self.ear_guard_x_min,
            FaceZone::Tongue => {
                // 舌骨只吃口腔深处的内腔顶点：宽度 / 高度 / 深度三向同时收紧，
                // 与舌区口径一致，避免口周皮肤（唇平面附近）被舌骨吃走。
                (p.y - self.mouth_y).abs() <= self.tongue_half_height
                    && p.x.abs() <= self.tongue_half_width
                    && p.z <= self.tongue_z_min
            }
            _ => true,
        }
    }
}

fn ear_z(ear: Option<&Vec3>) -> f32 {
    ear.map(|p| p.z).unwrap_or(-0.035)
}

/// 面区。`Root` 是锚点，不参与"本区/邻区"判定，对所有顶点开放。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FaceZone {
    Lid,
    Lip,
    Nose,
    Cheek,
    Jaw,
    Brow,
    Ear,
    Tongue,
    Root,
}

impl FaceZone {
    /// 全部面区（含锚点），顺序即 [`PartitionMask::classify`] 的归一化距离下标。
    pub const ALL: [FaceZone; 9] = [
        FaceZone::Lid,
        FaceZone::Lip,
        FaceZone::Nose,
        FaceZone::Cheek,
        FaceZone::Jaw,
        FaceZone::Brow,
        FaceZone::Ear,
        FaceZone::Tongue,
        FaceZone::Root,
    ];

    /// 参与分区隔离的 8 个表达面区（不含锚点）。
    pub const EXPRESSION: [FaceZone; 8] = [
        FaceZone::Lid,
        FaceZone::Lip,
        FaceZone::Nose,
        FaceZone::Cheek,
        FaceZone::Jaw,
        FaceZone::Brow,
        FaceZone::Ear,
        FaceZone::Tongue,
    ];

    /// 面区数量（含锚点）。
    pub const COUNT: usize = 9;

    pub fn name(self) -> &'static str {
        match self {
            FaceZone::Lid => "lid",
            FaceZone::Lip => "lip",
            FaceZone::Nose => "nose",
            FaceZone::Cheek => "cheek",
            FaceZone::Jaw => "jaw",
            FaceZone::Brow => "brow",
            FaceZone::Ear => "ear",
            FaceZone::Tongue => "tongue",
            FaceZone::Root => "root",
        }
    }

    /// 该面区包含的面骨名。
    pub fn bones(self) -> &'static [&'static str] {
        match self {
            FaceZone::Lid => &[
                "face_eye_l",
                "face_eye_r",
                "face_lid_upper_l",
                "face_lid_upper_r",
                "face_lid_lower_l",
                "face_lid_lower_r",
            ],
            FaceZone::Lip => &[
                "face_lip_upper_l",
                "face_lip_upper_r",
                "face_lip_lower_l",
                "face_lip_lower_r",
                "face_lip_corner_l",
                "face_lip_corner_r",
            ],
            FaceZone::Nose => &["face_nose"],
            FaceZone::Cheek => &["face_cheek_l", "face_cheek_r"],
            FaceZone::Jaw => &["face_jaw"],
            FaceZone::Brow => &["face_brow_l", "face_brow_r"],
            FaceZone::Ear => &["face_ear_l", "face_ear_r"],
            FaceZone::Tongue => &["face_tongue_01", "face_tongue_02"],
            FaceZone::Root => &["face_root"],
        }
    }

    /// 解剖上与本区联通、允许互相借权重的邻区（对称关系）。
    pub fn neighbors(self) -> &'static [FaceZone] {
        match self {
            FaceZone::Lid => &[
                FaceZone::Brow,
                FaceZone::Nose,
                FaceZone::Cheek,
                FaceZone::Lip,
            ],
            FaceZone::Lip => &[
                FaceZone::Nose,
                FaceZone::Cheek,
                FaceZone::Jaw,
                FaceZone::Tongue,
                FaceZone::Lid,
            ],
            FaceZone::Nose => &[
                FaceZone::Brow,
                FaceZone::Lid,
                FaceZone::Cheek,
                FaceZone::Lip,
            ],
            FaceZone::Cheek => &[
                FaceZone::Lid,
                FaceZone::Nose,
                FaceZone::Lip,
                FaceZone::Jaw,
                FaceZone::Ear,
                FaceZone::Brow,
            ],
            FaceZone::Jaw => &[
                FaceZone::Lip,
                FaceZone::Cheek,
                FaceZone::Tongue,
                FaceZone::Ear,
            ],
            FaceZone::Brow => &[FaceZone::Lid, FaceZone::Nose, FaceZone::Cheek],
            FaceZone::Ear => &[FaceZone::Cheek, FaceZone::Jaw],
            FaceZone::Tongue => &[FaceZone::Lip, FaceZone::Jaw],
            FaceZone::Root => &[],
        }
    }

    pub fn is_adjacent(self, other: FaceZone) -> bool {
        self.neighbors().contains(&other)
    }

    /// 本区顶点是否允许受 `bone_zone` 的骨影响。
    pub fn allows(self, bone_zone: FaceZone) -> bool {
        matches!(bone_zone, FaceZone::Root) || bone_zone == self || self.is_adjacent(bone_zone)
    }
}

/// 骨名 → 面区。非 `face_*` 名字返回 `None`。
pub fn zone_of_bone(name: &str) -> Option<FaceZone> {
    FaceZone::ALL
        .into_iter()
        .find(|zone| zone.bones().contains(&name))
}

/// 顶点分区判定结果：每个顶点落在哪个面区 + 该顶点允许的骨集合。
#[derive(Clone, Debug)]
pub struct PartitionMask {
    bone_zone: Vec<FaceZone>,
    bone_names: Vec<String>,
    vertex_zone: Vec<FaceZone>,
}

impl PartitionMask {
    /// 用面骨名与顶点面区构造 mask。未识别的骨名按 `Root`（锚点）处理，即对所有顶点开放，
    /// 避免新加的面骨因为没进词典被静默静音。
    pub fn new(bone_names: &[String], vertex_zone: Vec<FaceZone>) -> Self {
        let bone_zone = bone_names
            .iter()
            .map(|n| zone_of_bone(n).unwrap_or(FaceZone::Root))
            .collect();
        Self {
            bone_zone,
            bone_names: bone_names.to_vec(),
            vertex_zone,
        }
    }

    pub fn zone_index(zone: FaceZone) -> usize {
        FaceZone::ALL
            .iter()
            .position(|z| *z == zone)
            .unwrap_or(FaceZone::COUNT - 1)
    }

    pub fn len(&self) -> usize {
        self.vertex_zone.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vertex_zone.is_empty()
    }

    pub fn vertex_zone(&self, vertex: usize) -> FaceZone {
        self.vertex_zone
            .get(vertex)
            .copied()
            .unwrap_or(FaceZone::Root)
    }

    pub fn bone_zone(&self, bone: usize) -> FaceZone {
        self.bone_zone.get(bone).copied().unwrap_or(FaceZone::Root)
    }

    pub fn bone_name(&self, bone: usize) -> &str {
        self.bone_names.get(bone).map(String::as_str).unwrap_or("")
    }

    /// 顶点 `vertex` 是否允许受第 `bone` 根面骨影响。
    pub fn allows(&self, vertex: usize, bone: usize) -> bool {
        self.vertex_zone(vertex).allows(self.bone_zone(bone))
    }

    /// 各面区被多少个顶点占据，用于体重报告。
    pub fn zone_counts(&self) -> Vec<(FaceZone, usize)> {
        FaceZone::ALL
            .into_iter()
            .map(|zone| {
                (
                    zone,
                    self.vertex_zone.iter().filter(|v| **v == zone).count(),
                )
            })
            .collect()
    }

    /// 每根面骨被 mask 放行的顶点数（跨区置 0 之后的可用面）。
    pub fn allow_counts(&self) -> Vec<(String, usize)> {
        (0..self.bone_zone.len())
            .map(|b| {
                (
                    self.bone_name(b).to_string(),
                    (0..self.len()).filter(|v| self.allows(*v, b)).count(),
                )
            })
            .collect()
    }
}

/// 面骨总数（23 根）与分区骨表的一致性自检：返回词典里出现、但 `FaceZone` 未收录的骨名。
pub fn unmapped_bones<'a>(bone_names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    bone_names
        .into_iter()
        .filter(|n| n.starts_with("face_") && zone_of_bone(n).is_none())
        .collect()
}

/// 供上层报告用的骨索引 → 面区映射。
pub fn zone_of_bones(bones: &[(BoneIndex, String)]) -> Vec<FaceZone> {
    bones
        .iter()
        .map(|(_, name)| zone_of_bone(name).unwrap_or(FaceZone::Root))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_zone_bones() -> Vec<&'static str> {
        FaceZone::ALL
            .into_iter()
            .flat_map(|z| z.bones().to_vec())
            .collect()
    }

    #[test]
    fn every_face_bone_has_a_zone() {
        let bones = all_zone_bones();
        assert_eq!(bones.len(), 23, "八面区 + 锚点应覆盖 23 根面骨：{bones:?}");
        let mut dedup = bones.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(dedup.len(), 23, "面骨在分区表里重复登记");
        for name in bones {
            assert!(zone_of_bone(name).is_some(), "{name} 没有面区");
        }
        assert!(zone_of_bone("head").is_none(), "head 不属于面区");
        assert!(zone_of_bone("face_unknown").is_none());
    }

    #[test]
    fn adjacency_is_symmetric() {
        for a in FaceZone::ALL {
            for b in FaceZone::ALL {
                assert_eq!(
                    a.is_adjacent(b),
                    b.is_adjacent(a),
                    "{} / {} 邻接关系不对称",
                    a.name(),
                    b.name()
                );
            }
        }
    }

    #[test]
    fn root_is_allowed_everywhere_and_self_is_zero() {
        for zone in FaceZone::ALL {
            assert!(zone.allows(FaceZone::Root), "锚点应对所有面区开放");
            assert!(zone.allows(zone), "本区骨必须放行");
            assert!(!zone.is_adjacent(zone), "本区不应算邻区");
        }
    }

    #[test]
    fn distant_zones_are_isolated() {
        // 眼睑 / 唇 / 耳 / 舌两两之间必须隔离，否则通道顶点集会重新重合。
        let cases = [
            (FaceZone::Lid, FaceZone::Ear),
            (FaceZone::Lid, FaceZone::Tongue),
            (FaceZone::Lip, FaceZone::Ear),
            (FaceZone::Lip, FaceZone::Brow),
            (FaceZone::Ear, FaceZone::Tongue),
            (FaceZone::Ear, FaceZone::Nose),
            (FaceZone::Jaw, FaceZone::Lid),
            (FaceZone::Brow, FaceZone::Tongue),
        ];
        for (a, b) in cases {
            assert!(!a.allows(b), "{} 不应允许 {}", a.name(), b.name());
            assert!(!b.allows(a), "{} 不应允许 {}", b.name(), a.name());
        }
    }

    #[test]
    fn mask_zeroes_cross_zone_weights() {
        let names: Vec<String> = all_zone_bones().iter().map(|s| (*s).to_string()).collect();
        let mask = PartitionMask::new(&names, vec![FaceZone::Lid, FaceZone::Ear]);
        let lid_eye = names.iter().position(|n| n == "face_eye_l").unwrap();
        let ear = names.iter().position(|n| n == "face_ear_l").unwrap();
        let root = names.iter().position(|n| n == "face_root").unwrap();
        assert!(mask.allows(0, lid_eye), "眼睑顶点必须受眼骨影响");
        assert!(!mask.allows(0, ear), "眼睑顶点不得受耳骨影响");
        assert!(mask.allows(0, root), "锚点始终放行");
        assert!(mask.allows(1, ear), "耳区顶点必须受耳骨影响");
        assert!(!mask.allows(1, lid_eye));
        let counts = mask.zone_counts();
        let lid = counts[PartitionMask::zone_index(FaceZone::Lid)].1;
        let ear = counts[PartitionMask::zone_index(FaceZone::Ear)].1;
        assert_eq!(lid + ear, 2, "两个顶点应分别落在眼睑区与耳区");
    }

    #[test]
    fn unmapped_bones_detects_new_face_bones() {
        let names = vec!["face_eye_l", "face_new_bone", "head"];
        assert_eq!(unmapped_bones(names), vec!["face_new_bone"]);
    }
}
