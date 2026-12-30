//! 面骨几何适配：把 23 根 `face_*` 的模板布局贴合到**任意**人形头部。
//!
//! 设计要点（区别于「模板偏移按标量 scale 缩放」的旧做法）：
//!
//! 1. **朝向**不硬编码。按证据强度依次尝试：眼/牙材质名 → 成对近球形小岛（眼球）→
//!    头部前后突出度，给出置信度与来源，允许用 [`FaceFitOptions::facing`] 覆盖。
//!    突出度判据封顶 0.55：头发/兜帽常比鼻尖更突出（实测 mote3 后脑比鼻尖多 36 mm），
//!    单靠它必然判反，只留作兜底线索。
//! 2. **尺度各向异性**。模板 23 根骨在「左-上-前」局部基下的包围盒与本模型头部包围盒
//!    各轴独立线性映射，头宽/头高/头深比例不同的角色不会把面骨拉成一张扁平的脸。
//! 3. **表面吸附**。映射后的骨端点用 BVH 最近点吸到皮下 `inset` 米处，并回报吸附前的
//!    离体距离，作为「这条骨到底有没有落在几何上」的量化证据——补「校验静默通过 ≠ 对齐正确」的坑。
use glam::Vec3;
use nh_core::{Error, Result};
use nh_face::FACE_BONES;
use nh_mesh::{Material, MeshLod, SurfaceIndex};
use nh_skeleton::Skeleton;

/// 面骨适配参数。
#[derive(Clone, Debug)]
pub struct FaceFitOptions {
    /// 宿主头部骨名，UE 骨架里是 `head`。
    pub head_bone: String,
    /// 强制指定世界前方向（+Z 为脸）。`None` 时自动推断。
    pub facing: Option<Vec3>,
    /// 吸附后骨端点距表面的深度（米），落在皮下而不是紧贴表皮。
    pub inset: f32,
    /// 参与头部统计的顶点占比（离 head 骨最近的前 P% 顶点）。
    pub head_ratio: f32,
    /// 是否做表面吸附（`false` 时只做线性映射，用于纯几何对照）。
    pub snap: bool,
    /// 吸附搜索上限：离表面超过该距离视为模板映射明显跑偏，不吸附只记录。
    pub max_snap: f32,
}

impl Default for FaceFitOptions {
    fn default() -> Self {
        Self {
            head_bone: "head".to_string(),
            facing: None,
            inset: 0.012,
            head_ratio: 0.08,
            snap: true,
            max_snap: 0.09,
        }
    }
}

/// 单根面骨的目标位置。
#[derive(Clone, Debug)]
pub struct FaceBoneTarget {
    pub name: String,
    pub parent: String,
    /// 按本模型头尺度换算后的位置（吸附前）。
    pub mapped: Vec3,
    /// 最终世界坐标（吸附后）。
    pub world: Vec3,
    /// 吸附前位置到网格表面的距离（米）。
    pub gap: f32,
    /// 是否被吸附改写。
    pub snapped: bool,
}

/// 面骨适配结果。
#[derive(Clone, Debug)]
pub struct FaceFitPlan {
    pub head_origin: Vec3,
    pub head_center: Vec3,
    pub up: Vec3,
    pub left: Vec3,
    pub front: Vec3,
    /// 前方向来源：`material` / `convexity` / `override`。
    pub facing_source: String,
    /// 前方向置信度 `[0,1]`。
    pub facing_confidence: f32,
    /// 头部包围盒尺寸（左-上-前 局部基）。
    pub head_size: Vec3,
    /// 模板 23 根骨的包围盒尺寸。
    pub template_size: Vec3,
    /// 各轴缩放系数。
    pub scale: Vec3,
    pub targets: Vec<FaceBoneTarget>,
    pub notes: Vec<String>,
}

impl FaceFitPlan {
    /// 按名查询目标。
    pub fn target(&self, name: &str) -> Option<&FaceBoneTarget> {
        self.targets.iter().find(|t| t.name == name)
    }

    /// 面骨离体距离中位数（米）：贴合度体检主指标。
    pub fn median_gap(&self) -> f32 {
        median(self.targets.iter().map(|t| t.gap).collect())
    }
}

/// 模板 23 根骨在「相对 head」坐标系里的累积偏移。
///
/// `FACE_BONES` 的 `offset` 相对**父骨**声明，这里按父先子后累加成相对 head 的位置。
pub fn template_layout() -> Vec<(String, String, Vec3)> {
    let mut acc: Vec<(String, Vec3)> = vec![("head".to_string(), Vec3::ZERO)];
    let mut out = Vec::with_capacity(FACE_BONES.len());
    for def in FACE_BONES.iter() {
        let parent = acc
            .iter()
            .find(|(n, _)| n == def.parent)
            .map(|(_, v)| *v)
            .unwrap_or(Vec3::ZERO);
        let world = parent + def.offset;
        acc.push((def.name.to_string(), world));
        out.push((def.name.to_string(), def.parent.to_string(), world));
    }
    out
}

/// 规划 23 根面骨的目标位置。
pub fn plan_face(
    mesh: &MeshLod,
    materials: &[Material],
    skeleton: &Skeleton,
    opts: &FaceFitOptions,
) -> Result<FaceFitPlan> {
    let head = skeleton
        .find(&opts.head_bone)
        .ok_or_else(|| Error::Skeleton(format!("face fit: 头骨 `{}` 不存在", opts.head_bone)))?;
    let head_origin = skeleton.rest_global_of(head).translation;
    if mesh.vertices.is_empty() {
        return Err(Error::Mesh("face fit: 网格没有顶点".into()));
    }

    // ---- 1. 头部顶点集：离 head 骨最近的前 P%，半径取 96 分位（抗发际/配饰离群）
    let mut by_dist: Vec<(f32, usize)> = mesh
        .vertices
        .iter()
        .enumerate()
        .map(|(i, v)| (v.position.distance(head_origin), i))
        .collect();
    by_dist.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let k = ((mesh.vertices.len() as f32 * opts.head_ratio) as usize)
        .max(64)
        .min(mesh.vertices.len());
    let head_pts: Vec<Vec3> = by_dist[..k]
        .iter()
        .map(|&(_, i)| mesh.vertices[i].position)
        .collect();
    let centroid = mean(&head_pts);
    // 颅腔中心用包围盒中心，不用顶点均值：脸侧顶点比后脑密 3 倍，均值会被拽向前方，
    // 把「眼球比颅腔中心靠前多少」从 66 mm 压成 13 mm（历史踩坑：判据因此失真）。
    let skull_center = bbox_center(&head_pts);
    let head_radius = percentile_dist(&head_pts, &centroid, 0.96).max(1e-3);

    // ---- 2. 局部基：上 = 颈→头（退化 +Y），左 = 左右耳骨连线（退化 +X）
    let up = axis_from(skeleton, "neck_01", &opts.head_bone).unwrap_or(Vec3::Y);
    let left_raw = match (skeleton.find("face_ear_l"), skeleton.find("face_ear_r")) {
        (Some(l), Some(r)) => {
            let p = skeleton.rest_global_of(l).translation - skeleton.rest_global_of(r).translation;
            if p.length_squared() > 1e-10 {
                Some(p.normalize())
            } else {
                None
            }
        }
        _ => None,
    };
    let left_hint = left_raw.unwrap_or(Vec3::X);

    // ---- 3. 前方向 + 器官地标
    let facing = resolve_facing(
        mesh,
        materials,
        &centroid,
        &skull_center,
        head_radius,
        up,
        left_hint,
        opts,
    );
    let facing_source = facing.source.clone();
    let facing_confidence = facing.confidence;
    let mut notes = facing.notes.clone();

    // 正交化，保证右手系 front = left x up
    let front = (facing.front - up * facing.front.dot(up)).normalize_or_zero();
    let front = if front.length_squared() < 0.5 {
        let guess = left_hint.cross(up).normalize_or_zero();
        if guess.length_squared() < 0.5 {
            return Err(Error::Mesh("face fit: 无法建立头部局部基".into()));
        }
        guess
    } else {
        front
    };
    let left = up.cross(front).normalize_or_zero();
    let up = front.cross(left).normalize_or_zero();

    // ---- 4. 头部包围盒与模板包围盒
    let head_size = extent(&head_pts, left, up, front);
    let head_lo = bbox_min_world(&head_pts, left, up, front);
    let layout = template_layout();
    let tpl_pts: Vec<Vec3> = layout.iter().map(|(_, _, v)| *v).collect();
    let tpl_lo = bbox_min(&tpl_pts);
    let template_size = bbox_size(&tpl_pts);
    let mut scale = Vec3::new(
        safe_div(head_size.x, template_size.x),
        safe_div(head_size.y, template_size.y),
        safe_div(head_size.z, template_size.z),
    );

    // 模板里的眼对上界（横向尺度锚）与「眼—耳」垂直距（纵向尺度锚）
    let tpl_of = |want: &str| -> Option<Vec3> {
        layout
            .iter()
            .find(|(n, _, _)| n.eq_ignore_ascii_case(want))
            .map(|(_, _, v)| *v)
    };
    let tpl_eye_mid = match (tpl_of("face_eye_l"), tpl_of("face_eye_r")) {
        (Some(l), Some(r)) => Some((l + r) * 0.5),
        _ => None,
    };
    let tpl_eye_sep = match (tpl_of("face_eye_l"), tpl_of("face_eye_r")) {
        (Some(l), Some(r)) => Some((r.x - l.x).abs()),
        _ => None,
    };

    // ---- 5. 映射原点：有眼对时锚在「实测眼睛中点」，否则退回包围盒左下角
    //
    // 为什么不能只用包围盒：头部点云含脖子/发际，包围盒被撑大（mote3 头高 0.180 m，
    // 真实眼高只占包围盒 87%），模板整张脸按包围盒缩放会把眼骨压低 20~30 mm，
    // 眼球旋转枢轴一错，眨眼/转睛的视觉就差得很明显。
    let mut anchor = head_lo;
    let mut tpl_anchor = tpl_lo;
    if let Some((a, b)) = facing.eye_pair {
        let eye_mid = (a + b) * 0.5;
        let sep = (a - b).dot(left).abs();
        if let (Some(sep), Some(tpl_sep)) = (Some(sep), tpl_eye_sep) {
            if sep > 1e-4 && tpl_sep > 1e-4 {
                let s = sep / tpl_sep;
                if (0.4..=2.5).contains(&s) {
                    scale.x = s;
                }
            }
        }
        anchor = eye_mid;
        tpl_anchor = tpl_eye_mid.unwrap_or(tpl_lo);
        notes.push(format!(
            "面骨映射锚定实测眼睛中点 ({:+.3},{:+.3},{:+.3})，尺度 {:.2}/{:.2}/{:.2}",
            eye_mid.x, eye_mid.y, eye_mid.z, scale.x, scale.y, scale.z
        ));
    }

    // ---- 6. 表面索引（脸皮可能与头发/眼牙共用同一网格）
    let surface = build_surface(mesh)?;

    // 鼻尖 = 中线附近沿 front 最突出的点。鼻子是整张脸最凸的语义地标，
    // 模板里鼻骨离眼只有 12 mm（mote3 实测 45 mm），靠仿射缩放没法对上，必须实测覆盖。
    let nose_tip = {
        let mut best: Option<(f32, Vec3)> = None;
        let side_lim = head_radius * 0.22;
        // 用全网格而非头部子集：鼻子常是独立 mesh/材质，离 head 骨远，会被 head_pts 的前 8% 截掉。
        for v in mesh.vertices.iter() {
            let p = &v.position;
            let r = *p - skull_center;
            if r.length() > head_radius * 1.2 {
                continue;
            }
            if (r - up * r.dot(up) - front * r.dot(front)).length() > side_lim {
                continue;
            }
            let d = r.dot(front);
            if best.map(|(bd, _)| d > bd).unwrap_or(true) {
                best = Some((d, *p));
            }
        }
        best.map(|(_, p)| p)
    };
    if let Some(p) = nose_tip {
        notes.push(format!(
            "鼻骨按中线最突出点定位 ({:+.3},{:+.3},{:+.3})",
            p.x, p.y, p.z
        ));
    }

    // 这些骨的位置由地标/颅腔直接给出，绝不做表面吸附：
    // 眼骨枢轴必须在眼球球心（吸附会把它拽到眼球表面，转睛时眼球会甩出去），
    // 耳骨枢轴在耳廓质心，face_root 是整棵面骨子树的原点（放颅腔中心）。
    let anchored_bone = |name: &str| -> bool {
        matches!(
            name,
            "face_root" | "face_eye_l" | "face_eye_r" | "face_ear_l" | "face_ear_r" | "face_nose"
        )
    };

    let mut targets = Vec::with_capacity(layout.len());
    for (name, parent, tpl) in layout {
        let mut mapped = anchor
            + left * ((tpl.x - tpl_anchor.x) * scale.x)
            + up * ((tpl.y - tpl_anchor.y) * scale.y)
            + front * ((tpl.z - tpl_anchor.z) * scale.z);

        // 地标覆盖：眼骨 / 耳骨 / 面骨根
        let name_ref = name.as_str();
        if let Some((a, b)) = facing.eye_pair {
            let eye_mid = (a + b) * 0.5;
            let (el, er) = if (a - eye_mid).dot(left) < 0.0 {
                (a, b)
            } else {
                (b, a)
            };
            match name_ref {
                "face_eye_l" => mapped = el,
                "face_eye_r" => mapped = er,
                _ => {}
            }
        }
        if let Some((el, er)) = facing.ear_pair {
            match name_ref {
                "face_ear_l" => mapped = el,
                "face_ear_r" => mapped = er,
                _ => {}
            }
        }
        if name_ref == "face_root" {
            mapped = skull_center;
        }
        if name_ref == "face_nose" {
            if let Some(p) = nose_tip {
                mapped = p;
            }
        }

        let mut world = mapped;
        let mut gap = f32::INFINITY;
        let mut snapped = false;
        if let Some(surface) = surface.as_ref() {
            let hit = surface.query(mapped);
            gap = hit.distance;
            if !anchored_bone(name_ref)
                && opts.snap
                && hit.distance <= opts.max_snap
                && hit.normal.length_squared() > 0.5
            {
                // 法线朝外：沿 -normal 走到皮下 inset 米
                world = hit.closest - hit.normal * opts.inset;
                snapped = true;
            }
        }
        targets.push(FaceBoneTarget {
            name,
            parent,
            mapped,
            world,
            gap,
            snapped,
        });
    }

    let anchored_count = targets
        .iter()
        .filter(|t| anchored_bone(t.name.as_str()))
        .count();
    if anchored_count > 0 {
        notes.push(format!(
            "{anchored_count} 根骨按地标/颅腔中心定位，不做表面吸附（眼骨在眼球球心、耳骨在耳廓质心、face_root 在颅腔中心）"
        ));
    }
    let unsnapped: Vec<&str> = targets
        .iter()
        .filter(|t| !t.snapped && !anchored_bone(t.name.as_str()))
        .map(|t| t.name.as_str())
        .collect();
    if !unsnapped.is_empty() {
        notes.push(format!(
            "{} 根骨未吸附（离表面 > {:.3} m 或几何缺失）：{:?}",
            unsnapped.len(),
            opts.max_snap,
            unsnapped
        ));
    }

    Ok(FaceFitPlan {
        head_origin,
        head_center: centroid,
        up,
        left,
        front,
        facing_source,
        facing_confidence,
        head_size,
        template_size,
        scale,
        targets,
        notes,
    })
}

/// 把 plan 写回骨架：面骨世界位置按 plan 更新，rest_local 重算。
pub fn apply_plan(skeleton: &mut Skeleton, plan: &FaceFitPlan) -> Result<()> {
    let mut globals = skeleton.rest_global().to_vec();
    let mut touched = 0usize;
    for t in plan.targets.iter() {
        if let Some(idx) = skeleton.find(&t.name) {
            globals[idx as usize].translation = t.world;
            touched += 1;
        }
    }
    if touched == 0 {
        return Err(Error::Skeleton("face fit: 骨架里没有任何 face_* 骨".into()));
    }
    let locals = skeleton.compute_locals(&globals);
    skeleton.replace_rest_locals(&locals)?;
    Ok(())
}

// ---------------------------------------------------------------- 内部工具

/// 朝向前方向 + 从几何里捞出来的器官地标。
///
/// 地标既是「朝向」的证据，也是「面骨该落在哪」的锚点：眼球对给出眼骨与横向尺度，
/// 耳对给出耳骨与纵向尺度。两者都不依赖材质名，导出的 GLB 材质常被改名。
struct Facing {
    front: Vec3,
    source: String,
    confidence: f32,
    /// 两个眼球中心（未分左右，按 `left` 轴定序）。
    eye_pair: Option<(Vec3, Vec3)>,
    /// 两耳中心，已按 `left` 轴定序：`.0` 在 left 负侧（对应模板 `face_ear_l`）。
    ear_pair: Option<(Vec3, Vec3)>,
    notes: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn resolve_facing(
    mesh: &MeshLod,
    materials: &[Material],
    centroid: &Vec3,
    skull_center: &Vec3,
    head_radius: f32,
    up: Vec3,
    left_hint: Vec3,
    opts: &FaceFitOptions,
) -> Facing {
    let mut notes = Vec::new();
    let mut out = Facing {
        front: Vec3::Z,
        source: "convexity".to_string(),
        confidence: 0.1,
        eye_pair: None,
        ear_pair: None,
        notes: Vec::new(),
    };
    if let Some(f) = opts.facing {
        out.front = f;
        out.source = "override".to_string();
        out.confidence = 1.0;
        return out;
    }

    // 判据 1：眼/牙材质顶点质心（最强证据，前提是材质名可读）
    if let Some(dir) = feature_material_direction(mesh, materials, centroid, up) {
        out.front = dir;
        out.source = "material".to_string();
        out.confidence = 0.95;
        return out;
    }

    // 判据 2：成对的近球形小岛（眼球/虹膜）——语义上眼睛必在脸上，成对性还能给出左右轴
    let islands = mesh_islands(mesh);
    if let Some(eye) = eyeball_pair(&islands, skull_center, head_radius, up) {
        let (a, b) = eye.centers;
        notes.append(&mut eye.notes.clone());
        // 交叉校验（只调置信度、不改方向）：脸的顶点/细节通常比后脑密。
        let (fv, bv) = front_back_density(mesh, skull_center, head_radius, eye.front);
        let conf = if bv as f32 >= fv as f32 * 1.5 {
            notes.push(format!(
                "前后顶点比 {fv} : {bv} 与眼球对结论冲突，置信降到 0.5"
            ));
            0.5
        } else {
            notes.push(format!("前后顶点比 {fv} : {bv}"));
            eye.confidence
        };
        out.front = eye.front;
        out.source = "eyepair".to_string();
        out.confidence = conf;
        out.eye_pair = Some((a, b));
        // 耳对：眼球对成立时才找，且必须在 `left` 轴上分居两侧
        let left = up.cross(eye.front).normalize_or_zero();
        if let Some((mut pair_notes, l, r)) =
            ear_pair(&islands, *skull_center, head_radius, left, up, &eye)
        {
            notes.append(&mut pair_notes);
            out.ear_pair = Some((l, r));
        }
        out.notes = notes;
        return out;
    }
    notes.push("未找到成对眼球几何（材质名也不可用），退回突出度判据".to_string());

    // 判据 3：头部前后突出度（鼻尖/下巴比枕部更突出）
    //
    // 置信度封顶 0.55：这条判据在有头发/兜帽的资产上会判反——后脑（含头发）比鼻尖更突出，
    // 实测 mote3 中线后侧 +0.1466 m vs 前侧 +0.1008 m。永远不能单独让「朝向判据」通过。
    let base = left_hint.cross(up).normalize_or_zero();
    if base.length_squared() > 0.5 {
        let cloud = head_cloud(mesh, centroid);
        let plus = max_projection(&cloud, base);
        let minus = max_projection(&cloud, -base);
        let conf = ((plus - minus).abs() / plus.max(minus).max(1e-6)).clamp(0.0, 1.0);
        notes.push(format!(
            "前方向按突出度推断：+d {:.4} m / -d {:.4} m，置信 {:.2}（该判据不可信，仅兜底）",
            plus, minus, conf
        ));
        out.front = if plus >= minus { base } else { -base };
        out.source = "convexity".to_string();
        out.confidence = (0.4 + conf).min(0.55);
        out.notes = notes;
        return out;
    }

    notes.push("前方向判据全部失效，退回模板 +Z".to_string());
    out.notes = notes;
    out
}

/// 头部「颅腔中心」= 包围盒中心。
///
/// 不能用顶点均值：人形资产脸侧顶点（眼/嘴/唇/齿）密度远高于后脑，均值会被拉向前方，
/// 让「眼睛比颅腔中心靠前」的偏移量被严重低估。
fn bbox_center(pts: &[Vec3]) -> Vec3 {
    if pts.is_empty() {
        return Vec3::ZERO;
    }
    let lo = pts
        .iter()
        .copied()
        .fold(Vec3::splat(f32::INFINITY), |a, p| a.min(p));
    let hi = pts
        .iter()
        .copied()
        .fold(Vec3::splat(f32::NEG_INFINITY), |a, p| a.max(p));
    (lo + hi) * 0.5
}

fn percentile_dist(pts: &[Vec3], from: &Vec3, q: f32) -> f32 {
    if pts.is_empty() {
        return 0.0;
    }
    let mut d: Vec<f32> = pts.iter().map(|p| p.distance(*from)).collect();
    d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    d[((d.len() as f32 * q) as usize).min(d.len() - 1)]
}

/// 连通块统计（顶点数 / 质心 / 平均半径 / 半径标准差 / 包围盒对角）。
#[derive(Clone, Debug)]
struct Island {
    count: usize,
    center: Vec3,
    mean_radius: f32,
    rms: f32,
    diag: f32,
}

fn uf_find(parent: &mut [u32], mut a: u32) -> u32 {
    while parent[a as usize] != a {
        let gp = parent[parent[a as usize] as usize];
        parent[a as usize] = gp;
        a = gp;
    }
    a
}

/// 按三角连通性切出网格的连通块，并算出每块的球面度相关统计。
fn mesh_islands(mesh: &MeshLod) -> Vec<Island> {
    let n = mesh.vertices.len();
    if n == 0 {
        return Vec::new();
    }
    let mut parent: Vec<u32> = (0..n as u32).collect();
    for section in mesh.sections.iter() {
        // 索引进制必须是 3 的整数倍；尾部残缺那几项按原来的 chunks_exact 语义直接丢弃。
        for tri in section.indices.as_chunks::<3>().0 {
            if tri.iter().any(|&i| i as usize >= n) {
                continue;
            }
            let ra = uf_find(&mut parent, tri[0]);
            let rb = uf_find(&mut parent, tri[1]);
            if ra != rb {
                parent[ra as usize] = rb;
            }
            let rb = uf_find(&mut parent, tri[1]);
            let rc = uf_find(&mut parent, tri[2]);
            if rb != rc {
                parent[rb as usize] = rc;
            }
        }
    }

    let mut slot: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
    let mut group_of: Vec<u32> = Vec::with_capacity(n);
    let mut counts: Vec<u32> = Vec::new();
    for i in 0..n {
        let root = uf_find(&mut parent, i as u32);
        let id = match slot.get(&root) {
            Some(id) => *id,
            None => {
                counts.push(0);
                let id = (counts.len() - 1) as u32;
                slot.insert(root, id);
                id
            }
        };
        counts[id as usize] += 1;
        group_of.push(id);
    }

    let g = counts.len();
    let mut sum = vec![Vec3::ZERO; g];
    for (i, v) in mesh.vertices.iter().enumerate() {
        sum[group_of[i] as usize] += v.position;
    }
    let center: Vec<Vec3> = sum
        .iter()
        .zip(counts.iter())
        .map(|(s, c)| *s / (*c).max(1) as f32)
        .collect();
    let mut rsum = vec![0.0f32; g];
    let mut rsq = vec![0.0f32; g];
    let mut lo = vec![Vec3::splat(f32::INFINITY); g];
    let mut hi = vec![Vec3::splat(f32::NEG_INFINITY); g];
    for (i, v) in mesh.vertices.iter().enumerate() {
        let id = group_of[i] as usize;
        let d = v.position.distance(center[id]);
        rsum[id] += d;
        rsq[id] += d * d;
        lo[id] = lo[id].min(v.position);
        hi[id] = hi[id].max(v.position);
    }

    (0..g)
        .map(|id| {
            let c = counts[id].max(1) as f32;
            let mean_radius = rsum[id] / c;
            let var = (rsq[id] / c - mean_radius * mean_radius).max(0.0);
            Island {
                count: counts[id] as usize,
                center: center[id],
                mean_radius,
                rms: var.sqrt(),
                diag: (hi[id] - lo[id]).length(),
            }
        })
        .collect()
}

struct EyePair {
    front: Vec3,
    confidence: f32,
    centers: (Vec3, Vec3),
    notes: Vec<String>,
}

/// 用**成对的近球形小连通块**推断前方向并给出眼球中心。
///
/// 为什么不再依赖「头部前后突出度」：头发/兜帽常比鼻尖更突出，突出度判据会稳定判反。
/// 眼球对的位置则是语义确定的——眼睛永远在脸上；成对性天然给出左右轴与中线，
/// 中点相对颅腔中心的水平偏移就是前方向。
///
/// 返回 `None` 表示找不到合法配对（交由兜底判据）。
fn eyeball_pair(
    islands: &[Island],
    skull_center: &Vec3,
    head_radius: f32,
    up: Vec3,
) -> Option<EyePair> {
    if islands.len() < 2 {
        return None;
    }
    // 眼球口径：小（8~800 顶点）、半径 3~40 mm、够圆（半径标准差/均值 ≤ 0.22）、
    // 包围盒对角 ≤ 10 cm、且落在头部范围内。耳朵/头发丝会因不圆或过大被排除。
    let cands: Vec<&Island> = islands
        .iter()
        .filter(|i| {
            i.count >= 8
                && i.count <= 800
                && i.mean_radius >= 0.003
                && i.mean_radius <= 0.040
                && i.rms / i.mean_radius.max(1e-6) <= 0.22
                && i.diag <= 0.10
                && i.center.distance(*skull_center) <= head_radius * 1.4
        })
        .collect();
    if cands.len() < 2 {
        return None;
    }

    let mut best: Option<(f32, Vec3, f32, f32, Vec3, Vec3)> = None; // (评分, 前向, 分离, 半径均值, a, b)
    for i in 0..cands.len() {
        for j in (i + 1)..cands.len() {
            let (a, b) = (cands[i], cands[j]);
            let sep = a.center - b.center;
            let hsep = sep - up * sep.dot(up);
            let sep_len = hsep.length();
            // 左右分开、大致同高、尺寸相当、离中线够远——四条一起卡住「真成对」。
            if !(0.02..=0.16).contains(&sep_len) {
                continue;
            }
            if sep.dot(up).abs() > 0.35 * sep.length().max(1e-6) {
                continue;
            }
            let n_ratio = (a.count as f32 / b.count as f32).max(1e-6);
            if !(0.625..=1.6).contains(&n_ratio) {
                continue;
            }
            let r_ratio = (a.mean_radius / b.mean_radius.max(1e-6)).max(1e-6);
            if !(0.7..=1.43).contains(&r_ratio) {
                continue;
            }
            let mid = (a.center + b.center) * 0.5;
            let off = mid - *skull_center;
            let h = off - up * off.dot(up);
            if h.length() < head_radius * 0.25 {
                continue;
            }
            // 左右连线必须与「中线偏移方向」近似垂直：眼睛的连线是横的，脸的朝向是纵的。
            let axis = hsep / sep_len;
            let perp = axis.dot(h.normalize_or_zero()).abs();
            if perp > 0.5 {
                continue;
            }
            let q = 1.0 - 0.5 * (a.rms / a.mean_radius + b.rms / b.mean_radius);
            let score = q + 0.5 * (1.0 - perp) + 0.5 * (sep_len / 0.08).min(1.0);
            if best.map(|(s, ..)| score > s).unwrap_or(true) {
                best = Some((
                    score,
                    h.normalize_or_zero(),
                    sep_len,
                    0.5 * (a.mean_radius + b.mean_radius),
                    a.center,
                    b.center,
                ));
            }
        }
    }

    let (score, front, sep_len, radius, ca, cb) = best?;
    if front.length_squared() < 0.5 {
        return None;
    }
    let mut notes = vec![format!(
        "前方向按眼球对推断：分离 {:.3} m、半径 {:.1} mm、评分 {:.2}",
        sep_len,
        radius * 1000.0,
        score
    )];
    Some(EyePair {
        front,
        confidence: 0.95,
        centers: (ca, cb),
        notes: std::mem::take(&mut notes),
    })
}

/// 用**成对的侧向连通块**找耳朵（捏脸骨 `face_ear_*` 的锚点）。
///
/// 耳朵是耳位/耳大小/耳外翻三个捏脸参数的枢轴，落在皮肤表面上或后脑里都算错；
/// 直接取耳廓连通块的质心最稳。约束：分居左右、同高、尺寸相当、且明显比眼球"不圆"。
fn ear_pair(
    islands: &[Island],
    skull_center: Vec3,
    head_radius: f32,
    left: Vec3,
    up: Vec3,
    eye: &EyePair,
) -> Option<(Vec<String>, Vec3, Vec3)> {
    let eye_mid = (eye.centers.0 + eye.centers.1) * 0.5;
    let eye_h = eye_mid.dot(up);
    // 耳朵的主特征是「明显偏侧」，而不是尺寸或圆度（眼球本身就够圆也够小），
    // 所以这里只卡：够小、落在耳高带、横向超出 0.5r、且不是眼球本身。
    let cands: Vec<&Island> = islands
        .iter()
        .filter(|i| {
            let lat = (i.center - skull_center).dot(left);
            let is_eyeball = i.center.distance(eye.centers.0) < 0.006
                || i.center.distance(eye.centers.1) < 0.006;
            !is_eyeball
                && i.count >= 8
                && i.count <= 1200
                && i.mean_radius >= 0.005
                && i.mean_radius <= 0.060
                && i.diag <= 0.18
                && lat.abs() >= head_radius * 0.50
                && ((i.center.dot(up)) - eye_h).abs() <= 0.06
        })
        .collect();
    if cands.len() < 2 {
        return None;
    }

    let mut best: Option<(f32, &Island, &Island)> = None;
    for i in 0..cands.len() {
        for j in (i + 1)..cands.len() {
            let (a, b) = (cands[i], cands[j]);
            let la = (a.center - skull_center).dot(left);
            let lb = (b.center - skull_center).dot(left);
            if la * lb >= 0.0 {
                continue; // 必须在左右两侧
            }
            if (la.abs() - lb.abs()).abs() > 0.25 * la.abs().max(lb.abs()).max(1e-6) {
                continue;
            }
            let n_ratio = (a.count as f32 / b.count as f32).max(1e-6);
            if !(0.5..=2.0).contains(&n_ratio) {
                continue;
            }
            let dy = ((a.center - b.center).dot(up)).abs();
            if dy > 0.045 {
                continue;
            }
            let r_ratio = (a.mean_radius / b.mean_radius.max(1e-6)).max(1e-6);
            if !(0.5..=2.0).contains(&r_ratio) {
                continue;
            }
            let score = 1.0 - (dy / 0.045) - 0.5 * (n_ratio - 1.0).abs();
            if best.map(|(s, ..)| score > s).unwrap_or(true) {
                best = Some((score, a, b));
            }
        }
    }

    let (_, a, b) = best?;
    let la = (a.center - skull_center).dot(left);
    let (l, r) = if la < 0.0 {
        (a.center, b.center)
    } else {
        (b.center, a.center)
    };
    let notes = vec![format!(
        "耳骨按耳廓连通块定位：左耳 ({:+.3},{:+.3},{:+.3})、右耳 ({:+.3},{:+.3},{:+.3})",
        l.x, l.y, l.z, r.x, r.y, r.z
    )];
    Some((notes, l, r))
}

/// 头部范围内、沿 `front` 正负两侧各 `±0.15r` 之外的顶点数。
fn front_back_density(
    mesh: &MeshLod,
    skull_center: &Vec3,
    head_radius: f32,
    front: Vec3,
) -> (usize, usize) {
    let band = head_radius * 0.15;
    let (mut front_v, mut back_v) = (0usize, 0usize);
    for v in mesh.vertices.iter() {
        let p = v.position;
        if p.distance(*skull_center) > head_radius * 1.15 {
            continue;
        }
        let d = (p - *skull_center).dot(front);
        if d > band {
            front_v += 1;
        } else if d < -band {
            back_v += 1;
        }
    }
    (front_v, back_v)
}

fn head_cloud(mesh: &MeshLod, centroid: &Vec3) -> Vec<Vec3> {
    let mut d: Vec<f32> = mesh
        .vertices
        .iter()
        .map(|v| v.position.distance(*centroid))
        .collect();
    d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((d.len() as f32 * 0.75) as usize).min(d.len() - 1);
    let r = d[idx] * 0.55;
    mesh.vertices
        .iter()
        .filter(|v| v.position.distance(*centroid) <= r)
        .map(|v| v.position)
        .collect()
}

fn feature_material_direction(
    mesh: &MeshLod,
    materials: &[Material],
    centroid: &Vec3,
    up: Vec3,
) -> Option<Vec3> {
    let keys = ["eye", "tooth", "teeth", "yachi", "\u{773c}", "\u{7259}"];
    let mut sum = Vec3::ZERO;
    let mut n = 0usize;
    for section in mesh.sections.iter() {
        let Some(mat) = materials.get(section.material as usize) else {
            continue;
        };
        let name = mat.name.to_lowercase();
        if !keys.iter().any(|k| name.contains(k)) {
            continue;
        }
        let mut seen = std::collections::BTreeSet::new();
        for &idx in section.indices.iter() {
            if seen.insert(idx) {
                sum += mesh.vertices[idx as usize].position;
                n += 1;
            }
        }
    }
    if n < 8 {
        return None;
    }
    let c = sum / n as f32;
    let dir = c - *centroid;
    let dir = (dir - up * dir.dot(up)).normalize_or_zero();
    if dir.length_squared() < 0.5 {
        None
    } else {
        Some(dir)
    }
}

fn axis_from(skeleton: &Skeleton, from: &str, to: &str) -> Option<Vec3> {
    let a = skeleton.find(from)?;
    let b = skeleton.find(to)?;
    let d = skeleton.rest_global_of(b).translation - skeleton.rest_global_of(a).translation;
    if d.length_squared() > 1e-10 {
        Some(d.normalize())
    } else {
        None
    }
}

fn build_surface(mesh: &MeshLod) -> Result<Option<SurfaceIndex>> {
    let positions: Vec<Vec3> = mesh.vertices.iter().map(|v| v.position).collect();
    let mut indices = Vec::new();
    for s in mesh.sections.iter() {
        indices.extend_from_slice(&s.indices);
    }
    if indices.is_empty() {
        return Ok(None);
    }
    SurfaceIndex::build(&positions, &indices).map(Some)
}

fn mean(pts: &[Vec3]) -> Vec3 {
    if pts.is_empty() {
        return Vec3::ZERO;
    }
    pts.iter().copied().sum::<Vec3>() / pts.len() as f32
}

fn safe_div(a: f32, b: f32) -> f32 {
    if b.abs() < 1e-6 {
        1.0
    } else {
        a / b
    }
}

fn extent(pts: &[Vec3], x: Vec3, y: Vec3, z: Vec3) -> Vec3 {
    let lo = bbox_min_proj(pts, x, y, z);
    let hi = bbox_max_proj(pts, x, y, z);
    Vec3::new(
        (hi.x - lo.x).max(1e-4),
        (hi.y - lo.y).max(1e-4),
        (hi.z - lo.z).max(1e-4),
    )
}

/// 头部局部包围盒的最小角（世界坐标）。
fn bbox_min_world(pts: &[Vec3], x: Vec3, y: Vec3, z: Vec3) -> Vec3 {
    let lo = bbox_min_proj(pts, x, y, z);
    x * lo.x + y * lo.y + z * lo.z
}

fn bbox_min_proj(pts: &[Vec3], x: Vec3, y: Vec3, z: Vec3) -> Vec3 {
    pts.iter().fold(Vec3::splat(f32::INFINITY), |acc, p| {
        Vec3::new(
            acc.x.min(p.dot(x)),
            acc.y.min(p.dot(y)),
            acc.z.min(p.dot(z)),
        )
    })
}

fn bbox_max_proj(pts: &[Vec3], x: Vec3, y: Vec3, z: Vec3) -> Vec3 {
    pts.iter().fold(Vec3::splat(f32::NEG_INFINITY), |acc, p| {
        Vec3::new(
            acc.x.max(p.dot(x)),
            acc.y.max(p.dot(y)),
            acc.z.max(p.dot(z)),
        )
    })
}

fn bbox_min(pts: &[Vec3]) -> Vec3 {
    pts.iter()
        .copied()
        .fold(Vec3::splat(f32::INFINITY), |a, p| a.min(p))
}

fn bbox_size(pts: &[Vec3]) -> Vec3 {
    let lo = bbox_min(pts);
    let hi = pts
        .iter()
        .copied()
        .fold(Vec3::splat(f32::NEG_INFINITY), |a, p| a.max(p));
    (hi - lo).max(Vec3::splat(1e-4))
}

fn max_projection(pts: &[Vec3], axis: Vec3) -> f32 {
    pts.iter()
        .map(|p| p.dot(axis))
        .fold(f32::NEG_INFINITY, f32::max)
}

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_mesh::{MeshSection, Vertex};

    /// 造一个球面连通块：正八面体 8 个面各补一个投影到球面的重心点，共 14 顶点 / 24 三角。
    /// 所有顶点都严格落在球面上（rms=0），用于验证「眼球对」判据。
    fn add_sphere(lod: &mut MeshLod, center: Vec3, r: f32) {
        let base = lod.vertices.len() as u32;
        let dirs = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z];
        for d in dirs.iter() {
            lod.vertices.push(Vertex {
                position: center + *d * r,
                ..Default::default()
            });
        }
        let faces: [[u32; 3]; 8] = [
            [0, 2, 4],
            [2, 1, 4],
            [1, 3, 4],
            [3, 0, 4],
            [2, 0, 5],
            [1, 2, 5],
            [3, 1, 5],
            [0, 3, 5],
        ];
        if lod.sections.is_empty() {
            lod.sections.push(MeshSection::default());
        }
        for f in faces.iter() {
            let p = (lod.vertices[base as usize + f[0] as usize].position
                + lod.vertices[base as usize + f[1] as usize].position
                + lod.vertices[base as usize + f[2] as usize].position)
                / 3.0;
            let dir = (p - center).normalize_or_zero();
            lod.vertices.push(Vertex {
                position: center + dir * r,
                ..Default::default()
            });
            let c = lod.vertices.len() as u32 - 1;
            for k in 0..3 {
                let a = base + f[k];
                let b = base + f[(k + 1) % 3];
                lod.sections[0].indices.extend_from_slice(&[a, b, c]);
            }
        }
    }

    /// 压扁的球（模拟耳廓）：半径 x/z = r，y 方向压到 `half_h`，球面度低、连通块不大不小。
    fn add_flat_block(lod: &mut MeshLod, center: Vec3, r: f32, half_h: f32) {
        let base = lod.vertices.len() as u32;
        let dirs = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z];
        for d in dirs.iter() {
            lod.vertices.push(Vertex {
                position: center + Vec3::new(d.x * r, d.y * half_h, d.z * r),
                ..Default::default()
            });
        }
        let faces: [[u32; 3]; 8] = [
            [0, 2, 4],
            [2, 1, 4],
            [1, 3, 4],
            [3, 0, 4],
            [2, 0, 5],
            [1, 2, 5],
            [3, 1, 5],
            [0, 3, 5],
        ];
        if lod.sections.is_empty() {
            lod.sections.push(MeshSection::default());
        }
        for f in faces.iter() {
            let p = (lod.vertices[base as usize + f[0] as usize].position
                + lod.vertices[base as usize + f[1] as usize].position
                + lod.vertices[base as usize + f[2] as usize].position)
                / 3.0;
            let dir = (p - center).normalize_or_zero();
            lod.vertices.push(Vertex {
                position: center + Vec3::new(dir.x * r, dir.y * half_h, dir.z * r),
                ..Default::default()
            });
            let c = lod.vertices.len() as u32 - 1;
            for k in 0..3 {
                let a = base + f[k];
                let b = base + f[(k + 1) % 3];
                lod.sections[0].indices.extend_from_slice(&[a, b, c]);
            }
        }
    }

    #[test]
    fn eyeball_pair_gives_front_axis() {
        let skull = Vec3::new(0.0, 1.641, -0.003);
        // 眼睛在 +Z 侧（脸朝 +Z）
        let mut front_mesh = MeshLod::new();
        add_sphere(&mut front_mesh, Vec3::new(0.033, 1.699, 0.063), 0.02);
        add_sphere(&mut front_mesh, Vec3::new(-0.035, 1.699, 0.063), 0.02);
        let islands = mesh_islands(&front_mesh);
        let eye = eyeball_pair(&islands, &skull, 0.10, Vec3::Y).expect("应识别出眼球对");
        assert!(eye.front.z > 0.9, "front={:?}", eye.front);
        assert!(eye.front.x.abs() < 0.1, "front={:?}", eye.front);
        assert!(eye.confidence >= 0.9, "conf={}", eye.confidence);
        // 眼球中心必须与真值一致（眼骨枢轴直接用它）
        let mid = (eye.centers.0 + eye.centers.1) * 0.5;
        assert!((mid.z - 0.063).abs() < 1e-3, "mid={mid:?}");
        assert!((mid.y - 1.699).abs() < 1e-3, "mid={mid:?}");

        // 同一对球挪到 -Z 侧：方向必须跟着翻过来
        let mut back_mesh = MeshLod::new();
        add_sphere(&mut back_mesh, Vec3::new(0.033, 1.699, -0.063), 0.02);
        add_sphere(&mut back_mesh, Vec3::new(-0.035, 1.699, -0.063), 0.02);
        let islands2 = mesh_islands(&back_mesh);
        let eye2 = eyeball_pair(&islands2, &skull, 0.10, Vec3::Y).expect("应识别出眼球对");
        assert!(eye2.front.z < -0.9, "front={:?}", eye2.front);
    }

    #[test]
    fn no_pair_returns_none() {
        // 单只球（没有成对特征）不该给出方向
        let mut lod = MeshLod::new();
        add_sphere(&mut lod, Vec3::new(0.033, 1.699, 0.063), 0.02);
        let islands = mesh_islands(&lod);
        assert!(eyeball_pair(&islands, &Vec3::new(0.0, 1.641, -0.003), 0.10, Vec3::Y).is_none());
    }

    #[test]
    fn ear_pair_finds_side_blocks() {
        // 眼球对 + 两侧的耳廓块（比眼球更不圆、偏侧向）
        let skull = Vec3::new(0.0, 1.641, -0.003);
        let mut lod = MeshLod::new();
        add_sphere(&mut lod, Vec3::new(0.033, 1.699, 0.063), 0.02);
        add_sphere(&mut lod, Vec3::new(-0.035, 1.699, 0.063), 0.02);
        // 耳朵：扁平块（压扁的球），左在 -X
        add_flat_block(&mut lod, Vec3::new(-0.086, 1.664, -0.010), 0.022, 0.010);
        add_flat_block(&mut lod, Vec3::new(0.086, 1.666, -0.010), 0.022, 0.010);
        let islands = mesh_islands(&lod);
        let eye = eyeball_pair(&islands, &skull, 0.10, Vec3::Y).expect("应识别出眼球对");
        let left = Vec3::Y.cross(eye.front).normalize_or_zero();
        let (_, l, r) = ear_pair(&islands, skull, 0.10, left, Vec3::Y, &eye).expect("应识别出耳对");
        // left 轴 = up x front：脸朝 +Z 时 left 指向 -X，故左耳 x < 右耳 x
        assert!(
            (l - Vec3::new(-0.086, 1.664, -0.010)).length() < 2e-3,
            "l={l:?}"
        );
        assert!(
            (r - Vec3::new(0.086, 1.666, -0.010)).length() < 2e-3,
            "r={r:?}"
        );
    }

    #[test]
    fn skull_center_ignores_vertex_density() {
        // 脸侧塞一堆密集顶点，包围盒中心不应被拉走（顶点均值会被拉走）
        let mut pts = vec![
            Vec3::new(-0.1, 1.55, -0.1),
            Vec3::new(0.1, 1.55, 0.1),
            Vec3::new(-0.1, 1.75, 0.1),
            Vec3::new(0.1, 1.75, 0.1),
        ];
        for _ in 0..100 {
            pts.push(Vec3::new(0.0, 1.65, 0.1));
        }
        let c = bbox_center(&pts);
        assert!((c.z - 0.0).abs() < 1e-5, "bbox_center z={}", c.z);
        assert!(mean(&pts).z > 0.05);
    }

    #[test]
    fn template_is_23_bones_under_head() {
        let layout = template_layout();
        assert_eq!(layout.len(), 23);
        assert_eq!(layout[0].0, "face_root");
        assert_eq!(layout[0].1, "head");
        // face_root 抬起 0.08m（模板口径）
        assert!((layout[0].2.y - 0.08).abs() < 1e-5);
        // 左右眼必须在左右两侧且对称，且在前侧（+Z 脸）。
        // 口径：面朝 +Z 时角色左手边是 -X（与 `mannequin_91` 的 face_eye_l 世界 x 同号）。
        let l = layout.iter().find(|(n, _, _)| n == "face_eye_l").unwrap().2;
        let r = layout.iter().find(|(n, _, _)| n == "face_eye_r").unwrap().2;
        assert!(l.x < 0.0 && r.x > 0.0);
        assert!((l.x + r.x).abs() < 1e-5);
        assert!(l.z > 0.0);
    }
}
