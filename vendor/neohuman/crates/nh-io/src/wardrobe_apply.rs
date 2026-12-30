//! 换装落地通道：把解析后的装扮清单真正装进 GLB。
//!
//! 三条硬约束（与《neohuman-装饰与穿戴系统扩展方案》一致）：
//!
//! 1. **旧件只隐藏不删除**：被覆盖的 body section 不删 primitive，只把
//!    `primitives[i].indices.count` 置 0，并在 `primitives[i].extras.nh_hidden`
//!    记录「被谁、因为哪个区域隐藏」。顶点数据、骨骼、动画全部原样保留，
//!    随时可以「脱衣还原」。
//! 2. **刚性件挂点 / 软性件骨链**：`RigidSocket` 只写一个静态节点的 TRS
//!    （挂点骨全局变换 ∘ 配方偏移），绝不进 `skin.joints`；`Skinned` 件追加
//!    附着骨链到 `skin.joints` 尾部并同步重建 `inverseBindMatrices`。
//! 3. **确定性**：所有遍历按（layer 降序, id 升序）排序，所有 map 用 `BTreeMap`，
//!    浮点统一 6 位收敛。同一配方两次产出的 GLB 必须逐字节一致。
//!
//! 与原资产的关系是「只增量、不重排」：既有节点/网格/accessor 的索引一律不动
//! （动画通道按索引寻址），新内容只追加在尾部。

use crate::extras;
use crate::glb::GlbFile;
use crate::glb_write::{global_of, parent_map};
use glam::{Mat4, Quat, Vec3};
use nh_core::{Error, Result, Transform};
use nh_customize::{
    body_region_from_bone, BodyRegion, FitAlign, FitAxis, FitDef, GarmentSlot, Outfit, RegionSpan,
    Side, SoftChain, WearableCategory, WearableDef,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// 换装落地记录的 schema。
pub const WARDROBE_SCHEMA: &str = "nh-wardrobe/1";

/// 头部权重分区记录的 schema。
pub const HEAD_PARTITION_SCHEMA: &str = "nh-head-partition/1";

/// 颈部过渡带高度（米，自 `head` 骨枢轴向下量）。
///
/// 头部附件里只有发尾/鬓角这类下垂到颈侧的顶点需要跟脖子走；把过渡带压到
/// 60mm 以内，可以保证「头皮以上完全刚性」，又不会让发丝在低头时拉出口子。
pub const HEAD_NAPE_BAND_M: f32 = 0.06;

/// 颈骨在头部附件单顶点上的权重上限。
///
/// 上限卡在 0.35：再高就退化成「跟着躯干摆」，而头部附件的首要诉求是跟头，
/// 颈骨只负责过渡吸附，不承担主形变。
pub const HEAD_NECK_MAX_SHARE: f32 = 0.35;

/// UE Mannequin 的常见挂点 → 骨名映射。
///
/// 只收录「挂点名与骨名不同」的条目；同名的挂点（`hand_r` 等）由骨架直接命中。
/// 表里没有的挂点必须由配方显式给 `socket.bone`，否则报错——不猜。
const UE_SOCKET_TABLE: &[(&str, &str)] = &[
    ("weapon_r", "hand_r"),
    ("weapon_l", "hand_l"),
    ("weapon", "hand_r"),
    ("hand_socket_r", "hand_r"),
    ("hand_socket_l", "hand_l"),
    ("backpack", "spine_03"),
    ("back", "spine_03"),
    ("head_socket", "head"),
    ("head", "head"),
    ("hip_socket", "pelvis"),
    ("belt", "pelvis"),
];

/// 覆盖区间的上下界只在「区域内部相对位置」上有效，无法用于切分单个 primitive。
/// 因此区间只影响装配优先级与契约记录，隐藏判定按「区域 + 侧」进行，
/// 这一点必须在报告里如实写明（见 `notes` 的 `nh_span_not_split`）。
///
/// 装配选项。
#[derive(Clone, Debug)]
pub struct WardrobeOptions {
    /// 无真实网格时是否按配方生成最小几何夹具（可复现，结构验证用）。
    pub build_fixtures: bool,
    /// 夹具的粗细分段（1 = 最简，越大越像布料带褶皱）。
    pub fixture_segments: u32,
    /// 外部网格资产的搜索根目录（按 mesh 键相对查找）。
    pub asset_roots: Vec<PathBuf>,
}

impl Default for WardrobeOptions {
    fn default() -> Self {
        Self {
            build_fixtures: true,
            fixture_segments: 2,
            asset_roots: Vec::new(),
        }
    }
}

/// 被隐藏的一个 primitive。
#[derive(Clone, Debug)]
pub struct HiddenPrim {
    pub mesh: usize,
    pub primitive: usize,
    pub region: BodyRegion,
    pub side: Side,
    pub weight_share: f32,
    pub by: String,
}

/// 判定为「覆盖多区域、不能整块隐藏」而保留的 primitive。
#[derive(Clone, Debug)]
pub struct KeptPartial {
    pub mesh: usize,
    pub primitive: usize,
    pub dominant: BodyRegion,
    pub second: Option<BodyRegion>,
    pub dominant_share: f32,
    pub reason: &'static str,
}

/// 已装配的一件装扮。
#[derive(Clone, Debug)]
pub struct PlacedItem {
    pub id: String,
    pub category: &'static str,
    pub binding: &'static str,
    pub node: usize,
    pub mesh: usize,
    pub primitive_count: usize,
    pub vertex_count: usize,
    pub anchor_bone: String,
    pub anchor_joint: Option<usize>,
    pub soft_chain: Vec<String>,
    pub fixture: bool,
    /// 权重来源记录（直读 / 降级原因）。
    pub weights: Option<WeightReport>,
    /// fit 对位记录（scale/平移/对齐到哪个目标）。
    pub fit: Option<Value>,
    /// P1-3：是否归入头部附件（锚骨落在 `head` 子树，或 slot 为 head/hair）。
    /// 头部附件必须按头部骨链刚性蒙皮，且不吃躯干类体型形态键。
    pub head_attachment: bool,
    /// 头部权重分区记录（仅 `head_attachment` 件有）。
    pub head_partition: Option<HeadPartitionRec>,
}

/// 头部权重分区的落地记录（写进契约，供 verify 对照与人工审计）。
#[derive(Clone, Debug, Default)]
pub struct HeadPartitionRec {
    /// 分区所依据的头部骨（`head`）。
    pub head_bone: String,
    /// 颈过渡骨（`head` 的最近 neck 祖先，通常是 `neck_01`）；骨架无颈骨时为 None。
    pub neck_bone: Option<String>,
    /// 头皮带（`y >= head 枢轴`）：权重只落 head 子树。
    pub scalp_vertices: usize,
    /// 颈部过渡带（`y < head 枢轴`，向下 60mm 内线性升到 0.35 上限）：head 子树 + 颈骨。
    pub nape_vertices: usize,
    /// 原权重含 head 子树以外骨骼、被合并回头部的顶点数。
    pub rebased_vertices: usize,
    /// 实际出现的最大颈骨权重（0 表示该件完全刚性）。
    pub max_neck_share: f32,
    /// 单顶点最大影响骨数。
    pub max_influences: usize,
    /// 分区后实际用到的骨名（含软骨链）。
    pub used_bones: Vec<String>,
    /// 被剔除的非头部骨名（躯干/骨盆/四肢骨，最多留 8 个）。
    pub dropped_bones: Vec<String>,
}

/// 单件装扮的权重来源记录。
#[derive(Clone, Debug, Default)]
pub struct WeightReport {
    pub mode: &'static str,
    pub degraded: bool,
    pub reason: Option<String>,
    /// 源蒙皮 joint 数量（无蒙皮时 None）。
    pub source_skin_joints: Option<usize>,
    /// 复用/兜底实际用到的骨名。
    pub mapped_bones: Vec<String>,
    /// 单顶点最大影响骨数。
    pub max_influences: usize,
}

/// 一根软骨摆动通道的记录。
#[derive(Clone, Debug, Default)]
pub struct SwingRec {
    pub animation: usize,
    pub animation_name: String,
    pub wearable: String,
    pub bone: String,
    pub node: usize,
    pub keys: usize,
    pub max_deg: f32,
    pub driver: &'static str,
}

/// 追加的一根附着骨。
#[derive(Clone, Debug)]
pub struct SoftBoneRec {
    pub wearable: String,
    pub bone: String,
    pub node: usize,
    pub joint_index: usize,
    pub parent_bone: String,
    /// 该节是否参与摆动（配方 `soft.sway`，默认 true）。false 时只建骨不追加摆动通道。
    pub sway: bool,
    /// 所属分组序号（0 起）；单链件恒为 0。
    pub group: u8,
    /// 本件生效的分组总数（1 = 单链）。
    pub groups: u8,
}

/// 一件软性件的一条链（多链件有多条，各链骨名互不相同、各自挂到锚点骨下）。
#[derive(Clone, Debug, Default)]
pub struct ChainBones {
    /// 分组序号（0 起）。
    pub group: u8,
    /// 骨名序列（父 → 子）。
    pub bones: Vec<String>,
    /// 本链生效参数（节数/段长/刚度…，可被逐组覆盖改写）。
    pub params: nh_customize::SoftGroupParams,
}

/// 一条软链的走向记录：链骨世界方向来自该件网格主轴拟合，不再沿用父骨局部 -Y。
#[derive(Clone, Debug, Default)]
pub struct SoftAxisRec {
    pub wearable: String,
    /// 分组序号（0 起）；单链件恒为 0。
    pub group: u8,
    /// `mesh_principal`（顶点 PCA 主轴）/ `bbox_longest`（PCA 不显著时退包围盒最长轴）
    /// / `parent_local_y`（无网格可用，沿用父骨局部 -Y）。
    pub source: &'static str,
    /// 链首骨世界原点。
    pub origin: [f32; 3],
    /// 链首 → 链尾单位方向（世界空间）。
    pub direction: [f32; 3],
    /// 相邻两节链骨世界间距（米）。
    pub segment_spacing: f32,
    /// 链轴与该件网格主轴夹角（度）；无网格时为 None。
    pub angle_to_mesh_axis_deg: Option<f32>,
    /// 各节链骨世界原点，便于核对「均分排布」。
    pub joints: Vec<[f32; 3]>,
}

/// 装配报告（emit 用它写契约与参数快照）。
#[derive(Clone, Debug, Default)]
pub struct WardrobeApplyReport {
    pub hidden: Vec<HiddenPrim>,
    pub kept_partial: Vec<KeptPartial>,
    pub placed: Vec<PlacedItem>,
    pub soft_bones: Vec<SoftBoneRec>,
    pub soft_axes: Vec<SoftAxisRec>,
    pub swings: Vec<SwingRec>,
    pub tattoo_layers: Vec<Value>,
    pub joints_before: usize,
    pub joints_after: usize,
    pub meshes_before: usize,
    pub meshes_after: usize,
    pub nodes_before: usize,
    pub nodes_after: usize,
    pub fixtures: usize,
    pub real_meshes: usize,
    pub notes: Vec<Value>,
}

impl WardrobeApplyReport {
    pub fn hidden_count(&self) -> usize {
        self.hidden.len()
    }

    pub fn joints_added(&self) -> usize {
        self.joints_after.saturating_sub(self.joints_before)
    }

    /// 把装配结果写成契约里的 `wardrobe.apply` 段（确定性：全部按固定键序）。
    pub fn to_json(&self) -> Value {
        json!({
            "schema": WARDROBE_SCHEMA,
            "joints_before": self.joints_before,
            "joints_after": self.joints_after,
            "joints_added": self.joints_added(),
            "meshes_before": self.meshes_before,
            "meshes_after": self.meshes_after,
            "nodes_before": self.nodes_before,
            "nodes_after": self.nodes_after,
            "real_meshes": self.real_meshes,
            "fixtures": self.fixtures,
            "hidden": self.hidden.iter().map(|h| json!({
                "mesh": h.mesh,
                "primitive": h.primitive,
                "region": region_key(h.region),
                "side": side_key(h.side),
                "weight_share": round6(h.weight_share),
                "by": h.by,
                "method": "indices.count=0",
            })).collect::<Vec<_>>(),
            "kept_partial": self.kept_partial.iter().map(|k| json!({
                "mesh": k.mesh,
                "primitive": k.primitive,
                "dominant_region": region_key(k.dominant),
                "second_region": k.second.map(region_key),
                "dominant_share": round6(k.dominant_share),
                "reason": k.reason,
            })).collect::<Vec<_>>(),
            "placed": self.placed.iter().map(|p| json!({
                "id": p.id,
                "category": p.category,
                "binding": p.binding,
                "node": p.node,
                "mesh": p.mesh,
                "primitives": p.primitive_count,
                "vertices": p.vertex_count,
                "anchor_bone": p.anchor_bone,
                "anchor_joint": p.anchor_joint,
                "soft_chain": p.soft_chain,
                "fixture": p.fixture,
                "weights": p.weights.as_ref().map(|w| json!({
                    "mode": w.mode,
                    "degraded": w.degraded,
                    "reason": w.reason,
                    "source_skin_joints": w.source_skin_joints,
                    "mapped_bones": w.mapped_bones,
                    "max_influences": w.max_influences,
                })),
                "fit": p.fit,
                "head_attachment": p.head_attachment,
                "head_partition": p.head_partition.as_ref().map(|h| json!({
                    "schema": HEAD_PARTITION_SCHEMA,
                    "head_bone": h.head_bone,
                    "neck_bone": h.neck_bone,
                    "scalp": {
                        "rule": "y >= head 枢轴：权重只落 head 子树（含面部骨与挂在其下的软骨链）",
                        "vertices": h.scalp_vertices,
                    },
                    "nape": {
                        "rule": "y < head 枢轴：向下 HEAD_NAPE_BAND_M 内颈骨权重线性升到 HEAD_NECK_MAX_SHARE 上限",
                        "band_m": round6(HEAD_NAPE_BAND_M),
                        "max_share": round6(HEAD_NECK_MAX_SHARE),
                        "vertices": h.nape_vertices,
                    },
                    "rebased_vertices": h.rebased_vertices,
                    "max_neck_share": round6(h.max_neck_share),
                    "max_influences": h.max_influences,
                    "used_bones": h.used_bones,
                    "dropped_bones": h.dropped_bones,
                })),
            })).collect::<Vec<_>>(),
            "soft_bones": self.soft_bones.iter().map(|b| json!({
                "wearable": b.wearable,
                "bone": b.bone,
                "node": b.node,
                "joint": b.joint_index,
                "parent_bone": b.parent_bone,
                "sway": b.sway,
                "group": b.group,
                "groups": b.groups,
            })).collect::<Vec<_>>(),
            "soft_axes": self.soft_axes.iter().map(|a| json!({
                "wearable": a.wearable,
                "group": a.group,
                "source": a.source,
                "origin": [round6(a.origin[0]), round6(a.origin[1]), round6(a.origin[2])],
                "direction": [round6(a.direction[0]), round6(a.direction[1]), round6(a.direction[2])],
                "segment_spacing": round6(a.segment_spacing),
                "angle_to_mesh_axis_deg": a.angle_to_mesh_axis_deg.map(round6),
                "joints": a.joints.iter().map(|p| json!([round6(p[0]), round6(p[1]), round6(p[2])])).collect::<Vec<_>>(),
                "layout": "沿网格主轴均分、每节骨局部 -Y 对齐链方向",
            })).collect::<Vec<_>>(),
            "swings": self.swings.iter().map(|w| json!({
                "animation": w.animation,
                "animation_name": w.animation_name,
                "wearable": w.wearable,
                "bone": w.bone,
                "node": w.node,
                "path": "rotation",
                "keys": w.keys,
                "max_deg": round6(w.max_deg),
                "driver": w.driver,
            })).collect::<Vec<_>>(),
            "tattoo_layers": self.tattoo_layers,
            "notes": self.notes,
        })
    }
}

fn round6(v: f32) -> f64 {
    format!("{v:.6}").parse::<f64>().unwrap_or(0.0)
}

pub fn region_key(r: BodyRegion) -> &'static str {
    match r {
        BodyRegion::Head => "head",
        BodyRegion::Face => "face",
        BodyRegion::Torso => "torso",
        BodyRegion::Pelvis => "pelvis",
        BodyRegion::UpperArms => "upper_arms",
        BodyRegion::LowerArms => "lower_arms",
        BodyRegion::Hands => "hands",
        BodyRegion::Thighs => "thighs",
        BodyRegion::Calves => "calves",
        BodyRegion::Feet => "feet",
    }
}

pub fn side_key(s: Side) -> &'static str {
    match s {
        Side::Both => "both",
        Side::Left => "left",
        Side::Right => "right",
    }
}

/// 一块待写入的几何（骨骼局部空间）。
struct Geometry {
    positions: Vec<f32>,
    normals: Vec<f32>,
    indices: Vec<u32>,
    /// 每个顶点绑定到的骨（骨名 + 权重），长度与顶点数一致。
    binds: Vec<(String, f32)>,
    /// 源条目的映射来源说明（写契约用）。
    weight_source: Option<SourceWeights>,
    /// 源网格自带的蒙皮：每顶点 4 个源 joint 下标（按源 skin 顺序）。
    src_joints: Option<Vec<[u16; 4]>>,
    /// 源网格自带的蒙皮：每顶点 4 个归一化权重。
    src_weights: Option<Vec<[f32; 4]>>,
    /// 源 skin 的 joint 下标 → 骨名。
    src_joint_names: Vec<String>,
}

/// 源网格的蒙皮来源说明。
#[derive(Clone, Debug)]
struct SourceWeights {
    path: String,
    joint_count: usize,
    zero_weight: usize,
}

/// 软性件骨链的落点决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoftChainPlan {
    /// 复用配方显式给出的宿主骨链，不新增任何骨（`sway == false` 且给了链）。
    ReuseHostChain,
    /// 自建软骨链，挂到 `anchor` 骨下（`sway == true`，或没给宿主骨链）。
    RebuildForSway { anchor: String },
}

/// 决定软性件是复用宿主骨链还是自建骨链。
///
/// 摆动件必须自建链：显式宿主骨链（如 `["spine_01"]`）上的骨已被源动画驱动，
/// 在它上面叠加摆动旋转会改写既有动画通道，违反"不动既有 204 通道"的约束。
pub fn plan_soft_chain(chain: &nh_customize::SoftChain) -> SoftChainPlan {
    if chain.sway || chain.chain.is_empty() {
        let anchor = if !chain.chain.is_empty() {
            chain.chain[0].clone()
        } else {
            chain.parent_bone.clone()
        };
        SoftChainPlan::RebuildForSway { anchor }
    } else {
        SoftChainPlan::ReuseHostChain
    }
}

/// 装配入口：返回新的 GLB 与报告。原 GLB 不被修改。
pub fn apply_wardrobe(
    file: &GlbFile,
    outfit: &Outfit,
    opts: &WardrobeOptions,
) -> Result<(GlbFile, WardrobeApplyReport)> {
    let mut json = file.json.clone();
    let mut bin = file.bin.clone();

    let mut nodes: Vec<Value> = json["nodes"].as_array().cloned().unwrap_or_default();
    let mut meshes: Vec<Value> = json["meshes"].as_array().cloned().unwrap_or_default();
    let mut accessors: Vec<Value> = json["accessors"].as_array().cloned().unwrap_or_default();
    let mut views: Vec<Value> = json["bufferViews"].as_array().cloned().unwrap_or_default();
    let mut materials: Vec<Value> = json["materials"].as_array().cloned().unwrap_or_default();

    let mut report = WardrobeApplyReport {
        nodes_before: nodes.len(),
        meshes_before: meshes.len(),
        ..Default::default()
    };

    // ---- 0. 骨架基础信息
    let skin_count = json["skins"].as_array().map(|a| a.len()).unwrap_or(0);
    if skin_count == 0 {
        return Err(Error::Gltf(
            "资产没有 skin：换装必须基于已蒙皮骨架装配".into(),
        ));
    }
    let mut joints: Vec<usize> = json["skins"][0]["joints"]
        .as_array()
        .map(|a| a.iter().map(|v| v.as_u64().unwrap_or(0) as usize).collect())
        .unwrap_or_default();
    report.joints_before = joints.len();

    // 骨名 → skin 内局部 joint 下标（重复名取第一个，重复本身就是资产问题）
    let mut joint_of: BTreeMap<String, usize> = BTreeMap::new();
    for (ji, ni) in joints.iter().enumerate() {
        if let Some(name) = nodes.get(*ni).and_then(|n| n["name"].as_str()) {
            joint_of.entry(name.to_string()).or_insert(ji);
        }
    }
    let mut node_of: BTreeMap<String, usize> = BTreeMap::new();
    for (i, n) in nodes.iter().enumerate() {
        if let Some(name) = n["name"].as_str() {
            node_of.entry(name.to_string()).or_insert(i);
        }
    }
    let mut parents = parent_map(&nodes);

    // 区域包围盒：适配对位（fit.auto）的参照。必须在隐藏前算：隐藏只把
    // indices.count 置 0，顶点仍是原资产真实表面，这里按原样取。
    let region_box = region_bounds(file, &nodes, &joints);
    let bone_origins: BTreeMap<String, Vec3> = node_of
        .iter()
        .filter(|(_, n)| nodes.get(**n).and_then(|v| v["mesh"].as_u64()).is_none())
        .map(|(name, n)| (name.clone(), global_of(&nodes, &parents, *n).translation))
        .collect();

    // ---- 1. 隐藏被覆盖的 body section（不删 primitive）
    let hide: Vec<RegionSpan> = outfit
        .skinned_meshes()
        .iter()
        .flat_map(|d| d.regions.iter().cloned())
        .collect();
    let hidden_regions = outfit.hidden_regions();
    if !hidden_regions.is_empty() {
        hide_body_sections(
            file,
            &mut meshes,
            &mut accessors,
            &nodes,
            &joints,
            &hide,
            &hidden_regions,
            &outfit.hidden_owner(),
            &mut report,
        )?;
    }

    // ---- 1.5 软链骨走向：先按该件真实网格拟合主轴（含 fit），链骨沿该方向排布
    // 旧实现取父骨局部 -Y，在真实 UE 骨架上被映射成世界横向，导致发冠/长发/麻绳的
    // 链骨横着排、摆动枢轴与发丝垂落方向垂直。这里改为：
    //   网格顶点协方差 → 主轴（PCA，幂迭代）→ 方向背离锚骨 → 世界方向给 add_soft_chain
    let mut prebuilt: BTreeMap<String, (Geometry, Option<Value>)> = BTreeMap::new();
    let mut mesh_axis_of: BTreeMap<String, (Vec3, Vec3, f32, &'static str)> = BTreeMap::new();
    for def in outfit.skinned_meshes().iter() {
        let Some(chain) = def.soft.as_ref() else {
            continue;
        };
        // sway=true 时即使给了宿主骨链也会自建新链，仍需预建几何算网格主轴
        if (!chain.chain.is_empty() && !chain.sway) || def.fixture || def.mesh.trim().is_empty() {
            continue;
        }
        let mut geom = build_geometry(file, def, &chain.parent_bone, &[], opts)?;
        let trace = apply_fit(
            def.fit.as_ref(),
            &mut geom,
            &region_box,
            &bone_origins,
            &def.id,
        )?;
        if let Some((axis, src)) = mesh_principal_axis(&geom.positions) {
            let anchor_pos = node_of
                .get(&chain.parent_bone)
                .map(|n| global_of(&nodes, &parents, *n).translation)
                .unwrap_or(Vec3::ZERO);
            let (dir, start, span) = chain_layout(axis, anchor_pos, &geom.positions);
            mesh_axis_of.insert(def.id.clone(), (dir, start, span, src));
        }
        prebuilt.insert(def.id.clone(), (geom, trace));
    }

    // ---- 2. 软性件：先建骨链（几何要绑到链上）
    let mut chain_of: BTreeMap<String, Vec<ChainBones>> = BTreeMap::new();
    // 多链件的分组上下文（顶点→组归属），权重阶段与契约留痕都要用
    let mut multi_of: BTreeMap<String, MultiChainCtx> = BTreeMap::new();
    for def in outfit.soft().iter() {
        let chain = &def.soft.clone().expect("soft() 已保证 Some");
        // 三条路径见 `plan_soft_chain`：
        //   A. `sway == true`：自建骨链（哪怕配方给了宿主骨链，也改为挂到锚骨）
        //      —— 显式宿主骨链上的骨已被源动画驱动，叠摆动会改写既有通道，
        //      所以摆动件必须自带骨链，摆动通道只打在新骨上。
        //   B. `sway == false` 且给了宿主骨链：直接绑既有骨，不新增软骨（骨架最小改动）。
        //   C. `sway == false` 且未给宿主骨链：仍自建骨链，但不追加摆动通道。
        let plan = plan_soft_chain(chain);
        // 源蒙皮件的权重真值来自源网格，多链不接管权重；复用宿主骨链时也不新增骨。
        // 只有「自建链」才允许一组一条链。
        let source_skinned = prebuilt
            .get(&def.id)
            .map(|(g, _)| g.src_joints.is_some() && g.src_weights.is_some())
            .unwrap_or(false);
        let requested_groups = chain.resolved_groups();
        let groups = if source_skinned || matches!(plan, SoftChainPlan::ReuseHostChain) {
            1
        } else {
            requested_groups
        };
        if groups < requested_groups {
            report.notes.push(json!({
                "wearable": def.id,
                "kind": "soft_groups_ignored",
                "requested_groups": requested_groups,
                "effective_groups": groups,
                "why": if source_skinned {
                    "源网格自带蒙皮：权重真值以源 JOINTS_0/WEIGHTS_0 为准，多链分组不接管权重"
                } else {
                    "复用宿主骨链（sway=false 且给了链）：不新增骨，无多链可建"
                },
            }));
        }
        let chains = match plan {
            SoftChainPlan::ReuseHostChain => {
                for name in &chain.chain {
                    if !node_of.contains_key(name) {
                        return Err(Error::Gltf(format!(
                            "软性件 {} 的宿主骨链含不存在的骨 {}",
                            def.id, name
                        )));
                    }
                }
                vec![ChainBones {
                    group: 0,
                    bones: chain.chain.clone(),
                    params: chain.group_params(0),
                }]
            }
            SoftChainPlan::RebuildForSway { anchor } => {
                if !node_of.contains_key(&anchor) {
                    return Err(Error::Gltf(format!(
                        "软性件 {} 的锚骨 {} 不存在，无法挂自建摆动链",
                        def.id, anchor
                    )));
                }
                if !chain.chain.is_empty() {
                    report.notes.push(json!({
                        "wearable": def.id,
                        "kind": "soft_chain_rebuilt_for_sway",
                        "requested_chain": chain.chain.clone(),
                        "anchor_bone": anchor.clone(),
                        "segments": chain.segments,
                        "why": "宿主骨链已被源动画驱动，叠加摆动会改写既有通道，改为自建骨链",
                    }));
                }
                let anchored = nh_customize::SoftChain {
                    parent_bone: anchor.clone(),
                    chain: Vec::new(),
                    ..chain.clone()
                };
                // 多链：先用该件预建几何切组（几何与最终绑定同源），每组单独拟合主轴
                let anchor_pos = bone_origins.get(&anchor).copied().unwrap_or(Vec3::ZERO);
                let split = if groups > 1 {
                    prebuilt.get(&def.id).and_then(|(g, _)| {
                        split_groups(g, groups, chain.resolved_group_by(), anchor_pos)
                    })
                } else {
                    None
                };
                if groups > 1 && split.is_none() {
                    report.notes.push(json!({
                        "wearable": def.id,
                        "kind": "soft_groups_fallback_single",
                        "requested_groups": groups,
                        "why": "网格顶点在分组依据上分布过偏（存在空组），多链退化回单链，权重口径不受影响",
                    }));
                }
                match split {
                    Some(ctx) => {
                        let layouts = prebuilt
                            .get(&def.id)
                            .map(|(g, _)| group_layouts(g, &ctx, anchor_pos))
                            .unwrap_or_default();
                        let mut built = Vec::with_capacity(ctx.groups as usize);
                        for gi in 0..ctx.groups {
                            let params = chain.group_params(gi);
                            let layout = layouts
                                .get(gi as usize)
                                .map(|(d, s, span, _)| (*d, *s, *span));
                            let bones = add_soft_chain(
                                &mut nodes,
                                &mut joints,
                                &node_of,
                                &mut joint_of,
                                &parents,
                                def,
                                &anchored,
                                &params,
                                ctx.groups,
                                layout,
                                &mut report,
                            )?;
                            built.push(ChainBones {
                                group: gi,
                                bones,
                                params,
                            });
                        }
                        multi_of.insert(def.id.clone(), ctx);
                        built
                    }
                    None => {
                        let layout = mesh_axis_of
                            .get(&def.id)
                            .map(|(d, st, span, _)| (*d, *st, *span));
                        let params = chain.group_params(0);
                        let bones = add_soft_chain(
                            &mut nodes,
                            &mut joints,
                            &node_of,
                            &mut joint_of,
                            &parents,
                            def,
                            &anchored,
                            &params,
                            1,
                            layout,
                            &mut report,
                        )?;
                        vec![ChainBones {
                            group: 0,
                            bones,
                            params,
                        }]
                    }
                }
            }
        };
        chain_of.insert(def.id.clone(), chains);
    }
    // 加了骨就必须重建 inverseBindMatrices，否则 skin.joints 与 IBM 数量对不上（资产非法）
    if !report.soft_bones.is_empty() {
        let new_nodes: Vec<usize> = report.soft_bones.iter().map(|b| b.node).collect();
        parents = parent_map(&nodes);
        rebuild_ibm(
            file,
            &mut json,
            &mut accessors,
            &mut views,
            &mut bin,
            &nodes,
            &parents,
            &new_nodes,
        )?;
    }

    // 软链骨在模型空间的原点：无源蒙皮回退权重按「链首骨→链尾骨」轴投影做渐变，
    // 必须用装配后（含新增软骨）的全局变换，不能复用 fit 用的旧骨架原点表。
    let mut chain_origins: BTreeMap<String, Vec3> = BTreeMap::new();
    for def in outfit.skinned_meshes().iter() {
        let Some(chains) = chain_of.get(&def.id) else {
            continue;
        };
        for name in chains.iter().flat_map(|c| c.bones.iter()) {
            let node_idx = node_of.get(name).copied().or_else(|| {
                report
                    .soft_bones
                    .iter()
                    .find(|b| &b.bone == name)
                    .map(|b| b.node)
            });
            if let Some(ni) = node_idx {
                chain_origins
                    .entry(name.clone())
                    .or_insert_with(|| global_of(&nodes, &parents, ni).translation);
            }
        }
    }

    // ---- 2.5 回填软链走向记录：链骨世界原点、间距、与网格主轴夹角
    for def in outfit.soft().iter() {
        let Some(chain) = def.soft.as_ref() else {
            continue;
        };
        // 只记录「自动生成的软链」：显式宿主骨链不新增骨，单点无走向可言。
        // sway=true 的件即使配方给了宿主链也会重建自身骨链，同样需要记录走向。
        if !chain.chain.is_empty() && !chain.sway {
            continue;
        }
        let Some(built) = chain_of.get(&def.id) else {
            continue;
        };
        // 多链件逐组留痕：每组一条 SoftAxisRec，`group` 字段区分
        for cb in built.iter() {
            let segs = &cb.bones;
            if segs.len() < 2 {
                continue;
            }
            let pts: Vec<Vec3> = segs
                .iter()
                .filter_map(|name| {
                    node_of
                        .get(name)
                        .copied()
                        .or_else(|| {
                            report
                                .soft_bones
                                .iter()
                                .find(|b| &b.bone == name)
                                .map(|b| b.node)
                        })
                        .map(|ni| global_of(&nodes, &parents, ni).translation)
                })
                .collect();
            if pts.len() != segs.len() {
                continue;
            }
            let head = pts[0];
            let tail = *pts.last().expect("非空");
            let dir = tail - head;
            let span = dir.length();
            let unit = if span > 1e-9 { dir / span } else { Vec3::ZERO };
            let spacing = if pts.len() > 1 {
                (0..pts.len() - 1)
                    .map(|i| (pts[i + 1] - pts[i]).length())
                    .sum::<f32>()
                    / (pts.len() - 1) as f32
            } else {
                0.0
            };
            let (source, angle) = match mesh_axis_of.get(&def.id) {
                Some((a, _, _, src)) => {
                    let dot = unit.dot(*a).clamp(-1.0, 1.0);
                    (*src, Some(dot.abs().acos().to_degrees()))
                }
                None => ("parent_local_y", None),
            };
            report.soft_axes.push(SoftAxisRec {
                wearable: def.id.clone(),
                group: cb.group,
                source,
                origin: [head.x, head.y, head.z],
                direction: [unit.x, unit.y, unit.z],
                segment_spacing: spacing,
                angle_to_mesh_axis_deg: angle,
                joints: pts.iter().map(|p| [p.x, p.y, p.z]).collect(),
            });
        }
    }

    // ---- 3. 蒙皮件（服装 / 毛发 / 软性装备）：夹具或真实网格
    // P1-3：头部权重分区上下文。用「装配后」的骨架（含新增软骨）构建，因为
    // 头部附件的软链骨是第 1.5 阶段才挂到 head 下的，早建会漏掉它们。
    let head_ctx = HeadChainCtx::build(&nodes, &parents, &joint_of);
    for def in outfit.skinned_meshes().iter() {
        let chains = chain_of.get(&def.id).cloned().unwrap_or_default();
        let chain: Vec<String> = chains.iter().flat_map(|c| c.bones.clone()).collect();
        let multi = multi_of.get(&def.id);
        let anchor = pick_anchor(def, &chain, &joint_of, &hidden_regions)?;
        // 头部附件判定：锚骨落在 head 子树（覆盖 toushi 这种 chain=["head"] 与
        // toufa 这种重建链），或 slot 是 head/hair（锚骨被配到颈下时也不漏）。
        let head_by_anchor = head_ctx
            .as_ref()
            .map(|c| c.contains_joint(joint_of.get(&anchor).copied()))
            .unwrap_or(false);
        let head_by_slot = matches!(def.slot, GarmentSlot::Head | GarmentSlot::Hair);
        let head_attachment = head_ctx.is_some() && (head_by_anchor || head_by_slot);
        let (geom, fit_trace) = match prebuilt.remove(&def.id) {
            // 软链件已在 1.5 阶段预建并应用过 fit：直接复用，保证「拟合主轴用的几何」
            // 与「最终绑定的几何」完全同源，避免两次读取产生口径差异。
            Some((g, t)) => (g, t),
            None => {
                let mut g = build_geometry(file, def, &anchor, &chain, opts)?;
                let t = apply_fit(
                    def.fit.as_ref(),
                    &mut g,
                    &region_box,
                    &bone_origins,
                    &def.id,
                )?;
                (g, t)
            }
        };
        let (node_idx, mesh_idx, prims, verts, anchor_joint, weights, head_partition) =
            append_skinned(
                file,
                def,
                geom,
                &anchor,
                &mut json,
                &mut nodes,
                &mut meshes,
                &mut accessors,
                &mut views,
                &mut materials,
                &mut bin,
                &joint_of,
                &chains,
                multi,
                &chain_origins,
                if head_attachment {
                    head_ctx.as_ref().map(|ctx| HeadApply {
                        ctx,
                        base_joint: *joint_of
                            .get(&anchor)
                            .or_else(|| joint_of.get(&ctx.head_bone))
                            .unwrap_or(&ctx.head_joint) as u32,
                    })
                } else {
                    None
                },
            )?;
        report.placed.push(PlacedItem {
            id: def.id.clone(),
            category: def.category.key(),
            binding: def.binding.key(),
            node: node_idx,
            mesh: mesh_idx,
            primitive_count: prims,
            vertex_count: verts,
            anchor_bone: anchor.clone(),
            anchor_joint,
            soft_chain: chain.clone(),
            fixture: def.fixture || def.mesh.trim().is_empty(),
            weights: Some(weights),
            fit: fit_trace,
            head_attachment,
            head_partition,
        });
        if def.fixture || def.mesh.trim().is_empty() {
            report.fixtures += 1;
        } else {
            report.real_meshes += 1;
        }
    }

    // ---- 4. 刚性件：挂点骨 + 静态节点
    for def in outfit.rigid().iter() {
        let sock = def
            .socket
            .as_ref()
            .ok_or_else(|| Error::Gltf(format!("刚性件 {} 缺 socket", def.id)))?;
        let bone = resolve_socket_bone(&sock.socket, sock.bone.as_deref(), &node_of)?;
        let bone_node = *node_of
            .get(&bone)
            .ok_or_else(|| Error::Gltf(format!("挂点骨 {bone} 不在资产骨架里")))?;
        let mut place = global_of(&nodes, &parents, bone_node);
        place = place.composed(&Transform::new(
            Vec3::from_array(sock.offset.translation),
            Quat::from_array(sock.offset.rotation),
            Vec3::from_array(sock.offset.scale),
        ));
        let geom = build_geometry(file, def, &bone, &[], opts)?;
        let (node_idx, mesh_idx, prims, verts) = append_rigid(
            def,
            geom,
            &place,
            &bone,
            &mut nodes,
            &mut meshes,
            &mut accessors,
            &mut views,
            &mut materials,
            &mut bin,
        )?;
        report.placed.push(PlacedItem {
            id: def.id.clone(),
            category: def.category.key(),
            binding: def.binding.key(),
            node: node_idx,
            mesh: mesh_idx,
            primitive_count: prims,
            vertex_count: verts,
            anchor_bone: bone.clone(),
            anchor_joint: None,
            soft_chain: Vec::new(),
            fixture: def.fixture || def.mesh.trim().is_empty(),
            weights: Some(WeightReport {
                mode: "single_bone",
                degraded: false,
                reason: Some("刚性挂点件：socket 单骨静态节点，不参与蒙皮".into()),
                source_skin_joints: None,
                mapped_bones: vec![bone.clone()],
                max_influences: 1,
            }),
            fit: None,
            // 刚性件走静态节点（不参与蒙皮），权重分区对它无意义
            head_attachment: false,
            head_partition: None,
        });
        if def.fixture || def.mesh.trim().is_empty() {
            report.fixtures += 1;
        } else {
            report.real_meshes += 1;
        }
    }

    // ---- 5. 纹身：只记录 decal 配方（无 CPU 纹理合成，不做假的「已上色」）
    //
    // 单源化之后这里的定位变了：纹身的**外观真值**统一在
    // `appearance.detail.tattoo`（由 `nh-customize::detail` 产出），本清单只剩
    // 「这条装扮带了哪张贴图」这一条装配线索。所以恒 `authoritative:false` ——
    // 宿主若发现两边冲突，必须以 detail 为准。
    for def in outfit.tattoo_layers().iter() {
        let t = def.texture.as_ref().expect("tattoo 校验已保证 texture");
        report.tattoo_layers.push(json!({
            "id": def.id,
            "slot": "skin:decor",
            "layer": def.layer(),
            "texture": t.texture,
            "channel": t.channel,
            "tint": t.tint,
            "opacity": round6(t.opacity),
            "blend": t.blend,
            "applied": false,
            "authoritative": false,
            "reason": "纹身真值单源化到 appearance.detail.tattoo；本条仅记录贴图来源，nh-io 不做 CPU 纹理合成",
        }));
    }
    if report.placed.iter().any(|p| p.fixture) && !opts.build_fixtures {
        report.notes.push(json!({
            "code": "nh_fixture_skipped",
            "message": "配方缺真实网格且未开启夹具生成：该类装扮只记账未落地几何",
        }));
    }

    // ---- 5c. 软骨骼链：追加摆动旋转通道（只追加，既有通道一个不改）
    append_soft_swing(
        file,
        &mut json,
        &mut accessors,
        &mut views,
        &mut bin,
        &nodes,
        &report.soft_bones,
        &mut report.swings,
    )?;

    // ---- 6. 写回 JSON 树 + extras 元信息
    json["nodes"] = json!(nodes);
    json["meshes"] = json!(meshes);
    json["accessors"] = json!(accessors);
    json["bufferViews"] = json!(views);
    json["materials"] = json!(materials);
    json["skins"][0]["joints"] = json!(joints);
    json["buffers"][0]["byteLength"] = json!(bin.len());

    report.joints_after = joints.len();
    report.meshes_after = meshes.len();
    report.nodes_after = nodes.len();

    extras::set(
        &mut json,
        "wardrobe",
        json!({
            "schema": WARDROBE_SCHEMA,
            "count": report.placed.len(),
            "hidden_sections": report.hidden.len(),
            "joints_before": report.joints_before,
            "joints_after": report.joints_after,
            "soft_bones": report.soft_bones.len(),
            "swing_channels": report.swings.len(),
            "fixtures": report.fixtures,
            "real_meshes": report.real_meshes,
        }),
    );

    Ok((
        GlbFile {
            json,
            bin,
            version: file.version,
        },
        report,
    ))
}

fn side_of_bone(name: &str) -> Side {
    let n = name.to_ascii_lowercase();
    let left = n.ends_with("_l") || n.ends_with(".l") || n.contains("_left") || n.ends_with("left");
    let right =
        n.ends_with("_r") || n.ends_with(".r") || n.contains("_right") || n.ends_with("right");
    match (left, right) {
        (true, false) => Side::Left,
        (false, true) => Side::Right,
        _ => Side::Both,
    }
}

/// 按顶点权重给每个 primitive 定区域。
fn classify_primitives(
    file: &GlbFile,
    meshes: &[Value],
    nodes: &[Value],
    joints: &[usize],
) -> Vec<Vec<Option<(BodyRegion, Side, f32)>>> {
    let mut out: Vec<Vec<Option<(BodyRegion, Side, f32)>>> = Vec::with_capacity(meshes.len());
    for mesh in meshes {
        let prims = mesh["primitives"].as_array().cloned().unwrap_or_default();
        let mut row = Vec::with_capacity(prims.len());
        for prim in &prims {
            row.push(classify_primitive(file, prim, nodes, joints));
        }
        out.push(row);
    }
    out
}

fn classify_primitive(
    file: &GlbFile,
    prim: &Value,
    nodes: &[Value],
    joints: &[usize],
) -> Option<(BodyRegion, Side, f32)> {
    let attrs = prim.get("attributes")?;
    let jacc = attrs.get("JOINTS_0")?.as_u64()? as usize;
    let wacc = attrs.get("WEIGHTS_0")?.as_u64()? as usize;
    let (jc, js) = file.accessor_u32(jacc).ok()?;
    let (wc, ws) = file.accessor_f32(wacc).ok()?;
    if jc == 0 || wc == 0 {
        return None;
    }
    let verts = js.len() / jc;

    let mut per_region: BTreeMap<BodyRegion, f64> = BTreeMap::new();
    let mut per_side: BTreeMap<&'static str, f64> = BTreeMap::new();
    let mut total = 0f64;
    for v in 0..verts {
        for k in 0..jc {
            let w = ws.get(v * wc + k).copied().unwrap_or(0.0) as f64;
            if w <= 0.0 {
                continue;
            }
            let local_joint = js[v * jc + k] as usize;
            let Some(node_idx) = joints.get(local_joint) else {
                continue;
            };
            let name = nodes
                .get(*node_idx)
                .and_then(|n| n["name"].as_str())
                .unwrap_or_default();
            let Some(region) = body_region_from_bone(name) else {
                total += w;
                continue;
            };
            *per_region.entry(region).or_insert(0.0) += w;
            *per_side.entry(side_key(side_of_bone(name))).or_insert(0.0) += w;
            total += w;
        }
    }
    if total <= 0.0 || per_region.is_empty() {
        return None;
    }
    let (region, weight) = per_region
        .iter()
        .max_by(|a, b| {
            a.1.partial_cmp(b.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(b.0))
        })
        .map(|(r, w)| (*r, *w))?;
    // 侧：该区域权重里占优的一侧
    let side = {
        let l = per_side.get("left").copied().unwrap_or(0.0);
        let r = per_side.get("right").copied().unwrap_or(0.0);
        if l > r * 3.0 {
            Side::Left
        } else if r > l * 3.0 {
            Side::Right
        } else {
            Side::Both
        }
    };
    Some((region, side, (weight / total) as f32))
}

#[allow(clippy::too_many_arguments)]
fn hide_body_sections(
    file: &GlbFile,
    meshes: &mut [Value],
    accessors: &mut [Value],
    nodes: &[Value],
    joints: &[usize],
    hide_spans: &[RegionSpan],
    hidden_regions: &std::collections::BTreeSet<BodyRegion>,
    owner: &BTreeMap<BodyRegion, String>,
    report: &mut WardrobeApplyReport,
) -> Result<()> {
    let classes = classify_primitives(file, meshes, nodes, joints);
    for mi in 0..meshes.len() {
        let prim_count = meshes[mi]["primitives"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        for pi in 0..prim_count {
            let Some(Some((region, prim_side, share))) =
                classes.get(mi).and_then(|r| r.get(pi).cloned())
            else {
                report.notes.push(json!({
                    "code": "nh_unclassified_section",
                    "mesh": mi,
                    "primitive": pi,
                    "message": "该 section 的权重骨认不出身体区域：无法判定是否被覆盖，保留原样",
                }));
                continue;
            };
            if !hidden_regions.contains(&region) {
                continue;
            }
            // 侧匹配：配方声明 Both 则整块隐藏；单侧声明只在该侧占优时隐藏
            let sides: Vec<Side> = hide_spans
                .iter()
                .filter(|s| s.region == region)
                .map(|s| s.side)
                .collect();
            let side_ok = sides.is_empty()
                || sides.contains(&Side::Both)
                || match prim_side {
                    Side::Both => true,
                    s => sides.contains(&s),
                };
            if !side_ok {
                report.kept_partial.push(KeptPartial {
                    mesh: mi,
                    primitive: pi,
                    dominant: region,
                    second: None,
                    dominant_share: share,
                    reason: "side_mismatch",
                });
                report.notes.push(json!({
                    "code": "nh_hide_side_skipped",
                    "mesh": mi,
                    "primitive": pi,
                    "region": region_key(region),
                    "section_side": side_key(prim_side),
                    "message": "覆盖区只涉及单侧，而该 section 跨两侧：整块隐藏会连未覆盖的一侧一起藏掉，故保留",
                }));
                continue;
            }
            // 权重份额过低说明它是跨区域的合并 section：隐藏会削掉别的区域
            if share < 0.8 {
                report.kept_partial.push(KeptPartial {
                    mesh: mi,
                    primitive: pi,
                    dominant: region,
                    second: None,
                    dominant_share: share,
                    reason: "multi_region",
                });
                report.notes.push(json!({
                    "code": "nh_hide_multi_region_skipped",
                    "mesh": mi,
                    "primitive": pi,
                    "region": region_key(region),
                    "dominant_share": round6(share),
                    "message": "该 section 跨多个身体区域（主导区权重 <80%），整块隐藏会削掉未覆盖区域，故保留并记账",
                }));
                continue;
            }

            let has_indices = meshes[mi]["primitives"][pi]
                .get("indices")
                .map(|v| !v.is_null())
                .unwrap_or(false);
            if !has_indices {
                report.notes.push(json!({
                    "code": "nh_hide_no_indices",
                    "mesh": mi,
                    "primitive": pi,
                    "message": "该 section 无 indices 访问器，无法用 count=0 隐藏（不删除 primitive）",
                }));
                continue;
            }
            if let Err(why) = zero_indices(meshes, accessors, mi, pi) {
                report.notes.push(json!({
                    "code": "nh_hide_zero_failed",
                    "mesh": mi,
                    "primitive": pi,
                    "message": why,
                }));
                continue;
            }
            let by = owner.get(&region).cloned().unwrap_or_default();
            let prim = &mut meshes[mi]["primitives"][pi];
            prim["extras"]["nh_hidden"] = json!({
                "schema": WARDROBE_SCHEMA,
                "region": region_key(region),
                "side": side_key(prim_side),
                "weight_share": round6(share),
                "by": by,
                "method": "indices.count=0",
            });
            report.hidden.push(HiddenPrim {
                mesh: mi,
                primitive: pi,
                region,
                side: prim_side,
                weight_share: share,
                by,
            });
        }
    }
    Ok(())
}

/// 把某 section 的索引条数清零（不删 primitive、不动节点拓扑）。
///
/// glTF 允许 `primitive.indices` 有两种写法：
/// - 对象形式 `{"count": N, ...}`：直接把它自己的 `count` 置 0；
/// - 数字形式（规范主流写法）：它只是 accessor 下标，真实条数在
///   `accessors[i].count`，必须清 accessor 的 `count`。
///   若该 accessor 被多个 section 共享，清零会连带隐藏别的区域，
///   此时拒绝并交由调用方记账保留（绝不静默改坏其它 section）。
fn zero_indices(
    meshes: &mut [Value],
    accessors: &mut [Value],
    mesh: usize,
    prim: usize,
) -> std::result::Result<&'static str, String> {
    match meshes[mesh]["primitives"][prim].get("indices").cloned() {
        Some(Value::Object(_)) => {
            meshes[mesh]["primitives"][prim]["indices"]["count"] = json!(0);
            Ok("indices.count=0")
        }
        Some(Value::Number(n)) => {
            let ai = n
                .as_u64()
                .ok_or_else(|| "primitive.indices 访问器下标非法".to_string())?
                as usize;
            if accessors.get(ai).is_none() {
                return Err(format!("primitive.indices 指向的访问器 {ai} 越界"));
            }
            let mut refs = 0usize;
            for m in meshes.iter() {
                if let Some(ps) = m["primitives"].as_array() {
                    for p in ps {
                        if p.get("indices").and_then(Value::as_u64) == Some(ai as u64) {
                            refs += 1;
                        }
                    }
                }
            }
            if refs > 1 {
                return Err(format!(
                    "indices 访问器 {ai} 被 {refs} 个 section 共享，清零会连带隐藏未覆盖区域"
                ));
            }
            accessors[ai]["count"] = json!(0);
            Ok("indices.count=0")
        }
        _ => Err("primitive.indices 既不是对象也不是访问器下标".to_string()),
    }
}

/// 追加附着骨链，返回骨名序列（父 → 子）。
///
/// 走向优先级：`layout`（该件网格主轴拟合出的世界方向 + 链首世界坐标 + 沿轴跨度）
/// 优先，缺失时才退回父骨局部 -Y。
/// 首节骨把自身局部 -Y 用旋转对齐到链方向、位移落到父骨局部空间；后续各节
/// 旋转取单位四元数、位移 (0, -L, 0)，因此整条链在世界空间沿同一方向等距排布。
/// 给出 layout 时链长按「跨度 / 节数」等分，使链首落在锚点一侧的网格端点、
/// 链尾落在另一端，权重沿链投影的 t 才能覆盖整件网格（t=0 贴发根、t=1 到发梢）。
#[allow(clippy::too_many_arguments)]
fn add_soft_chain(
    nodes: &mut Vec<Value>,
    joints: &mut Vec<usize>,
    node_of: &BTreeMap<String, usize>,
    joint_of: &mut BTreeMap<String, usize>,
    parents: &[Option<usize>],
    def: &WearableDef,
    chain: &SoftChain,
    params: &nh_customize::SoftGroupParams,
    groups: u8,
    layout: Option<(Vec3, Vec3, f32)>,
    report: &mut WardrobeApplyReport,
) -> Result<Vec<String>> {
    let parent_node = *node_of.get(&chain.parent_bone).ok_or_else(|| {
        Error::Gltf(format!(
            "毛发/软性件 {} 的附着骨 {} 不在资产骨架里",
            def.id, chain.parent_bone
        ))
    })?;
    let parent_global = global_of(nodes, parents, parent_node);
    let parent_inv = parent_global.inverse();
    // 首节骨的旋转与位移：把父骨全局变换反解到局部，让世界方向严格等于沿链方向；
    // 有 layout 时首节原点直接落在网格沿轴的近端，链长 = 跨度 / 节数（均分）。
    let (first_rot, first_trans, seg_len) = match layout {
        Some((dir, start_world, span)) if dir.length_squared() > 1e-12 && span > 1e-6 => {
            let dir = dir.normalize();
            let local_dir = parent_inv.transform_vector(dir);
            // 骨 i 落在 t = i/(n-1)：间距 = 跨度/(n-1)，链首在近端、链尾正好在远端，
            // 与渐变权重「t→骨下标 i = t*(n-1)」的映射严格一致
            let seg = (span / params.segments.saturating_sub(1).max(1) as f32).max(1e-6);
            let t_local = parent_inv.transform_point(start_world);
            let rot = if local_dir.length_squared() > 1e-12 {
                Quat::from_rotation_arc(Vec3::NEG_Y, local_dir.normalize())
            } else {
                Quat::IDENTITY
            };
            (rot, t_local, seg)
        }
        _ => (
            Quat::IDENTITY,
            Vec3::new(0.0, -params.segment_length_m, 0.0),
            params.segment_length_m,
        ),
    };
    let mut prev = parent_node;
    let mut names = Vec::new();
    for seg in 1..=params.segments {
        // 多链件的骨名必须带组号，否则同件各组的同名骨会撞名（歧义装配）
        let name = if groups > 1 {
            format!("nh_{}_soft_g{:02}_{:02}", def.id, params.group, seg)
        } else {
            format!("nh_{}_soft_{:02}", def.id, seg)
        };
        if node_of.contains_key(&name) {
            return Err(Error::Gltf(format!(
                "附着骨名 {name} 已存在：同配方重复落地会产生歧义"
            )));
        }
        let node_idx = nodes.len();
        let (t, rot) = if seg == 1 {
            (first_trans, Some(first_rot))
        } else {
            (Vec3::new(0.0, -seg_len, 0.0), None)
        };
        let axis_source = if layout.is_some() {
            "mesh_axis"
        } else {
            "parent_local_y"
        };
        let mut node = json!({
            "name": name,
            "translation": [round6(t.x), round6(t.y), round6(t.z)],
            "extras": {
                "nh_soft_chain": {
                    "schema": WARDROBE_SCHEMA,
                    "wearable": def.id,
                    "segment": seg,
                    "segments": params.segments,
                    "group": params.group,
                    "groups": groups,
                    "stiffness": round6(params.stiffness),
                    "damping": round6(params.damping),
                    "gravity": round6(params.gravity),
                    "axis_source": axis_source,
                }
            }
        });
        if let Some(r) = rot {
            node["rotation"] = json!([round6(r.x), round6(r.y), round6(r.z), round6(r.w)]);
        }
        nodes.push(node);
        // 挂到上一级（第一段挂锚点骨）
        attach_child(nodes, prev, node_idx);
        let joint_index = joints.len();
        joints.push(node_idx);
        joint_of.insert(name.clone(), joint_index);
        report.soft_bones.push(SoftBoneRec {
            wearable: def.id.clone(),
            bone: name.clone(),
            node: node_idx,
            joint_index,
            parent_bone: if seg == 1 {
                chain.parent_bone.clone()
            } else {
                names.last().cloned().unwrap_or_default()
            },
            sway: chain.sway,
            group: params.group,
            groups,
        });
        names.push(name);
        prev = node_idx;
    }
    let _ = parents;
    Ok(names)
}

/// 网格顶点主轴拟合（世界空间）：协方差矩阵 + 幂迭代求主特征向量。
///
/// 返回 (单位主轴, 来源标签)。主轴不显著（第一特征值不到平均特征值 1.05 倍，
/// 近似各向同性）时退回包围盒最长轴并标记 `bbox_longest`；顶点不足 3 个返回 None。
fn mesh_principal_axis(positions: &[f32]) -> Option<(Vec3, &'static str)> {
    let verts = positions.len() / 3;
    if verts < 3 {
        return None;
    }
    let mut c = Vec3::ZERO;
    for i in 0..verts {
        c += Vec3::new(positions[i * 3], positions[i * 3 + 1], positions[i * 3 + 2]);
    }
    c /= verts as f32;
    let (mut xx, mut xy, mut xz) = (0f64, 0f64, 0f64);
    let (mut yy, mut yz, mut zz) = (0f64, 0f64, 0f64);
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for i in 0..verts {
        let p = Vec3::new(positions[i * 3], positions[i * 3 + 1], positions[i * 3 + 2]);
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
        let d = p - c;
        xx += (d.x * d.x) as f64;
        xy += (d.x * d.y) as f64;
        xz += (d.x * d.z) as f64;
        yy += (d.y * d.y) as f64;
        yz += (d.y * d.z) as f64;
        zz += (d.z * d.z) as f64;
    }
    let extent = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    let longest = (0..3)
        .max_by(|a, b| {
            extent[*a]
                .partial_cmp(&extent[*b])
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(1);
    let bbox_axis = Vec3::new(
        if longest == 0 { 1.0 } else { 0.0 },
        if longest == 1 { 1.0 } else { 0.0 },
        if longest == 2 { 1.0 } else { 0.0 },
    );
    // 幂迭代：以包围盒最长轴作初值（确定性），固定 32 轮收敛
    let mut v = bbox_axis;
    for _ in 0..32 {
        let nv = Vec3::new(
            (xx * v.x as f64 + xy * v.y as f64 + xz * v.z as f64) as f32,
            (xy * v.x as f64 + yy * v.y as f64 + yz * v.z as f64) as f32,
            (xz * v.x as f64 + yz * v.y as f64 + zz * v.z as f64) as f32,
        );
        let l = nv.length();
        if l < 1e-12 {
            return Some((bbox_axis, "bbox_longest"));
        }
        v = nv / l;
    }
    let av = Vec3::new(
        (xx * v.x as f64 + xy * v.y as f64 + xz * v.z as f64) as f32,
        (xy * v.x as f64 + yy * v.y as f64 + yz * v.z as f64) as f32,
        (xz * v.x as f64 + yz * v.y as f64 + zz * v.z as f64) as f32,
    );
    let lambda = v.dot(av) as f64 / verts as f64;
    let mean = (xx + yy + zz) / 3.0 / verts as f64;
    // 第一特征值不显著高于均值 → 主轴不可信，退包围盒最长轴
    if mean <= 0.0 || lambda < mean * 1.05 {
        return Some((bbox_axis, "bbox_longest"));
    }
    // 符号不在这里定：由 chain_layout 按「链首贴锚骨」规则决定
    Some((v.normalize(), "mesh_principal"))
}

/// 链轴布置：主轴符号 + 链首位置 + 沿轴跨度。
///
/// 符号规则：让链首落在**离锚骨原点更近**的那一端。垂落类软性件（长发、飘带、
/// 绳索）贴根的一端必然更靠近附着骨，链首在贴根端，权重渐变 t=0 就是发根、
/// t=1 是发梢，摆动枢轴也落在贴根处。旧实现按「质心背离锚点」定号，当锚骨原点
/// 位于网格主体下方（长发披落到腰、原点在颈根）时整条链会被翻成朝上，
/// 正是本轮要修的朝向缺陷。
///
/// 返回 `(单位方向, 链首世界坐标, 沿轴投影跨度)`；跨度供 add_soft_chain 按节数
/// 均分链长，使链尾落在网格另一端。
fn chain_layout(axis: Vec3, anchor: Vec3, positions: &[f32]) -> (Vec3, Vec3, f32) {
    let verts = positions.len() / 3;
    let mut centroid = Vec3::ZERO;
    for i in 0..verts {
        centroid += Vec3::new(positions[i * 3], positions[i * 3 + 1], positions[i * 3 + 2]);
    }
    if verts > 0 {
        centroid /= verts as f32;
    }
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for i in 0..verts {
        let d = (Vec3::new(positions[i * 3], positions[i * 3 + 1], positions[i * 3 + 2])
            - centroid)
            .dot(axis);
        lo = lo.min(d);
        hi = hi.max(d);
    }
    if lo > hi {
        lo = 0.0;
        hi = 0.0;
    }
    let a = (anchor - centroid).dot(axis);
    if (a - lo).abs() <= (a - hi).abs() {
        // 锚点更靠近投影低端 → 链从低端出发，沿 +axis 生长
        (axis, centroid + axis * lo, hi - lo)
    } else {
        (-axis, centroid + axis * hi, hi - lo)
    }
}

fn attach_child(nodes: &mut [Value], parent: usize, child: usize) {
    if nodes[parent].get("children").is_none() {
        nodes[parent]["children"] = json!([]);
    }
    if let Some(arr) = nodes[parent]["children"].as_array_mut() {
        arr.push(json!(child));
    }
}

/// 选锚点骨：软性件取链尾骨；否则取覆盖区域里「最深」的一根骨。
fn pick_anchor(
    def: &WearableDef,
    chain: &[String],
    joint_of: &BTreeMap<String, usize>,
    _hidden: &std::collections::BTreeSet<BodyRegion>,
) -> Result<String> {
    if let Some(last) = chain.last() {
        return Ok(last.clone());
    }
    if let Some(s) = &def.soft {
        return Ok(s.parent_bone.clone());
    }
    let regions: Vec<BodyRegion> = def.regions.iter().map(|r| r.region).collect();
    let mut best: Option<(usize, String)> = None;
    for (name, &joint) in joint_of.iter() {
        let Some(region) = body_region_from_bone(name) else {
            continue;
        };
        if !regions.is_empty() && !regions.contains(&region) {
            continue;
        }
        // joint 下标越大越靠末端（原资产骨架按父→子顺序导出），用它近似「最深」
        let better = match &best {
            None => true,
            Some((bj, bn)) => joint > *bj || (joint == *bj && name < bn),
        };
        if better {
            best = Some((joint, name.clone()));
        }
    }
    best.map(|(_, n)| n).ok_or_else(|| {
        Error::Gltf(format!(
            "装扮 {} 找不到覆盖区域对应的驱动骨（regions={:?}）",
            def.id,
            regions.iter().map(|r| region_key(*r)).collect::<Vec<_>>()
        ))
    })
}

fn resolve_socket_bone(
    socket: &str,
    explicit: Option<&str>,
    node_of: &BTreeMap<String, usize>,
) -> Result<String> {
    if let Some(b) = explicit {
        if node_of.contains_key(b) {
            return Ok(b.to_string());
        }
        return Err(Error::Gltf(format!("配方指定的挂点骨 {b} 不在资产骨架里")));
    }
    if node_of.contains_key(socket) {
        return Ok(socket.to_string());
    }
    for (name, bone) in UE_SOCKET_TABLE {
        if *name == socket && node_of.contains_key(*bone) {
            return Ok((*bone).to_string());
        }
    }
    Err(Error::Gltf(format!(
        "挂点 {socket} 无法解析到骨：资产无同名骨，UE 挂点表也没有映射；请在配方里显式给 socket.bone"
    )))
}

/// 生成几何：真实网格优先，否则最小夹具。
fn build_geometry(
    _file: &GlbFile,
    def: &WearableDef,
    anchor: &str,
    chain: &[String],
    opts: &WardrobeOptions,
) -> Result<Geometry> {
    if !def.mesh.trim().is_empty() {
        return load_external_mesh(def, &opts.asset_roots);
    }
    if !opts.build_fixtures {
        return Err(Error::Gltf(format!(
            "装扮 {} 既无网格也未开启夹具生成",
            def.id
        )));
    }
    Ok(fixture_geometry(def, anchor, chain, opts.fixture_segments))
}

/// 真实网格：从资产根的 GLB 里取第一个 primitive 的 POSITION/NORMAL/索引。
///
/// 只取几何，不做重定向：顶点按 anchor 100% 绑定，属「结构可用、Skinned 跟随单骨」，
/// 报告里会把这一点写进 notes，不冒充完整蒙皮重定向。
fn load_external_mesh(def: &WearableDef, roots: &[PathBuf]) -> Result<Geometry> {
    let key = def.mesh.trim();
    let mut candidates: Vec<PathBuf> = Vec::new();
    let direct = PathBuf::from(key);
    if direct.is_file() {
        candidates.push(direct.clone());
    }
    if !key.to_ascii_lowercase().ends_with(".glb") {
        let mut p = PathBuf::from(format!("{key}.glb"));
        if p.is_file() {
            candidates.push(p.clone());
        }
        p = PathBuf::from(format!("{key}.GLB"));
        if p.is_file() {
            candidates.push(p);
        }
    }
    for root in roots {
        for suffix in ["", ".glb", ".GLB"] {
            let p = root.join(format!("{key}{suffix}"));
            if p.is_file() {
                candidates.push(p);
            }
        }
    }
    let Some(path) = candidates.into_iter().next() else {
        return Err(Error::Gltf(format!(
            "装扮 {} 的网格资源 {key} 找不到（可给绝对路径、或配置 asset_roots 搜索根）",
            def.id
        )));
    };
    let src = GlbFile::from_path(&path)?;
    let prim = &src.json["meshes"][0]["primitives"][0];
    let attrs = prim.get("attributes").ok_or_else(|| {
        Error::Gltf(format!(
            "{} 的第一个 primitive 无 attributes",
            path.display()
        ))
    })?;
    let pos_acc = attrs
        .get("POSITION")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| Error::Gltf(format!("{} 无 POSITION", path.display())))?
        as usize;
    let (pc, positions) = src.accessor_f32(pos_acc)?;
    if pc != 3 {
        return Err(Error::Gltf("POSITION 不是 VEC3".into()));
    }
    let normals = match attrs.get("NORMAL").and_then(|v| v.as_u64()) {
        Some(a) => {
            let (nc, n) = src.accessor_f32(a as usize)?;
            if nc != 3 {
                return Err(Error::Gltf("NORMAL 不是 VEC3".into()));
            }
            n
        }
        None => [0.0, 0.0, 1.0].repeat(positions.len() / 3),
    };
    let indices = match prim.get("indices").and_then(|v| v.as_u64()) {
        Some(a) => src.accessor_u32(a as usize)?.1,
        None => (0..(positions.len() / 3) as u32).collect(),
    };
    let verts = positions.len() / 3;

    // 源蒙皮直读：JOINTS_0/WEIGHTS_0 + skin.joints 的骨名，供按骨名映射复用。
    let skin_idx = src.json["meshes"][0]["primitives"][0]
        .get("skin")
        .and_then(Value::as_u64)
        .or_else(|| {
            src.json["nodes"].as_array().and_then(|ns| {
                ns.iter().find_map(|n| {
                    let mesh = n.get("mesh").and_then(Value::as_u64)?;
                    (mesh == 0)
                        .then(|| n.get("skin").and_then(Value::as_u64))
                        .flatten()
                })
            })
        });
    let mut src_joint_names: Vec<String> = Vec::new();
    if let Some(si) = skin_idx {
        if let Some(arr) = src.json["skins"][si as usize]["joints"].as_array() {
            for jn in arr {
                let node = jn.as_u64().unwrap_or(0) as usize;
                src_joint_names.push(
                    src.json["nodes"][node]["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                );
            }
        }
    }
    let mut src_joints: Option<Vec<[u16; 4]>> = None;
    let mut src_weights: Option<Vec<[f32; 4]>> = None;
    let mut zero_weight = 0usize;
    let mut joint_count = 0usize;
    if let (Some(jacc), Some(wacc)) = (
        attrs.get("JOINTS_0").and_then(Value::as_u64),
        attrs.get("WEIGHTS_0").and_then(Value::as_u64),
    ) {
        if !src_joint_names.is_empty() {
            if let (Ok((4, jd)), Ok((4, wd))) = (
                src.accessor_u32(jacc as usize),
                src.accessor_f32(wacc as usize),
            ) {
                if jd.len() >= verts * 4 && wd.len() >= verts * 4 {
                    let mut jr: Vec<[u16; 4]> = Vec::with_capacity(verts);
                    let mut wr: Vec<[f32; 4]> = Vec::with_capacity(verts);
                    for vi in 0..verts {
                        let mut w = [0f32; 4];
                        let mut sum = 0f32;
                        for (k, slot) in w.iter_mut().enumerate() {
                            *slot = wd[vi * 4 + k].max(0.0);
                            sum += *slot;
                        }
                        if sum > 1e-6 {
                            for slot in w.iter_mut() {
                                *slot /= sum;
                            }
                        } else {
                            zero_weight += 1;
                        }
                        jr.push([
                            jd[vi * 4] as u16,
                            jd[vi * 4 + 1] as u16,
                            jd[vi * 4 + 2] as u16,
                            jd[vi * 4 + 3] as u16,
                        ]);
                        wr.push(w);
                    }
                    joint_count = src_joint_names.len();
                    src_joints = Some(jr);
                    src_weights = Some(wr);
                }
            }
        }
    }

    Ok(Geometry {
        binds: vec![(String::new(), 1.0); verts],
        positions,
        normals,
        indices,
        weight_source: Some(SourceWeights {
            path: path.display().to_string(),
            joint_count,
            zero_weight,
        }),
        src_joints,
        src_weights,
        src_joint_names,
    })
}

/// 最小夹具：可复现的薄板/盒体，只用于验证装配结构，不代表真实服装外观。
fn fixture_geometry(def: &WearableDef, anchor: &str, chain: &[String], segments: u32) -> Geometry {
    let seg = segments.clamp(1, 8);
    let layer = def.layer() as f32;
    let mut positions: Vec<f32> = Vec::new();
    let mut normals: Vec<f32> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut binds: Vec<(String, f32)> = Vec::new();

    if !chain.is_empty() {
        // 毛发：沿骨链每一段生成一段「带」，逐段绑到对应骨，权重可验证
        let len = def
            .soft
            .as_ref()
            .map(|s| s.segment_length_m)
            .unwrap_or(0.08);
        let half = 0.05 + 0.01 * layer;
        for (si, bone) in chain.iter().enumerate() {
            let y0 = -(si as f32) * len;
            let y1 = y0 - len;
            let base = positions.len() as u32 / 3;
            for (y, ring) in [(y0, si), (y1, si + 1)] {
                let _ = ring;
                positions.extend_from_slice(&[-half, y, 0.0]);
                positions.extend_from_slice(&[half, y, 0.0]);
                positions.extend_from_slice(&[-half, y, -0.02]);
                positions.extend_from_slice(&[half, y, -0.02]);
                for _ in 0..4 {
                    normals.extend_from_slice(&[0.0, 0.0, -1.0]);
                    binds.push((bone.clone(), 1.0));
                }
            }
            indices.extend_from_slice(&[
                base,
                base + 1,
                base + 5,
                base,
                base + 5,
                base + 4,
                base + 2,
                base + 6,
                base + 3,
                base + 3,
                base + 6,
                base + 7,
                base,
                base + 4,
                base + 6,
                base,
                base + 6,
                base + 2,
            ]);
        }
        return Geometry {
            positions,
            normals,
            indices,
            binds,
            weight_source: None,
            src_joints: None,
            src_weights: None,
            src_joint_names: Vec::new(),
        };
    }

    // 服装 / 刚性件：以锚点骨为原点的薄盒，逐段沿 -Y 延长
    let width = 0.16 + 0.01 * layer;
    let depth = 0.06;
    let total = 0.18 * seg as f32;
    let y_top = 0.02;
    let y_bot = y_top - total;
    let base = 0u32;
    let xs = [-width / 2.0, width / 2.0];
    let zs = [-depth / 2.0, depth / 2.0];
    for y in [y_top, y_bot] {
        for z in zs {
            for x in xs {
                positions.extend_from_slice(&[x, y, z]);
                let n = Vec3::new(0.0, 0.0, if z < 0.0 { -1.0 } else { 1.0 });
                normals.extend_from_slice(&[n.x, n.y, n.z]);
                binds.push((anchor.to_string(), 1.0));
            }
        }
    }
    indices.extend_from_slice(&[
        base,
        base + 2,
        base + 3,
        base,
        base + 3,
        base + 1,
        base + 4,
        base + 5,
        base + 7,
        base + 4,
        base + 7,
        base + 6,
        base,
        base + 1,
        base + 5,
        base,
        base + 5,
        base + 4,
        base + 2,
        base + 6,
        base + 7,
        base + 2,
        base + 7,
        base + 3,
    ]);
    Geometry {
        positions,
        normals,
        indices,
        binds,
        weight_source: None,
        src_joints: None,
        src_weights: None,
        src_joint_names: Vec::new(),
    }
}

/// 追加一根附着骨后，重建 inverseBindMatrices（保留旧矩阵值，只在尾部追加）。
#[allow(clippy::too_many_arguments)]
fn rebuild_ibm(
    file: &GlbFile,
    json: &mut Value,
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    bin: &mut Vec<u8>,
    nodes: &[Value],
    parents: &[Option<usize>],
    new_joint_nodes: &[usize],
) -> Result<()> {
    let ibm_acc = json["skins"][0]["inverseBindMatrices"]
        .as_u64()
        .ok_or_else(|| Error::Gltf("skin 缺 inverseBindMatrices：无法追加附着骨".into()))?
        as usize;
    let (comps, old) = file.accessor_f32(ibm_acc)?;
    if comps != 16 {
        return Err(Error::Gltf("inverseBindMatrices 不是 MAT4".into()));
    }
    let old_joints: Vec<usize> = json["skins"][0]["joints"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_u64().map(|x| x as usize))
                .collect()
        })
        .unwrap_or_default();
    let old_count = old.len() / 16;
    if old_joints.len() != old_count {
        return Err(Error::Gltf(format!(
            "skin.joints({}) 与 IBM({}) 数量不一致：无法安全追加附着骨",
            old_joints.len(),
            old_count
        )));
    }
    // 绑定矩阵必须按「子骨 = inv(局部绑定) × 父骨 IBM」递推，不能一律用 inv(静止全局)：
    // 源资产的绑定姿态与节点静止姿态并不完全重合（如 head 的 IBM 带 1.0333 缩放），
    // 若新骨按 inv(静止全局) 生成，静止时软组织与父骨的蒙皮矩阵会差一个偏移/缩放，
    // 表现为发根相对 head 的残差（实测约 6cm）。
    let mut node_to_joint: BTreeMap<usize, usize> = BTreeMap::new();
    for (j, n) in old_joints.iter().enumerate() {
        node_to_joint.insert(*n, j);
    }
    for (k, n) in new_joint_nodes.iter().enumerate() {
        node_to_joint.insert(*n, old_count + k);
    }
    let mut new_ibm: Vec<Mat4> = Vec::with_capacity(new_joint_nodes.len());
    for node_idx in new_joint_nodes {
        let local = node_local_matrix(nodes, *node_idx);
        let parent_ibm = parents
            .get(*node_idx)
            .copied()
            .flatten()
            .and_then(|p| node_to_joint.get(&p).copied())
            .map(|pj| {
                if pj < old_count {
                    Mat4::from_cols_slice(&old[pj * 16..pj * 16 + 16])
                } else {
                    new_ibm[pj - old_count]
                }
            });
        let m = match parent_ibm {
            Some(pibm) => local.inverse() * pibm,
            None => global_of(nodes, parents, *node_idx).to_mat4().inverse(),
        };
        new_ibm.push(m);
    }
    let mut data = old;
    for m in &new_ibm {
        data.extend_from_slice(&m.to_cols_array());
    }
    let acc = push_mat4_accessor(accessors, views, bin, &data)?;
    json["skins"][0]["inverseBindMatrices"] = json!(acc);
    Ok(())
}

/// 节点自身的局部变换（TRS → Mat4），用于按父骨 IBM 递推绑定矩阵。
fn node_local_matrix(nodes: &[Value], idx: usize) -> Mat4 {
    let n = &nodes[idx];
    if let Some(m) = n.get("matrix").and_then(|v| v.as_array()) {
        if m.len() == 16 {
            let v: Vec<f32> = m.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect();
            return Mat4::from_cols_slice(&v);
        }
    }
    let t = n.get("translation").and_then(|v| v.as_array());
    let r = n.get("rotation").and_then(|v| v.as_array());
    let s = n.get("scale").and_then(|v| v.as_array());
    let f = |a: Option<&Vec<Value>>, i: usize, d: f32| {
        a.and_then(|v| v.get(i))
            .and_then(|x| x.as_f64())
            .unwrap_or(d as f64) as f32
    };
    let tr = Vec3::new(f(t, 0, 0.0), f(t, 1, 0.0), f(t, 2, 0.0));
    let rot = Quat::from_xyzw(f(r, 0, 0.0), f(r, 1, 0.0), f(r, 2, 0.0), f(r, 3, 1.0));
    let sc = Vec3::new(f(s, 0, 1.0), f(s, 1, 1.0), f(s, 2, 1.0));
    Mat4::from_scale_rotation_translation(sc, rot, tr)
}

fn push_mat4_accessor(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    bin: &mut Vec<u8>,
    data: &[f32],
) -> Result<usize> {
    let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (view, offset) = push_view(views, bin, &bytes);
    let count = data.len() / 16;
    accessors.push(json!({
        "bufferView": view,
        "byteOffset": offset,
        "componentType": 5126,
        "count": count,
        "type": "MAT4",
        "extras": { "generator": "neohuman::nh-io wardrobe_apply" },
    }));
    Ok(accessors.len() - 1)
}

fn push_view(views: &mut Vec<Value>, bin: &mut Vec<u8>, bytes: &[u8]) -> (usize, usize) {
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    views.push(json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": bytes.len(),
    }));
    (views.len() - 1, 0)
}

#[allow(clippy::too_many_arguments)]
fn push_vec3_accessor(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    bin: &mut Vec<u8>,
    data: &[f32],
    with_bounds: bool,
) -> usize {
    let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (view, _) = push_view(views, bin, &bytes);
    let count = data.len() / 3;
    let mut acc = json!({
        "bufferView": view,
        "byteOffset": 0,
        "componentType": 5126,
        "count": count,
        "type": "VEC3",
        "extras": { "generator": "neohuman::nh-io wardrobe_apply" },
    });
    if with_bounds {
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for i in 0..count {
            for c in 0..3 {
                let v = data[i * 3 + c];
                min[c] = min[c].min(v);
                max[c] = max[c].max(v);
            }
        }
        acc["min"] = json!([min[0], min[1], min[2]]);
        acc["max"] = json!([max[0], max[1], max[2]]);
    }
    accessors.push(acc);
    accessors.len() - 1
}

fn push_scalar_u32_accessor(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    bin: &mut Vec<u8>,
    data: &[u32],
) -> usize {
    let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (view, _) = push_view(views, bin, &bytes);
    accessors.push(json!({
        "bufferView": view,
        "byteOffset": 0,
        "componentType": 5125,
        "count": data.len(),
        "type": "SCALAR",
        "extras": { "generator": "neohuman::nh-io wardrobe_apply" },
    }));
    accessors.len() - 1
}

fn push_vec4_f32_accessor(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    bin: &mut Vec<u8>,
    data: &[f32],
) -> usize {
    let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (view, _) = push_view(views, bin, &bytes);
    accessors.push(json!({
        "bufferView": view,
        "byteOffset": 0,
        "componentType": 5126,
        "count": data.len() / 4,
        "type": "VEC4",
        "extras": { "generator": "neohuman::nh-io wardrobe_apply" },
    }));
    accessors.len() - 1
}

/// 写出 JOINTS_0 accessor：glTF 2.0 规定 joint 索引只能是
/// UNSIGNED_BYTE(5121) 或 UNSIGNED_SHORT(5123)，**不允许** FLOAT(5126)。
///
/// 按实际出现的最大 joint 索引选型：全部 ≤ 255 用 u8（每顶点 4 字节），
/// 否则用 u16（每顶点 8 字节）；超过 65535 直接报错（skin.joints 长度上限）。
/// 值本身是 `skin.joints` 的下标，可直接写入，不做任何重排或偏移。
fn push_vec4_joints_accessor(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    bin: &mut Vec<u8>,
    data: &[u32],
) -> Result<usize> {
    let max = data.iter().copied().max().unwrap_or(0);
    let (component_type, bytes): (u32, Vec<u8>) = if max <= u8::MAX as u32 {
        (5121, data.iter().map(|v| *v as u8).collect())
    } else if max <= u16::MAX as u32 {
        (
            5123,
            data.iter()
                .flat_map(|v| (*v as u16).to_le_bytes())
                .collect(),
        )
    } else {
        return Err(Error::Gltf(format!(
            "joint 索引 {max} 超出 u16 上限，skin.joints 长度非法"
        )));
    };
    let (view, _) = push_view(views, bin, &bytes);
    accessors.push(json!({
        "bufferView": view,
        "byteOffset": 0,
        "componentType": component_type,
        "count": data.len() / 4,
        "type": "VEC4",
        "extras": {
            "generator": "neohuman::nh-io wardrobe_apply",
            "nh_joint_component": if component_type == 5121 { "u8" } else { "u16" },
        },
    }));
    Ok(accessors.len() - 1)
}

/// 无源蒙皮但带软链时的回退权重：沿「链首骨 → 链尾骨」轴做渐变自动权重。
///
/// 顶点投影到链轴得归一化 t（超出链段按端点夹取）；把 t 映射到 n 根链骨的
/// 均匀节点（骨 i 位于 i/(n-1)），只在相邻两节之间线性混合，因此单顶点
/// 影响骨数 ≤2 且权重和恒为 1：t=0 → 链首骨 100%，t=1 → 链尾骨 100%。
/// 链长 <2（无链或单节）或链骨原点缺失时返回 None，由调用方退回单骨。
///
/// **退化姿态兜底（仅极端情况）**：链骨走向已改为沿该件网格主轴均分排布，正常
/// 情况下顶点在链轴上的投影跨度应接近网格主走向跨度。只有当跨度不足网格主走向
/// 跨度的 10%（链轴与网格走向近乎垂直，说明链骨朝向完全没对上）时，才改用网格
/// 包围盒最长轴作为投影轴——这是防御性分支，触发即意味着上游朝向逻辑有问题，
/// 契约里会写明 `mesh_extent` 便于追查。
/// 返回的第三项是实际生效的投影轴种类（`chain_axis` / `mesh_extent`），用于契约留痕。
fn chain_gradient_weights(
    geom: &Geometry,
    chain: &[String],
    joint_of: &BTreeMap<String, usize>,
    origins: &BTreeMap<String, Vec3>,
) -> Option<(Vec<u32>, Vec<f32>, usize, &'static str)> {
    if chain.len() < 2 {
        return None;
    }
    let mut chain_joints: Vec<u32> = Vec::with_capacity(chain.len());
    for name in chain {
        chain_joints.push(*joint_of.get(name)? as u32);
    }
    let head = *origins.get(&chain[0])?;
    let tail = *origins.get(chain.last()?)?;
    let raw_axis = tail - head;
    let axis_len2 = raw_axis.length_squared();
    if axis_len2 < 1e-8 {
        return None;
    }
    let verts = geom.positions.len() / 3;
    if verts == 0 {
        return None;
    }
    let segs = (chain.len() - 1) as f32;
    let last_seg = chain.len() - 2;

    // 网格包围盒：主走向跨度 + 质心（用于退化轴的方向判定）
    let mut bb_min = [f32::MAX; 3];
    let mut bb_max = [f32::MIN; 3];
    for vi in 0..verts {
        for k in 0..3 {
            let v = geom.positions[vi * 3 + k];
            bb_min[k] = bb_min[k].min(v);
            bb_max[k] = bb_max[k].max(v);
        }
    }
    let extent = [
        bb_max[0] - bb_min[0],
        bb_max[1] - bb_min[1],
        bb_max[2] - bb_min[2],
    ];
    let centroid = Vec3::new(
        (bb_min[0] + bb_max[0]) * 0.5,
        (bb_min[1] + bb_max[1]) * 0.5,
        (bb_min[2] + bb_max[2]) * 0.5,
    );
    let longest = (0..3)
        .max_by(|a, b| {
            extent[*a]
                .partial_cmp(&extent[*b])
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(1);
    let longest_axis = Vec3::new(
        if longest == 0 { 1.0 } else { 0.0 },
        if longest == 1 { 1.0 } else { 0.0 },
        if longest == 2 { 1.0 } else { 0.0 },
    );

    let unit_chain = raw_axis / axis_len2.sqrt();
    let (chain_min, chain_max) = projection_range(geom, head, unit_chain);
    let chain_span = chain_max - chain_min;
    let mesh_span = extent[longest];
    // 投影跨度 < 网格主走向跨度的 10% → 链轴与该件走向近乎垂直（极端异常），
    // 才改用网格主走向兜底；正常装配下链轴即网格主轴，走 chain_axis 分支
    let use_mesh_axis = chain_span < mesh_span * 0.1;
    let (axis, t_kind) = if use_mesh_axis {
        let mut a = longest_axis;
        if (centroid - head).dot(a) < 0.0 {
            a = -a;
        }
        (a, "mesh_extent")
    } else {
        (unit_chain, "chain_axis")
    };

    // 归一化基准：链轴走「链首骨→链尾骨」距离（链骨按 span/(n-1) 均分，该距离即
    // 整件网格沿轴跨度），t=0 贴发根、t=1 到发梢；网格轴走网格自身投影极值。
    let (proj_min, proj_max) = projection_range(geom, head, axis);
    let scale = if use_mesh_axis {
        (proj_max - proj_min).max(1e-6)
    } else {
        raw_axis.length()
    };
    let offset = if use_mesh_axis { proj_min } else { 0.0 };

    let mut jd: Vec<u32> = Vec::with_capacity(verts * 4);
    let mut wd: Vec<f32> = Vec::with_capacity(verts * 4);
    let mut max_influences = 1usize;
    for vi in 0..verts {
        let p = Vec3::new(
            geom.positions[vi * 3],
            geom.positions[vi * 3 + 1],
            geom.positions[vi * 3 + 2],
        );
        let t = (((p - head).dot(axis) - offset) / scale).clamp(0.0, 1.0);
        let s = t * segs;
        let i = (s.floor() as usize).min(last_seg);
        let f = (s - i as f32).clamp(0.0, 1.0);
        let (mut wa, mut wb) = (1.0f32 - f, f);
        // 超容差归一化（理论上 f+(1-f) 已为 1，兜住浮点尾差）
        let sum = wa + wb;
        if (sum - 1.0).abs() > 1e-6 {
            wa /= sum;
            wb /= sum;
        }
        if wa <= 1e-6 {
            wa = 0.0;
            wb = 1.0;
        } else if wb <= 1e-6 {
            wa = 1.0;
            wb = 0.0;
        }
        let inf = usize::from(wa > 0.0) + usize::from(wb > 0.0);
        max_influences = max_influences.max(inf);
        jd.extend_from_slice(&[chain_joints[i], chain_joints[i + 1], 0, 0]);
        wd.extend_from_slice(&[wa, wb, 0.0, 0.0]);
    }
    Some((jd, wd, max_influences, t_kind))
}

/// 多链件（`soft.groups > 1`）的分组上下文：顶点 → 组归属，以及权重边界软混合用的归一化位置。
pub struct MultiChainCtx {
    pub groups: u8,
    /// `azimuth`（绕锚点竖直轴方位角扇区）/ `vertex_order`（按顶点序等分）。
    pub by: &'static str,
    /// 每组顶点下标。
    pub members: Vec<Vec<usize>>,
    /// 每顶点所属组（硬归属，用于报告与自检）。
    pub group_of: Vec<u8>,
    /// 每顶点在分组坐标上的归一化位置 `[0,1)`（方位角 u 或序号 u）。
    pub u_of: Vec<f32>,
}

impl MultiChainCtx {
    /// 单组在 u 轴上占据的跨度。
    fn span(&self) -> f32 {
        1.0 / self.groups.max(1) as f32
    }
}

/// 把一件网格的顶点切成 N 组。
///
/// `azimuth`：绕锚点骨竖直轴（世界 Y）的方位角等分扇区。2 组时正好落在
/// 左半/右半（分界在正前/正后），即头发最常用的「左右两缕独立甩动」。
/// `vertex_order`：按顶点序号等分，用于没有环绕结构的悬挂类软件。
///
/// 任一组为空（顶点分布过偏，切了也没意义）时返回 `None`，调用方回落单链。
fn split_groups(geom: &Geometry, groups: u8, by: &str, anchor: Vec3) -> Option<MultiChainCtx> {
    let verts = geom.positions.len() / 3;
    let n = groups.clamp(1, 8);
    if verts == 0 || n < 2 {
        return None;
    }
    let order = by == "vertex_order";
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); n as usize];
    let mut group_of = vec![0u8; verts];
    let mut u_of = vec![0f32; verts];
    // 方位角起点：必须落在顶点分布最稀疏的方向，否则分界线会正好压在最密的
    // 一缕上（长发左右两缕就是这样被劈成「各让一半权重」而互相拉扯）。
    let ang0 = if order {
        0.0
    } else {
        let angs: Vec<f32> = (0..verts)
            .map(|vi| {
                let d = Vec3::new(
                    geom.positions[vi * 3],
                    geom.positions[vi * 3 + 1],
                    geom.positions[vi * 3 + 2],
                ) - anchor;
                d.z.atan2(d.x)
            })
            .collect();
        azimuth_origin(&angs, n)
    };
    for vi in 0..verts {
        let u = if order {
            (vi as f32 + 0.5) / verts as f32
        } else {
            let d = Vec3::new(
                geom.positions[vi * 3],
                geom.positions[vi * 3 + 1],
                geom.positions[vi * 3 + 2],
            ) - anchor;
            let ang = d.z.atan2(d.x);
            // 必须按 2π 取余再归一：`ang - ang0` 落在 (-2π, 2π)，直接除不清负号，
            // 负数会被下面的 clamp 全收进 0 组——2 组时表现为「左后一角被并进前半圈」，
            // 4 组时直接把最后一组清空、`split_groups` 判空回落单链（实测 groups=4 出 1 条链）。
            ((ang - ang0) / (2.0 * std::f32::consts::PI))
                .rem_euclid(1.0)
                .clamp(0.0, 0.999_999)
        };
        let g = ((u * n as f32).floor() as u32).min(n as u32 - 1) as u8;
        group_of[vi] = g;
        u_of[vi] = u;
        members[g as usize].push(vi);
    }
    if members.iter().any(|m| m.is_empty()) {
        return None;
    }
    Some(MultiChainCtx {
        groups: n,
        by: if order { "vertex_order" } else { "azimuth" },
        members,
        group_of,
        u_of,
    })
}

/// 方位角分组的起点：让 **n 条分界线整体** 离顶点最远（最大化「顶点到最近分界线」
/// 的最小角距离）。
///
/// 两缕长发（方位角聚在 0 与 π）会得到 π/2 起点，分界线正好过两缕之间两道空隙，
/// 两缕各自落在组中央而不是压线；整圈均匀分布（裙摆、发冠）各候选等价，等分即可。
///
/// 不能只按「直方图最空桶」定起点：起点与它的 1/n 周对侧同时是分界线，几个分界线
/// 各自落在不同空桶里也可能整体贴着数据（比如只差 12°），结果两缕被划进同一组。
fn azimuth_origin(angs: &[f32], groups: u8) -> f32 {
    const BINS: usize = 72;
    if angs.is_empty() {
        return 0.0;
    }
    let tau = 2.0 * std::f32::consts::PI;
    let n = groups.max(2) as f32;
    let step = tau / n;
    let mut bins = [0u32; BINS];
    for a in angs {
        let t = (*a + std::f32::consts::PI) / tau;
        let idx = ((t * BINS as f32).floor() as isize).clamp(0, BINS as isize - 1) as usize;
        bins[idx] += 1;
    }
    // 用非空桶的中心代表顶点，避免上万顶点 × 72 候选的 O(V·BINS) 开销
    let occupied: Vec<f32> = bins
        .iter()
        .enumerate()
        .filter(|(_, c)| **c > 0)
        .map(|(i, _)| (i as f32 + 0.5) / BINS as f32 * tau - std::f32::consts::PI)
        .collect();
    let mut best = 0.0f32;
    let mut best_score = -1.0f32;
    for i in 0..BINS {
        let a0 = (i as f32 + 0.5) / BINS as f32 * tau - std::f32::consts::PI;
        let mut score = f32::MAX;
        for a in &occupied {
            let rel = ((a - a0) / step).rem_euclid(1.0);
            score = score.min(rel.min(1.0 - rel) * step);
        }
        if score > best_score {
            best_score = score;
            best = a0;
        }
    }
    best
}

/// 每组的主轴布局：组内顶点 PCA 主轴 → (方向, 链首世界坐标, 沿轴跨度, 来源标签)。
///
/// 必须**按组**拟合：整件 PCA 只能给出一条链，长发左右两缕会被拟合成一根
/// 横贯两侧的轴，摆动方向就完全错了。
fn group_layouts(
    geom: &Geometry,
    ctx: &MultiChainCtx,
    anchor: Vec3,
) -> Vec<(Vec3, Vec3, f32, &'static str)> {
    ctx.members
        .iter()
        .map(|m| {
            let mut sub: Vec<f32> = Vec::with_capacity(m.len() * 3);
            for vi in m {
                sub.extend_from_slice(&geom.positions[vi * 3..vi * 3 + 3]);
            }
            match mesh_principal_axis(&sub) {
                Some((axis, src)) => {
                    let (d, s, span) = chain_layout(axis, anchor, &sub);
                    (d, s, span, src)
                }
                None => (Vec3::NEG_Y, anchor, 0.0, "parent_local_y"),
            }
        })
        .collect()
}

/// 多链渐变权重：每顶点先按组归属选链，再沿该链轴投影做相邻两节线性混合；
/// 靠近组边界时把一部分权重让给邻组，避免两缕交界处被硬切（摆动时撕裂）。
///
/// 影响骨数上界 = 2 骨 × 2 组 = 4，与 glTF 每顶点 4 影响的上限一致。
fn multi_chain_gradient_weights(
    geom: &Geometry,
    chains: &[ChainBones],
    ctx: &MultiChainCtx,
    joint_of: &BTreeMap<String, usize>,
    origins: &BTreeMap<String, Vec3>,
) -> Option<(Vec<u32>, Vec<f32>, usize, &'static str)> {
    struct GroupChain {
        joints: Vec<u32>,
        head: Vec3,
        axis: Vec3,
        scale: f32,
    }
    let verts = geom.positions.len() / 3;
    let n = chains.len();
    if verts == 0 || n < 2 || ctx.groups as usize != n {
        return None;
    }
    let mut per: Vec<GroupChain> = Vec::with_capacity(n);
    for c in chains {
        if c.bones.len() < 2 {
            return None;
        }
        let joints: Option<Vec<u32>> = c
            .bones
            .iter()
            .map(|name| joint_of.get(name).map(|j| *j as u32))
            .collect();
        let joints = joints?;
        let head = *origins.get(&c.bones[0])?;
        let tail = *origins.get(c.bones.last()?)?;
        let raw = tail - head;
        let len = raw.length();
        if len < 1e-5 {
            return None;
        }
        per.push(GroupChain {
            joints,
            head,
            axis: raw / len,
            scale: len,
        });
    }
    // 沿链轴投影取「相邻两节骨 + 线性混合系数」
    let sample = |c: &GroupChain, p: Vec3| -> (u32, u32, f32, f32) {
        let segs = (c.joints.len() - 1) as f32;
        let t = (((p - c.head).dot(c.axis)) / c.scale).clamp(0.0, 1.0);
        let s = t * segs;
        let i = (s.floor() as usize).min(c.joints.len() - 2);
        let f = (s - i as f32).clamp(0.0, 1.0);
        (c.joints[i], c.joints[i + 1], 1.0 - f, f)
    };
    let span = ctx.span();
    // 组间过渡带宽度（占单组跨度的比例）：太小会在交界处突变，太大则两缕互相牵连
    const BLEND_FRAC: f32 = 0.15;
    let mut jd: Vec<u32> = Vec::with_capacity(verts * 4);
    let mut wd: Vec<f32> = Vec::with_capacity(verts * 4);
    let mut max_influences = 2usize;
    for vi in 0..verts {
        let p = Vec3::new(
            geom.positions[vi * 3],
            geom.positions[vi * 3 + 1],
            geom.positions[vi * 3 + 2],
        );
        let g = ctx.group_of[vi] as usize;
        let (ja, jb, wa, wb) = sample(&per[g], p);
        let local = (ctx.u_of[vi] - g as f32 * span).clamp(0.0, span);
        let (edge, to_next) = if local < span * 0.5 {
            (local / span, false)
        } else {
            ((span - local) / span, true)
        };
        let mut slots = [(ja, wa), (jb, wb), (0u32, 0f32), (0u32, 0f32)];
        if edge < BLEND_FRAC {
            let nb = if to_next {
                (g + 1) % n
            } else {
                (g + n - 1) % n
            };
            let mix = 0.5 * (1.0 - edge / BLEND_FRAC);
            let (na, nbb, nwa, nwb) = sample(&per[nb], p);
            slots = [
                (ja, wa * (1.0 - mix)),
                (jb, wb * (1.0 - mix)),
                (na, nwa * mix),
                (nbb, nwb * mix),
            ];
        }
        // 归一化 + 剪枝（丢零权重后再压缩，保证前 k 槽连续）
        let sum: f32 = slots.iter().map(|s| s.1).sum();
        let inv = if sum > 1e-9 { 1.0 / sum } else { 0.0 };
        let mut jrow = [0u32; 4];
        let mut wrow = [0f32; 4];
        let mut k = 0usize;
        for (j, w) in slots {
            let w = w * inv;
            if w <= 1e-6 || k >= 4 {
                continue;
            }
            jrow[k] = j;
            wrow[k] = w;
            k += 1;
        }
        if k == 0 {
            // 兜底：权重全零时绑到本组链首，绝不写出零权重顶点
            jrow[0] = per[g].joints[0];
            wrow[0] = 1.0;
            k = 1;
        }
        max_influences = max_influences.max(k);
        jd.extend_from_slice(&jrow);
        wd.extend_from_slice(&wrow);
    }
    Some((jd, wd, max_influences, ctx.by))
}

/// 顶点在给定单位轴上的投影极值（相对 `origin`）。
fn projection_range(geom: &Geometry, origin: Vec3, axis: Vec3) -> (f32, f32) {
    let verts = geom.positions.len() / 3;
    let mut lo = f32::MAX;
    let mut hi = f32::MIN;
    for vi in 0..verts {
        let p = Vec3::new(
            geom.positions[vi * 3],
            geom.positions[vi * 3 + 1],
            geom.positions[vi * 3 + 2],
        );
        let d = (p - origin).dot(axis);
        lo = lo.min(d);
        hi = hi.max(d);
    }
    (lo, hi)
}

/// 头部骨链上下文：哪些骨算「头部骨链」、颈过渡骨是谁、head 枢轴在哪。
///
/// 为什么不用 BodyRegion 判：`BodyRegion` 只分 head/face/torso，判不出「颈部过渡」，
/// 也判不出「挂 head 下的软骨链算不算头」。这里按**骨架拓扑**（head 子树）判定，
/// 软骨链天然落在子树内，躯干骨天然落在子树外，不依赖任何命名白名单。
#[derive(Clone, Debug)]
struct HeadChainCtx {
    /// head 骨名（`head`）。
    head_bone: String,
    /// head 在 skin.joints 里的局部下标。
    head_joint: usize,
    /// 头部骨链：head 子树内全部骨的 joint 局部下标，供逐顶点判定用。
    joints: BTreeSet<usize>,
    /// joint 局部下标 → 骨名，用于记录实际用到 / 被剔除的骨。
    joint_name: BTreeMap<usize, String>,
    /// 颈骨：head 的祖先链里最近的、名字含 `neck` 的骨（本骨架为 `neck_01`）。
    neck_bone: Option<String>,
    neck_joint: Option<usize>,
    /// head 骨世界原点 y（米），颈部过渡带自它向下量。
    head_y: f32,
}

impl HeadChainCtx {
    /// 从骨架拓扑构建；资产没有 `head` 骨或 `head` 不在 skin 里时返回 None。
    fn build(
        nodes: &[Value],
        parents: &[Option<usize>],
        joint_of: &BTreeMap<String, usize>,
    ) -> Option<Self> {
        let head_bone = "head".to_string();
        let head_joint = *joint_of.get(&head_bone)?;
        let head_node = nodes
            .iter()
            .position(|n| n["name"].as_str() == Some(head_bone.as_str()))?;

        let mut joints: BTreeSet<usize> = BTreeSet::new();
        let mut joint_name: BTreeMap<usize, String> = BTreeMap::new();
        let mut stack = vec![head_node];
        let mut seen: BTreeSet<usize> = BTreeSet::new();
        while let Some(ni) = stack.pop() {
            if !seen.insert(ni) {
                continue;
            }
            if let Some(name) = nodes.get(ni).and_then(|n| n["name"].as_str()) {
                if let Some(j) = joint_of.get(name) {
                    joints.insert(*j);
                    joint_name.insert(*j, name.to_string());
                }
            }
            for c in nodes
                .get(ni)
                .and_then(|n| n["children"].as_array())
                .into_iter()
                .flatten()
            {
                if let Some(ci) = c.as_u64() {
                    stack.push(ci as usize);
                }
            }
        }
        // 颈骨只看祖先链，不看子节点：head 子树里的 `face_*` 绝不能被当成颈骨
        let mut cur = head_node;
        let mut neck: Option<(String, usize)> = None;
        for _ in 0..8 {
            let Some(p) = parents.get(cur).copied().flatten() else {
                break;
            };
            let name = nodes
                .get(p)
                .and_then(|n| n["name"].as_str())
                .unwrap_or_default();
            if name.to_ascii_lowercase().contains("neck") {
                if let Some(j) = joint_of.get(name) {
                    neck = Some((name.to_string(), *j));
                }
                break;
            }
            cur = p;
        }
        let head_y = global_of(nodes, parents, head_node).translation.y;
        Some(Self {
            head_bone,
            head_joint,
            joints,
            joint_name,
            neck_bone: neck.as_ref().map(|n| n.0.clone()),
            neck_joint: neck.map(|n| n.1),
            head_y,
        })
    }

    /// 锚骨是否落在头部骨链上。
    fn contains_joint(&self, joint: Option<usize>) -> bool {
        joint.map(|j| self.joints.contains(&j)).unwrap_or(false)
    }
}

/// 头部附件的权重分区：头皮/面部带锁死 head 子树，颈部窄带做 head↔neck 过渡。
///
/// 输入是 `resolve_vertex_weights` 的产物（已是目标骨架的 joint 局部下标 + 权重），
/// 输出是分区后的同一结构。规则：
///
/// - **头皮 / 面部带**（`y >= head 枢轴`）：权重只保留 head 子树内的骨；子树外的
///   权重（躯干/骨盆/四肢）整体丢弃，并把子树内权重按比例放大到 1。子树内一根都
///   没有时（源蒙皮完全绑在躯干上）整顶点重挂到 `base_joint`（锚骨或 head）。
/// - **颈部过渡带**（`y < head 枢轴`，向下 `HEAD_NAPE_BAND_M`）：head 子树权重占
///   `1 - n`、颈骨占 `n`，`n` 由 0 线性升到 `HEAD_NECK_MAX_SHARE` 上限；更靠下的
///   取上限，避免发尾彻底跟躯干走。
///
/// 全程不动入参，输出按「权重降序 + joint 升序」排前 4 位后重新归一，
/// 保证同一输入两次运行逐字节一致。
fn partition_head_weights(
    positions: &[f32],
    joints_data: &[u32],
    weights_data: &[f32],
    ctx: &HeadChainCtx,
    base_joint: u32,
) -> (Vec<u32>, Vec<f32>, HeadPartitionRec) {
    let verts = positions.len() / 3;
    let mut rec = HeadPartitionRec {
        head_bone: ctx.head_bone.clone(),
        neck_bone: ctx.neck_bone.clone(),
        ..Default::default()
    };
    let mut jd: Vec<u32> = Vec::with_capacity(verts * 4);
    let mut wd: Vec<f32> = Vec::with_capacity(verts * 4);
    let mut used: BTreeSet<usize> = BTreeSet::new();
    let mut dropped: BTreeSet<usize> = BTreeSet::new();

    for vi in 0..verts {
        let y = positions.get(vi * 3 + 1).copied().unwrap_or(ctx.head_y);
        // 目标颈权重：枢轴以下 60mm 内线性升到上限，再往下取上限
        let mut neck_share = 0.0f32;
        if ctx.neck_joint.is_some() {
            let below = ctx.head_y - y;
            if below > 0.0 {
                let t = (below / HEAD_NAPE_BAND_M).clamp(0.0, 1.0);
                neck_share = t * HEAD_NECK_MAX_SHARE;
            }
        }
        // 拆出「头部骨链内权重」与「链外权重」
        let mut chain: Vec<(u32, f32)> = Vec::new();
        let mut outside = 0.0f32;
        for k in 0..4 {
            let w = weights_data.get(vi * 4 + k).copied().unwrap_or(0.0);
            if w <= 1e-6 {
                continue;
            }
            let j = joints_data.get(vi * 4 + k).copied().unwrap_or(0) as usize;
            if ctx.joints.contains(&j) {
                chain.push((j as u32, w));
            } else if Some(j) == ctx.neck_joint {
                // 源蒙皮本来就给了颈权重：保留，但压到上限之内
                neck_share = neck_share.max(w.min(HEAD_NECK_MAX_SHARE));
            } else {
                outside += w;
                dropped.insert(j);
            }
        }
        if outside > 1e-4 {
            rec.rebased_vertices += 1;
        }
        let sum: f32 = chain.iter().map(|c| c.1).sum();
        if sum <= 1e-6 {
            // 整顶点没有任何头部权重：重挂到锚骨（锚骨不在头部骨链时用 head 自身）
            chain.clear();
            chain.push((base_joint, 1.0));
            rec.rebased_vertices += 1;
        }
        let sum: f32 = chain.iter().map(|c| c.1).sum();
        let keep = (1.0 - neck_share).clamp(0.0, 1.0);
        let mut out: Vec<(u32, f32)> = chain.iter().map(|(j, w)| (*j, w / sum * keep)).collect();
        if let (Some(nj), true) = (ctx.neck_joint, neck_share > 1e-6) {
            out.push((nj as u32, neck_share));
            rec.nape_vertices += 1;
            rec.max_neck_share = rec.max_neck_share.max(neck_share);
        } else {
            rec.scalp_vertices += 1;
        }
        // 权重降序 + joint 升序：并列时按 joint 定序，杜绝排序抖动带来的字节漂移
        out.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        out.truncate(4);
        // 截断会丢掉最小的一项（多链件组边界混合后可能占 4 槽 + 颈骨 = 5 项），
        // 直接按剩余项归一化会把丢掉的份额按比例摊给**颈骨**，把颈权重顶过上限
        // （实测 0.35 → 0.417）。这里把颈权重重新压回上限，超出部分只回填给头部链骨。
        if let (Some(nj), true) = (ctx.neck_joint, out.len() > 1) {
            let total: f32 = out.iter().map(|c| c.1).sum();
            let cap = total * HEAD_NECK_MAX_SHARE;
            if let Some(pos) = out.iter().position(|(j, _)| *j as usize == nj) {
                let over = out[pos].1 - cap;
                if over > 1e-6 {
                    let chain_sum: f32 = out
                        .iter()
                        .filter(|(j, _)| *j as usize != nj)
                        .map(|c| c.1)
                        .sum();
                    out[pos].1 = cap;
                    if chain_sum > 1e-9 {
                        for (j, w) in out.iter_mut() {
                            if *j as usize != nj {
                                *w += over * (*w / chain_sum);
                            }
                        }
                    } else {
                        out[pos].1 = total;
                    }
                }
            }
        }
        let total: f32 = out.iter().map(|c| c.1).sum();
        let mut slots = [0u32; 4];
        let mut wts = [0f32; 4];
        let mut n = 0usize;
        for (j, w) in out.iter() {
            if *w <= 0.0 {
                continue;
            }
            slots[n] = *j;
            wts[n] = w / total;
            used.insert(*j as usize);
            n += 1;
        }
        rec.max_influences = rec.max_influences.max(n);
        jd.extend_from_slice(&slots);
        wd.extend_from_slice(&wts);
    }
    // head 自身必须出现在 used 里（即便该件全绑在软骨上也说明它跟着头）
    used.insert(ctx.head_joint);
    rec.used_bones = used
        .iter()
        .filter_map(|j| ctx.joint_name.get(j).cloned())
        .collect();
    rec.dropped_bones = dropped
        .iter()
        .filter_map(|j| ctx.joint_name.get(j).cloned())
        .take(8)
        .collect();
    (jd, wd, rec)
}

/// 逐顶点权重解析：复用源网格 JOINTS_0/WEIGHTS_0（按骨名映射）；
/// 无源蒙皮但存在长度 ≥2 的软链时按链轴渐变自动生成权重（`chain_gradient`）；
/// 其余情况整件退回锚骨单骨，并把 degraded 原因写进报告。
///
/// 硬约束：**禁止静默降级**——`mode == "single_bone"` 且非夹具时 `degraded`
/// 必为 true，`reason` 必非空。
fn resolve_vertex_weights(
    def: &WearableDef,
    geom: &Geometry,
    anchor: &str,
    joint_of: &BTreeMap<String, usize>,
    chains: &[ChainBones],
    multi: Option<&MultiChainCtx>,
    chain_origins: &BTreeMap<String, Vec3>,
) -> Result<(Vec<u32>, Vec<f32>, WeightReport)> {
    let verts = geom.positions.len() / 3;
    // 单链路径的扁平骨名（多链件在下面单独处理，不会走到这里）
    let chain: Vec<String> = chains.first().map(|c| c.bones.clone()).unwrap_or_default();
    let chain = chain.as_slice();
    let anchor_joint = *joint_of.get(anchor).ok_or_else(|| {
        Error::Gltf(format!(
            "装扮 {} 绑定的骨 {anchor} 不在 skin.joints 里",
            def.id
        ))
    })? as u32;
    let source_joints = geom
        .weight_source
        .as_ref()
        .map(|s| s.joint_count)
        .filter(|n| *n > 0);

    let single_bone = |why: Option<String>, degraded: bool| -> (Vec<u32>, Vec<f32>, WeightReport) {
        let mut jd = Vec::with_capacity(verts * 4);
        let mut wd = Vec::with_capacity(verts * 4);
        for _ in 0..verts {
            jd.extend_from_slice(&[anchor_joint, 0, 0, 0]);
            wd.extend_from_slice(&[1.0, 0.0, 0.0, 0.0]);
        }
        (
            jd,
            wd,
            WeightReport {
                mode: "single_bone",
                degraded,
                reason: why,
                source_skin_joints: source_joints,
                mapped_bones: vec![anchor.to_string()],
                max_influences: 1,
            },
        )
    };

    let (src_j, src_w) = match (geom.src_joints.as_ref(), geom.src_weights.as_ref()) {
        (Some(j), Some(w)) if j.len() == verts && w.len() == verts => (j, w),
        _ => {
            // 多链件：每组一条独立链，逐顶点按组归属取链 + 组边界软混合
            if let Some(ctx) = multi {
                if let Some((jd, wd, max_inf, group_by)) =
                    multi_chain_gradient_weights(geom, chains, ctx, joint_of, chain_origins)
                {
                    let mut mapped: Vec<String> = Vec::new();
                    for c in chains {
                        mapped.extend(c.bones.clone());
                    }
                    return Ok((
                        jd,
                        wd,
                        WeightReport {
                            mode: "multi_chain_gradient",
                            degraded: false,
                            reason: Some(format!(
                                "无源蒙皮：{} 组多链按组拟合主轴（分组依据 {}），逐顶点归属本组链做投影渐变，组边界 {}% 跨度内与邻组软混合；每链独立刚度",
                                chains.len(),
                                group_by,
                                15
                            )),
                            source_skin_joints: source_joints,
                            mapped_bones: mapped,
                            max_influences: max_inf,
                        },
                    ));
                }
            }
            // 无源蒙皮但存在软链：按链轴渐变生成自动权重，避免整件刚性绑在叶端骨
            if let Some((jd, wd, max_inf, axis_kind)) =
                chain_gradient_weights(geom, chain, joint_of, chain_origins)
            {
                let axis_note = if axis_kind == "mesh_extent" {
                    "；链轴与该件网格走向近乎垂直（跨度不足 10%），投影轴降级为网格主走向兜底"
                } else {
                    ""
                };
                return Ok((
                    jd,
                    wd,
                    WeightReport {
                        mode: "chain_gradient",
                        degraded: false,
                        reason: Some(format!(
                            "无源蒙皮：按软链 {} 的链轴投影生成渐变自动权重（{}→{}，相邻两节线性混合，投影轴 {}）{}",
                            chain.len(),
                            chain[0],
                            chain[chain.len() - 1],
                            axis_kind,
                            axis_note
                        )),
                        source_skin_joints: source_joints,
                        mapped_bones: chain.to_vec(),
                        max_influences: max_inf,
                    },
                ));
            }
            // 真实网格无蒙皮 → 降级且必须写明原因；夹具本来就是按锚骨生成，不算降级
            return Ok(match &geom.weight_source {
                None => single_bone(
                    Some("夹具几何：按锚骨单骨生成（无源蒙皮）".to_string()),
                    false,
                ),
                Some(src) => single_bone(
                    Some(if src.joint_count > 0 {
                        format!(
                            "源网格 {} 的 JOINTS_0/WEIGHTS_0 无法解释（缺 skin 或分量不足）",
                            src.path
                        )
                    } else {
                        format!(
                            "源网格 {} 无 JOINTS_0/WEIGHTS_0（无蒙皮），按锚骨 {anchor} 单骨 100%",
                            src.path
                        )
                    }),
                    true,
                ),
            });
        }
    };

    let mut missing: BTreeSet<String> = BTreeSet::new();
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut mapped: Vec<([u32; 4], [f32; 4])> = Vec::with_capacity(verts);
    let mut zero_vertices: Vec<usize> = Vec::new();
    let mut max_inf = 0u8;
    for vi in 0..verts {
        let jrow = src_j[vi];
        let wrow = src_w[vi];
        let mut jl = [0u32; 4];
        let mut wl = [0f32; 4];
        let mut inf = 0u8;
        for k in 0..4 {
            if wrow[k] <= 1e-6 {
                continue;
            }
            let name = geom
                .src_joint_names
                .get(jrow[k] as usize)
                .map(String::as_str)
                .unwrap_or_default();
            if name.is_empty() {
                missing.insert(format!("joint#{}", jrow[k]));
                continue;
            }
            match joint_of.get(name) {
                Some(ji) => {
                    jl[k] = *ji as u32;
                    wl[k] = wrow[k];
                    inf += 1;
                    used.insert(name.to_string());
                }
                None => {
                    missing.insert(name.to_string());
                }
            }
        }
        if inf == 0 {
            zero_vertices.push(vi);
        }
        max_inf = max_inf.max(inf);
        mapped.push((jl, wl));
    }

    if !missing.is_empty() {
        let mut names: Vec<&str> = missing.iter().map(String::as_str).collect();
        let total = names.len();
        names.truncate(8);
        let suffix = if total > names.len() {
            format!(" 等 {total} 根")
        } else {
            String::new()
        };
        return Ok(single_bone(
            Some(format!(
                "源蒙皮骨名无法映射到目标骨架：{}{suffix}（整件退回锚骨 {anchor} 单骨 100%）",
                names.join(", ")
            )),
            true,
        ));
    }

    if zero_vertices.len() == verts {
        return Ok(single_bone(
            Some(format!(
                "源网格 {} 的 WEIGHTS_0 全为 0（{} 顶点），按锚骨 {anchor} 单骨兜底",
                geom.weight_source
                    .as_ref()
                    .map(|s| s.path.as_str())
                    .unwrap_or("?"),
                geom.weight_source
                    .as_ref()
                    .map(|s| s.zero_weight)
                    .unwrap_or(verts)
            )),
            true,
        ));
    }

    // 少量零权重顶点：按锚骨兜底，但整体模式仍是 source_skin，并如实标注降级
    let partial_zero = !zero_vertices.is_empty();
    for vi in zero_vertices {
        mapped[vi] = ([anchor_joint, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]);
        used.insert(anchor.to_string());
        max_inf = max_inf.max(1);
    }

    let mut jd: Vec<u32> = Vec::with_capacity(verts * 4);
    let mut wd: Vec<f32> = Vec::with_capacity(verts * 4);
    for (j, w) in &mapped {
        jd.extend_from_slice(j);
        wd.extend_from_slice(w);
    }
    Ok((
        jd,
        wd,
        WeightReport {
            mode: "source_skin",
            degraded: partial_zero,
            reason: partial_zero.then(|| {
                format!("部分顶点源权重为 0，已按锚骨 {anchor} 兜底（其余顶点复用源蒙皮）")
            }),
            source_skin_joints: source_joints,
            mapped_bones: used.into_iter().collect(),
            max_influences: max_inf.max(1) as usize,
        },
    ))
}

/// 身体区域包围盒（骨架空间，取权重最大的那根骨所属区域）。
/// 隐藏件只把 `indices.count` 置 0，顶点不动，因此这里对原始资产直接采样。
fn region_bounds(
    file: &GlbFile,
    nodes: &[Value],
    joints: &[usize],
) -> BTreeMap<BodyRegion, ([f32; 3], [f32; 3])> {
    let mut out: BTreeMap<BodyRegion, ([f32; 3], [f32; 3])> = BTreeMap::new();
    for mesh in file.json["meshes"].as_array().cloned().unwrap_or_default() {
        for prim in mesh["primitives"].as_array().cloned().unwrap_or_default() {
            let Some(attrs) = prim["attributes"].as_object() else {
                continue;
            };
            let Some(pos_acc) = attrs.get("POSITION").and_then(Value::as_u64) else {
                continue;
            };
            let Ok((pc, pos)) = file.accessor_f32(pos_acc as usize) else {
                continue;
            };
            if pc != 3 || pos.len() < 3 {
                continue;
            }
            let skin = match (
                attrs.get("JOINTS_0").and_then(Value::as_u64),
                attrs.get("WEIGHTS_0").and_then(Value::as_u64),
            ) {
                (Some(j), Some(w)) => {
                    match (file.accessor_u32(j as usize), file.accessor_f32(w as usize)) {
                        (Ok((4, jd)), Ok((4, wd))) => Some((jd, wd)),
                        _ => None,
                    }
                }
                _ => None,
            };
            for vi in 0..pos.len() / 3 {
                let joint_idx = match &skin {
                    Some((jd, wd)) if jd.len() >= (vi + 1) * 4 && wd.len() >= (vi + 1) * 4 => {
                        let mut best = 0usize;
                        let mut bw = f32::NEG_INFINITY;
                        for k in 0..4 {
                            if wd[vi * 4 + k] > bw {
                                bw = wd[vi * 4 + k];
                                best = k;
                            }
                        }
                        jd[vi * 4 + best] as usize
                    }
                    _ => 0,
                };
                let Some(node) = joints.get(joint_idx) else {
                    continue;
                };
                let Some(name) = nodes.get(*node).and_then(|n| n["name"].as_str()) else {
                    continue;
                };
                let Some(region) = body_region_from_bone(name) else {
                    continue;
                };
                let p = [pos[vi * 3], pos[vi * 3 + 1], pos[vi * 3 + 2]];
                let e = out
                    .entry(region)
                    .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
                for ((lo, hi), v) in e.0.iter_mut().zip(e.1.iter_mut()).zip(p) {
                    *lo = lo.min(v);
                    *hi = hi.max(v);
                }
            }
        }
    }
    out
}

/// 落地 `fit`：`p' = R · (S · (p − C)) + C + T`，再叠加 auto 对位修正。
/// 纯几何层，不动骨架、不改 skin。
fn apply_fit(
    fit: Option<&FitDef>,
    geom: &mut Geometry,
    region_box: &BTreeMap<BodyRegion, ([f32; 3], [f32; 3])>,
    bone_origins: &BTreeMap<String, Vec3>,
    id: &str,
) -> Result<Option<Value>> {
    let Some(fit) = fit else {
        return Ok(None);
    };
    let verts = geom.positions.len() / 3;
    if verts == 0 {
        return Ok(None);
    }
    let (src_min, src_max) = bounds(&geom.positions);
    let src_size = [
        src_max[0] - src_min[0],
        src_max[1] - src_min[1],
        src_max[2] - src_min[2],
    ];
    let center = Vec3::new(
        (src_min[0] + src_max[0]) * 0.5,
        (src_min[1] + src_max[1]) * 0.5,
        (src_min[2] + src_max[2]) * 0.5,
    );

    let mut scale = fit.scale.xyz();
    for (a, s) in scale.iter().enumerate() {
        if !s.is_finite() || s.abs() < 1e-6 {
            return Err(Error::Gltf(format!(
                "装扮 {id} 的 fit.scale 非法（第 {a} 轴为 {s}）"
            )));
        }
    }

    // auto 目标：region 包围盒 或 锚骨原点（退化盒）
    let mut target: Option<([f32; 3], [f32; 3])> = None;
    let mut target_label = String::new();
    let mut fit_axis: Option<FitAxis> = None;
    let mut uniform = true;
    let mut fill = 1.0f32;
    if let Some(auto) = &fit.auto {
        fit_axis = auto.fit_axis;
        uniform = auto.uniform;
        fill = auto.fill;
        if let Some(region) = auto.region {
            let Some((lo, hi)) = region_box.get(&region) else {
                return Err(Error::Gltf(format!(
                    "装扮 {id} 的 fit.auto.region = {region:?} 在资产本体上没有任何顶点，拒绝静默跳过"
                )));
            };
            target = Some((*lo, *hi));
            target_label = format!("{region:?}").to_ascii_lowercase();
        } else if let Some(bone) = &auto.bone {
            let Some(origin) = bone_origins.get(bone) else {
                return Err(Error::Gltf(format!(
                    "装扮 {id} 的 fit.auto.bone = {bone} 不在资产骨架里"
                )));
            };
            let o = [origin.x, origin.y, origin.z];
            target = Some((o, o));
            target_label = bone.clone();
        }
    }

    // 尺寸归一：按 fit_axis 的目标尺寸 × fill / 源尺寸
    if let (Some(axis), Some((lo, hi))) = (fit_axis, target) {
        let ai = match axis {
            FitAxis::X => 0,
            FitAxis::Y => 1,
            FitAxis::Z => 2,
        };
        let target_size = hi[ai] - lo[ai];
        if src_size[ai] > 1e-6 && target_size > 1e-6 && fill.is_finite() && fill > 0.0 {
            let ratio = target_size * fill / src_size[ai];
            if uniform {
                for s in scale.iter_mut() {
                    *s *= ratio;
                }
            } else {
                scale[ai] *= ratio;
            }
        }
    }

    let q = Quat::from_array(fit.rotation);
    if !q.is_finite() {
        return Err(Error::Gltf(format!("装扮 {id} 的 fit.rotation 含非法值")));
    }
    let q = q.normalize();
    for i in 0..verts {
        let p = Vec3::new(
            geom.positions[i * 3],
            geom.positions[i * 3 + 1],
            geom.positions[i * 3 + 2],
        ) - center;
        let ps = Vec3::new(p.x * scale[0], p.y * scale[1], p.z * scale[2]);
        let pr = q * ps + center;
        geom.positions[i * 3] = pr.x;
        geom.positions[i * 3 + 1] = pr.y;
        geom.positions[i * 3 + 2] = pr.z;

        let n = Vec3::new(
            geom.normals[i * 3],
            geom.normals[i * 3 + 1],
            geom.normals[i * 3 + 2],
        );
        // 非等比缩放下法线用逆转置：n' = R · (n / S)
        let ns = Vec3::new(n.x / scale[0], n.y / scale[1], n.z / scale[2]);
        let nr = (q * ns).normalize_or_zero();
        geom.normals[i * 3] = nr.x;
        geom.normals[i * 3 + 1] = nr.y;
        geom.normals[i * 3 + 2] = nr.z;
    }

    let (mut min2, mut max2) = bounds(&geom.positions);
    let mut trans = Vec3::from_array(fit.translation);
    let mut applied: Vec<&'static str> = Vec::new();
    if let Some(auto) = &fit.auto {
        for al in &auto.align {
            match (al, target) {
                (FitAlign::CenterX, Some((lo, hi))) => {
                    trans.x += (lo[0] + hi[0]) * 0.5 - (min2[0] + max2[0]) * 0.5;
                }
                (FitAlign::CenterY, Some((lo, hi))) => {
                    trans.y += (lo[1] + hi[1]) * 0.5 - (min2[1] + max2[1]) * 0.5;
                }
                (FitAlign::CenterZ, Some((lo, hi))) => {
                    trans.z += (lo[2] + hi[2]) * 0.5 - (min2[2] + max2[2]) * 0.5;
                }
                (FitAlign::Top, Some((_, hi))) => {
                    trans.y += hi[1] - max2[1];
                }
                (FitAlign::Bottom, Some((lo, _))) => {
                    trans.y += lo[1] - min2[1];
                }
                _ => {}
            }
            applied.push(al.key());
        }
    }
    for i in 0..verts {
        geom.positions[i * 3] += trans.x;
        geom.positions[i * 3 + 1] += trans.y;
        geom.positions[i * 3 + 2] += trans.z;
    }
    let (rmin, rmax) = bounds(&geom.positions);
    let _ = (&mut min2, &mut max2);

    let r6 = |a: [f32; 3]| [round6(a[0]), round6(a[1]), round6(a[2])];
    let src_min6 = r6(src_min);
    let src_max6 = r6(src_max);
    let src_size6 = r6(src_size);
    let scale6 = r6(scale);
    let rot6 = [
        round6(fit.rotation[0]),
        round6(fit.rotation[1]),
        round6(fit.rotation[2]),
        round6(fit.rotation[3]),
    ];
    let trans6 = r6([trans.x, trans.y, trans.z]);
    let user_trans6 = r6(fit.translation);
    let rmin6 = r6(rmin);
    let rmax6 = r6(rmax);
    let result_size6 = [
        round6(rmax[0] - rmin[0]),
        round6(rmax[1] - rmin[1]),
        round6(rmax[2] - rmin[2]),
    ];
    let auto_json = if target_label.is_empty() {
        Value::Null
    } else {
        json!({
            "target": target_label,
            "fit_axis": fit_axis.map(FitAxis::key),
            "fill": round6(fill),
            "uniform": uniform,
            "align": applied,
        })
    };

    Ok(Some(json!({
        "source_bbox": { "min": src_min6, "max": src_max6 },
        "source_size": src_size6,
        "scale_applied": scale6,
        "rotation_applied": rot6,
        "translation_applied": trans6,
        "user_translation": user_trans6,
        "auto_target": auto_json,
        "result_bbox": { "min": rmin6, "max": rmax6 },
        "result_size": result_size6,
    })))
}

/// 给软骨骼链追加摆动旋转通道：每个动画里每根 soft 骨追加 1 个 sampler + 1 个 channel。
/// **只追加**：既有通道、既有 sampler、既有 accessor 一个不改（动画按索引寻址）。
#[allow(clippy::too_many_arguments)]
fn append_soft_swing(
    file: &GlbFile,
    json: &mut Value,
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    bin: &mut Vec<u8>,
    nodes: &[Value],
    soft: &[SoftBoneRec],
    out: &mut Vec<SwingRec>,
) -> Result<()> {
    if soft.is_empty() {
        return Ok(());
    }
    let anim_count = json["animations"].as_array().map(Vec::len).unwrap_or(0);
    if anim_count == 0 {
        return Ok(());
    }
    let node_of: BTreeMap<String, usize> = nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| n["name"].as_str().map(|s| (s.to_string(), i)))
        .collect();

    for ai in 0..anim_count {
        let channels = json["animations"][ai]["channels"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let samplers = json["animations"][ai]["samplers"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if channels.is_empty() {
            continue;
        }
        let mut ref_input: Option<usize> = None;
        for ch in &channels {
            if ch["target"]["path"].as_str() == Some("rotation") {
                let si = ch["sampler"].as_u64().unwrap_or(0) as usize;
                if let Some(inp) = samplers.get(si).and_then(|s| s["input"].as_u64()) {
                    ref_input = Some(inp as usize);
                    break;
                }
            }
        }
        let Some(input_acc) = ref_input else {
            continue;
        };
        let Ok((tc, times)) = file.accessor_f32(input_acc) else {
            continue;
        };
        if tc != 1 || times.len() < 2 {
            continue;
        }
        let n = times.len();
        let anim_name = json["animations"][ai]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        let mut segs: BTreeMap<String, usize> = BTreeMap::new();
        // 本动画里已生成的摆动通道：上一节的摆动可作为下一节的驱动源，
        // 让整条软链按「父节带动子节」逐级传递，而不是各节独立摇摆。
        let mut driven: BTreeMap<usize, Vec<[f32; 4]>> = BTreeMap::new();
        for b in soft {
            // 配方关掉摆动的骨：只建骨、不追加旋转通道（骨骼仍在 skin 里，权重照常）
            if !b.sway {
                continue;
            }
            let seg = {
                let c = segs.entry(b.wearable.clone()).or_insert(0);
                *c += 1;
                *c
            };
            // 已存在同名同路径通道说明源资产自己驱动了这根骨：不重复追加
            let exists = channels.iter().any(|c| {
                c["target"]["node"].as_u64() == Some(b.node as u64)
                    && c["target"]["path"].as_str() == Some("rotation")
            });
            if exists {
                continue;
            }

            // 驱动源：父骨的旋转（取本动画里父骨的 rotation 通道）
            let parent_node = node_of.get(&b.parent_bone).copied();
            let mut ref_quats: Option<Vec<[f32; 4]>> = None;
            for ch in &channels {
                if ch["target"]["path"].as_str() != Some("rotation") {
                    continue;
                }
                if ch["target"]["node"].as_u64() != parent_node.map(|x| x as u64) {
                    continue;
                }
                let si = ch["sampler"].as_u64().unwrap_or(0) as usize;
                if let Some(outp) = samplers.get(si).and_then(|s| s["output"].as_u64()) {
                    if let Ok((qc, vals)) = file.accessor_f32(outp as usize) {
                        if qc == 4 && vals.len() >= n * 4 {
                            let mut v: Vec<[f32; 4]> = Vec::with_capacity(n);
                            for i in 0..n {
                                v.push([
                                    vals[i * 4],
                                    vals[i * 4 + 1],
                                    vals[i * 4 + 2],
                                    vals[i * 4 + 3],
                                ]);
                            }
                            ref_quats = Some(v);
                        }
                    }
                }
                break;
            }

            // 父骨本身没有源通道（例如父骨是上一节生成的软骨）时，
            // 用上一节刚生成的摆动作为驱动源，保证链条逐级传递。
            let mut src_label = "anchor_rotation_delta";
            if ref_quats.is_none() {
                if let Some(pn) = parent_node {
                    if let Some(v) = driven.get(&pn) {
                        ref_quats = Some(v.clone());
                        src_label = "parent_swing_propagated";
                    }
                }
            }

            // 骨自身的绑定局部旋转：本层软骨为「-Y 对齐链方向」而带了非单位旋转，
            // 动画 rotation 通道是节点局部旋转的绝对值，必须与它复合，
            // 否则第 0 帧会把绑定朝向抹成单位四元数，网格直接脱离锚骨。
            let q_rest = nodes
                .get(b.node)
                .and_then(|nd| nd.get("rotation"))
                .and_then(|r| r.as_array())
                .filter(|a| a.len() == 4)
                .map(|a| {
                    [
                        a[0].as_f64().unwrap_or(0.0) as f32,
                        a[1].as_f64().unwrap_or(0.0) as f32,
                        a[2].as_f64().unwrap_or(0.0) as f32,
                        a[3].as_f64().unwrap_or(1.0) as f32,
                    ]
                })
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);

            let gain = 0.5 / (seg as f32).sqrt();
            // 源通道驱动时按节数递增相位滞后；父节摆动本身已含滞后，不再叠加
            let base_lag = (((n as f32 / 16.0).round() as usize).max(1) * seg).min((n / 3).max(1));
            let lag = if src_label == "parent_swing_propagated" {
                0
            } else {
                base_lag
            };
            let mut flat: Vec<f32> = Vec::with_capacity(n * 4);
            let mut max_deg = 0f32;
            let driver = if let Some(qs) = ref_quats.as_ref() {
                let q0 = qs[0];
                for i in 0..n {
                    let j = i.saturating_sub(lag);
                    let dq = q_mul(qs[j], q_conj(q0));
                    let w = dq[3].clamp(-1.0, 1.0);
                    let theta = 2.0 * w.acos();
                    let q_delta = if theta.abs() < 1e-6 {
                        [0.0, 0.0, 0.0, 1.0]
                    } else {
                        let s = (theta * 0.5).sin();
                        let axis = [dq[0] / s, dq[1] / s, dq[2] / s];
                        q_axis_angle(axis, theta * gain)
                    };
                    // 父空间偏移左乘绑定局部旋转：帧 0 偏移为单位四元数时正好还原绑定姿态
                    let q_local = q_mul(q_delta, q_rest);
                    max_deg = max_deg.max(theta.to_degrees() * gain);
                    flat.extend_from_slice(&q_local);
                }
                src_label
            } else {
                let dur = times[n - 1] - times[0];
                for i in 0..n {
                    let t = times[i] - times[0];
                    let phase = if dur > 1e-6 { t / dur } else { 0.0 };
                    let amp = 0.07 * gain;
                    let ang = amp * (std::f32::consts::TAU * 1.5 * phase + seg as f32 * 0.7).sin();
                    max_deg = max_deg.max(ang.to_degrees().abs());
                    // 绕骨自身局部 X 摆动 → 右乘绑定旋转
                    flat.extend_from_slice(&q_mul(q_rest, q_axis_angle([1.0, 0.0, 0.0], ang)));
                }
                "idle_sine"
            };

            // 本节的摆动写入缓存，供下一节（子骨）作为驱动源
            let mut qv: Vec<[f32; 4]> = Vec::with_capacity(n);
            for i in 0..n {
                qv.push([
                    flat[i * 4],
                    flat[i * 4 + 1],
                    flat[i * 4 + 2],
                    flat[i * 4 + 3],
                ]);
            }
            driven.insert(b.node, qv);

            let out_acc = push_vec4_f32_accessor(accessors, views, bin, &flat);
            let anim = json["animations"]
                .get_mut(ai)
                .ok_or_else(|| Error::Gltf("动画索引越界".into()))?;
            let new_si = anim["samplers"].as_array().map(Vec::len).unwrap_or(0);
            if let Some(arr) = anim["samplers"].as_array_mut() {
                arr.push(json!({
                    "input": input_acc,
                    "output": out_acc,
                    "interpolation": "LINEAR",
                }));
            }
            if let Some(arr) = anim["channels"].as_array_mut() {
                arr.push(json!({
                    "sampler": new_si,
                    "target": { "node": b.node, "path": "rotation" },
                }));
            }
            out.push(SwingRec {
                animation: ai,
                animation_name: anim_name.clone(),
                wearable: b.wearable.clone(),
                bone: b.bone.clone(),
                node: b.node,
                keys: n,
                max_deg,
                driver,
            });
        }
    }
    Ok(())
}

/// 四元数乘法（x, y, z, w）。
fn q_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// 四元数共轭（单位四元数即逆）。
fn q_conj(a: [f32; 4]) -> [f32; 4] {
    [-a[0], -a[1], -a[2], a[3]]
}

/// 轴角 → 四元数（axis 需已归一化）。
fn q_axis_angle(axis: [f32; 3], angle: f32) -> [f32; 4] {
    let s = (angle * 0.5).sin();
    [axis[0] * s, axis[1] * s, axis[2] * s, (angle * 0.5).cos()]
}

/// 头部附件的分区计划：命中即按 head 子树重写权重。
#[derive(Clone, Copy)]
struct HeadApply<'a> {
    ctx: &'a HeadChainCtx,
    /// 顶点整条落在头部骨链外时用来兜底的 joint（锚骨，或 head 自身）。
    base_joint: u32,
}

/// `append_skinned` 的写盘结果：mesh / node / accessor / material 索引 +
/// 权重报告 + 头部权重分区记录（后者只在头部附件出现）。
type SkinnedAppendOut = (
    usize,
    usize,
    usize,
    usize,
    Option<usize>,
    WeightReport,
    Option<HeadPartitionRec>,
);

/// 追加一个蒙皮件：新 mesh + 新节点（skin=0），节点追加到场景根。
#[allow(clippy::too_many_arguments)]
fn append_skinned(
    file: &GlbFile,
    def: &WearableDef,
    mut geom: Geometry,
    anchor: &str,
    json: &mut Value,
    nodes: &mut Vec<Value>,
    meshes: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    materials: &mut Vec<Value>,
    bin: &mut Vec<u8>,
    joint_of: &BTreeMap<String, usize>,
    chains: &[ChainBones],
    multi: Option<&MultiChainCtx>,
    chain_origins: &BTreeMap<String, Vec3>,
    head: Option<HeadApply<'_>>,
) -> Result<SkinnedAppendOut> {
    // 绑骨：夹具已带 binds；真实网格 binds 为空名，统一绑到 anchor
    for (bone, _) in geom.binds.iter_mut() {
        if bone.is_empty() {
            *bone = anchor.to_string();
        }
    }
    let chain: Vec<String> = chains.iter().flat_map(|c| c.bones.clone()).collect();
    let (mut joints_data, mut weights_data, mut weights) =
        resolve_vertex_weights(def, &geom, anchor, joint_of, chains, multi, chain_origins)?;
    // P1-3：头部附件在这里把权重分区钉回头部骨链。JOINTS_0/WEIGHTS_0 只在本函数写盘，
    // 分区必须发生在写盘之前，下游 morph 烘焙与 verify 读的都是这份权重。
    let mut head_partition = None;
    if let Some(h) = head {
        let (jd, wd, rec) = partition_head_weights(
            &geom.positions,
            &joints_data,
            &weights_data,
            h.ctx,
            h.base_joint,
        );
        joints_data = jd;
        weights_data = wd;
        weights.mode = "head_partition";
        weights.reason = Some(format!(
            "头部附件权重分区：头皮 {} / 颈部过渡 {} 顶点，剔除链外权重 {} 顶点，最大颈权重 {:.2}",
            rec.scalp_vertices, rec.nape_vertices, rec.rebased_vertices, rec.max_neck_share
        ));
        weights.mapped_bones = rec.used_bones.clone();
        weights.max_influences = rec.max_influences.max(1);
        head_partition = Some(rec);
    }

    let pos_acc = push_vec3_accessor(accessors, views, bin, &geom.positions, true);
    let nrm_acc = push_vec3_accessor(accessors, views, bin, &geom.normals, false);
    // JOINTS_0 必须按 glTF 2.0 写 5121/5123（浮点会直接被 UE/校验器拒绝）
    let j_acc = push_vec4_joints_accessor(accessors, views, bin, &joints_data)?;
    let w_acc = push_vec4_f32_accessor(accessors, views, bin, &weights_data);
    let idx_acc = push_scalar_u32_accessor(accessors, views, bin, &geom.indices);

    materials.push(json!({
        "name": format!("M_nh_{}", def.id),
        "pbrMetallicRoughness": {
            "baseColorFactor": material_color(def),
            "metallicFactor": 0.0,
            "roughnessFactor": 0.85,
        },
        "doubleSided": true,
        "extras": {
            "nh_wardrobe": { "schema": WARDROBE_SCHEMA, "wearable": def.id, "fixture": def.fixture || def.mesh.trim().is_empty() }
        }
    }));
    let mat_index = materials.len() - 1;

    let mesh_index = meshes.len();
    meshes.push(json!({
        "name": format!("SM_nh_{}", def.id),
        "primitives": [{
            "attributes": {
                "POSITION": pos_acc,
                "NORMAL": nrm_acc,
                "JOINTS_0": j_acc,
                "WEIGHTS_0": w_acc,
            },
            "indices": idx_acc,
            "material": mat_index,
            "mode": 4,
        }],
        "extras": {
            "nh_wardrobe": {
                "schema": WARDROBE_SCHEMA,
                "id": def.id,
                "category": def.category.key(),
                "binding": def.binding.key(),
                "anchor_bone": anchor,
                "soft_chain": chain,
                "soft_groups": chains.len(),
                "soft_chains": chains.iter().map(|c| json!({
                    "group": c.group,
                    "groups": chains.len(),
                    "segments": c.params.segments,
                    "bones": c.bones,
                    "segment_length_m": round6(c.params.segment_length_m),
                    "stiffness": round6(c.params.stiffness),
                    "damping": round6(c.params.damping),
                    "gravity": round6(c.params.gravity),
                })).collect::<Vec<_>>(),
                "fixture": def.fixture || def.mesh.trim().is_empty(),
                "morph_follow": def.morph_follow,
                "head_attachment": head_partition.is_some(),
            }
        }
    }));

    let node_index = nodes.len();
    nodes.push(json!({
        "name": format!("NH_{}", def.id),
        "mesh": mesh_index,
        "skin": 0,
        "extras": {
            "nh_wardrobe": {
                "schema": WARDROBE_SCHEMA,
                "id": def.id,
                "category": def.category.key(),
                "binding": def.binding.key(),
                "anchor_bone": anchor,
                "slot": def.slot.key(),
                "layer": def.layer(),
                "material_params": def.material_params,
            }
        }
    }));
    push_scene_root(json, node_index);

    let _ = file;
    let anchor_joint = joint_of.get(anchor).copied();
    Ok((
        node_index,
        mesh_index,
        1,
        geom.positions.len() / 3,
        anchor_joint,
        weights,
        head_partition,
    ))
}

/// 追加一个刚性件：静态节点，TRS = 挂点骨全局 ∘ 配方偏移，不进 joints。
#[allow(clippy::too_many_arguments)]
fn append_rigid(
    def: &WearableDef,
    geom: Geometry,
    place: &Transform,
    bone: &str,
    nodes: &mut Vec<Value>,
    meshes: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    materials: &mut Vec<Value>,
    bin: &mut Vec<u8>,
) -> Result<(usize, usize, usize, usize)> {
    let (min, max) = bounds(&geom.positions);
    let pos_acc = push_vec3_accessor(accessors, views, bin, &geom.positions, true);
    let nrm_acc = push_vec3_accessor(accessors, views, bin, &geom.normals, false);
    let idx_acc = push_scalar_u32_accessor(accessors, views, bin, &geom.indices);
    let _ = (min, max);

    materials.push(json!({
        "name": format!("M_nh_{}", def.id),
        "pbrMetallicRoughness": {
            "baseColorFactor": material_color(def),
            "metallicFactor": 0.6,
            "roughnessFactor": 0.4,
        },
        "doubleSided": true,
        "extras": {
            "nh_wardrobe": { "schema": WARDROBE_SCHEMA, "wearable": def.id, "fixture": def.fixture || def.mesh.trim().is_empty() }
        }
    }));
    let mat_index = materials.len() - 1;

    let mesh_index = meshes.len();
    meshes.push(json!({
        "name": format!("SM_nh_{}", def.id),
        "primitives": [{
            "attributes": { "POSITION": pos_acc, "NORMAL": nrm_acc },
            "indices": idx_acc,
            "material": mat_index,
            "mode": 4,
        }],
        "extras": {
            "nh_wardrobe": {
                "schema": WARDROBE_SCHEMA,
                "id": def.id,
                "category": def.category.key(),
                "binding": def.binding.key(),
                "anchor_bone": bone,
                "fixture": def.fixture || def.mesh.trim().is_empty(),
            }
        }
    }));

    let node_index = nodes.len();
    nodes.push(json!({
        "name": format!("NH_{}", def.id),
        "mesh": mesh_index,
        "translation": [place.translation.x, place.translation.y, place.translation.z],
        "rotation": [place.rotation.x, place.rotation.y, place.rotation.z, place.rotation.w],
        "scale": [place.scale.x, place.scale.y, place.scale.z],
        "extras": {
            "nh_socket": {
                "schema": WARDROBE_SCHEMA,
                "id": def.id,
                "socket": def.socket.as_ref().map(|s| s.socket.clone()),
                "bone": bone,
                "binding": "rigid_socket",
            }
        }
    }));
    Ok((node_index, mesh_index, 1, geom.positions.len() / 3))
}

fn bounds(data: &[f32]) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for i in 0..data.len() / 3 {
        for c in 0..3 {
            min[c] = min[c].min(data[i * 3 + c]);
            max[c] = max[c].max(data[i * 3 + c]);
        }
    }
    (min, max)
}

fn material_color(def: &WearableDef) -> [f32; 4] {
    if let Some(t) = &def.texture {
        return [t.tint[0], t.tint[1], t.tint[2], t.opacity];
    }
    match def.category {
        WearableCategory::Clothing => [0.55, 0.6, 0.7, 1.0],
        WearableCategory::Hair => [0.18, 0.12, 0.09, 1.0],
        WearableCategory::Equipment => [0.45, 0.45, 0.5, 1.0],
        WearableCategory::Tattoo => [0.2, 0.2, 0.2, 1.0],
    }
}

fn push_scene_root(json: &mut Value, node: usize) {
    let scenes = json["scenes"].as_array_mut();
    let Some(scenes) = scenes else {
        json["scenes"] = json!([{ "nodes": [node] }]);
        return;
    };
    if scenes.is_empty() {
        scenes.push(json!({ "nodes": [] }));
    }
    if scenes[0].get("nodes").is_none() {
        scenes[0]["nodes"] = json!([]);
    }
    if let Some(arr) = scenes[0]["nodes"].as_array_mut() {
        arr.push(json!(node));
    }
}

/// 供 emit 使用：把装扮清单转成契约段（槽位占用、隐藏区、morph 跟随）。
pub fn outfit_contract(outfit: &Outfit) -> Value {
    let mut v = outfit.to_json();
    let r = outfit.resolve();
    // 槽位占用补上「谁在哪个槽、layer 多少」，便于 UE 侧按槽重建
    v["active_by_slot"] = json!(r
        .active
        .iter()
        .map(|d| {
            (
                d.occupancy().key(),
                json!({
                    "id": d.id,
                    "category": d.category.key(),
                    "slot": format!("{:?}", d.slot).to_ascii_lowercase(),
                    "layer": d.layer(),
                    "priority": d.priority,
                    "binding": d.binding.key(),
                }),
            )
        })
        .collect::<BTreeMap<String, Value>>());
    v
}

/// 校验 + 装配：配方级错误（结构非法）在这里一次性挡掉，绝不半落地。
pub fn apply_wardrobe_checked(
    file: &GlbFile,
    outfit: &Outfit,
    opts: &WardrobeOptions,
) -> Result<(GlbFile, WardrobeApplyReport)> {
    for def in outfit.items() {
        let issues = def.validate();
        if !issues.is_empty() {
            let msg: Vec<String> = issues.iter().map(|i| i.to_string()).collect();
            return Err(Error::Gltf(format!(
                "装扮 {} 配方非法：{}",
                def.id,
                msg.join("；")
            )));
        }
    }
    apply_wardrobe(file, outfit, opts)
}

#[cfg(test)]
mod fit_and_weight_tests {
    use super::*;
    use nh_customize::FitScale;

    fn quad_geom() -> Geometry {
        Geometry {
            positions: vec![0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 0.0, 3.0, 0.0, 1.0, 3.0, 0.0],
            normals: vec![0.0; 12],
            indices: vec![0, 1, 2, 2, 1, 3],
            binds: vec![(String::new(), 1.0); 4],
            weight_source: None,
            src_joints: None,
            src_weights: None,
            src_joint_names: Vec::new(),
        }
    }

    fn def(id: &str) -> WearableDef {
        WearableDef {
            id: id.into(),
            ..Default::default()
        }
    }

    #[test]
    fn fit_scale_and_translation_use_bbox_center() {
        let mut g = quad_geom();
        let fit = FitDef {
            scale: FitScale::Uniform(2.0),
            translation: [1.0, 0.0, 0.0],
            ..Default::default()
        };
        let trace = apply_fit(
            Some(&fit),
            &mut g,
            &BTreeMap::new(),
            &BTreeMap::new(),
            "coat",
        )
        .expect("fit ok")
        .expect("trace");
        assert_eq!(trace["scale_applied"], json!([2.0, 2.0, 2.0]));
        assert_eq!(trace["translation_applied"], json!([1.0, 0.0, 0.0]));
        let min = &trace["result_bbox"]["min"];
        let max = &trace["result_bbox"]["max"];
        assert!((min[0].as_f64().unwrap() - 0.5).abs() < 1e-6);
        assert!((max[0].as_f64().unwrap() - 2.5).abs() < 1e-6);
        assert!((max[1].as_f64().unwrap() - 4.0).abs() < 1e-6);
        assert_eq!(g.positions[0], 0.5);
    }

    #[test]
    fn fit_nonuniform_only_scales_fit_axis() {
        let mut g = quad_geom();
        let fit = FitDef {
            auto: Some(nh_customize::AutoFit {
                region: Some(BodyRegion::Head),
                fit_axis: Some(FitAxis::X),
                fill: 2.0,
                uniform: false,
                ..Default::default()
            }),
            ..Default::default()
        };
        let box_map = BTreeMap::from([(
            BodyRegion::Head,
            ([0.0f32, 0.0f32, 0.0f32], [1.0f32, 0.25f32, 0.0f32]),
        )]);
        let trace = apply_fit(Some(&fit), &mut g, &box_map, &BTreeMap::new(), "hair")
            .expect("fit ok")
            .expect("trace");
        let s = trace["scale_applied"].as_array().unwrap();
        assert!((s[0].as_f64().unwrap() - 2.0).abs() < 1e-6);
        assert!((s[1].as_f64().unwrap() - 1.0).abs() < 1e-6);
        assert_eq!(trace["auto_target"]["target"], json!("head"));
    }

    #[test]
    fn source_skin_weights_are_reused_by_bone_name() {
        let mut g = quad_geom();
        g.weight_source = Some(SourceWeights {
            path: "src.glb".into(),
            joint_count: 2,
            zero_weight: 0,
        });
        g.src_joint_names = vec!["head".into(), "hair_root".into()];
        g.src_joints = Some(vec![[0, 1, 0, 0], [1, 1, 1, 1], [0, 0, 0, 0], [1, 0, 0, 0]]);
        g.src_weights = Some(vec![
            [0.5, 0.5, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
        ]);
        let joint_of = BTreeMap::from([
            ("head".to_string(), 0usize),
            ("hair_root".to_string(), 7usize),
        ]);
        let (jd, wd, rep) = resolve_vertex_weights(
            &def("hair"),
            &g,
            "hair_root",
            &joint_of,
            &[],
            None,
            &BTreeMap::new(),
        )
        .expect("ok");
        assert_eq!(rep.mode, "source_skin");
        assert!(!rep.degraded);
        assert_eq!(rep.source_skin_joints, Some(2));
        assert_eq!(rep.max_influences, 2);
        assert_eq!(rep.mapped_bones, vec!["hair_root", "head"]);
        assert_eq!(&jd[..4], &[0, 7, 0, 0]);
        assert!((wd[0] - 0.5).abs() < 1e-6 && (wd[1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn unmapped_source_bone_degrades_and_records_reason() {
        let mut g = quad_geom();
        g.weight_source = Some(SourceWeights {
            path: "src.glb".into(),
            joint_count: 2,
            zero_weight: 0,
        });
        g.src_joint_names = vec!["head".into(), "unknown_bone".into()];
        g.src_joints = Some(vec![[1, 0, 0, 0]; 4]);
        g.src_weights = Some(vec![[1.0, 0.0, 0.0, 0.0]; 4]);
        let joint_of = BTreeMap::from([("head".to_string(), 0usize)]);
        let (_, wd, rep) = resolve_vertex_weights(
            &def("hair"),
            &g,
            "head",
            &joint_of,
            &[],
            None,
            &BTreeMap::new(),
        )
        .expect("ok");
        assert_eq!(rep.mode, "single_bone");
        assert!(rep.degraded);
        let reason = rep.reason.expect("reason");
        assert!(reason.contains("unknown_bone"), "{reason}");
        assert_eq!(&wd[..4], &[1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn mesh_without_skin_degrades_with_reason() {
        let mut g = quad_geom();
        g.weight_source = Some(SourceWeights {
            path: "plain.glb".into(),
            joint_count: 0,
            zero_weight: 0,
        });
        let joint_of = BTreeMap::from([("head".to_string(), 0usize)]);
        let (_, _, rep) = resolve_vertex_weights(
            &def("hat"),
            &g,
            "head",
            &joint_of,
            &[],
            None,
            &BTreeMap::new(),
        )
        .expect("ok");
        assert_eq!(rep.mode, "single_bone");
        assert!(rep.degraded);
        let reason = rep.reason.expect("reason");
        assert!(reason.contains("JOINTS_0"), "{reason}");
    }

    /// 坚直四点：y=1/2/2.5/3，用于验证沿链轴的渐变与端点夹取。
    fn vertical_line_geom() -> Geometry {
        Geometry {
            positions: vec![0.0, 1.0, 0.0, 0.0, 2.0, 0.0, 0.0, 2.5, 0.0, 0.0, 3.0, 0.0],
            normals: vec![0.0; 12],
            indices: vec![0, 1, 2, 2, 1, 3],
            binds: vec![(String::new(), 1.0); 4],
            weight_source: None,
            src_joints: None,
            src_weights: None,
            src_joint_names: Vec::new(),
        }
    }

    /// 单组 ChainBones，供旧测试复用单链口径。
    fn chain_bones(chain: &[String]) -> Vec<ChainBones> {
        vec![ChainBones {
            group: 0,
            bones: chain.to_vec(),
            params: nh_customize::SoftGroupParams::default(),
        }]
    }

    fn three_bone_chain() -> (Vec<String>, BTreeMap<String, usize>, BTreeMap<String, Vec3>) {
        let chain = vec!["h0".to_string(), "h1".to_string(), "h2".to_string()];
        let joint_of = BTreeMap::from([
            ("h0".to_string(), 11usize),
            ("h1".to_string(), 12usize),
            ("h2".to_string(), 13usize),
        ]);
        let origins = BTreeMap::from([
            ("h0".to_string(), Vec3::new(0.0, 1.0, 0.0)),
            ("h1".to_string(), Vec3::new(0.0, 2.0, 0.0)),
            ("h2".to_string(), Vec3::new(0.0, 3.0, 0.0)),
        ]);
        (chain, joint_of, origins)
    }

    #[test]
    fn no_source_skin_with_soft_chain_gradients_along_axis() {
        let mut g = vertical_line_geom();
        g.weight_source = Some(SourceWeights {
            path: "hair.glb".into(),
            joint_count: 0,
            zero_weight: 0,
        });
        let (chain, joint_of, origins) = three_bone_chain();
        let (jd, wd, rep) = resolve_vertex_weights(
            &def("hair"),
            &g,
            "h2",
            &joint_of,
            &chain_bones(&chain),
            None,
            &origins,
        )
        .expect("ok");
        assert_eq!(rep.mode, "chain_gradient");
        assert!(!rep.degraded);
        assert_eq!(rep.max_influences, 2);
        assert_eq!(rep.mapped_bones, chain);
        // t=0：100% 链首骨 h0(joint 11)
        assert_eq!(&jd[..4], &[11, 12, 0, 0]);
        assert_eq!(&wd[..4], &[1.0, 0.0, 0.0, 0.0]);
        // t=0.5：100% 中间骨 h1(joint 12)
        assert_eq!(&jd[4..8], &[12, 13, 0, 0]);
        assert_eq!(&wd[4..8], &[1.0, 0.0, 0.0, 0.0]);
        // t=0.75：相邻两节各 50%，权重和 =1
        assert_eq!(&jd[8..12], &[12, 13, 0, 0]);
        assert!((wd[8] - 0.5).abs() < 1e-6 && (wd[9] - 0.5).abs() < 1e-6);
        assert!((wd[8] + wd[9] - 1.0).abs() < 1e-6);
        // t=1：100% 链尾骨 h2(joint 13)
        assert_eq!(&wd[12..16], &[0.0, 1.0, 0.0, 0.0]);
        for vi in 0..4 {
            assert!(wd[vi * 4] + wd[vi * 4 + 1] + wd[vi * 4 + 2] + wd[vi * 4 + 3] - 1.0 < 1e-6);
        }
    }

    #[test]
    fn single_segment_chain_keeps_single_bone_fallback() {
        let g = vertical_line_geom();
        let joint_of = BTreeMap::from([("h0".to_string(), 11usize)]);
        let origins = BTreeMap::from([("h0".to_string(), Vec3::new(0.0, 1.0, 0.0))]);
        let chain = vec!["h0".to_string()];
        let (_, wd, rep) = resolve_vertex_weights(
            &def("hair"),
            &g,
            "h0",
            &joint_of,
            &chain_bones(&chain),
            None,
            &origins,
        )
        .expect("ok");
        assert_eq!(rep.mode, "single_bone");
        assert_eq!(&wd[..4], &[1.0, 0.0, 0.0, 0.0]);
    }

    /// 链轴与该件网格走向垂直（真实 UE 骨架的软链横向、发丝纵向）时，
    /// 纯链轴投影会全部饱和到同一端；必须改用网格主走向，让渐变铺满整件。
    #[test]
    fn perpendicular_chain_axis_falls_back_to_mesh_extent() {
        let mut g = vertical_line_geom();
        g.weight_source = Some(SourceWeights {
            path: "hair.glb".into(),
            joint_count: 0,
            zero_weight: 0,
        });
        let chain = vec!["h0".to_string(), "h1".to_string(), "h2".to_string()];
        let joint_of = BTreeMap::from([
            ("h0".to_string(), 11usize),
            ("h1".to_string(), 12usize),
            ("h2".to_string(), 13usize),
        ]);
        // 链沿 +X 横铺，网格沿 +Y 竖直：投影退化
        let origins = BTreeMap::from([
            ("h0".to_string(), Vec3::new(0.0, 0.5, 0.0)),
            ("h1".to_string(), Vec3::new(1.0, 0.5, 0.0)),
            ("h2".to_string(), Vec3::new(2.0, 0.5, 0.0)),
        ]);
        let (jd, wd, rep) = resolve_vertex_weights(
            &def("hair"),
            &g,
            "h2",
            &joint_of,
            &chain_bones(&chain),
            None,
            &origins,
        )
        .expect("ok");
        assert_eq!(rep.mode, "chain_gradient");
        assert!(!rep.degraded);
        assert_eq!(rep.max_influences, 2);
        let reason = rep.reason.clone().unwrap_or_default();
        assert!(reason.contains("mesh_extent"), "{reason}");
        // 网格沿 +Y 从 y=1 到 y=3，按投影极值归一化后 t 覆盖 0..1
        // y=1（最低点）→ t=0 → 链首骨 h0(joint 11) 100%
        assert_eq!(&jd[..4], &[11, 12, 0, 0]);
        assert_eq!(&wd[..4], &[1.0, 0.0, 0.0, 0.0]);
        // y=2 → t=0.5 → 中间骨 h1(joint 12) 100%
        assert_eq!(&jd[4..8], &[12, 13, 0, 0]);
        assert_eq!(&wd[4..8], &[1.0, 0.0, 0.0, 0.0]);
        // y=2.5 → t=0.75 → 相邻两节各 50%
        assert_eq!(&jd[8..12], &[12, 13, 0, 0]);
        assert!((wd[8] - 0.5).abs() < 1e-6 && (wd[9] - 0.5).abs() < 1e-6);
        // y=3（最高点）→ t=1 → 链尾骨 h2(joint 13) 100%
        assert_eq!(&wd[12..16], &[0.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn soft_swing_appends_channels_without_touching_existing() {
        let times: Vec<f32> = vec![0.0, 1.0];
        let quats: Vec<f32> = vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let mut bin = Vec::new();
        for v in &times {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for v in &quats {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let mut json = json!({
            "asset": {"version": "2.0"},
            "nodes": [{"name": "head"}, {"name": "soft_01"}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 8},
                {"buffer": 0, "byteOffset": 8, "byteLength": 32}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR"},
                {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"}
            ],
            "buffers": [{"byteLength": bin.len()}],
            "animations": [{
                "name": "idle",
                "channels": [{"sampler": 0, "target": {"node": 0, "path": "rotation"}}],
                "samplers": [{"input": 0, "output": 1, "interpolation": "LINEAR"}]
            }]
        });
        let file = GlbFile {
            json: json.clone(),
            bin: bin.clone(),
            version: 2,
        };
        let mut accessors = json["accessors"].as_array().cloned().unwrap();
        let mut views = json["bufferViews"].as_array().cloned().unwrap();
        let nodes = json["nodes"].as_array().cloned().unwrap();
        let soft = vec![SoftBoneRec {
            wearable: "hair".into(),
            bone: "soft_01".into(),
            node: 1,
            joint_index: 1,
            parent_bone: "head".into(),
            sway: true,
            group: 0,
            groups: 1,
        }];
        let mut recs = Vec::new();
        append_soft_swing(
            &file,
            &mut json,
            &mut accessors,
            &mut views,
            &mut bin,
            &nodes,
            &soft,
            &mut recs,
        )
        .expect("swing ok");
        let channels = json["animations"][0]["channels"].as_array().unwrap();
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0]["target"]["node"], json!(0));
        assert_eq!(channels[1]["target"]["node"], json!(1));
        assert_eq!(channels[1]["target"]["path"], json!("rotation"));
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].keys, 2);
        assert_eq!(recs[0].driver, "anchor_rotation_delta");
    }

    #[test]
    fn soft_swing_chain_propagates_to_child_segments() {
        let times: Vec<f32> = vec![0.0, 0.5, 1.0];
        let quats: Vec<f32> = vec![
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ];
        let mut bin = Vec::new();
        for v in &times {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for v in &quats {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let mut json = json!({
            "asset": {"version": "2.0"},
            "nodes": [{"name": "head"}, {"name": "soft_01"}, {"name": "soft_02"}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 12},
                {"buffer": 0, "byteOffset": 12, "byteLength": 48}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "SCALAR"},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC4"}
            ],
            "buffers": [{"byteLength": bin.len()}],
            "animations": [{
                "name": "idle",
                "channels": [{"sampler": 0, "target": {"node": 0, "path": "rotation"}}],
                "samplers": [{"input": 0, "output": 1, "interpolation": "LINEAR"}]
            }]
        });
        let file = GlbFile {
            json: json.clone(),
            bin: bin.clone(),
            version: 2,
        };
        let mut accessors = json["accessors"].as_array().cloned().unwrap();
        let mut views = json["bufferViews"].as_array().cloned().unwrap();
        let nodes = json["nodes"].as_array().cloned().unwrap();
        let soft = vec![
            SoftBoneRec {
                wearable: "hair".into(),
                bone: "soft_01".into(),
                node: 1,
                joint_index: 1,
                parent_bone: "head".into(),
                sway: true,
                group: 0,
                groups: 1,
            },
            SoftBoneRec {
                wearable: "hair".into(),
                bone: "soft_02".into(),
                node: 2,
                joint_index: 2,
                parent_bone: "soft_01".into(),
                sway: true,
                group: 0,
                groups: 1,
            },
        ];
        let mut recs = Vec::new();
        append_soft_swing(
            &file,
            &mut json,
            &mut accessors,
            &mut views,
            &mut bin,
            &nodes,
            &soft,
            &mut recs,
        )
        .expect("swing ok");
        let channels = json["animations"][0]["channels"].as_array().unwrap();
        assert_eq!(channels.len(), 3, "只在既有通道后追加，不替换");
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].driver, "anchor_rotation_delta");
        assert_eq!(
            recs[1].driver, "parent_swing_propagated",
            "第二节必须由上一节的摆动驱动，不能退化成 idle_sine"
        );
        assert!(recs[1].max_deg > 0.0, "子节应有非零摆幅");
    }

    /// 竖长点云的主轴必须落到 Y；横宽点云必须落到 X。
    #[test]
    fn mesh_principal_axis_follows_vertex_distribution() {
        let mut vertical = Vec::new();
        for i in 0..40 {
            let y = i as f32 * 0.05;
            vertical.extend_from_slice(&[0.01 * (i % 3) as f32, y, 0.01 * (i % 5) as f32]);
        }
        let (a, src) = mesh_principal_axis(&vertical).expect("axis");
        assert_eq!(src, "mesh_principal");
        assert!(a.y.abs() > 0.99, "竖长点云主轴应接近 Y，实际 {a:?}");

        let mut wide = Vec::new();
        for i in 0..40 {
            let x = i as f32 * 0.05;
            wide.extend_from_slice(&[x, 0.01 * (i % 3) as f32, 0.01 * (i % 5) as f32]);
        }
        let (b, _) = mesh_principal_axis(&wide).expect("axis");
        assert!(b.x.abs() > 0.99, "横宽点云主轴应接近 X，实际 {b:?}");
    }

    /// 退化输入：顶点太少返回 None；各向同性点云退包围盒最长轴并标注来源。
    #[test]
    fn mesh_principal_axis_degrades_safely() {
        assert!(mesh_principal_axis(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0]).is_none());
        // 正立方体八顶点：各轴方差相同，主轴不显著 → bbox_longest
        let mut cube = Vec::new();
        for x in [0.0f32, 1.0] {
            for y in [0.0f32, 1.0] {
                for z in [0.0f32, 1.0] {
                    cube.extend_from_slice(&[x, y, z]);
                }
            }
        }
        let (a, src) = mesh_principal_axis(&cube).expect("axis");
        assert_eq!(src, "bbox_longest");
        assert!((a.length() - 1.0).abs() < 1e-6);
    }

    /// 主轴定号：链首必须落在离锚骨更近的一端（贴根端），长发披落时即朝向网格。
    #[test]
    fn chain_layout_puts_head_at_anchor_near_end() {
        // 点子全在锚点下方 0.2~1.5m，锚点在原点
        let pts = vec![0.0, -0.5, 0.0, 0.0, -1.5, 0.0, 0.0, -0.2, 0.0];
        let anchor = Vec3::new(0.0, 0.0, 0.0);
        let (dir, start, span) = chain_layout(Vec3::Y, anchor, &pts);
        assert!(dir.y < -0.99, "应翻向网格所在的下方，实际 {dir:?}");
        assert!(
            (start.y + 0.2).abs() < 1e-4,
            "链首应贴在近端 -0.2，实际 {start:?}"
        );
        assert!((span - 1.3).abs() < 1e-4, "沿轴跨度应为 1.3，实际 {span}");
        // 已朝下则保持方向不变
        let (dir2, _, _) = chain_layout(Vec3::NEG_Y, anchor, &pts);
        assert!(dir2.y < -0.99);
    }

    /// 父骨带 90° 旋转时，链骨世界方向仍严格等于请求方向（旧实现会横过去）。
    #[test]
    fn soft_chain_follows_requested_world_direction() {
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let mut nodes = vec![json!({
            "name": "head",
            "rotation": [0.0, 0.0, half, half],  // 绕 Z 轴 90°：局部 -Y → 世界 +X
        })];
        let mut joints = vec![0usize];
        let node_of = BTreeMap::from([("head".to_string(), 0usize)]);
        let mut joint_of = node_of.clone();
        let mut parents = parent_map(&nodes);
        let mut report = WardrobeApplyReport::default();
        let d = def("toufa");
        let chain = nh_customize::SoftChain {
            parent_bone: "head".into(),
            chain: Vec::new(),
            segments: 3,
            sway: true,
            segment_length_m: 0.1,
            stiffness: 0.5,
            damping: 0.5,
            gravity: 1.0,
            groups: 1,
            group_by: String::new(),
            group_overrides: Vec::new(),
        };
        let want = Vec3::new(0.0, -1.0, 0.0); // 发丝垂落：世界向下
        let names = add_soft_chain(
            &mut nodes,
            &mut joints,
            &node_of,
            &mut joint_of,
            &parents,
            &d,
            &chain,
            &chain.group_params(0),
            1,
            Some((want, Vec3::ZERO, 0.3)),
            &mut report,
        )
        .expect("chain ok");
        assert_eq!(names.len(), 3);
        parents = parent_map(&nodes);
        let name2i: BTreeMap<String, usize> = nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n["name"].as_str().map(|s| (s.to_string(), i)))
            .collect();
        let origins: Vec<Vec3> = names
            .iter()
            .map(|n| global_of(&nodes, &parents, name2i[n]).translation)
            .collect();
        for (i, o) in origins.iter().enumerate() {
            // 链首贴在近端（0），其后各节按 跨度/(节数-1)=0.15 均分
            let expect = Vec3::new(0.0, -0.15 * i as f32, 0.0);
            assert!(
                (*o - expect).length() < 1e-4,
                "第 {i} 节世界原点应沿 -Y 均分，实际 {o:?} 期望 {expect:?}"
            );
        }
    }

    /// JOINTS_0 必须按 glTF 2.0 写 5121/5123，绝不能是 5126（浮点）。
    /// 小索引 → u8；越 255 → u16；越 65535 → 报错。
    #[test]
    fn joints_accessor_uses_unsigned_component_types() {
        let mut accessors = Vec::new();
        let mut views = Vec::new();
        let mut bin = Vec::new();
        let idx = push_vec4_joints_accessor(
            &mut accessors,
            &mut views,
            &mut bin,
            &[1, 2, 0, 0, 93, 0, 0, 0],
        )
        .expect("u8 分支");
        assert_eq!(accessors[idx]["componentType"], json!(5121));
        assert_eq!(accessors[idx]["type"], json!("VEC4"));
        assert_eq!(accessors[idx]["count"], json!(2));
        // u8 每顶点 4 字节
        assert_eq!(bin.len(), 8);
        assert_eq!(views[0]["byteLength"], json!(8));

        let mut accessors = Vec::new();
        let mut views = Vec::new();
        let mut bin = Vec::new();
        let idx = push_vec4_joints_accessor(
            &mut accessors,
            &mut views,
            &mut bin,
            &[0, 300, 0, 0, 94, 0, 0, 0],
        )
        .expect("u16 分支");
        assert_eq!(accessors[idx]["componentType"], json!(5123));
        // u16 每顶点 8 字节，值按 little-endian 写入且与 joints 下标一致
        assert_eq!(bin.len(), 16);
        assert_eq!(u16::from_le_bytes([bin[2], bin[3]]), 300);
        assert_eq!(u16::from_le_bytes([bin[8], bin[9]]), 94);

        let mut accessors = Vec::new();
        let mut views = Vec::new();
        let mut bin = Vec::new();
        assert!(push_vec4_joints_accessor(
            &mut accessors,
            &mut views,
            &mut bin,
            &[70_000, 0, 0, 0]
        )
        .is_err());
    }

    /// 给了宿主骨链的摆动件必须改建自有链：否则摆动旋转打在既有动画通道上。
    #[test]
    fn sway_rebuilds_own_chain_instead_of_touching_host_bones() {
        let ci = |chain: Vec<&str>, segments: usize, sway: bool| -> nh_customize::SoftChain {
            serde_json::from_value(json!({
                "parent_bone": "spine_01",
                "chain": chain,
                "segments": segments,
                "sway": sway,
            }))
            .expect("SoftChain 反序列化")
        };
        // ① 摆动 + 显式宿主骨链 → 自建链，锚骨取链首
        assert_eq!(
            plan_soft_chain(&ci(vec!["spine_01"], 1, true)),
            SoftChainPlan::RebuildForSway {
                anchor: "spine_01".into()
            }
        );
        assert_eq!(
            plan_soft_chain(&ci(vec!["neck_01", "head"], 2, true)),
            SoftChainPlan::RebuildForSway {
                anchor: "neck_01".into()
            }
        );
        // ② 不摆动 + 显式宿主骨链 → 复用既有骨，绝不新增骨
        assert_eq!(
            plan_soft_chain(&ci(vec!["spine_01"], 1, false)),
            SoftChainPlan::ReuseHostChain
        );
        // ③ 无宿主骨链 → 无论是否摆动都自建，锚骨取 parent_bone
        assert_eq!(
            plan_soft_chain(&ci(vec![], 3, true)),
            SoftChainPlan::RebuildForSway {
                anchor: "spine_01".into()
            }
        );
        assert_eq!(
            plan_soft_chain(&ci(vec![], 3, false)),
            SoftChainPlan::RebuildForSway {
                anchor: "spine_01".into()
            }
        );
    }

    /// 左右两缕长发：x<0 与 x>0 各 4 点，从头顶 anchor 垂下。
    /// 返回 (geom, anchor, chains, joint_of, origins)——链按分组 PCA 拟合生成，
    /// 与真实装配链路一致（不手写组号）。
    #[allow(clippy::type_complexity)]
    fn two_locks() -> (
        Geometry,
        Vec3,
        Vec<ChainBones>,
        BTreeMap<String, usize>,
        BTreeMap<String, Vec3>,
    ) {
        let mut pos = Vec::new();
        for side in [1.0f32, -1.0] {
            for k in 0..4 {
                let y = 2.0 - 0.2 * k as f32;
                pos.extend_from_slice(&[0.1 * side, y, 0.0]);
            }
        }
        let verts = pos.len() / 3;
        let g = Geometry {
            positions: pos,
            normals: vec![0.0; verts * 3],
            indices: Vec::new(),
            binds: vec![(String::new(), 1.0); verts],
            weight_source: None,
            src_joints: None,
            src_weights: None,
            src_joint_names: Vec::new(),
        };
        let anchor = Vec3::new(0.0, 2.0, 0.0);
        let ctx = split_groups(&g, 2, "azimuth", anchor).expect("切组");
        let layouts = group_layouts(&g, &ctx, anchor);
        let mut joint_of = BTreeMap::new();
        let mut origins = BTreeMap::new();
        let mut chains = Vec::new();
        for (gi, (dir, start, span, _src)) in layouts.iter().enumerate() {
            let mut bones = Vec::new();
            for k in 0..2usize {
                let name = format!("nh_hair_soft_g{gi}_{k:02}");
                joint_of.insert(name.clone(), 20 + gi * 2 + k);
                origins.insert(name.clone(), *start + *dir * (*span * k as f32));
                bones.push(name);
            }
            chains.push(ChainBones {
                group: gi as u8,
                bones,
                params: nh_customize::SoftGroupParams::default(),
            });
        }
        (g, anchor, chains, joint_of, origins)
    }

    #[test]
    fn split_groups_azimuth_pairs_left_and_right() {
        let (g, anchor, chains, _, _) = two_locks();
        let ctx = split_groups(&g, 2, "azimuth", anchor).expect("切组");
        assert_eq!(ctx.groups, 2);
        // 两缕各 4 点被完整分到不同组，且两组链确实朝相反侧
        assert_eq!(ctx.members[0].len(), 4);
        assert_eq!(ctx.members[1].len(), 4);
        let x0 = chains[0].bones.len();
        assert_eq!(x0, 2);
        let left0 = g.positions[ctx.members[0][0] * 3];
        let left1 = g.positions[ctx.members[1][0] * 3];
        assert!(
            left0 * left1 < 0.0,
            "两缕应落在相反侧，实际 {left0} / {left1}"
        );
        // 4 组时方位角只剩两个密集方向 → 必有空组，必须回落
        assert!(split_groups(&g, 4, "azimuth", anchor).is_none());
        // vertex_order 永远等分，不会空组
        let vo = split_groups(&g, 4, "vertex_order", anchor).expect("序号切组");
        assert_eq!(vo.groups, 4);
        assert!(vo.members.iter().all(|m| m.len() == 2));
    }

    /// 环绕一圈的四个正交点（0° / 90° / 180° / 270°）切 4 组：
    /// 每组正好一点、绝不允许出现空组。这是 `u` 归一必须按 2π 取余的回归点——
    /// 少了 `rem_euclid` 时，负角顶点被 clamp 进 0 组，后两组清空 → 回落单链。
    #[test]
    fn split_groups_azimuth_wraps_and_fills_every_group() {
        let anchor = Vec3::new(0.0, 2.0, 0.0);
        let mut positions = Vec::new();
        for k in 0..4 {
            let ang = k as f32 * std::f32::consts::FRAC_PI_2;
            positions.push(anchor.x + 0.1 * ang.cos());
            positions.push(anchor.y - 0.05);
            positions.push(anchor.z + 0.1 * ang.sin());
        }
        // 再来一圈偏移 30°，避免恰好落在分界线上的偶然等价
        for k in 0..4 {
            let ang = k as f32 * std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_6;
            positions.push(anchor.x + 0.1 * ang.cos());
            positions.push(anchor.y - 0.10);
            positions.push(anchor.z + 0.1 * ang.sin());
        }
        let verts = positions.len() / 3;
        let g = Geometry {
            positions,
            normals: vec![0.0; verts * 3],
            indices: Vec::new(),
            binds: vec![(String::new(), 1.0); verts],
            weight_source: None,
            src_joints: None,
            src_weights: None,
            src_joint_names: Vec::new(),
        };
        let ctx = split_groups(&g, 4, "azimuth", anchor).expect("环绕顶点必须切成 4 组");
        assert_eq!(ctx.groups, 4);
        assert!(
            ctx.members.iter().all(|m| m.len() == 2),
            "四组应各含 2 点，实际 {:?}",
            ctx.members.iter().map(Vec::len).collect::<Vec<_>>()
        );
        // u 必须与方位角严格同序：绕一圈 u 递增，不存在折叠
        let mut pairs: Vec<(f32, f32)> = (0..8)
            .map(|vi| {
                let d = Vec3::new(
                    g.positions[vi * 3],
                    g.positions[vi * 3 + 1],
                    g.positions[vi * 3 + 2],
                ) - anchor;
                (d.z.atan2(d.x), ctx.u_of[vi])
            })
            .collect();
        pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        for w in pairs.windows(2) {
            let du = (w[1].1 - w[0].1).rem_euclid(1.0);
            let da = (w[1].0 - w[0].0).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
            assert!(
                (du - da).abs() < 1e-3,
                "u 增量 {du} 与方位角增量 {da} 不一致（疑似负角折叠）"
            );
        }
    }

    #[test]
    fn split_groups_boundary_avoids_dense_locks() {
        let (g, anchor, _, _, _) = two_locks();
        let ctx = split_groups(&g, 2, "azimuth", anchor).expect("切组");
        // 两缕顶点必须落在各自组的「靠内」区间（u 距组边界 > 混合带宽），
        // 否则交界混合会把左右两缕互相拖拽。
        let span = ctx.span();
        for vi in 0..ctx.group_of.len() {
            let gidx = ctx.group_of[vi] as f32;
            let local = (ctx.u_of[vi] - gidx * span).clamp(0.0, span);
            let edge = (local / span).min(1.0 - local / span);
            assert!(
                edge > 0.15,
                "顶点 {vi} 距组边界仅 {edge}（占组跨度），会落进混合带"
            );
        }
    }

    #[test]
    fn multi_chain_weights_stay_normalized_and_bounded() {
        let (g, anchor, chains, joint_of, origins) = two_locks();
        let ctx = split_groups(&g, 2, "azimuth", anchor).expect("切组");
        let (jd, wd, max_inf, mode) =
            multi_chain_gradient_weights(&g, &chains, &ctx, &joint_of, &origins).expect("多链权重");
        assert_eq!(mode, "azimuth");
        assert!(max_inf <= 4, "每顶点影响骨不得超过 4，实际 {max_inf}");
        assert!(max_inf >= 2, "沿链渐变至少要混两节骨");
        let verts = g.positions.len() / 3;
        for vi in 0..verts {
            let w: Vec<f32> = (0..4).map(|k| wd[vi * 4 + k]).collect();
            let sum: f32 = w.iter().sum();
            assert!((sum - 1.0).abs() < 1e-4, "顶点 {vi} 权重和 {sum}");
            // 本组权重必须占多数：左右两缕不允许互相接管
            let own = ctx.group_of[vi] as usize;
            let mut own_w = 0.0f32;
            let mut other_w = 0.0f32;
            let own_bones: Vec<usize> = chains[own].bones.iter().map(|b| joint_of[b]).collect();
            for k in 0..4 {
                if w[k] <= 1e-6 {
                    continue;
                }
                if own_bones.contains(&(jd[vi * 4 + k] as usize)) {
                    own_w += w[k];
                } else {
                    other_w += w[k];
                }
            }
            assert!(
                own_w > other_w,
                "顶点 {vi} 本组权重 {own_w} 未占多数（另一组 {other_w}）"
            );
        }
    }

    #[test]
    fn multi_chain_weights_refuse_when_joints_missing() {
        let (g, anchor, chains, _, origins) = two_locks();
        let ctx = split_groups(&g, 2, "azimuth", anchor).expect("切组");
        // joint_of 为空：链骨没进 skin，必须拒绝（不能静默写出无效 JOINTS_0）
        assert!(
            multi_chain_gradient_weights(&g, &chains, &ctx, &BTreeMap::new(), &origins).is_none()
        );
    }
}
