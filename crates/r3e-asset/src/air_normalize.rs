//! AIR 单位 / 轴向自检与规范化（方案 §6.1，G1）。
//!
//! # 背景
//!
//! ai-ide `asset3d` 插件的 AIR 声明了 `units = { meters_per_unit: 1.0, up_axis: "+Y" }`，
//! 但同批打包产物实际仍是源资产的原生单位 / 轴向（`source.native_unit_meters = 0.01`、
//! `source.native_up_axis = "+Z"`），且引擎此前完全不消费 `units`，直接渲染会巨大且躺倒。
//!
//! # 判据（不按绝对身高裁定，避免误伤大 / 小体型角色）
//!
//! 1. **声明是否可信**：`units` 与包自带 `source.native_*` 自洽（尺度换算比在
//!    0.1..10 且轴向一致）即视为正确声明，不做任何变换；两者明显冲突才判「声明未生效」。
//! 2. **校正范围**：冲突时按 `source.native_*` 构造源空间 → 引擎约定（米、+Y up、
//!    +Z front）的相似变换 `S`（`+Z` up 的包取 `(x, y, z) → (x, z, -y) × scale`）。
//!    再看**骨架绑定世界**与**网格几何**各自的最长跨度轴：
//!    * 骨架已是 Y-up、网格还是 Z-up → 生成器只把换算烘焙进了根节点（本包实测：
//!      node0 = 绕 X -90° + scale 0.01），**只变换网格几何**（顶点 / 法线 / 切线 /
//!      morph / AABB）；节点、动画局部 TRS、逆绑定矩阵经节点链已是引擎空间，不再重复变换；
//!    * 骨架与网格都还是 Z-up → 整包都在源空间，**骨架侧与网格侧同乘 S**
//!      （节点 TRS、动画平移 / 旋转、IBM、网格几何、morph、collider tail）；
//!    * 两侧都已 Y-up 或主导轴混杂 → 不改数据，只给出告警（不猜）。
//! 3. 校正后再用校正后的网格 AABB 与骨架 AABB 做量级自洽检查（各轴尺寸比在 10 倍内），
//!    不自洽则放弃校正并告警。缺 `source` 元数据（或轴向不受支持）时同样保持原值 + 告警。
//!
//! `AirDoc` 本身不被改写（[`analyze`] 返回只读计划，转换层按计划逐项生成 `AssetEntry`）。

use r3e_core::morph::{MorphSet, MorphTarget};
use r3e_core::{Mat4, Quat, Vec3};

use crate::air_import::{AirDoc, AirMesh, AirMorphTarget, AirNode};

/// 校正模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalizeMode {
    /// 声明可信或无法自洽校正：不做任何变换。
    None,
    /// 骨架 / IBM / 动画已是引擎空间，只校正网格几何（顶点 / 法线 / morph / AABB）。
    GeometryOnly,
    /// 骨架与网格都停在源空间：两侧同乘源空间无关变换。
    SkeletonAndGeometry,
}

/// 源轴向 → 引擎轴向的转换。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisFix {
    /// 轴向已一致（+Y up）。
    None,
    /// 源 +Z up / -Y front → 引擎 +Y up / +Z front：`(x, y, z) → (x, z, -y)`。
    ZUpToYUp,
}

/// 轴对齐包围盒（`min` / `max`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Aabb {
    fn from_points(points: impl Iterator<Item = [f32; 3]>) -> Option<Self> {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let mut any = false;
        for p in points {
            if !p.iter().all(|v| v.is_finite()) {
                continue;
            }
            any = true;
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        any.then_some(Self { min, max })
    }

    /// 三轴尺寸。
    pub fn size(&self) -> [f32; 3] {
        [
            self.max[0] - self.min[0],
            self.max[1] - self.min[1],
            self.max[2] - self.min[2],
        ]
    }

    /// 最长跨度所在轴：0 = X / 1 = Y / 2 = Z。
    pub fn dominant_axis(&self) -> usize {
        let s = self.size();
        if s[1] >= s[0] && s[1] >= s[2] {
            1
        } else if s[0] >= s[2] {
            0
        } else {
            2
        }
    }
}

/// 网格几何校正产物（顶点 / 法线 / AABB）。
#[derive(Debug, Clone)]
pub struct NormalizedGeometry {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
}

/// 校正计划（[`analyze`] 的只读产物）。
#[derive(Debug, Clone)]
pub struct AirNormalizePlan {
    pub declared_meters_per_unit: f32,
    pub declared_up_axis: String,
    pub declared_front_axis: String,
    pub source_native_unit_meters: Option<f32>,
    pub source_native_up_axis: Option<String>,
    /// 声明与源元数据是否明显冲突（「声明未生效」的判定）。
    pub metadata_mismatch: bool,
    /// 实际采用的校正模式。
    pub mode: NormalizeMode,
    /// 采用的轴向转换。
    pub axis: AxisFix,
    /// 采用的尺度（`mode == None` 时恒为 1.0）。
    pub scale: f32,
    /// 校正前网格 AABB（原始坐标）。
    pub mesh_before: Option<Aabb>,
    /// 校正后网格 AABB（`mode == None` 时等于 `mesh_before`）。
    pub mesh_after: Option<Aabb>,
    /// 骨架绑定世界 AABB（节点层级当前坐标）。
    pub skeleton: Option<Aabb>,
    /// 未校正 / 放弃校正时的原因说明。
    pub warning: Option<String>,
}

impl AirNormalizePlan {
    /// 是否不做任何变换。
    pub fn is_identity(&self) -> bool {
        self.mode == NormalizeMode::None
    }

    /// 是否判定为「声明错标并已校正」。
    pub fn unit_mismatch(&self) -> bool {
        self.metadata_mismatch && self.mode != NormalizeMode::None
    }

    /// 是否需要变换网格几何（顶点 / 法线 / morph / AABB）。
    pub fn transforms_geometry(&self) -> bool {
        self.mode != NormalizeMode::None
    }

    /// 是否需要变换骨架侧（节点 TRS / 动画 / IBM / collider tail）。
    pub fn transforms_skeleton(&self) -> bool {
        self.mode == NormalizeMode::SkeletonAndGeometry
    }

    /// 轴向转换的旋转四元数。
    pub fn axis_quat(&self) -> Quat {
        match self.axis {
            AxisFix::None => Quat::IDENTITY,
            // 绕 X -90°：+Z up → +Y up，-Y front → +Z front。
            AxisFix::ZUpToYUp => Quat::from_xyzw(
                -std::f32::consts::FRAC_1_SQRT_2,
                0.0,
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
            ),
        }
    }

    /// 相似变换矩阵（仅当 `mode != None` 时可能非单位阵）：`scale × 轴向旋转`，无平移。
    pub fn matrix(&self) -> Mat4 {
        if self.mode == NormalizeMode::None {
            return Mat4::IDENTITY;
        }
        Mat4::from_scale_rotation_translation(Vec3::splat(self.scale), self.axis_quat(), Vec3::ZERO)
    }

    /// 变换一个位置 / 平移向量到引擎空间。
    pub fn point(&self, p: [f32; 3]) -> [f32; 3] {
        if self.mode == NormalizeMode::None {
            return p;
        }
        let s = self.scale;
        match self.axis {
            AxisFix::None => [p[0] * s, p[1] * s, p[2] * s],
            AxisFix::ZUpToYUp => [p[0] * s, p[2] * s, -p[1] * s],
        }
    }

    /// 变换一个 AABB（8 个角点过 [`Self::point`] 后取 min/max）。
    pub fn bounds(&self, min: [f32; 3], max: [f32; 3]) -> ([f32; 3], [f32; 3]) {
        transform_aabb(self, min, max)
    }

    /// 网格几何校正产物。
    pub fn geometry(&self, mesh: &AirMesh) -> NormalizedGeometry {
        if self.mode == NormalizeMode::None {
            return NormalizedGeometry {
                positions: mesh.positions.clone(),
                normals: mesh.normals.clone(),
                aabb_min: mesh.aabb_min,
                aabb_max: mesh.aabb_max,
            };
        }
        let (aabb_min, aabb_max) = self.bounds(mesh.aabb_min, mesh.aabb_max);
        NormalizedGeometry {
            positions: mesh.positions.iter().map(|p| self.point(*p)).collect(),
            normals: mesh.normals.iter().map(|n| self.direction(*n)).collect(),
            aabb_min,
            aabb_max,
        }
    }

    /// 把 AIR 形变目标转成引擎 `MorphTarget`（增量位置 / 法线随几何一起校正）。
    pub fn morph_target(&self, target: &AirMorphTarget) -> MorphTarget {
        let positions = if self.transforms_geometry() {
            target.positions.iter().map(|p| self.point(*p)).collect()
        } else {
            target.positions.clone()
        };
        let mut morph = MorphTarget::new(target.name.clone(), positions);
        if let Some(normals) = &target.normals {
            let normals = if self.transforms_geometry() {
                normals.iter().map(|n| self.direction(*n)).collect()
            } else {
                normals.clone()
            };
            morph = morph.with_normals(normals);
        }
        morph
    }

    /// 构建网格的 `MorphSet`（找不到 `morph_sets` 记录时给空集）。
    pub fn morph_set(&self, doc: &AirDoc, mesh_index: usize) -> MorphSet {
        doc.morph_sets
            .iter()
            .find(|set| set.mesh == mesh_index as u32)
            .map(|set| {
                MorphSet::new(
                    set.targets
                        .iter()
                        .map(|target| self.morph_target(target))
                        .collect(),
                )
            })
            .unwrap_or_default()
    }

    /// 节点位置 / 旋转校正（整包源空间时生效；GeometryOnly 原样返回）。
    pub fn node_parts(&self, node: &AirNode) -> ([f32; 3], [f32; 4]) {
        if self.transforms_skeleton() {
            (self.point(node.position), self.quat(node.rotation))
        } else {
            (node.position, node.rotation)
        }
    }

    /// 节点本地 TRS 矩阵（列主序元数据用）。
    pub fn node_local_matrix(&self, node: &AirNode) -> Mat4 {
        let (position, rotation) = self.node_parts(node);
        let quat = Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]);
        let quat = if quat.is_finite() && quat.length_squared() > 1e-12 {
            quat.normalize()
        } else {
            Quat::IDENTITY
        };
        Mat4::from_scale_rotation_translation(Vec3::from(node.scale), quat, Vec3::from(position))
    }

    /// 骨架 bind 世界矩阵校正（整包源空间时左乘相似变换）。
    pub fn bind_world(&self, bind_world: Mat4) -> Mat4 {
        if self.transforms_skeleton() && bind_world.is_finite() {
            self.matrix() * bind_world
        } else {
            bind_world
        }
    }

    /// 动画关键帧的局部平移 / 旋转校正；`None` 表示该属性缺轨，沿用已转换的绑定姿态默认值。
    pub fn local_trs(
        &self,
        sampled_position: Option<[f32; 3]>,
        sampled_rotation: Option<[f32; 4]>,
        default_position: [f32; 3],
        default_rotation: [f32; 4],
    ) -> ([f32; 3], [f32; 4]) {
        let position = match sampled_position {
            Some(p) if self.transforms_skeleton() => self.point(p),
            Some(p) => p,
            None => default_position,
        };
        let rotation = match sampled_rotation {
            Some(q) if self.transforms_skeleton() => self.quat(q),
            Some(q) => q,
            None => default_rotation,
        };
        (position, rotation)
    }

    /// collider tail 校正（按源空间偏移处理；GeometryOnly 也随校正生效）。
    pub fn collider_tail(&self, tail: [f32; 3]) -> [f32; 3] {
        if self.transforms_geometry() {
            self.point(tail)
        } else {
            tail
        }
    }

    /// 变换一个方向向量（法线）：只旋转并归一化，不带平移 / 尺度。
    pub fn direction(&self, n: [f32; 3]) -> [f32; 3] {
        if self.mode == NormalizeMode::None {
            return n;
        }
        let out = match self.axis {
            AxisFix::None => n,
            AxisFix::ZUpToYUp => [n[0], n[2], -n[1]],
        };
        let len = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2]).sqrt();
        if len > 1e-12 {
            [out[0] / len, out[1] / len, out[2] / len]
        } else {
            out
        }
    }

    /// 变换一个局部旋转四元数：`R_axis × q`。
    pub fn quat(&self, q: [f32; 4]) -> [f32; 4] {
        if self.mode == NormalizeMode::None || self.axis == AxisFix::None {
            return q;
        }
        let q = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
        let out = self.axis_quat() * q;
        [out.x, out.y, out.z, out.w]
    }
}

/// 变换 AABB：8 个角点过 `point` 后取 min/max。
fn transform_aabb(plan: &AirNormalizePlan, min: [f32; 3], max: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    if plan.mode == NormalizeMode::None {
        return (min, max);
    }
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for ix in 0..2 {
        for iy in 0..2 {
            for iz in 0..2 {
                let p = plan.point([
                    if ix == 0 { min[0] } else { max[0] },
                    if iy == 0 { min[1] } else { max[1] },
                    if iz == 0 { min[2] } else { max[2] },
                ]);
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
    }
    (lo, hi)
}

/// 骨架绑定世界 AABB（节点局部 TRS 沿父链累乘得到的各节点世界位置）。
fn skeleton_aabb(doc: &AirDoc) -> Option<Aabb> {
    if doc.nodes.is_empty() {
        return None;
    }
    let by_index: std::collections::HashMap<u32, usize> = doc
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.index, i))
        .collect();
    let mut memo: std::collections::HashMap<u32, Mat4> = std::collections::HashMap::new();
    let mut points: Vec<[f32; 3]> = Vec::with_capacity(doc.nodes.len());
    for node in &doc.nodes {
        // 沿父链上溯，把尚未求出的祖先压栈，再自顶向下累乘
        let mut chain: Vec<u32> = Vec::new();
        let mut cur = node.index;
        let mut guard = 0usize;
        while !memo.contains_key(&cur) && guard < 64 {
            guard += 1;
            let Some(&i) = by_index.get(&cur) else {
                break;
            };
            chain.push(cur);
            match doc.nodes[i].parent {
                Some(p) if p != cur => cur = p,
                _ => break,
            }
        }
        for &idx in chain.iter().rev() {
            let Some(&i) = by_index.get(&idx) else {
                continue;
            };
            let n = &doc.nodes[i];
            let local = Mat4::from_scale_rotation_translation(
                Vec3::from(n.scale),
                sanitize_quat(n.rotation),
                Vec3::from(n.position),
            );
            let world = match n.parent {
                Some(p) if p != idx => match memo.get(&p) {
                    Some(pw) => *pw * local,
                    None => local,
                },
                _ => local,
            };
            memo.insert(idx, world);
        }
        if let Some(w) = memo.get(&node.index) {
            points.push([w.w_axis.x, w.w_axis.y, w.w_axis.z]);
        }
    }
    Aabb::from_points(points.into_iter())
}

fn sanitize_quat(q: [f32; 4]) -> Quat {
    let quat = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    if quat.is_finite() && quat.length_squared() > 1e-12 {
        quat.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// 网格几何 AABB（优先由顶点求得，顶点为空时退回声明 AABB）。
fn mesh_aabb(doc: &AirDoc) -> Option<Aabb> {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for mesh in &doc.meshes {
        if !mesh.positions.is_empty() {
            for p in &mesh.positions {
                if !p.iter().all(|v| v.is_finite()) {
                    continue;
                }
                any = true;
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        } else if mesh
            .aabb_min
            .iter()
            .chain(mesh.aabb_max.iter())
            .all(|v| v.is_finite())
        {
            any = true;
            for k in 0..3 {
                lo[k] = lo[k].min(mesh.aabb_min[k]);
                hi[k] = hi[k].max(mesh.aabb_max[k]);
            }
        }
    }
    any.then_some(Aabb { min: lo, max: hi })
}

/// 校正后网格 AABB 与目标骨架 AABB 的量级自洽（各轴尺寸比在 10 倍内）。
///
/// 阈值放得较宽：网格含武器 / 披风等附着物时会比骨头包围盒长出一截（本包大剑让 z 轴
/// 网格/骨架比达到约 5.5 倍）；这里只需拦住「厘米当米 / 米当厘米」这类 100 倍级错误。
fn sizes_aligned(mesh: &Aabb, skel: &Aabb) -> bool {
    let ms = mesh.size();
    let ss = skel.size();
    for k in 0..3 {
        // 某轴在两侧都退化（例如单平面 / 纯直线骨架）时跳过该轴
        if ms[k] <= 1e-6 && ss[k] <= 1e-6 {
            continue;
        }
        let big = ms[k].max(ss[k]);
        let small = ms[k].min(ss[k]);
        if small <= 1e-6 || big / small > 10.0 {
            return false;
        }
    }
    true
}

/// 加载期告警：放弃校正或判定错标并校正时各记一条 `log::warn`。
pub fn log_report(source_path: &str, plan: &AirNormalizePlan) {
    if let Some(warning) = &plan.warning {
        log::warn!("AIR `{source_path}` 单位/轴向：{warning}");
    }
    if plan.unit_mismatch() {
        log::warn!(
            "AIR `{source_path}` 单位/轴向声明不可信（声明 {} m/unit、up {}、front {}；源 {} m/unit、up {}），已按源元数据校正（模式 {:?}，轴向 {:?}，尺度 {}）",
            plan.declared_meters_per_unit,
            plan.declared_up_axis,
            plan.declared_front_axis,
            plan.source_native_unit_meters.unwrap_or(f32::NAN),
            plan.source_native_up_axis.as_deref().unwrap_or("?"),
            plan.mode,
            plan.axis,
            plan.scale,
        );
    }
}

/// 分析一份 AIR 文档，给出单位 / 轴向校正计划（只读，不改 `doc`）。
pub fn analyze(doc: &AirDoc) -> AirNormalizePlan {
    let declared_scale = doc.units.meters_per_unit;
    let declared_up = doc.units.up_axis.clone();
    let declared_front = doc.units.front_axis.clone();
    let src_scale = doc
        .source
        .native_unit_meters
        .filter(|s| s.is_finite() && *s > 0.0);
    let src_up = doc
        .source
        .native_up_axis
        .clone()
        .filter(|s| matches!(s.as_str(), "+Y" | "+Z"));

    let scale_mismatch = match src_scale {
        Some(s) if declared_scale.is_finite() && declared_scale > 0.0 => {
            let ratio = declared_scale / s;
            ratio > 10.0 || ratio < 0.1
        }
        _ => false,
    };
    let axis_mismatch = match &src_up {
        Some(s) => !declared_up.eq_ignore_ascii_case(s),
        None => false,
    };
    let metadata_mismatch = scale_mismatch || axis_mismatch;

    let skeleton = skeleton_aabb(doc);
    let mesh_before = mesh_aabb(doc);
    let mut plan = AirNormalizePlan {
        declared_meters_per_unit: declared_scale,
        declared_up_axis: declared_up,
        declared_front_axis: declared_front,
        source_native_unit_meters: doc.source.native_unit_meters,
        source_native_up_axis: doc.source.native_up_axis.clone(),
        metadata_mismatch,
        mode: NormalizeMode::None,
        axis: AxisFix::None,
        scale: 1.0,
        mesh_before,
        mesh_after: mesh_before,
        skeleton,
        warning: None,
    };
    if !metadata_mismatch {
        return plan;
    }

    let Some(src_scale) = src_scale else {
        plan.warning = Some(
            "声明与源元数据冲突，但缺少 source.native_unit_meters，无法确定校正尺度（保持原值）"
                .into(),
        );
        return plan;
    };
    let Some(src_up) = src_up else {
        plan.warning =
            Some("声明与源元数据冲突，但缺少或不支持 source.native_up_axis（保持原值）".into());
        return plan;
    };
    let axis = match src_up.as_str() {
        "+Z" => AxisFix::ZUpToYUp,
        _ => AxisFix::None,
    };
    plan.scale = src_scale;
    plan.axis = axis;

    let mode = match (mesh_before, skeleton) {
        (Some(mesh), Some(skel)) => match (skel.dominant_axis(), mesh.dominant_axis()) {
            (1, 2) => NormalizeMode::GeometryOnly,
            (2, 2) => NormalizeMode::SkeletonAndGeometry,
            (1, 1) => {
                plan.warning = Some(
                    "声明与源元数据冲突，但骨架与网格均已是最长轴 +Y：疑似仅元数据错标，保持原值"
                        .into(),
                );
                NormalizeMode::None
            }
            (s, m) => {
                plan.warning = Some(format!(
                    "无法判定校正范围：骨架主导轴 {s}、网格主导轴 {m}（保持原值）"
                ));
                NormalizeMode::None
            }
        },
        (Some(_), None) => NormalizeMode::GeometryOnly,
        (None, Some(_)) => NormalizeMode::SkeletonAndGeometry,
        (None, None) => {
            plan.warning = Some("声明与源元数据冲突，但既无网格也无节点（保持原值）".into());
            NormalizeMode::None
        }
    };

    if mode != NormalizeMode::None {
        plan.mode = mode;
        let after = mesh_before.map(|m| {
            let (lo, hi) = transform_aabb(&plan, m.min, m.max);
            Aabb { min: lo, max: hi }
        });
        let target_skel = match (mode, skeleton) {
            (NormalizeMode::SkeletonAndGeometry, Some(s)) => {
                let (lo, hi) = transform_aabb(&plan, s.min, s.max);
                Some(Aabb { min: lo, max: hi })
            }
            (_, s) => s,
        };
        let aligned = match (after, target_skel) {
            (Some(m), Some(s)) => sizes_aligned(&m, &s),
            _ => true,
        };
        if !aligned {
            plan.mode = NormalizeMode::None;
            plan.axis = AxisFix::None;
            plan.scale = 1.0;
            plan.warning = Some(format!(
                "按源元数据校正后网格与骨架量级不自洽（模式 {mode:?}），放弃校正（保持原值）"
            ));
        } else {
            plan.mesh_after = after;
        }
    }
    if plan.mode == NormalizeMode::None {
        plan.axis = AxisFix::None;
        plan.scale = 1.0;
    }
    plan
}
