//! 骨骼蒙皮（P4）：关节绑定、逆绑定矩阵与每帧关节矩阵求解。
//!
//! 这一层只放**与图形 API 无关**的数据与数学：
//!
//! * [`SkinData`] —— 资产侧的原始蒙皮描述（哪些 FBX 节点是关节）；
//! * [`SkinInstance`] —— 场景侧的运行实例（关节已绑到真实 `NodeId`，
//!   并在绑定时抓到「静止姿态世界矩阵」作为逆绑定矩阵）；
//! * [`SkinInstance::solve`] —— 每帧把「当前关节世界矩阵」折算成着色器要的蒙皮矩阵。
//!
//! # 顶点空间约定（与 P2/P3 一脉相承）
//!
//! 资产层导入网格时已把顶点烘焙到**世界空间**（`geometry_to_world` 之后），
//! 且这份坐标是「资产实例变换之前」的：设 `p` 为顶点缓冲里的位置，`X` 为
//! 网格节点世界矩阵，则静止姿态下顶点应落在 `X * p`（与 P3 静态画面一致）。
//!
//! 设 `B_i` 为关节世界矩阵，绑定时记下网格局部空间的绑定姿态
//!
//! ```text
//! L_rest_i = X_rest⁻¹ * B_rest_i
//! ```
//!
//! 每帧关节矩阵取
//!
//! ```text
//! M_i = X⁻¹ * B_now_i * L_rest_i⁻¹
//! ```
//!
//! 渲染层算 `world = X * (Σ w_i M_i p)`。静止姿态下 `B_now = B_rest`，
//! `world = X * p`；整体平移 / 旋转实例时 `X` 与 `B` 同步变化，`M_i` 仍为单位阵，
//! 网格跟着走而不变形 —— 这正是 P4 的数值验收口径。

use glam::Mat4;

use crate::NodeId;

/// 每顶点最多参与蒙皮的关节数（与 `Vertex::joints/weights` 长度一致）。
pub const MAX_JOINTS_PER_VERTEX: usize = 4;

/// 单帧关节矩阵总槽位上限（GPU storage buffer 容量）。
///
/// 超出时渲染层会截断并告警；老虎样本只用 37 个，余量充足。
pub const MAX_JOINT_MATRICES: usize = 4096;

/// 资产侧的一个关节：指向 FBX 节点树里的某个节点。
#[derive(Debug, Clone, Default)]
pub struct SkinJoint {
    /// 在 `AssetEntry::nodes` 中的下标（等价于动画轨道里的 `node_index`）。
    pub node_index: u32,
    /// `Root/Arm/Hand` 形式的节点路径，用于日志与脚本定位。
    pub path: String,
    /// `cluster.bind_to_world`，仅作元数据保留，不参与求解。
    ///
    /// 引擎的逆绑定矩阵取自「场景静止姿态世界矩阵」。`skin_probe` 实测：老虎样本用
    /// `bind_to_world⁻¹` 时，即使动画停在第 0 帧，1018 个顶点仍全体偏移（max 0.6715）；
    /// 改用静止姿态逆矩阵后同一帧偏移为 0 —— 说明该资产的 bind 姿态与节点默认姿态不一致，
    /// 以导入位姿为静止姿态才能保证「不动画时画面与 P3 一致」。
    pub bind_world: Mat4,
    /// 资产自带的逆绑定矩阵（已转到引擎坐标/单位）。
    ///
    /// `Some` 时蒙皮直接用它对网格局部空间的顶点做 `B_now · IBM`（与参考渲染器
    /// `jointMatrix = worldTransform * ibm` 一致）；`None` 时退回「静止姿态求逆」。
    pub inverse_bind: Option<Mat4>,
}

/// 资产侧的蒙皮描述：一个变形器的一组关节。
#[derive(Debug, Clone, Default)]
pub struct SkinData {
    pub name: String,
    pub joints: Vec<SkinJoint>,
}

impl SkinData {
    pub fn joint_count(&self) -> usize {
        self.joints.len()
    }

    pub fn is_empty(&self) -> bool {
        self.joints.is_empty()
    }
}

/// 场景侧的一条关节绑定：FBX 节点已落到真实场景节点上。
#[derive(Debug, Clone)]
pub struct SkinBinding {
    pub node: NodeId,
    /// 来源 FBX 节点下标（日志用）。
    pub node_index: u32,
    pub path: String,
    /// 绑定时抓到的静止姿态世界矩阵（含资产实例变换）。
    pub rest_world: Mat4,
    /// 逆绑定矩阵 = `L_rest⁻¹`，其中 `L_rest = X_rest⁻¹ * rest_world`
    /// 是关节在网格局部空间的绑定姿态。
    pub inverse_bind: Mat4,
}

/// 场景侧的一个蒙皮实例：驱动某个网格节点的顶点形变。
#[derive(Debug, Clone)]
pub struct SkinInstance {
    pub name: String,
    /// 使用本蒙皮的网格节点（渲染层据此把关节矩阵槽位塞进实例数据）。
    pub mesh_node: NodeId,
    pub bindings: Vec<SkinBinding>,
    /// 每帧求解出的蒙皮矩阵，顺序与 `bindings` 一致，也是顶点的关节下标空间。
    pub joint_matrices: Vec<Mat4>,
    /// 骨骼树顶点（关节链的共同根），作为「相对变换」的基准节点。
    ///
    /// 真实导入路径里网格节点是**独立根**（继承实例变换 `X` 但不在骨架树下），
    /// 骨骼节点挂在资产实例根下，两者没有 NodeId 意义上的公共祖先。于是改以
    /// 骨骼树顶点为基准：沿局部链求出 `anchor⁻¹ · joint`，再乘常量
    /// [`Self::frame_local`] 的逆回到网格局部空间。
    pub frame_anchor: Option<NodeId>,
    /// 网格节点相对 [`Self::frame_anchor`] 的变换，**绑定时算一次即固定**。
    ///
    /// 它是常量，所以整体刚体运动（`X` 变化但骨骼不动）不会让它变动，
    /// 关节矩阵的位级稳定性因此不受实例变换影响。
    pub frame_local: Mat4,
    /// M1：驱动本蒙皮的**实体**节点（资产实例根 = 位置唯一权威）。
    ///
    /// `None` 表示没有实体概念（脚本直接建的蒙皮 / 手工构造的测试实例），
    /// 渲染层此时回落到「网格节点自己的世界矩阵」，行为与 M1 之前逐位一致。
    pub entity: Option<NodeId>,
    /// M1：绑定时实体的世界矩阵，常量。
    ///
    /// 渲染层用 `entity_now · entity_bind⁻¹ · mesh_bind` 组装实例变换：
    /// 实体不动时它退化成 `mesh_bind`（与旧行为逐位相同），实体一动网格整体跟随。
    pub entity_bind: Mat4,
    /// M1：绑定时网格节点的世界矩阵，常量。局部网格空间的顶点要靠它回到世界。
    pub mesh_bind: Mat4,
    /// F09：每个关节名下**实测**的脚掌厚度（米）：绑定姿态下「关节高度 - 该关节
    /// 权重占优的蒙皮顶点最低高度」。
    ///
    /// 只有绑定期能拿到网格顶点，所以这里在绑定时量一次即固定；IK 的脚底口径优先
    /// 用它，缺项才退回「末端骨高度」启发式（见 `scene::anim_ik`）。骨骼末端关节一般
    /// 停在踝/跖骨处，比真实鞋底高出一截，只用骨高度会让脚掌按进地表。
    pub sole_thickness: Vec<(NodeId, f32)>,
}

impl SkinInstance {
    pub fn new(name: impl Into<String>, mesh_node: NodeId) -> Self {
        Self {
            name: name.into(),
            mesh_node,
            bindings: Vec::new(),
            joint_matrices: Vec::new(),
            frame_anchor: None,
            frame_local: Mat4::IDENTITY,
            entity: None,
            entity_bind: Mat4::IDENTITY,
            mesh_bind: Mat4::IDENTITY,
            sole_thickness: Vec::new(),
        }
    }

    /// F09：登记某关节实测的脚掌厚度（绑定姿态下量的，正值向下）。
    ///
    /// 非有限值和负值一律丢弃：厚度只能把脚踝抬高，写坏数据宁可退回启发式。
    pub fn set_sole(&mut self, node: NodeId, thickness: f32) {
        if !thickness.is_finite() || thickness <= 0.0 {
            return;
        }
        match self.sole_thickness.iter_mut().find(|(n, _)| *n == node) {
            Some(slot) => slot.1 = thickness,
            None => self.sole_thickness.push((node, thickness)),
        }
    }

    /// F09：该关节实测的脚掌厚度；没有实测值（或已失效）时返回 `None`。
    pub fn sole(&self, node: NodeId) -> Option<f32> {
        self.sole_thickness
            .iter()
            .find(|(n, _)| *n == node)
            .map(|(_, t)| *t)
    }

    /// M1：登记「驱动本蒙皮的实体」，绑定姿态取调用当刻的世界矩阵（静止姿态）。
    ///
    /// 必须在动画推进前调用（与 [`Self::add_joint`] / [`Self::bind_frame`] 同一时刻），
    /// 之后两个矩阵都是常量：实体移动不重算，网格靠
    /// [`Self::model_world`] 整体跟随。
    pub fn bind_entity(&mut self, entity: NodeId, entity_world: Mat4, mesh_world: Mat4) {
        self.entity = Some(entity);
        self.entity_bind = entity_world;
        self.mesh_bind = mesh_world;
    }

    /// M1：本帧的实例变换。
    ///
    /// ```text
    /// model = entity_now · entity_bind⁻¹ · mesh_bind
    /// ```
    ///
    /// * 实体没绑（`None`）或实体节点已销毁 → 回落到 `mesh_world`（旧行为）；
    /// * 实体没动 → `entity_now = entity_bind`，退化成 `mesh_bind`，位级不变。
    ///
    /// 这里**不接受**「动画根位移」参与：位置权威只有实体（方案 v2.0 §2.1）。
    pub fn model_world(&self, entity_now: Option<Mat4>, mesh_world: Mat4) -> Mat4 {
        if self.entity.is_none() {
            return mesh_world;
        }
        match entity_now {
            Some(now) => now * self.entity_bind.inverse() * self.mesh_bind,
            None => mesh_world,
        }
    }

    /// 固定「相对基准」：`frame_local = anchor_world⁻¹ * mesh_world`。
    ///
    /// 必须在**静止姿态**调用（与 [`Self::add_joint`] 同一时刻），之后不再重算。
    pub fn bind_frame(&mut self, anchor: NodeId, anchor_world: Mat4, mesh_world: Mat4) {
        self.frame_anchor = Some(anchor);
        self.frame_local = anchor_world.inverse() * mesh_world;
    }

    /// 追加一条关节绑定。
    ///
    /// `rest_world` 是关节的静止姿态世界矩阵，`mesh_world` 是同一时刻网格节点的
    /// 世界矩阵；两者相除得到网格局部空间的绑定姿态，再取逆作为逆绑定矩阵。
    pub fn add_joint(
        &mut self,
        node: NodeId,
        node_index: u32,
        path: impl Into<String>,
        rest_world: Mat4,
        mesh_world: Mat4,
    ) {
        let rest_local = mesh_world.inverse() * rest_world;
        self.bindings.push(SkinBinding {
            node,
            node_index,
            path: path.into(),
            rest_world,
            inverse_bind: rest_local.inverse(),
        });
    }

    /// 追加一条带资产逆绑定矩阵的关节绑定（glTF `inverseBindMatrices`）。
    ///
    /// 渲染层算 `world = X * (Σ w_i M_i p)`，而 `M_i = rel_i * inverse_bind`、
    /// `rel_i = X⁻¹ · B_now_i`（见 [`Self::solve_from_relative`]），于是
    /// `world = B_now_i · inverse_bind · p` —— 与参考渲染器
    /// `jointMatrix = worldTransform * ibm`（蒙皮顶点不再乘 modelMatrix）逐式一致。
    /// 因此 `asset_inverse_bind` 原样（资产空间）使用即可，不能再乘 `mesh_world`。
    pub fn add_joint_with_inverse_bind(
        &mut self,
        node: NodeId,
        node_index: u32,
        path: impl Into<String>,
        rest_world: Mat4,
        _mesh_world: Mat4,
        asset_inverse_bind: Mat4,
    ) {
        self.bindings.push(SkinBinding {
            node,
            node_index,
            path: path.into(),
            rest_world,
            inverse_bind: asset_inverse_bind,
        });
    }

    pub fn joint_count(&self) -> usize {
        self.bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// 求解本帧关节矩阵。
    ///
    /// * `mesh_world` —— 网格节点的当前世界矩阵（资产实例变换）；
    /// * `world_of` —— 由 `NodeId` 取当前世界矩阵（关节节点被销毁时返回 `None`，
    ///   该关节退化为单位矩阵，避免整网格塌到原点）。
    pub fn solve<F>(&mut self, mesh_world: Mat4, world_of: F)
    where
        F: Fn(NodeId) -> Option<Mat4>,
    {
        let inv_model = mesh_world.inverse();
        self.joint_matrices.clear();
        self.joint_matrices.reserve(self.bindings.len());
        for b in &self.bindings {
            let now = world_of(b.node).unwrap_or(Mat4::IDENTITY);
            self.joint_matrices.push(inv_model * now * b.inverse_bind);
        }
    }

    /// 用「关节相对网格节点」的变换填装本帧关节矩阵。
    ///
    /// 与 [`Self::solve`] 的区别：入参 `rels[i]` 已经是网格局部空间的关节变换
    /// （`mesh_world⁻¹ * joint_world`），于是求解里不再出现资产实例变换 `X`。
    /// `X` 非单位阵时它会让 `X⁻¹ · X` 在浮点上留下末位抖动，位级比较（脏段上传）
    /// 会把「整体旋转到底、骨骼没动」误判成全脏；沿局部链求相对变换可消掉这段抖动。
    ///
    /// 长度必须覆盖 `joint_count()`；调用方对无法建立相对链的关节自行回退到
    /// `mesh_world⁻¹ * joint_world`（见 `Scene::update_skinning`）。
    pub fn solve_from_relative(&mut self, rels: &[Mat4]) {
        self.joint_matrices.clear();
        self.joint_matrices.reserve(self.bindings.len());
        for (b, rel) in self.bindings.iter().zip(rels.iter()) {
            self.joint_matrices.push(*rel * b.inverse_bind);
        }
    }

    /// 关节矩阵相对单位阵的最大偏移量（数值验收用：静止姿态应≈0）。
    pub fn max_deviation(&self) -> f32 {
        let mut max = 0.0f32;
        for m in &self.joint_matrices {
            let d = (*m - Mat4::IDENTITY).to_cols_array();
            for v in d {
                max = max.max(v.abs());
            }
        }
        max
    }

    /// 本帧是否已经求解过（矩阵数与关节数一致且有值）。
    pub fn is_solved(&self) -> bool {
        !self.bindings.is_empty() && self.joint_matrices.len() == self.bindings.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn translation(x: f32, y: f32, z: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(x, y, z))
    }

    /// 静止姿态：顶点落在 `X * p`，与 P3 静态画面一致（实例平移不能丢）。
    #[test]
    fn rest_pose_keeps_vertices_at_model_space() {
        let mut skin = SkinInstance::new("s", 1);
        let model = translation(5.0, 0.0, 0.0);
        skin.add_joint(
            2,
            0,
            "Root/Joint",
            model * translation(0.0, 2.0, 0.0),
            model,
        );
        skin.solve(model, |id| {
            assert_eq!(id, 2);
            Some(model * translation(0.0, 2.0, 0.0))
        });
        let p = Vec3::new(1.0, 2.0, 3.0);
        let out = model.transform_point3(skin.joint_matrices[0].transform_point3(p));
        let want = model.transform_point3(p);
        assert!(
            (out - want).length() < 1e-5,
            "静止姿态应等于模型变换后的位置: {out:?}"
        );
    }

    /// 绑定后又整体平移实例：网格跟着走且不产生形变（M = I）。
    #[test]
    fn instance_translation_does_not_deform() {
        let mut skin = SkinInstance::new("s", 1);
        let rest_model = Mat4::IDENTITY;
        let joint_rest = translation(0.0, 1.0, 0.0);
        skin.add_joint(2, 0, "Root/Joint", joint_rest, rest_model);

        let moved = translation(3.0, 0.0, 0.0);
        skin.solve(moved, |_| Some(moved * joint_rest));
        assert!(skin.max_deviation() < 1e-5, "整体平移不应产生形变");

        let p = Vec3::new(0.0, 1.0, 0.0);
        let out = moved.transform_point3(skin.joint_matrices[0].transform_point3(p));
        assert!((out - Vec3::new(3.0, 1.0, 0.0)).length() < 1e-5, "{out:?}");
    }

    /// 关节相对网格运动：顶点按位移量跟随。
    #[test]
    fn bone_motion_moves_vertices_by_delta() {
        let mut skin = SkinInstance::new("s", 1);
        skin.add_joint(
            2,
            0,
            "Root/Joint",
            translation(0.0, 1.0, 0.0),
            Mat4::IDENTITY,
        );
        skin.solve(Mat4::IDENTITY, |_| Some(translation(0.0, 3.0, 0.0)));
        let p = Vec3::new(0.0, 1.0, 0.0);
        let out = skin.joint_matrices[0].transform_point3(p);
        assert!((out - Vec3::new(0.0, 3.0, 0.0)).length() < 1e-5, "{out:?}");
        assert!(skin.max_deviation() > 1.0);
    }

    /// 实例缩放后仍以静止姿态为基准：M = I，顶点落在缩放后的位置。
    #[test]
    fn instance_scale_does_not_deform() {
        let mut skin = SkinInstance::new("s", 1);
        let rest_model = Mat4::IDENTITY;
        let joint_rest = translation(0.0, 2.0, 0.0);
        skin.add_joint(2, 0, "Root/Joint", joint_rest, rest_model);

        let scaled = Mat4::from_scale(Vec3::splat(2.0));
        skin.solve(scaled, |_| Some(scaled * joint_rest));
        assert!(skin.max_deviation() < 1e-5, "整体缩放不应产生形变");
        let p = Vec3::new(0.0, 1.0, 0.0);
        let out = scaled.transform_point3(skin.joint_matrices[0].transform_point3(p));
        assert!((out - Vec3::new(0.0, 2.0, 0.0)).length() < 1e-5, "{out:?}");
    }
}

#[cfg(test)]
mod ibm_tests {
    use super::*;
    use glam::Vec3;

    /// 带资产 IBM 的关节：`world = X · (Σ w M p)` 应等于 `B_now · IBM · p`。
    #[test]
    fn asset_inverse_bind_matches_reference_joint_matrix() {
        let mut skin = SkinInstance::new("s", 1);
        let pair = Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0));
        let ibm = pair.inverse();
        skin.add_joint_with_inverse_bind(2, 0, "Root/Joint", pair, Mat4::IDENTITY, ibm);
        // 静止态：rel = B_rest，world = X · rel · ibm = 单位阵
        skin.solve_from_relative(&[pair]);
        let p = Vec3::new(0.2, 0.4, 0.6);
        let out = skin.joint_matrices[0].transform_point3(p);
        assert!((out - p).length() < 1e-5, "{out:?}");
        // 关节平移 +1：顶点跟着 +1
        let moved = Mat4::from_translation(Vec3::new(2.0, 2.0, 3.0));
        skin.solve_from_relative(&[moved]);
        let out = skin.joint_matrices[0].transform_point3(p);
        assert!(
            (out - (p + Vec3::new(1.0, 0.0, 0.0))).length() < 1e-5,
            "{out:?}"
        );
    }
}
