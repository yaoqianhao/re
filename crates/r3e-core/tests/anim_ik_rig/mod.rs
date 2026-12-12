//! `anim_ik` 测试的共用夹具（`tests/anim_ik_rig/mod.rs`，子目录故不成为独立 test target）。
//!
//! 一个髋间距 0.3m、腿长 0.45 + 0.45 的双腿角色，外加台阶 / 25 度坡 / 远离角色的地表构造。
//! 判据文件（`tests/anim_ik.rs` 通用 IK + `tests/anim_ik_sole.rs` F09 脚底口径）只写判据，
//! 不重复摆场景。
//!
//! 同一份夹具会被两个 test target 各编译一遍，任一份用不到的条目在另一份里就是
//! dead_code / unused_imports —— 这不是缺陷，故整体放行（同 `r3e-character/tests/common`）。

#![allow(dead_code, unused_imports)]

pub use std::sync::Arc;

pub use glam::{Mat4, Quat, Vec3};
pub use r3e_core::anim::AnimBinding;
pub use r3e_core::anim_ik::{
    foot_align_rotation, ground_height, ground_normal, is_uniform_scale, quat_from_matrix,
    sole_thickness, solve_two_bone, IkChainDecl, IkDecl, LegPose, DEFAULT_IK_GROUND_OFFSET,
    DEFAULT_IK_WEIGHT, IK_FOOT_AIRBORNE_EPS, IK_FOOT_ERROR_LIMIT, IK_MAX_FOOT_PITCH, IK_REACH_EPS,
    IK_SOLE_THICKNESS_MAX,
};
pub use r3e_core::{
    AnimClip, AnimDecl, AnimInstance, AnimKey, AnimTrack, ObjectDesc, Scene, SkinInstance,
    TerrainPatch,
};

// ---------------------------------------------------------------------------
// 夹具：一个髋间距 0.3m 的双腿角色，腿长各 0.45 + 0.45
// ---------------------------------------------------------------------------

/// 大腿（髋 -> 膝）长度。
pub const UPPER: f32 = 0.45;
/// 小腿（膝 -> 脚踝）长度。
pub const LOWER: f32 = 0.45;
/// 完全伸直时的可达距离（未减夹紧余量）。
pub const LEG_MAX: f32 = UPPER + LOWER;
/// 髋离地高度：站直时脚踝比地面低 4cm，留给 IK 往上拉。
pub const HIP_Y: f32 = 0.86;
/// 左髋 / 右髋相对角色的横向偏移（跨 0.3m：两条腿各踩一侧踏面）。
pub const HALF_STANCE: f32 = 0.15;
/// 60Hz 步长。
pub const DT: f32 = 1.0 / 60.0;
/// 台阶高度（判据一）。
pub const STEP_HEIGHT: f32 = 0.15;
/// 坡度（判据一）。
pub const SLOPE_DEG: f32 = 25.0;
/// 坡地基准抬高：25° 坡跨 0.3m 会拉开 0.14m 高差，低于脚踝出生位的那一侧腿长不够，
/// 故整块坡抬 0.1m，让两只脚都落在 `0.9m` 可达范围内（判据①说的是「踏面精度」，不是「腿长够不够」）。
pub const SLOPE_LIFT: f32 = 0.1;

pub type Leg = (u64, u64, u64);

/// 一个双腿角色的测试台：`hero` -> 两条 `hip -> knee -> foot` 链。
pub struct Rig {
    pub scene: Scene,
    pub root: u64,
    pub left: Leg,
    pub right: Leg,
    /// 位移执行层每帧推给实体的速度（`Vec3::ZERO` 表示原地不动，判据②用）。
    ///
    /// M2 起位置权威只有实体，测试自己扮演位移执行层：每帧 `position += advance * DT`。
    /// 这个字段就是解耦之后「谁在推实体」的唯一答案。
    pub advance: Vec3,
    /// 脚掌厚度基准（米）。目标点是**脚底**（F09），脚踝要高出地表一整个脚掌厚度。
    ///
    /// 合成骨架没有蒙皮绑定，运行时推导不出厚度，走兜底常量 [`DEFAULT_IK_GROUND_OFFSET`]
    /// —— 所以这里的缺省值与运行期走的是同一个常量，对账不会两头各说一套。
    pub sole: f32,
}

impl Rig {
    /// 造场景。
    ///
    /// `advance` 给 `Some(speed)` 时，[`Rig::step`] 每帧把实体按 `speed * DT` 往前推
    /// （判据二要的是「边被推着走边贴地」）。`tracks` 里的路径按场景节点名解析
    /// （如 `hero/hip_l/knee`），绑不上的轨道不入绑定表。
    ///
    /// 注意这里**不再**挂 `Root` 位移轨道：M1 起动画根平移在采样阶段恒置零，
    /// 挂上去也是原地踏步，反而会让「谁该动」变得含糊。
    pub fn new(
        root_y: f32,
        terrain: Vec<TerrainPatch>,
        decl: Option<IkDecl>,
        tracks: Vec<AnimTrack>,
        advance: Option<Vec3>,
    ) -> Rig {
        let advance = advance.unwrap_or(Vec3::ZERO);
        let mut scene = Scene::new();
        scene.terrain = terrain;
        scene
            .spawn(ObjectDesc {
                name: "hero".into(),
                position: Some([0.0, root_y, 0.0]),
                ..ObjectDesc::default()
            })
            .expect("spawn hero");
        let root = scene.find_id("hero").expect("hero 有 id");
        let left = spawn_leg(&mut scene, "l", -HALF_STANCE);
        let right = spawn_leg(&mut scene, "r", HALF_STANCE);

        let mut bindings = Vec::new();
        for (index, track) in tracks.iter().enumerate() {
            let node = scene.find_id(&track.node_path);
            if let Some(node) = node {
                bindings.push(AnimBinding {
                    node,
                    node_index: 0,
                    path: track.node_path.clone(),
                    track: index as u32,
                });
            }
        }

        let clip = Arc::new(AnimClip {
            name: "stand".into(),
            duration: 10.0,
            tracks,
        });
        let mut instance = AnimInstance::new("stand", clip);
        instance.bindings = bindings;
        instance.ik.set_decl(decl);
        scene.add_anim_instance(instance);

        Rig {
            scene,
            root,
            left,
            right,
            advance,
            sole: DEFAULT_IK_GROUND_OFFSET,
        }
    }

    /// 跑一帧：先 `update_animations`（IK 在其尾部），再由位移执行层推实体，
    /// 最后刷新世界矩阵以便对账。
    ///
    /// 顺序与运行时同：动画采样只解决姿态，实体位置由位移执行层在采样之后写。
    pub fn step(&mut self) {
        self.scene.update_animations(DT);
        self.advance_root();
        self.scene.update_world_transforms();
    }

    /// 位移执行层替身：把实体按 [`Rig::advance`] 推一帧。
    ///
    /// M3 会在这里塞进碰撞约束、地面射线与外力叠加；本测试只需要「有东西在推实体」。
    fn advance_root(&mut self) {
        if self.advance == Vec3::ZERO {
            return;
        }
        if let Some(node) = self.scene.get_mut(self.root) {
            node.transform.position += self.advance * DT;
        }
    }

    pub fn ik(&self) -> &r3e_core::anim_ik::IkState {
        &self.scene.anim_instance("stand").expect("实例在").ik
    }

    pub fn foot_world(&self, id: u64) -> Vec3 {
        self.scene.get(id).expect("脚踝在").world.w_axis.truncate()
    }

    /// 脚踝 `(x, z)` 处的地表高度（判据一的对账基准）。
    pub fn ground_under(&self, foot: u64) -> f32 {
        let foot = self.foot_world(foot);
        ground_height(&self.scene.terrain, foot.x, foot.z).expect("脚下应该有地面")
    }

    /// 脚踝与「地表 + 脚掌厚度 + 偏移」的竖直误差（米）。
    ///
    /// F09 起脚踝的落点不再等于地表：脚底才是锚点，脚踝高出地表一整个厚度。
    pub fn foot_error(&self, foot: u64, offset: f32) -> f32 {
        let ground = self.ground_under(foot);
        (self.foot_world(foot).y - (ground + self.sole + offset)).abs()
    }

    /// 脚底与「地表 + 偏移」的竖直误差（米）——判据直接对脚底说话。
    pub fn sole_error(&self, foot: u64, offset: f32) -> f32 {
        let ground = self.ground_under(foot);
        (self.foot_world(foot).y - self.sole - (ground + offset)).abs()
    }

    pub fn root_position(&self) -> Vec3 {
        self.scene
            .get(self.root)
            .expect("hero 在")
            .transform
            .position
    }

    pub fn all_ids(&self) -> Vec<u64> {
        vec![
            self.root,
            self.left.0,
            self.left.1,
            self.left.2,
            self.right.0,
            self.right.1,
            self.right.2,
        ]
    }
}

/// 造一条 `hip -> knee -> foot` 的腿，返回 `(髋, 膝, 脚踝)` 的 id。
///
/// 站立姿态：髋在 `(x, HIP_Y, 0)`，膝在髋正下方 `UPPER`，脚踝在膝正下方 `LOWER`
/// —— 完全共线（解算里最退化的那种），正是判据①要逼的形态。
fn spawn_leg(scene: &mut Scene, side: &str, x: f32) -> (u64, u64, u64) {
    let hip_name = format!("hip_{side}");
    let knee_name = format!("knee_{side}");
    let foot_name = format!("foot_{side}");
    // 腿挂在 `hero` 下：根运动推着实体走时，整条腿跟着平移（判据②）
    scene
        .spawn(ObjectDesc {
            name: hip_name.clone(),
            parent: Some("hero".into()),
            position: Some([x, HIP_Y, 0.0]),
            ..ObjectDesc::default()
        })
        .expect("spawn hip");
    scene
        .spawn(ObjectDesc {
            name: knee_name.clone(),
            parent: Some(hip_name.clone()),
            position: Some([0.0, -UPPER, 0.0]),
            ..ObjectDesc::default()
        })
        .expect("spawn knee");
    scene
        .spawn(ObjectDesc {
            name: foot_name.clone(),
            parent: Some(knee_name.clone()),
            position: Some([0.0, -LOWER, 0.0]),
            ..ObjectDesc::default()
        })
        .expect("spawn foot");
    (
        scene.find_id(&hip_name).expect("hip 有 id"),
        scene.find_id(&knee_name).expect("knee 有 id"),
        scene.find_id(&foot_name).expect("foot 有 id"),
    )
}

/// 一条位置轨道：`0s` 在原点，`dur` 秒走到 `speed * dur`（恒速，便于对账）。
pub fn linear_track(path: &str, dur: f32, speed: Vec3) -> AnimTrack {
    AnimTrack {
        node_path: path.to_string(),
        node_index: 0,
        keys: vec![
            AnimKey {
                time: 0.0,
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
            AnimKey {
                time: dur,
                position: speed * dur,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        ],
        step: false,
    }
}

/// 两条腿的链声明（零偏移、满权重）。
pub fn both_legs() -> IkDecl {
    IkDecl::new(vec![
        IkChainDecl::new("hip_l", "knee_l", "foot_l"),
        IkChainDecl::new("hip_r", "knee_r", "foot_r"),
    ])
}

/// 一块平坦地表：`h` 米高，覆盖 `[-4, 4]²`。
pub fn flat(name: &str, h: f32) -> TerrainPatch {
    let mut patch = TerrainPatch::flat(name, [-4.0, -4.0], [8.0, 8.0]);
    patch.resolution = [2, 2];
    patch.heights = vec![h; 4];
    patch
}

/// 大块平坦地表：`h` 米高，覆盖 `[-32, 32]²`（判据②要跑 10m 的根运动，不能出块）。
pub fn wide_flat(name: &str, h: f32) -> TerrainPatch {
    let mut patch = TerrainPatch::flat(name, [-32.0, -32.0], [64.0, 64.0]);
    patch.resolution = [2, 2];
    patch.heights = vec![h; 4];
    patch
}

/// 台阶：`x < 0` 处 0 米、`x >= 0` 处 `STEP_HEIGHT` 米。
///
/// 分辨率越高过渡带越窄（[`TerrainPatch::sample_height`] 是块内双线性），用 65 格
/// 把过渡带压到 6cm，接近真台阶；判据①不看「台阶边缘有多陡」，只看「脚踩在采到的
/// 地面上」，故两条腿各自落在哪一侧不影响结论。
pub fn step_terrain() -> TerrainPatch {
    const N: u32 = 65;
    let mut patch = TerrainPatch::flat("step", [-4.0, -4.0], [8.0, 8.0]);
    patch.resolution = [N, N];
    let mut heights = Vec::with_capacity((N * N) as usize);
    for _z in 0..N {
        for x in 0..N {
            let world_x = -4.0 + (x as f32) * (8.0 / (N - 1) as f32);
            heights.push(if world_x < 0.0 { 0.0 } else { STEP_HEIGHT });
        }
    }
    patch.heights = heights;
    patch
}

/// 25 度坡：沿 `+x` 抬升，`h(x) = tan(25°) · x`。
pub fn slope_terrain() -> TerrainPatch {
    slope_terrain_deg(SLOPE_DEG)
}

/// 任意坡度的坡地：`h(x) = SLOPE_LIFT + tan(deg) · x`（F09 要扫 5°/15°/30°/40°）。
pub fn slope_terrain_deg(deg: f32) -> TerrainPatch {
    const N: u32 = 33;
    let deg: f32 = deg;
    let mut patch = TerrainPatch::flat("slope", [-4.0, -4.0], [8.0, 8.0]);
    patch.resolution = [N, 2];
    let mut heights = Vec::with_capacity((N * 2) as usize);
    for _z in 0..2 {
        for x in 0..N {
            let world_x = -4.0 + (x as f32) * (8.0 / (N - 1) as f32);
            heights.push(SLOPE_LIFT + deg.to_radians().tan() * world_x);
        }
    }
    patch.heights = heights;
    patch
}

/// 一块远离角色的地表（脚踝 `(x, z)` 落不进去 → 判据⑤）。
pub fn far_terrain() -> TerrainPatch {
    TerrainPatch::flat("far", [100.0, 100.0], [4.0, 4.0])
}

pub fn pose_bits(rig: &Rig) -> Vec<[u32; 7]> {
    rig.all_ids()
        .into_iter()
        .map(|id| {
            let t = rig.scene.get(id).expect("节点在").transform;
            [
                t.position.x.to_bits(),
                t.position.y.to_bits(),
                t.position.z.to_bits(),
                t.rotation.x.to_bits(),
                t.rotation.y.to_bits(),
                t.rotation.z.to_bits(),
                t.rotation.w.to_bits(),
            ]
        })
        .collect()
}

pub fn all_finite(rig: &Rig) -> bool {
    rig.all_ids().into_iter().all(|id| {
        let t = rig.scene.get(id).expect("节点在").transform;
        t.position.is_finite() && t.rotation.is_finite() && t.scale.is_finite()
    })
}
