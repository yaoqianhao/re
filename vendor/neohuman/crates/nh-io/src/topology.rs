//! 拓扑契约（`nh-topology/3`）：男女两套基础模型「必须是同一副模子」的机器可读证明。
//!
//! 为什么必须单独成契约：需求锁定的决策 5 是「男女同拓扑」——共用骨架名与顺序、共用 UV 布局、
//! 共用形态键名称与顺序、共用参数目录。这四件事**任何一件漂移**，后果都是静默且昂贵的：
//!
//! - 顶点/索引数不同 → 同一个 face code 在两套模型上求值结果对不上，脸码不通用；
//! - UV 布局不同 → 妆容/纹身/皮肤贴图要出两套，美术成本翻倍；
//! - 形态键顺序不同 → `weights[]` 按下标写入，男女站在一起时表情会互相错位；
//! - 骨骼名与顺序不同 → 动画重定向失败，动作包必须两套。
//!
//! 这些漂移在编辑器里全都「看起来正常」，只能靠契约在 CI 里当场拦下。约定：契约比对
//! **任一字段不等即失败**（`Error`），不设容差、不做模糊匹配——拓扑是离散事实，不是几何量。
//!
//! 与 `nh-param-decl/1` 的分工：参数表管「有哪些旋钮、区间多少」，拓扑契约管「两套模型是不是
//! 同一副模子」。前者是能力清单，后者是不变量（invariant），校验方式也不同：前者自洽校验，
//! 后者必须**两份互校**。

use crate::glb::GlbFile;
use crate::verify::{Issue, Level};
use nh_core::Result;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// 拓扑契约版本。字段增删改语义一律升版本号。
///
/// 版本含义（每一版都只是**纯增量**，旧版契约仍然合法，见 [`TOPOLOGY_SCHEMA_COMPAT`]）：
///
/// - `/2`：加 `meshes[].detail_uv_hash` 与顶层 `detail_uv_hash`（细节独立 UV 通道
///   `TEXCOORD_1` 的数据指纹）；
/// - `/3`：加 `meshes[].head_uv_hash` 与顶层 `head_uv_hash`（head 专用子域 UV 通道
///   `TEXCOORD_2` 的数据指纹）；
/// - `/4`：加可选的 `lash_hash`（附件几何层——睫毛 `nh_lash` 的拓扑指纹，见
///   [`OPTIONAL_MESHES`]）；
/// - `/5`：加可选的 `brow_hash`（同属附件几何层——独立眉网格 `nh_brow` 的拓扑指纹）。
///   眉毛与睫毛共用「附件层」纪律（不进主指纹、不算基础 mesh），但**各记各的指纹**：
///   两者的生成器、参数、跟随骨都不同，混成一个汇总指纹会让「只调了眉形」报成
///   「睫毛也变了」。
///
/// 旧产物不因「契约加了一个可选字段」被判坏：`/1`～`/4` 都照常读入。
pub const TOPOLOGY_SCHEMA: &str = "nh-topology/5";

/// 仍被接受的旧版契约（`validate` 用）。顺序即「从旧到新」。
pub const TOPOLOGY_SCHEMA_COMPAT: [&str; 5] = [
    "nh-topology/1",
    "nh-topology/2",
    TOPOLOGY_SCHEMA_COMPAT_HEAD_UV,
    TOPOLOGY_SCHEMA_COMPAT_LASH,
    TOPOLOGY_SCHEMA,
];

/// `/4`：带睫毛附件层指纹的那一版。理由同 [`TOPOLOGY_SCHEMA_COMPAT_HEAD_UV`]。
pub const TOPOLOGY_SCHEMA_COMPAT_LASH: &str = "nh-topology/4";

/// `/3`：带 head 子域 UV 指纹的那一版。单独提出来是因为 [`Topology::schema`]
/// 要按「真用到哪一路」精确回写，不能一律写最新版。
pub const TOPOLOGY_SCHEMA_COMPAT_HEAD_UV: &str = "nh-topology/3";

/// **指纹域**，与 [`TOPOLOGY_SCHEMA`] 故意解耦。
///
/// 指纹回答的是「两份模型是不是同一副模子」，schema 回答的是「契约有哪些字段」。
/// 二者混用会让「给契约加一个可选字段」直接改掉全部产物的指纹——而指纹是脸码的
/// `topology` 段（`face_code_cmd` 拿它当 `topology_id`），一改就等于静默废掉既有脸码。
/// 因此这里钉死一串**永不随契约版本漂移**的域标识。
pub const FINGERPRINT_DOMAIN: &str = "nh-topology/1";

/// 基础 UV 集：`uv_hash` 只认这一路。
///
/// 收窄前 `uv_hash` 累积全部 `TEXCOORD_*`，于是「给产物加细节 UV」会把同副模子的
/// `uv_hash` 一并改掉，男女互校当场报 `TOPO_UV_LAYOUT`。收窄后：基础 UV 布局仍是一等
/// 不变量，细节 UV 有自己的指纹字段，各判各的。
pub const BASE_UV_SET: &str = "TEXCOORD_0";

/// 细节独立 UV 集（面纹 / 纹身的贴花空间）。属**可选扩展**：单侧存在不算拓扑漂移。
pub const DETAIL_UV_SET: &str = "TEXCOORD_1";

/// 细节独立 UV 的生成器标识（写进契约，便于将来换算法时区分）。
pub const DETAIL_UV_GENERATOR: &str = "front_planar_v1";

/// head 专用子域 UV 集（虹膜花纹 / 眼白 / 瞳孔高光 / 睫毛的贴图空间）。
///
/// 与 [`DETAIL_UV_SET`] 一样属**可选扩展**：单侧存在不算拓扑漂移，不进主指纹。
/// 它与细节 UV 的根本区别只在**域**：`TEXCOORD_1` 是全模型包围盒（眼球 ~39 px），
/// `TEXCOORD_2` 只看 head 主导顶点（眼球 ~148 px），两者算法同源、互不替代。
pub const HEAD_UV_SET: &str = "TEXCOORD_2";

/// head 专用子域 UV 的生成器标识。
pub const HEAD_UV_GENERATOR: &str = "head_planar_v1";

/// 全部**可选扩展 UV 集**：既不参与「同副模子」指纹，也不参与属性 / UV 集清单比对。
///
/// 这里是唯一出处——指纹、`compare` 的属性表与 UV 集清单、`validate` 的自洽检查
/// 都从它派生。再新增一路可选 UV 时只改这一行，不会出现「指纹排除了、比对没排除」
/// 这种半途口径。
pub const OPTIONAL_UV_SETS: [&str; 2] = [DETAIL_UV_SET, HEAD_UV_SET];

/// **可选附件 mesh**：叠在基础模型上的装饰几何，不参与「同副模子」判定。
///
/// 睫毛（`nh_lash`）是第一个成员：它由 P2 细节层按需生成，顶点/索引数随睫毛卡片
/// 数量与密度变化。若算进主指纹，同一副模子只要「开/关睫毛」就换掉脸码的
/// `topology` 段——等于把「是不是这张脸」和「化没化妆」混成一件事。
///
/// 与 [`OPTIONAL_UV_SETS`] 同一套纪律：**排除**在主指纹与 mesh 清单比对之外，
/// 但事实照记（`meshes[]` 里逐 mesh 保留），并另设汇总指纹 `lash_hash`。
/// 这里是唯一出处——指纹、`compare` 的 mesh 序列、`base_mesh_count` 都从它派生。
pub const OPTIONAL_MESHES: [&str; 2] = [
    crate::lash_write::LASH_MESH_NAME,
    crate::brow_write::BROW_MESH_NAME,
];

/// 该名字的 mesh 是否属可选附件层。
pub fn is_optional_mesh(name: &str) -> bool {
    OPTIONAL_MESHES.contains(&name)
}

/// 允许的性别域。`unisex` = 未分化 / 单模型阶段的占位值。
pub const GENDERS: [&str; 3] = ["male", "female", "unisex"];

/// 附件几何指纹的域（与主指纹、两路 UV 汇总指纹各自独立，互不串味）。
const LASH_DOMAIN: &str = "nh-lash/1";

/// 眉网格附件层的指纹域。与 [`LASH_DOMAIN`] 分开：两者是不同生成器的产物，
/// 用同一个域会让「眉/睫指纹互撞」在理论上成立，而这类冲突排查成本极高。
const BROW_DOMAIN: &str = "nh-brow/1";

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
/// UV 量化步长：1e-4 远小于任何烘焙器能稳定重现的精度，又不至于被浮点噪声触发误报。
const UV_QUANT: f32 = 1e4;

fn fnv_bytes(h: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *h ^= u64::from(*b);
        *h = h.wrapping_mul(FNV_PRIME);
    }
}

fn fnv_i64(h: &mut u64, v: i64) {
    fnv_bytes(h, &v.to_le_bytes());
}

fn fnv_str(h: &mut u64, s: &str) {
    fnv_bytes(h, &(s.len() as u64).to_le_bytes());
    fnv_bytes(h, s.as_bytes());
}

fn hex64(h: u64) -> String {
    format!("{h:016x}")
}

/// 单个 mesh 的拓扑指纹。字段全部是「离散事实」，不含量化容差。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MeshTopology {
    pub name: String,
    pub vertex_count: usize,
    pub index_count: usize,
    pub primitive_count: usize,
    /// 所有 primitive 的属性并集（按名排序），如 `JOINTS_0` / `TEXCOORD_0`。
    pub attributes: Vec<String>,
    /// UV 集合（`TEXCOORD_*` 排序）。
    pub uv_sets: Vec<String>,
    /// 基础 UV（[`BASE_UV_SET`]）数据指纹：顶点重排、UV 翻转、UV 分区改动都会变。
    pub uv_hash: String,
    /// 细节独立 UV（[`DETAIL_UV_SET`]）数据指纹；空串 = 该 mesh 没有这一路。
    ///
    /// **故意不进** [`Topology::compute_fingerprint`]：细节 UV 是可选的贴花扩展，
    /// 开关纹身不该换脸码的 `topology` 段。
    pub detail_uv_hash: String,
    /// head 专用子域 UV（[`HEAD_UV_SET`]）数据指纹；空串 = 该 mesh 没有这一路。
    ///
    /// 同样**故意不进**主指纹：它回答的是「眼睛画得清不清楚」，
    /// 而不是「是不是同一副模子」。
    pub head_uv_hash: String,
    /// 形态键名称与**顺序**（顺序即 `weights[]` 下标，绝不能漂）。
    pub morph_names: Vec<String>,
    /// 索引流指纹：顶点数不变但连接关系变了（重拓扑）会变。
    pub index_hash: String,
}

impl MeshTopology {
    fn to_json(&self) -> Value {
        let mut v = json!({
            "name": self.name,
            "vertex_count": self.vertex_count,
            "index_count": self.index_count,
            "primitive_count": self.primitive_count,
            "attributes": self.attributes,
            "uv_sets": self.uv_sets,
            "uv_hash": self.uv_hash,
            "morph_names": self.morph_names,
            "index_hash": self.index_hash,
        });
        // 只在真有这一路时才写：空串占位等于给旧产物平白加字段，校验会把它当成
        // 「版本与字段不符」，也会让「有没有细节 UV」这个问题失去唯一判据。
        if !self.detail_uv_hash.is_empty() {
            v["detail_uv_hash"] = json!(self.detail_uv_hash);
        }
        if !self.head_uv_hash.is_empty() {
            v["head_uv_hash"] = json!(self.head_uv_hash);
        }
        v
    }

    fn from_json(v: &Value) -> Self {
        let strs = |key: &str| -> Vec<String> {
            v[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        Self {
            name: v["name"].as_str().unwrap_or("").to_string(),
            vertex_count: v["vertex_count"].as_u64().unwrap_or(0) as usize,
            index_count: v["index_count"].as_u64().unwrap_or(0) as usize,
            primitive_count: v["primitive_count"].as_u64().unwrap_or(0) as usize,
            attributes: strs("attributes"),
            uv_sets: strs("uv_sets"),
            uv_hash: v["uv_hash"].as_str().unwrap_or("").to_string(),
            detail_uv_hash: v["detail_uv_hash"].as_str().unwrap_or("").to_string(),
            head_uv_hash: v["head_uv_hash"].as_str().unwrap_or("").to_string(),
            morph_names: strs("morph_names"),
            index_hash: v["index_hash"].as_str().unwrap_or("").to_string(),
        }
    }
}

/// 一份完整的拓扑契约。`fingerprint` 是全部字段的摘要，用于「一眼判断两份模型是否同源」。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Topology {
    /// 性别域（`male` / `female` / `unisex`）。未标注时为空，比对时忽略。
    pub gender: Option<String>,
    pub mesh_count: usize,
    pub primitive_count: usize,
    pub vertex_count: usize,
    pub index_count: usize,
    pub skin_count: usize,
    pub joint_count: usize,
    /// 主 skin 的骨骼名序列（顺序即 joint 索引）。
    pub bone_names: Vec<String>,
    pub meshes: Vec<MeshTopology>,
    /// 细节独立 UV 的**全模型汇总指纹**；空串 = 整副模型没有这一路。
    ///
    /// 汇总口径是「每个 mesh 的名字 + 其 `detail_uv_hash`」：贴花空间跨 mesh 拼接后
    /// 的任何一处变化都能反映出来，且与 mesh 顺序无关之外的事实一一对应。
    pub detail_uv_hash: String,
    /// head 专用子域 UV 的**全模型汇总指纹**；空串 = 整副模型没有这一路。
    ///
    /// 汇总口径与 `detail_uv_hash` 同构：按 mesh 顺序喂入「mesh 名 + 该 mesh 的
    /// `head_uv_hash`」，只对真有这一路的 mesh 计数。
    pub head_uv_hash: String,
    /// 可选附件几何（睫毛 `nh_lash`）的**汇总指纹**；空串 = 产物里没有这一层。
    ///
    /// 与两路 UV 汇总指纹同样**不进** [`Self::compute_fingerprint`]：开不开睫毛
    /// 是配方差异，不是「换了一张脸」。
    pub lash_hash: String,
    /// 可选附件几何（独立眉网格 `nh_brow`）的**汇总指纹**；空串 = 产物里没有这一层。
    ///
    /// 与 `lash_hash` 同一条纪律、各自独立记账：眉毛走独立网格是「画法升级」，
    /// 不该让既有脸码的 `topology` 段失效。
    pub brow_hash: String,
    /// 全字段指纹（不含 gender / fingerprint 自身，也不含 `detail_uv_hash` /
    /// `head_uv_hash` / `lash_hash`）。
    pub fingerprint: String,
}

impl Topology {
    /// 从 GLB 现场提取拓扑事实。只读，不解码 POSITION（用 accessor.count，省一次全量解码）。
    pub fn extract(file: &GlbFile) -> Result<Self> {
        let nodes = file.array("nodes");
        let skins = file.array("skins");

        // ---- 骨骼：主 skin 的 joints → 节点名。名字缺失时用 node_{idx} 兜底，
        // 保证「同一个索引必须对应同一个名字」这条不变量在无名字资产上也能校验。
        let mut bone_names: Vec<String> = Vec::new();
        if let Some(sk) = skins.first() {
            for jn in sk["joints"].as_array().cloned().unwrap_or_default() {
                let idx = jn.as_u64().unwrap_or(u64::MAX) as usize;
                let name = nodes
                    .get(idx)
                    .and_then(|n| n["name"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("node_{idx}"));
                bone_names.push(name);
            }
        }

        let accessors = file.array("accessors");
        let acc_count = |idx: u64| -> usize {
            accessors
                .get(idx as usize)
                .and_then(|a| a["count"].as_u64())
                .unwrap_or(0) as usize
        };

        let mut meshes: Vec<MeshTopology> = Vec::new();
        for (mi, m) in file.array("meshes").iter().enumerate() {
            let prims = m["primitives"].as_array().cloned().unwrap_or_default();
            let mut mt = MeshTopology {
                name: m["name"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("mesh_{mi}")),
                primitive_count: prims.len(),
                ..Default::default()
            };
            let mut attributes: BTreeSet<String> = BTreeSet::new();
            let mut uv_sets: BTreeSet<String> = BTreeSet::new();
            let mut uv_h = FNV_OFFSET;
            let mut duv_h = FNV_OFFSET;
            let mut huv_h = FNV_OFFSET;
            let mut idx_h = FNV_OFFSET;

            for (pi, p) in prims.iter().enumerate() {
                fnv_i64(&mut uv_h, pi as i64);
                fnv_i64(&mut idx_h, pi as i64);
                let attrs = p["attributes"].as_object().cloned().unwrap_or_default();
                for k in attrs.keys() {
                    attributes.insert(k.clone());
                }
                if let Some(pos) = attrs.get("POSITION").and_then(Value::as_u64) {
                    mt.vertex_count += acc_count(pos);
                }
                if let Some(ind) = p["indices"].as_u64() {
                    mt.index_count += acc_count(ind);
                    let (_, data) = file.accessor_u32(ind as usize)?;
                    fnv_i64(&mut idx_h, data.len() as i64);
                    for v in &data {
                        fnv_i64(&mut idx_h, i64::from(*v));
                    }
                }
                // UV：按集合名排序后逐 primitive 累积，量化到 1e-4。
                // 三路分流：`uv_hash` 只吃 `TEXCOORD_0`（同副模子的判据），
                // 细节集进 `detail_uv_hash`、head 子域进 `head_uv_hash`——否则
                // 「加一路贴花 / 眼表 UV」就会被当成「基础 UV 布局变了」，男女互校直接误杀。
                for (key, val) in attrs.iter() {
                    if !key.starts_with("TEXCOORD_") {
                        continue;
                    }
                    uv_sets.insert(key.clone());
                    // `TEXCOORD_3` 及以上没有契约语义（既不参与「同副模子」判定，也不是
                    // 贴花 / 眼表空间），不进任何指纹——只出现在 `uv_sets` 事实清单里。
                    let sink: Option<&mut u64> = if key == BASE_UV_SET {
                        Some(&mut uv_h)
                    } else if key == DETAIL_UV_SET {
                        Some(&mut duv_h)
                    } else if key == HEAD_UV_SET {
                        Some(&mut huv_h)
                    } else {
                        None
                    };
                    if let (Some(sink), Some(ai)) = (sink, val.as_u64()) {
                        let (comps, data) = file.accessor_f32(ai as usize)?;
                        fnv_str(sink, key);
                        fnv_i64(sink, comps as i64);
                        fnv_i64(sink, data.len() as i64);
                        for v in &data {
                            let q = if v.is_finite() {
                                (v * UV_QUANT).round() as i64
                            } else {
                                i64::MIN
                            };
                            fnv_i64(sink, q);
                        }
                    }
                }
            }

            // 形态键名表：优先 mesh 级（本平台与 UE/Blender 惯例），退回 primitive 级，
            // 都没有时按 target 数生成占位名——名字本身也是契约的一部分，不能留空。
            let mut morph_names: Vec<String> = m["extras"]["targetNames"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|x| x.as_str().unwrap_or("").to_string())
                        .collect()
                })
                .unwrap_or_default();
            if morph_names.is_empty() {
                for p in &prims {
                    if let Some(names) = p["extras"]["targetNames"].as_array() {
                        morph_names = names
                            .iter()
                            .map(|x| x.as_str().unwrap_or("").to_string())
                            .collect();
                        break;
                    }
                }
            }
            if morph_names.is_empty() {
                let target_count = prims
                    .first()
                    .and_then(|p| p["targets"].as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                morph_names = (0..target_count).map(|i| format!("target_{i}")).collect();
            }

            mt.attributes = attributes.into_iter().collect();
            mt.uv_sets = uv_sets.into_iter().collect();
            mt.uv_hash = hex64(uv_h);
            // 只有真的采集到 `TEXCOORD_1` 数据才算「有细节 UV」：`uv_sets` 里出现键名
            // 但 accessor 是坏的，两者会不一致，以数据指纹为准。
            if duv_h != FNV_OFFSET {
                mt.detail_uv_hash = hex64(duv_h);
            }
            if huv_h != FNV_OFFSET {
                mt.head_uv_hash = hex64(huv_h);
            }
            mt.index_hash = hex64(idx_h);
            mt.morph_names = morph_names;
            meshes.push(mt);
        }

        let mut t = Topology {
            gender: None,
            mesh_count: meshes.len(),
            primitive_count: meshes.iter().map(|m| m.primitive_count).sum(),
            vertex_count: meshes.iter().map(|m| m.vertex_count).sum(),
            index_count: meshes.iter().map(|m| m.index_count).sum(),
            skin_count: skins.len(),
            joint_count: bone_names.len(),
            bone_names,
            meshes,
            detail_uv_hash: String::new(),
            head_uv_hash: String::new(),
            lash_hash: String::new(),
            brow_hash: String::new(),
            fingerprint: String::new(),
        };
        t.detail_uv_hash = t.compute_detail_uv_hash();
        t.head_uv_hash = t.compute_head_uv_hash();
        t.lash_hash = t.compute_lash_hash();
        t.brow_hash = t.compute_brow_hash();
        t.fingerprint = t.compute_fingerprint();
        Ok(t)
    }

    /// 标注性别域。非法值直接拒绝——性别会参与基础模型选择，猜错比报错更贵。
    pub fn with_gender(mut self, gender: Option<&str>) -> Result<Self> {
        if let Some(g) = gender {
            let key = g.trim().to_ascii_lowercase();
            if !GENDERS.contains(&key.as_str()) {
                return Err(nh_core::Error::Gltf(format!(
                    "gender = `{g}` 非法，只接受 {:?}",
                    GENDERS
                )));
            }
            self.gender = Some(key);
        }
        Ok(self)
    }

    /// 全字段指纹。手写规范串而非依赖 serde 序列化顺序：
    /// 契约里任何一个字节变了、指纹就必须变，这件事不能交给 Map 的实现细节保证。
    pub fn compute_fingerprint(&self) -> String {
        let mut h = FNV_OFFSET;
        // 用**固定域**而不是 `TOPOLOGY_SCHEMA`：指纹是脸码的 `topology` 段，
        // 契约版本号一涨就换指纹，等于把全部既有脸码静默作废。
        fnv_str(&mut h, FINGERPRINT_DOMAIN);
        // `mesh_count` 是「产物里一共几个 mesh」的事实（含附件层），指纹只吃基础口径：
        // 否则加一层睫毛就等于换副模子。没有附件层时直接走汇总字段，
        // 保证老产物的指纹逐位不变（不能让契约升级把既有脸码静默作废）。
        fnv_i64(&mut h, self.base_mesh_count() as i64);
        fnv_i64(&mut h, self.base_primitive_count() as i64);
        fnv_i64(&mut h, self.base_vertex_count() as i64);
        fnv_i64(&mut h, self.base_index_count() as i64);
        fnv_i64(&mut h, self.joint_count as i64);
        fnv_i64(&mut h, self.bone_names.len() as i64);
        for n in &self.bone_names {
            fnv_str(&mut h, n);
        }
        for m in self.meshes.iter().filter(|m| !is_optional_mesh(&m.name)) {
            fnv_str(&mut h, &m.name);
            fnv_i64(&mut h, m.vertex_count as i64);
            fnv_i64(&mut h, m.index_count as i64);
            fnv_i64(&mut h, m.primitive_count as i64);
            // 细节独立 UV 是可选扩展：属性表与 UV 集清单里出现 `TEXCOORD_1` 不算
            // 「同副模子」被破坏，否则给产物加纹身贴花就会换掉脸码的 topology 段。
            for a in m
                .attributes
                .iter()
                .filter(|a| !OPTIONAL_UV_SETS.contains(&(**a).as_str()))
            {
                fnv_str(&mut h, a);
            }
            for u in m
                .uv_sets
                .iter()
                .filter(|u| !OPTIONAL_UV_SETS.contains(&(**u).as_str()))
            {
                fnv_str(&mut h, u);
            }
            fnv_str(&mut h, &m.uv_hash);
            fnv_str(&mut h, &m.index_hash);
            // 形态键**故意不进指纹**：M1/M2 之后形态键集合是「配方投影」的——体型/捏脸
            // 只烘焙权重非零的键，同副模子在不同参数下产出不同的 morph 子集。若把子集
            // 写进指纹，男女互校与「改完参数是否还是同模子」两个问题会被搅在一起。
            // 形态键的顺序正确性由 compare 的公共子序列判定单独负责。
        }
        hex64(h)
    }

    /// 细节独立 UV 的全模型汇总指纹。**不进** [`Self::compute_fingerprint`]。
    ///
    /// 口径：按 mesh 顺序，逐个喂入「mesh 名 + 该 mesh 的 detail_uv_hash」，
    /// 只对真有这一路的 mesh 计数（否则「有 3 个 mesh 没 UV」这种常量噪音也会进指纹）。
    pub fn compute_detail_uv_hash(&self) -> String {
        let mut h = FNV_OFFSET;
        fnv_str(&mut h, DETAIL_UV_SET);
        fnv_str(&mut h, DETAIL_UV_GENERATOR);
        let mut n = 0i64;
        for m in self.meshes.iter().filter(|m| !m.detail_uv_hash.is_empty()) {
            fnv_str(&mut h, &m.name);
            fnv_str(&mut h, &m.detail_uv_hash);
            n += 1;
        }
        if n == 0 {
            return String::new();
        }
        fnv_i64(&mut h, n);
        hex64(h)
    }

    /// 本模型是否带细节独立 UV。
    pub fn has_detail_uv(&self) -> bool {
        !self.detail_uv_hash.is_empty()
    }

    /// head 专用子域 UV 的全模型汇总指纹。**不进** [`Self::compute_fingerprint`]。
    ///
    /// 口径与 [`Self::compute_detail_uv_hash`] 完全同构（mesh 名 + 该 mesh 的
    /// `head_uv_hash`，只对真有这一路的 mesh 计数），换域不换算法。
    pub fn compute_head_uv_hash(&self) -> String {
        let mut h = FNV_OFFSET;
        fnv_str(&mut h, HEAD_UV_SET);
        fnv_str(&mut h, HEAD_UV_GENERATOR);
        let mut n = 0i64;
        for m in self.meshes.iter().filter(|m| !m.head_uv_hash.is_empty()) {
            fnv_str(&mut h, &m.name);
            fnv_str(&mut h, &m.head_uv_hash);
            n += 1;
        }
        if n == 0 {
            return String::new();
        }
        fnv_i64(&mut h, n);
        hex64(h)
    }

    /// 本模型是否带 head 专用子域 UV。
    pub fn has_head_uv(&self) -> bool {
        !self.head_uv_hash.is_empty()
    }

    /// 可选附件几何（睫毛）的汇总指纹。**不进** [`Self::compute_fingerprint`]。
    ///
    /// 口径：只喂 [`OPTIONAL_MESHES`] 里的 mesh，逐个「名字 + 顶点数 + 索引数 +
    /// 索引指纹」；一个都没有就返回空串（=「这条配方没开睫毛」，与「开了但算错」
    /// 在契约上可区分）。
    pub fn compute_lash_hash(&self) -> String {
        self.optional_layer_hash(LASH_DOMAIN, crate::lash_write::LASH_MESH_NAME)
    }

    /// 独立眉网格（`nh_brow`）的汇总指纹。口径与 [`Self::compute_lash_hash`] 同构，
    /// 只吃眉毛那一层。**不进** [`Self::compute_fingerprint`]。
    pub fn compute_brow_hash(&self) -> String {
        self.optional_layer_hash(BROW_DOMAIN, crate::brow_write::BROW_MESH_NAME)
    }

    /// 附件层汇总指纹的通用实现：按**层名**过滤，而不是「所有可选 mesh」。
    ///
    /// 这一点是刻意与 [`is_optional_mesh`] 分开的：`is_optional_mesh` 回答「要不要排除
    /// 出基础口径」，这里回答「这一层自己有没有变」。把两者合成一个谓词，
    /// 加第三种附件时就会互相污染。
    fn optional_layer_hash(&self, domain: &str, layer: &str) -> String {
        let mut h = FNV_OFFSET;
        fnv_str(&mut h, domain);
        let mut n = 0i64;
        for m in self.meshes.iter().filter(|m| m.name == layer) {
            fnv_str(&mut h, &m.name);
            fnv_i64(&mut h, m.vertex_count as i64);
            fnv_i64(&mut h, m.index_count as i64);
            fnv_str(&mut h, &m.index_hash);
            n += 1;
        }
        if n == 0 {
            return String::new();
        }
        fnv_i64(&mut h, n);
        hex64(h)
    }

    /// 本产物是否带睫毛等可选附件几何。
    pub fn has_lash(&self) -> bool {
        !self.lash_hash.is_empty()
    }

    /// 可选附件几何（睫毛）的 mesh 明细，按 `meshes[]` 原顺序。渲染侧与跟随校验
    /// 都从这里取，避免各自按名字硬编码。
    pub fn lash_meshes(&self) -> impl Iterator<Item = &MeshTopology> {
        self.meshes
            .iter()
            .filter(|m| m.name == crate::lash_write::LASH_MESH_NAME)
    }

    /// 本产物是否带独立眉网格。
    pub fn has_brow(&self) -> bool {
        !self.brow_hash.is_empty()
    }

    /// 独立眉网格的明细（同上：不是「所有附件层」）。
    pub fn brow_meshes(&self) -> impl Iterator<Item = &MeshTopology> {
        self.meshes
            .iter()
            .filter(|m| m.name == crate::brow_write::BROW_MESH_NAME)
    }

    /// **基础 mesh 数**（排除可选附件层）。指纹与 mesh 清单比对只吃这一份口径；
    /// [`Self::mesh_count`] 仍是产物事实（含附件层）。
    pub fn base_mesh_count(&self) -> usize {
        self.meshes
            .iter()
            .filter(|m| !is_optional_mesh(&m.name))
            .count()
    }

    /// 基础 mesh 的顶点之和（不含附件层）。比对时用它，避免「一侧有睫毛」被当成
    /// 「顶点数被改了」。
    ///
    /// 没有附件层时直接用汇总字段 `vertex_count`：两者必须逐位相等，
    /// 否则契约升级会悄悄换掉老产物的指纹。
    pub fn base_vertex_count(&self) -> usize {
        if !self.has_optional_meshes() {
            return self.vertex_count;
        }
        self.meshes
            .iter()
            .filter(|m| !is_optional_mesh(&m.name))
            .map(|m| m.vertex_count)
            .sum()
    }

    /// 基础 mesh 的索引数之和（不含附件层）。口径同 [`Self::base_vertex_count`]。
    pub fn base_index_count(&self) -> usize {
        if !self.has_optional_meshes() {
            return self.index_count;
        }
        self.meshes
            .iter()
            .filter(|m| !is_optional_mesh(&m.name))
            .map(|m| m.index_count)
            .sum()
    }

    /// 基础 mesh 的 primitive 数之和（不含附件层）。口径同 [`Self::base_vertex_count`]。
    pub fn base_primitive_count(&self) -> usize {
        if !self.has_optional_meshes() {
            return self.primitive_count;
        }
        self.meshes
            .iter()
            .filter(|m| !is_optional_mesh(&m.name))
            .map(|m| m.primitive_count)
            .sum()
    }

    /// 产物里是否有可选附件层（睫毛等）。
    pub fn has_optional_meshes(&self) -> bool {
        self.meshes.iter().any(|m| is_optional_mesh(&m.name))
    }

    /// 本产物应写的 schema 版本（惰性升版 B′）。
    ///
    /// 每一版只对应「真的用了那一路扩展」：`/2` = 有 `detail_uv_hash`，
    /// `/3` = 有 `head_uv_hash`，`/4` = 有 `lash_hash`（新版必带旧版字段，故按
    /// 新→旧判定）。
    /// 一路可选扩展都没用的资产照旧写 `/1`，让旧客户端仍能读，
    /// 「新仓产物旧仓读不了」的不兼容面因此只限于「真加了贴花 / 眼表 UV / 附件几何
    /// 的产物」。
    pub fn schema(&self) -> &'static str {
        if self.has_brow() {
            TOPOLOGY_SCHEMA
        } else if self.has_lash() {
            TOPOLOGY_SCHEMA_COMPAT_LASH
        } else if self.has_head_uv() {
            TOPOLOGY_SCHEMA_COMPAT_HEAD_UV
        } else if self.has_detail_uv() {
            TOPOLOGY_SCHEMA_COMPAT[1]
        } else {
            TOPOLOGY_SCHEMA_COMPAT[0]
        }
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "schema": self.schema(),
            "mesh_count": self.mesh_count,
            "primitive_count": self.primitive_count,
            "vertex_count": self.vertex_count,
            "index_count": self.index_count,
            "skin_count": self.skin_count,
            "joint_count": self.joint_count,
            "bone_names": self.bone_names,
            "morph_names": self.morph_names(),
            "meshes": self.meshes.iter().map(MeshTopology::to_json).collect::<Vec<_>>(),
            "fingerprint": self.fingerprint,
        });
        if let Some(g) = &self.gender {
            v["gender"] = json!(g);
        }
        // 同上：只有真有这一路才写，空串占位会让「有没有细节 UV」失去唯一判据。
        if !self.detail_uv_hash.is_empty() {
            v["detail_uv_hash"] = json!(self.detail_uv_hash);
        }
        if !self.head_uv_hash.is_empty() {
            v["head_uv_hash"] = json!(self.head_uv_hash);
        }
        // 没有睫毛时**不写**这个键：键缺失 = 这条配方没开附件层，与「开了但指纹
        // 算空」不会混淆。
        if !self.lash_hash.is_empty() {
            v["lash_hash"] = json!(self.lash_hash);
        }
        // 同上：键缺失 = 没走独立眉网格这条路线（老产物，眉毛烘焙在贴图里）。
        if !self.brow_hash.is_empty() {
            v["brow_hash"] = json!(self.brow_hash);
        }
        v
    }

    pub fn from_json(v: &Value) -> Result<Self> {
        let strs = |key: &str| -> Vec<String> {
            v[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let meshes: Vec<MeshTopology> = v["meshes"]
            .as_array()
            .map(|a| a.iter().map(MeshTopology::from_json).collect())
            .unwrap_or_default();
        let mut t = Topology {
            gender: v["gender"].as_str().map(str::to_string),
            mesh_count: v["mesh_count"].as_u64().unwrap_or(meshes.len() as u64) as usize,
            primitive_count: v["primitive_count"].as_u64().unwrap_or(0) as usize,
            vertex_count: v["vertex_count"].as_u64().unwrap_or(0) as usize,
            index_count: v["index_count"].as_u64().unwrap_or(0) as usize,
            skin_count: v["skin_count"].as_u64().unwrap_or(1) as usize,
            joint_count: v["joint_count"].as_u64().unwrap_or(0) as usize,
            bone_names: strs("bone_names"),
            meshes,
            detail_uv_hash: v["detail_uv_hash"].as_str().unwrap_or("").to_string(),
            head_uv_hash: v["head_uv_hash"].as_str().unwrap_or("").to_string(),
            lash_hash: v["lash_hash"].as_str().unwrap_or("").to_string(),
            brow_hash: v["brow_hash"].as_str().unwrap_or("").to_string(),
            fingerprint: v["fingerprint"].as_str().unwrap_or("").to_string(),
        };
        // 指纹必须与「按明细重算」完全一致：`validate` 靠这条抓「契约被手改 / 迁移丢字段」。
        if t.fingerprint.is_empty() {
            t.fingerprint = t.compute_fingerprint();
        }
        // 汇总指纹同理：`/1` 契约没有这个键，按 mesh 明细现算（旧产物也能得到同一结论）。
        if t.detail_uv_hash.is_empty() {
            t.detail_uv_hash = t.compute_detail_uv_hash();
        }
        if t.head_uv_hash.is_empty() {
            t.head_uv_hash = t.compute_head_uv_hash();
        }
        // `/1`～`/3` 契约没有这个键：按 mesh 明细现算，旧产物同样得到同一结论。
        if t.lash_hash.is_empty() {
            t.lash_hash = t.compute_lash_hash();
        }
        // 同理：`/1`～`/4` 契约没有这个键，按明细现算。
        if t.brow_hash.is_empty() {
            t.brow_hash = t.compute_brow_hash();
        }
        Ok(t)
    }

    /// 全部 mesh 的形态键名表（顺序拼接，供契约顶层快速查看）。
    pub fn morph_names(&self) -> Vec<String> {
        self.meshes
            .iter()
            .flat_map(|m| m.morph_names.iter().cloned())
            .collect()
    }
}

fn add(out: &mut Vec<Issue>, level: Level, code: &'static str, detail: String) {
    out.push(Issue {
        level,
        code,
        detail,
    });
}

fn capped(items: &[String]) -> String {
    let shown = items.iter().take(6).cloned().collect::<Vec<_>>().join("、");
    if items.len() > 6 {
        format!("{shown}（仅列前 6 / 共 {}）", items.len())
    } else {
        shown
    }
}

/// 两套模型互校。**任一字段不等即 Error**，不做模糊匹配。
///
/// `reference` = 已冻结的基准（如男性基础模型），`current` = 待验收的新模型（如女性）。
/// 差异按「先结构后细节」排列，便于直接贴进 CI 日志。
pub fn compare(reference: &Topology, current: &Topology) -> Vec<Issue> {
    let mut issues: Vec<Issue> = Vec::new();

    if let (Some(a), Some(b)) = (&reference.gender, &current.gender) {
        if a != b && a != "unisex" && b != "unisex" {
            add(
                &mut issues,
                Level::Info,
                "TOPO_GENDER",
                format!("性别域不同（{a} vs {b}）——拓扑仍按同一副模子校验"),
            );
        }
    }

    // ---- 骨架：名字与顺序都是索引语义，逐位比
    if reference.joint_count != current.joint_count {
        add(
            &mut issues,
            Level::Error,
            "TOPO_JOINT_COUNT",
            format!(
                "joint 数不同：基准 {} vs 当前 {}（同拓扑模型必须共骨架）",
                reference.joint_count, current.joint_count
            ),
        );
    }
    if reference.bone_names != current.bone_names {
        let ra: BTreeSet<&String> = reference.bone_names.iter().collect();
        let ca: BTreeSet<&String> = current.bone_names.iter().collect();
        let missing: Vec<String> = ra.difference(&ca).map(|s| (*s).clone()).collect();
        let extra: Vec<String> = ca.difference(&ra).map(|s| (*s).clone()).collect();
        if !missing.is_empty() || !extra.is_empty() {
            let mut parts = Vec::new();
            if !missing.is_empty() {
                parts.push(format!("缺少 {}", capped(&missing)));
            }
            if !extra.is_empty() {
                parts.push(format!("多出 {}", capped(&extra)));
            }
            add(
                &mut issues,
                Level::Error,
                "TOPO_BONE_SET",
                format!("骨骼名集合不一致：{}", parts.join("；")),
            );
        }
        if reference.bone_names.len() == current.bone_names.len() {
            let drift: Vec<String> = reference
                .bone_names
                .iter()
                .zip(current.bone_names.iter())
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .take(6)
                .map(|(i, (a, b))| format!("[{i}] {a}→{b}"))
                .collect();
            if !drift.is_empty() {
                add(
                    &mut issues,
                    Level::Error,
                    "TOPO_BONE_ORDER",
                    format!(
                        "骨骼顺序漂移（joint 索引是权重寻址依据，顺序变了动画必错位）：{}",
                        drift.join("、")
                    ),
                );
            }
        }
    }

    // ---- mesh 数量与逐 mesh 事实
    //
    // 序列一律取**基础 mesh**（排除 [`OPTIONAL_MESHES`]）：睫毛这类按需生成的附件层
    // 开与关是配方差异，不该把「同副模子」判成漂移。附件层自己比（见本段末尾）。
    let base_ref: Vec<&MeshTopology> = reference
        .meshes
        .iter()
        .filter(|m| !is_optional_mesh(&m.name))
        .collect();
    let base_cur: Vec<&MeshTopology> = current
        .meshes
        .iter()
        .filter(|m| !is_optional_mesh(&m.name))
        .collect();
    if base_ref.len() != base_cur.len() {
        add(
            &mut issues,
            Level::Error,
            "TOPO_MESH_COUNT",
            format!(
                "mesh 数不同：基准 {} vs 当前 {}（不计附件层）",
                base_ref.len(),
                base_cur.len()
            ),
        );
    }
    let n = base_ref.len().max(base_cur.len());
    for i in 0..n {
        match (base_ref.get(i), base_cur.get(i)) {
            (Some(a), Some(b)) => {
                let where_ = format!("mesh[{i}] `{}`", a.name);
                if a.name != b.name {
                    add(
                        &mut issues,
                        Level::Error,
                        "TOPO_MESH_NAME",
                        format!("mesh[{i}] 名称/顺序漂移：`{}` vs `{}`", a.name, b.name),
                    );
                }
                if a.vertex_count != b.vertex_count {
                    add(
                        &mut issues,
                        Level::Error,
                        "TOPO_VERTEX_COUNT",
                        format!(
                            "{where_} 顶点数不同：{} vs {}（同拓扑模型必须逐顶点对应）",
                            a.vertex_count, b.vertex_count
                        ),
                    );
                }
                if a.index_count != b.index_count {
                    add(
                        &mut issues,
                        Level::Error,
                        "TOPO_INDEX_COUNT",
                        format!(
                            "{where_} 索引数不同：{} vs {}",
                            a.index_count, b.index_count
                        ),
                    );
                }
                if a.primitive_count != b.primitive_count {
                    add(
                        &mut issues,
                        Level::Error,
                        "TOPO_PRIMITIVE_COUNT",
                        format!(
                            "{where_} primitive 数不同：{} vs {}（子网格拆分不同意味着材质槽位不同）",
                            a.primitive_count, b.primitive_count
                        ),
                    );
                }
                // `TEXCOORD_1`（细节 UV）与 `TEXCOORD_2`（head 子域 UV）都是**可选扩展**：
                // 一侧有纹身 / 另一侧没有，属正常配方差异，不是「同一副模子被破坏」。
                // 基础属性 / UV 集仍须全等。
                let base_attrs = |m: &MeshTopology| -> BTreeSet<String> {
                    m.attributes
                        .iter()
                        .filter(|x| !OPTIONAL_UV_SETS.contains(&(**x).as_str()))
                        .cloned()
                        .collect()
                };
                if base_attrs(a) != base_attrs(b) {
                    let ra = base_attrs(a);
                    let ca = base_attrs(b);
                    let missing: Vec<String> = ra.difference(&ca).map(|s| (*s).clone()).collect();
                    let extra: Vec<String> = ca.difference(&ra).map(|s| (*s).clone()).collect();
                    add(
                        &mut issues,
                        Level::Error,
                        "TOPO_ATTRIBUTES",
                        format!(
                            "{where_} 顶点属性集合不同：缺 [{}]，多 [{}]",
                            capped(&missing),
                            capped(&extra)
                        ),
                    );
                }
                let base_uvs = |m: &MeshTopology| -> Vec<String> {
                    m.uv_sets
                        .iter()
                        .filter(|x| !OPTIONAL_UV_SETS.contains(&(**x).as_str()))
                        .cloned()
                        .collect()
                };
                if base_uvs(a) != base_uvs(b) {
                    add(
                        &mut issues,
                        Level::Error,
                        "TOPO_UV_SETS",
                        format!(
                            "{where_} UV 集合不同：{:?} vs {:?}（妆容/贴图无法共用）",
                            base_uvs(a),
                            base_uvs(b)
                        ),
                    );
                }
                // 细节 UV 单侧存在：披露但不判错（Info）。两侧都有则指纹必须相同——
                // 同一副模子上的贴花空间若两边算出不同指纹，说明注入算法或输入不一致。
                match (a.detail_uv_hash.is_empty(), b.detail_uv_hash.is_empty()) {
                    (true, false) | (false, true) => add(
                        &mut issues,
                        Level::Info,
                        "TOPO_DETAIL_UV_ONE_SIDE",
                        format!(
                            "{where_} 细节独立 UV 只有单侧存在（基准 {} / 当前 {}）：属配方差异，不影响同副模子判定",
                            if a.detail_uv_hash.is_empty() {
                                "无"
                            } else {
                                "有"
                            },
                            if b.detail_uv_hash.is_empty() {
                                "无"
                            } else {
                                "有"
                            }
                        ),
                    ),
                    (false, false) if a.detail_uv_hash != b.detail_uv_hash => add(
                        &mut issues,
                        Level::Warn,
                        "TOPO_DETAIL_UV_MISMATCH",
                        format!(
                            "{where_} 细节 UV 指纹不同（{} vs {}）：贴花空间不同源，纹身/面纹在同一副模子上会落错位",
                            a.detail_uv_hash, b.detail_uv_hash
                        ),
                    ),
                    _ => {}
                }
                // head 子域 UV 同理：单侧存在是配方差异，两侧都有就必须同源。
                match (a.head_uv_hash.is_empty(), b.head_uv_hash.is_empty()) {
                    (true, false) | (false, true) => add(
                        &mut issues,
                        Level::Info,
                        "TOPO_HEAD_UV_ONE_SIDE",
                        format!(
                            "{where_} head 子域 UV 只有单侧存在（基准 {} / 当前 {}）：属配方差异，不影响同副模子判定",
                            if a.head_uv_hash.is_empty() { "无" } else { "有" },
                            if b.head_uv_hash.is_empty() { "无" } else { "有" }
                        ),
                    ),
                    (false, false) if a.head_uv_hash != b.head_uv_hash => add(
                        &mut issues,
                        Level::Warn,
                        "TOPO_HEAD_UV_MISMATCH",
                        format!(
                            "{where_} head 子域 UV 指纹不同（{} vs {}）：眼表空间不同源，虹膜花纹/瞳孔高光会在同一副模子上落错位",
                            a.head_uv_hash, b.head_uv_hash
                        ),
                    ),
                    _ => {}
                }
                // UV / 索引指纹只在「规模相同」时才比：规模已错时再报指纹是噪声
                if a.vertex_count == b.vertex_count && a.uv_hash != b.uv_hash {
                    add(
                        &mut issues,
                        Level::Error,
                        "TOPO_UV_LAYOUT",
                        format!(
                            "{where_} UV 布局指纹不同（{} vs {}）：顶点重排、UV 翻转或分区改动都会导致贴图错位",
                            a.uv_hash, b.uv_hash
                        ),
                    );
                }
                if a.index_count == b.index_count && a.index_hash != b.index_hash {
                    add(
                        &mut issues,
                        Level::Error,
                        "TOPO_INDEX_TOPOLOGY",
                        format!(
                            "{where_} 索引流指纹不同（{} vs {}）：连接关系被重拓扑，顶点对应关系已失效",
                            a.index_hash, b.index_hash
                        ),
                    );
                }
                // 形态键：**只对公共键施加顺序约束**。
                // 集合不同是正常现象（配方只烘焙非零权重的键），拿集合相等当同拓扑判据
                // 会误杀合法产物；但一旦两个资产共有的那个键在 weights[] 里的下标顺序
                // 不一致，表情驱动就会整体错位——这才是必须拦下的。判定退化为：
                // 「公共键在两侧序列中的相对顺序必须完全相同」。
                if a.morph_names != b.morph_names {
                    let (common_ref, common_cur) =
                        common_subsequence(&a.morph_names, &b.morph_names);
                    if common_ref != common_cur {
                        let drift: Vec<String> = common_ref
                            .iter()
                            .zip(common_cur.iter())
                            .enumerate()
                            .filter(|(_, (x, y))| x != y)
                            .take(4)
                            .map(|(k, (x, y))| format!("[{k}] {x}→{y}"))
                            .collect();
                        add(
                            &mut issues,
                            Level::Error,
                            "TOPO_MORPH_ORDER",
                            format!(
                                "{where_} 公共形态键顺序漂移（weights[] 按下标写入，顺序错=表情全错）：{}",
                                drift.join("、")
                            ),
                        );
                    }
                    let ra: BTreeSet<&String> = a.morph_names.iter().collect();
                    let ca: BTreeSet<&String> = b.morph_names.iter().collect();
                    let only_ref: Vec<String> = ra.difference(&ca).map(|s| (*s).clone()).collect();
                    let only_cur: Vec<String> = ca.difference(&ra).map(|s| (*s).clone()).collect();
                    if !only_ref.is_empty() || !only_cur.is_empty() {
                        add(
                            &mut issues,
                            Level::Info,
                            "TOPO_MORPH_SUBSET",
                            format!(
                                "{where_} 形态键子集不同（配方不同，属正常）：仅基准 [{}]，仅当前 [{}]；公共键顺序一致",
                                capped(&only_ref),
                                capped(&only_cur)
                            ),
                        );
                    }
                }
            }
            (Some(a), None) => add(
                &mut issues,
                Level::Error,
                "TOPO_MESH_MISSING",
                format!("当前模型缺少 mesh[{i}] `{}`", a.name),
            ),
            (None, Some(b)) => add(
                &mut issues,
                Level::Error,
                "TOPO_MESH_EXTRA",
                format!("当前模型多出 mesh[{i}] `{}`", b.name),
            ),
            (None, None) => {}
        }
    }

    // ---- 附件几何层（睫毛）：**单独比**，不参与主指纹
    //
    // 单侧存在 = 配方差异（一侧开了睫毛、一侧没开），只披露；两侧都有但指纹不同
    // = 同一套生成器在同副模子上算出两套睫毛几何，必须拦下（否则左右眼/双人协作
    // 会出现「同脸不同睫」而无人知晓）。
    match (reference.has_lash(), current.has_lash()) {
        (true, false) | (false, true) => add(
            &mut issues,
            Level::Info,
            "TOPO_LASH_ONE_SIDE",
            format!(
                "睫毛（附件几何）只有单侧存在（基准 {} / 当前 {}）：属配方差异，不影响同副模子判定",
                if reference.has_lash() { "有" } else { "无" },
                if current.has_lash() { "有" } else { "无" }
            ),
        ),
        (true, true) if reference.lash_hash != current.lash_hash => add(
            &mut issues,
            Level::Warn,
            "TOPO_LASH_MISMATCH",
            format!(
                "睫毛几何指纹不同（{} vs {}）：同一套生成器在同一副模子上应得到同一套睫毛，请核对眼球吸附或卡片参数",
                reference.lash_hash, current.lash_hash
            ),
        ),
        _ => {}
    }

    // ---- 附件几何层（独立眉网格）：规则同睫毛，但**各判各的**
    //
    // 眉毛单侧存在 = 配方差异（只画了一边眉），只披露；两侧都有却指纹不同
    // = 同参数算出两套眉，必须拦下。与睫毛分开判，避免「调了眉形」被报成「睫毛变了」。
    match (reference.has_brow(), current.has_brow()) {
        (true, false) | (false, true) => add(
            &mut issues,
            Level::Info,
            "TOPO_BROW_ONE_SIDE",
            format!(
                "独立眉网格只有单侧存在（基准 {} / 当前 {}）：属配方差异（一边走网格一边走贴图），不影响同副模子判定",
                if reference.has_brow() { "有" } else { "无" },
                if current.has_brow() { "有" } else { "无" }
            ),
        ),
        (true, true) if reference.brow_hash != current.brow_hash => add(
            &mut issues,
            Level::Warn,
            "TOPO_BROW_MISMATCH",
            format!(
                "眉网格指纹不同（{} vs {}）：同参数在同一副模子上应得到同一套眉毛，请核对眉形参数或脸皮吸附",
                reference.brow_hash, current.brow_hash
            ),
        ),
        _ => {}
    }

    // ---- 顶层汇总数（防止分项都对、汇总写错）
    //
    // 同样排除附件层：一侧开睫毛不该报「总顶点数被改了」。
    if reference.base_vertex_count() != current.base_vertex_count() {
        add(
            &mut issues,
            Level::Error,
            "TOPO_TOTAL_VERTEX",
            format!(
                "总顶点数不同（不计附件层）：{} vs {}",
                reference.base_vertex_count(),
                current.base_vertex_count()
            ),
        );
    }
    if reference.fingerprint != current.fingerprint && issues.is_empty() {
        add(
            &mut issues,
            Level::Error,
            "TOPO_FINGERPRINT",
            format!(
                "分项全等但整体指纹不同（{} vs {}）：契约里有字段未被逐项校验覆盖，需补校验项",
                reference.fingerprint, current.fingerprint
            ),
        );
    }
    issues
}

/// 自洽校验一份**已序列化**的拓扑契约（供 `verify` 使用）。
///
/// 校验口径（跨工具、跨版本都成立）：
/// - `schema` 必须是 [`TOPOLOGY_SCHEMA`]；
/// - `gender`（若存在）必须在 [`GENDERS`] 内；
/// - 汇总数与 `meshes` 明细必须一致（计数写错会让下游「快速判断」直接判错）；
/// - `meshes` 非空、每个 mesh 必须有 `uv_sets` 与 `index_hash`；
/// - `fingerprint` 必须与按明细重算的结果一致（防止手改契约或迁移丢字段）。
pub fn validate(v: &Value) -> (usize, Vec<Issue>) {
    let mut checks = 0usize;
    let mut issues: Vec<Issue> = Vec::new();

    checks += 1;
    let schema = v["schema"].as_str().unwrap_or("");
    // 旧契约（`/1`）仍合法：加一个可选字段不该让历史产物一夜之间全部体检失败。
    if !TOPOLOGY_SCHEMA_COMPAT.contains(&schema) {
        add(
            &mut issues,
            Level::Error,
            "TOPO_SCHEMA",
            format!(
                "topology.schema = {schema:?}，应为 {TOPOLOGY_SCHEMA}（仍接受 {TOPOLOGY_SCHEMA_COMPAT:?}）"
            ),
        );
    }

    // 版本与字段必须自洽：每一版新字段都有自己的「最低版本」门槛，出现了却没升版，
    // 就是「加字段没升版本」或「按旧模板手工拼的契约」，两种都要在 CI 里现形。
    checks += 1;
    let rank = TOPOLOGY_SCHEMA_COMPAT.iter().position(|s| *s == schema);
    let mesh_has = |key: &str| -> bool {
        v["meshes"]
            .as_array()
            .map(|a| a.iter().any(|m| !m[key].as_str().unwrap_or("").is_empty()))
            .unwrap_or(false)
    };
    let has_detail_field =
        !v["detail_uv_hash"].as_str().unwrap_or("").is_empty() || mesh_has("detail_uv_hash");
    let has_head_field =
        !v["head_uv_hash"].as_str().unwrap_or("").is_empty() || mesh_has("head_uv_hash");
    // `lash_hash` 只在顶层（附件层是「整副模型有没有、指纹多少」，不按 mesh 摊开）。
    let has_lash_field = !v["lash_hash"].as_str().unwrap_or("").is_empty();
    // `detail_uv_hash` 的最低版本是 `/2`，`head_uv_hash` 的最低版本是 `/3`。
    if has_detail_field && rank.is_some_and(|r| r < 1) {
        add(
            &mut issues,
            Level::Warn,
            "TOPO_SCHEMA_DETAIL_UV",
            format!(
                "topology.schema = {schema}（旧版）却含 detail_uv_hash：应升到 {}",
                TOPOLOGY_SCHEMA_COMPAT[1]
            ),
        );
    }
    if has_head_field && rank.is_some_and(|r| r < 2) {
        add(
            &mut issues,
            Level::Warn,
            "TOPO_SCHEMA_HEAD_UV",
            format!(
                "topology.schema = {schema}（旧版）却含 head_uv_hash：应升到 {TOPOLOGY_SCHEMA_COMPAT_HEAD_UV}"
            ),
        );
    }
    // `brow_hash` 的最低版本是 `/5`。
    let has_brow_field = !v["brow_hash"].as_str().unwrap_or("").is_empty();
    if has_brow_field && rank.is_some_and(|r| r < 4) {
        add(
            &mut issues,
            Level::Warn,
            "TOPO_SCHEMA_BROW",
            format!("topology.schema = {schema}（旧版）却含 brow_hash：应升到 {TOPOLOGY_SCHEMA}"),
        );
    }
    // `lash_hash` 的最低版本是 `/4`。
    if has_lash_field && rank.is_some_and(|r| r < 3) {
        add(
            &mut issues,
            Level::Warn,
            "TOPO_SCHEMA_LASH",
            format!("topology.schema = {schema}（旧版）却含 lash_hash：应升到 {TOPOLOGY_SCHEMA}"),
        );
    }

    // 旧版契约的反向自洽：合法但要留痕。读入侧把缺的 UV 通道按「没有」回填
    // （指纹只吃 `TEXCOORD_0`），因此 `/1`、`/2` 在本版**照常可用**；这里出 Info
    // 只是给 CI / 宿主一个可统计的口径——「还有多少存量资产没按最新版重跑」。
    checks += 1;
    if rank.is_some_and(|r| r < TOPOLOGY_SCHEMA_COMPAT.len() - 1) {
        let missing = if has_lash_field || rank == Some(3) {
            "附件几何（独立眉网格）视为无——眉毛回退为贴图烘焙"
        } else if has_head_field || rank == Some(2) {
            "附件几何（睫毛）视为无（渲染侧只按基础 mesh 出图）"
        } else if has_detail_field || rank == Some(1) {
            "head 子域 UV 视为空（虹膜/眼表贴图退化为全身域采样），附件几何视为无"
        } else {
            "细节 UV 与 head 子域 UV 均视为空（指纹只吃 TEXCOORD_0），附件几何视为无"
        };
        add(
            &mut issues,
            Level::Info,
            "TOPO_SCHEMA_LEGACY",
            format!(
                "topology.schema = {schema}（旧版）：按「{missing}」回填读入，指纹只吃 {BASE_UV_SET}；仅在真要用这些通道时才需重跑到 {TOPOLOGY_SCHEMA}"
            ),
        );
    }

    checks += 1;
    if let Some(g) = v.get("gender").and_then(Value::as_str) {
        if !GENDERS.contains(&g) {
            add(
                &mut issues,
                Level::Error,
                "TOPO_GENDER_VALUE",
                format!("topology.gender = `{g}` 不在 {GENDERS:?} 内"),
            );
        }
    }

    checks += 1;
    let meshes = v["meshes"].as_array().cloned().unwrap_or_default();
    if meshes.is_empty() {
        add(
            &mut issues,
            Level::Error,
            "TOPO_EMPTY",
            "topology.meshes 为空：契约必须随资产声明逐 mesh 结构".into(),
        );
        return (checks, issues);
    }

    checks += 1;
    let mut sum_v = 0usize;
    let mut sum_i = 0usize;
    let mut sum_p = 0usize;
    let mut bad: Vec<String> = Vec::new();
    for (i, m) in meshes.iter().enumerate() {
        sum_v += m["vertex_count"].as_u64().unwrap_or(0) as usize;
        sum_i += m["index_count"].as_u64().unwrap_or(0) as usize;
        sum_p += m["primitive_count"].as_u64().unwrap_or(0) as usize;
        // 「显式说明」的口径是键存在且是数组：空数组 = 明确声明「这个 mesh 没有 UV」，
        // 不能被当成漏填（服装夹具这类程序化几何本来就没有 UV）。
        let uv_ok = m["uv_sets"].is_array();
        let hash_ok = m["index_hash"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        if !uv_ok || !hash_ok {
            bad.push(format!("mesh[{i}] `{}`", m["name"].as_str().unwrap_or("?")));
        }
    }
    if !bad.is_empty() {
        add(
            &mut issues,
            Level::Warn,
            "TOPO_MESH_INCOMPLETE",
            format!(
                "{} 个 mesh 缺 uv_sets 或 index_hash（无 UV 本身合法，但要显式说明）：{}",
                bad.len(),
                capped(&bad)
            ),
        );
    }
    checks += 1;
    for (key, expect) in [
        ("vertex_count", sum_v),
        ("index_count", sum_i),
        ("primitive_count", sum_p),
    ] {
        if let Some(got) = v[key].as_u64() {
            if got as usize != expect {
                add(
                    &mut issues,
                    Level::Error,
                    "TOPO_SUM_MISMATCH",
                    format!("topology.{key} = {got}，但 meshes 明细之和为 {expect}"),
                );
            }
        }
    }

    checks += 1;
    if let Some(fp) = v["fingerprint"].as_str() {
        let recomputed = Topology::from_json(v);
        if let Ok(t) = recomputed {
            let calc = t.compute_fingerprint();
            if calc != fp {
                add(
                    &mut issues,
                    Level::Error,
                    "TOPO_FINGERPRINT_STALE",
                    format!(
                        "fingerprint = {fp} 与按明细重算的 {calc} 不一致（契约被手改或字段丢失）"
                    ),
                );
            }
        }
    } else {
        add(
            &mut issues,
            Level::Error,
            "TOPO_FINGERPRINT_MISSING",
            "topology 缺 fingerprint：无法做「一条命令判断两份模型是否同源」".into(),
        );
    }

    (checks, issues)
}

/// 两侧序列的公共元素，各自保持原相对顺序。用于「只约束公共键顺序」的形态键比对。
fn common_subsequence<'a>(a: &'a [String], b: &'a [String]) -> (Vec<&'a String>, Vec<&'a String>) {
    let sb: BTreeSet<&String> = b.iter().collect();
    let sa: BTreeSet<&String> = a.iter().collect();
    (
        a.iter().filter(|x| sb.contains(*x)).collect(),
        b.iter().filter(|x| sa.contains(*x)).collect(),
    )
}

/// 从 GLB 的 `extras.neohuman.topology` 读出契约（不存在时返回 `None`，不报错）。
pub fn from_extras(file: &GlbFile) -> Option<Value> {
    crate::extras::get(&file.json, "topology").cloned()
}

/// 便捷入口：提取 + 标注性别。
///
/// 性别解析三级回退，优先级从高到低：命令行显式传入 → 资产自述
/// （`extras.neohuman.topology.gender`）→ 留空（视为未标注）。
/// 为什么要有第二级：`nh topology x.glb base.topology.json` 这类「从产物反推基准」
/// 的用法如果读不到性别，重新生成的基准会悄悄丢掉性别域，下游互校时就少了一道校验。
pub fn extract_glb(path: impl AsRef<std::path::Path>, gender: Option<&str>) -> Result<Topology> {
    let f = GlbFile::from_path(path)?;
    let t = Topology::extract(&f)?;
    if gender.is_some() {
        return t.with_gender(gender);
    }
    let declared = from_extras(&f)
        .and_then(|v| v["gender"].as_str().map(str::to_string))
        .filter(|g| GENDERS.contains(&g.as_str()));
    t.with_gender(declared.as_deref())
}

/// 契约摘要（给 CLI / 报告用的一句话）。
pub fn summary(t: &Topology) -> String {
    format!(
        "{} mesh / {} prim / {} 顶点 / {} 索引 / {} 骨 / {} 形态键 / fp {}",
        t.mesh_count,
        t.primitive_count,
        t.vertex_count,
        t.index_count,
        t.joint_count,
        t.morph_names().len(),
        t.fingerprint
    )
}

/// 差异按级别统计。
pub fn counts(issues: &[Issue]) -> (usize, usize, usize) {
    let e = issues.iter().filter(|i| i.level == Level::Error).count();
    let w = issues.iter().filter(|i| i.level == Level::Warn).count();
    (e, w, issues.len() - e - w)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 最小但合法的 GLB：3 顶点 / 3 索引（u16）/ 1 UV 集 / 2 形态键 / 2 骨。
    /// 手工拼 bufferView 偏移，保证每个 accessor 都能真解码——测试若用假数据就失去意义。
    fn sample(uv: [f32; 6], morph_names: &[&str]) -> GlbFile {
        let mut bin: Vec<u8> = Vec::new();
        for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for v in uv {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let idx_off = bin.len();
        for i in [0u16, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let tgt_off = bin.len();
        for _ in 0..9 {
            bin.extend_from_slice(&0.0f32.to_le_bytes());
        }

        let names = morph_names
            .iter()
            .map(|n| format!("\"{n}\""))
            .collect::<Vec<_>>()
            .join(",");
        let targets = morph_names
            .iter()
            .map(|_| "{\"POSITION\": 3}".to_string())
            .collect::<Vec<_>>()
            .join(",");
        let json = format!(
            r#"{{"asset":{{"version":"2.0","generator":"nh-test"}},
"nodes":[{{"name":"root"}},{{"name":"hips"}}],
"skins":[{{"joints":[0,1]}}],
"meshes":[{{"name":"body",
  "extras":{{"targetNames":[{names}]}},
  "primitives":[{{"attributes":{{"POSITION":0,"TEXCOORD_0":1}},"indices":2,"targets":[{targets}]}}]}}],
"accessors":[
  {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
  {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}},
  {{"bufferView":2,"componentType":5123,"count":3,"type":"SCALAR"}},
  {{"bufferView":3,"componentType":5126,"count":3,"type":"VEC3"}}],
"bufferViews":[
  {{"buffer":0,"byteOffset":0,"byteLength":36}},
  {{"buffer":0,"byteOffset":36,"byteLength":24}},
  {{"buffer":0,"byteOffset":{idx_off},"byteLength":6}},
  {{"buffer":0,"byteOffset":{tgt_off},"byteLength":36}}],
"buffers":[{{"byteLength":{len}}}]}}"#,
            len = bin.len()
        );

        let mut jb = json.into_bytes();
        while jb.len() % 4 != 0 {
            jb.push(b' ');
        }
        let total = 12 + 8 + jb.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(jb.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
        out.extend_from_slice(&jb);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        out.extend_from_slice(&bin);
        GlbFile::from_bytes(&out).expect("tiny glb 可解析")
    }

    fn topo(uv: [f32; 6], morphs: &[&str]) -> Topology {
        Topology::extract(&sample(uv, morphs)).expect("extract")
    }

    const UV0: [f32; 6] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0];
    const NAMES: [&str; 2] = ["shape_a", "shape_b"];

    #[test]
    fn extract_records_counts_and_bones() {
        let t = topo(UV0, &NAMES);
        assert_eq!(t.mesh_count, 1);
        assert_eq!(t.vertex_count, 3);
        assert_eq!(t.index_count, 3);
        assert_eq!(t.primitive_count, 1);
        assert_eq!(t.skin_count, 1);
        assert_eq!(t.joint_count, 2);
        assert_eq!(t.bone_names, vec!["root", "hips"]);
        assert_eq!(t.meshes[0].attributes, vec!["POSITION", "TEXCOORD_0"]);
        assert_eq!(t.meshes[0].uv_sets, vec!["TEXCOORD_0"]);
        assert_eq!(
            t.morph_names(),
            vec!["shape_a".to_string(), "shape_b".to_string()]
        );
        assert_eq!(t.fingerprint.len(), 16);
    }

    #[test]
    fn fingerprint_is_deterministic_and_sensitive() {
        let a = topo(UV0, &NAMES);
        let b = topo(UV0, &NAMES);
        assert_eq!(a.fingerprint, b.fingerprint, "同输入必须同指纹");
        assert_eq!(a.compute_fingerprint(), a.fingerprint, "指纹必须可复算");

        // 形态键**不进指纹**：集合随配方投影（只烘焙非零权重的键），若把子集写进指纹，
        // 「男女是否同模子」与「两份配方挑的键是否一样」会被搅成一件事。
        // 顺序正确性改由 compare 的公共子序列判定负责。
        let reordered = topo(UV0, &["shape_b", "shape_a"]);
        assert_eq!(
            a.fingerprint, reordered.fingerprint,
            "形态键换序不应改变拓扑指纹（只影响 compare 的顺序判定）"
        );
        assert!(
            compare(&a, &reordered)
                .iter()
                .any(|i| i.code == "TOPO_MORPH_ORDER"),
            "换序必须由 compare 报 TOPO_MORPH_ORDER"
        );

        let nudged = topo([0.001, 0.0, 1.0, 0.0, 0.0, 1.0], &NAMES);
        assert_ne!(a.fingerprint, nudged.fingerprint, "UV 挪 1e-3 指纹必变");
    }

    #[test]
    fn gender_is_validated_and_normalized() {
        let t = topo(UV0, &NAMES);
        assert!(t.clone().with_gender(Some("robot")).is_err());
        assert_eq!(
            t.clone()
                .with_gender(Some("FEMALE"))
                .unwrap()
                .gender
                .as_deref(),
            Some("female")
        );
        assert_eq!(t.with_gender(None).unwrap().gender, None);
    }

    #[test]
    fn same_model_across_genders_has_no_error() {
        let a = topo(UV0, &NAMES).with_gender(Some("male")).unwrap();
        let b = topo(UV0, &NAMES).with_gender(Some("female")).unwrap();
        let issues = compare(&a, &b);
        assert!(
            issues.iter().all(|i| i.level != Level::Error),
            "男女同拓扑时不应有 error：{issues:?}"
        );
    }

    #[test]
    fn morph_reorder_is_error_not_warning() {
        let a = topo(UV0, &NAMES);
        let b = topo(UV0, &["shape_b", "shape_a"]);
        let issues = compare(&a, &b);
        assert!(
            issues
                .iter()
                .any(|i| i.code == "TOPO_MORPH_ORDER" && i.level == Level::Error),
            "{issues:?}"
        );
    }

    #[test]
    fn morph_set_drift_is_informational() {
        // 集合不同是「配方挑了不同子集」，属正常；不得升级为 Error，否则会误杀合法产物。
        let a = topo(UV0, &NAMES);
        let b = topo(UV0, &["shape_a", "shape_c"]);
        let issues = compare(&a, &b);
        assert!(
            issues
                .iter()
                .any(|i| i.code == "TOPO_MORPH_SUBSET" && i.level == Level::Info),
            "子集差异应报 info：{issues:?}"
        );
        assert!(
            issues.iter().all(|i| i.level != Level::Error),
            "子集差异不该是 error：{issues:?}"
        );
        assert!(!issues.iter().any(|i| i.code == "TOPO_MORPH_ORDER"));

        // 但公共键的顺序漂移必须拦：weights[] 按下标写入，顺序错=表情全错。
        let c = topo(UV0, &["shape_b", "shape_a"]);
        let issues = compare(&a, &c);
        assert!(
            issues
                .iter()
                .any(|i| i.code == "TOPO_MORPH_ORDER" && i.level == Level::Error),
            "公共键换序必须是 error：{issues:?}"
        );
    }

    #[test]
    fn uv_drift_is_error() {
        let a = topo(UV0, &NAMES);
        let b = topo([0.5, 0.0, 1.0, 0.0, 0.0, 1.0], &NAMES);
        let issues = compare(&a, &b);
        assert!(
            issues.iter().any(|i| i.code == "TOPO_UV_LAYOUT"),
            "{issues:?}"
        );
    }

    #[test]
    fn bone_and_vertex_drift_are_errors() {
        let a = topo(UV0, &NAMES);
        let mut b = a.clone();
        b.bone_names = vec!["root".into(), "pelvis".into()];
        b.vertex_count = 4;
        b.meshes[0].vertex_count = 4;
        let issues = compare(&a, &b);
        let codes: Vec<&str> = issues.iter().map(|i| i.code).collect();
        assert!(codes.contains(&"TOPO_BONE_SET"), "{codes:?}");
        assert!(codes.contains(&"TOPO_VERTEX_COUNT"), "{codes:?}");
        assert!(codes.contains(&"TOPO_TOTAL_VERTEX"), "{codes:?}");
    }

    #[test]
    fn serialized_contract_roundtrips_and_validates() {
        let t = topo(UV0, &NAMES).with_gender(Some("female")).unwrap();
        let j = t.to_json();
        let (checks, issues) = validate(&j);
        assert!(checks >= 6, "校验项太少");
        assert!(issues.iter().all(|i| i.level != Level::Error), "{issues:?}");
        let back = Topology::from_json(&j).unwrap();
        assert_eq!(back.fingerprint, t.fingerprint);
        assert_eq!(back.gender.as_deref(), Some("female"));
        assert_eq!(back.meshes.len(), 1);
    }

    #[test]
    fn stale_or_hand_edited_contract_is_caught() {
        let t = topo(UV0, &NAMES);
        let mut j = t.to_json();
        j["vertex_count"] = json!(99);
        let (_, issues) = validate(&j);
        let codes: Vec<&str> = issues.iter().map(|i| i.code).collect();
        assert!(codes.contains(&"TOPO_SUM_MISMATCH"), "{codes:?}");
        assert!(codes.contains(&"TOPO_FINGERPRINT_STALE"), "{codes:?}");

        let mut j2 = t.to_json();
        j2.as_object_mut().unwrap().remove("fingerprint");
        let (_, issues2) = validate(&j2);
        assert!(
            issues2.iter().any(|i| i.code == "TOPO_FINGERPRINT_MISSING"),
            "{issues2:?}"
        );
    }

    #[test]
    fn empty_and_wrong_schema_contracts_are_rejected() {
        let (_, issues) = validate(&json!({"schema": "nh-topology/0", "meshes": []}));
        let codes: Vec<&str> = issues.iter().map(|i| i.code).collect();
        assert!(codes.contains(&"TOPO_SCHEMA"), "{codes:?}");
        assert!(codes.contains(&"TOPO_EMPTY"), "{codes:?}");

        let (_, issues) =
            validate(&json!({"schema": TOPOLOGY_SCHEMA, "gender": "robot", "meshes": []}));
        assert!(issues.iter().any(|i| i.code == "TOPO_GENDER_VALUE"));
    }

    /// 程序化服装这类没有 UV 的 mesh：`uv_sets: []` 是「显式声明没有 UV」，
    /// 不能被 TOPO_MESH_INCOMPLETE 当成漏填拦下来。
    #[test]
    fn validate_accepts_explicit_empty_uv_sets() {
        let mut t = topo(UV0, &["jawOpen"]);
        t.meshes[0].uv_sets.clear();
        let v = t.to_json();
        let (_, issues) = validate(&v);
        let codes: Vec<&str> = issues.iter().map(|i| i.code).collect();
        assert!(
            !codes.contains(&"TOPO_MESH_INCOMPLETE"),
            "显式空 uv_sets 不应被判不完整：{codes:?}"
        );
    }

    /// 往一副已有拓扑上挂一层睫毛（`nh_lash`），模拟 P2 写盘的产物。
    fn with_lash(mut t: Topology, index_hash: &str) -> Topology {
        t.meshes.push(MeshTopology {
            name: crate::lash_write::LASH_MESH_NAME.to_string(),
            vertex_count: 304,
            index_count: 684,
            primitive_count: 1,
            attributes: ["JOINTS_0", "NORMAL", "POSITION", "TEXCOORD_0", "WEIGHTS_0"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            uv_sets: vec![BASE_UV_SET.to_string()],
            uv_hash: "lash-uv".into(),
            detail_uv_hash: String::new(),
            head_uv_hash: String::new(),
            morph_names: Vec::new(),
            index_hash: index_hash.into(),
        });
        t.mesh_count = t.meshes.len();
        t.primitive_count = t.meshes.iter().map(|m| m.primitive_count).sum();
        t.vertex_count = t.meshes.iter().map(|m| m.vertex_count).sum();
        t.index_count = t.meshes.iter().map(|m| m.index_count).sum();
        t.lash_hash = t.compute_lash_hash();
        t.fingerprint = t.compute_fingerprint();
        t
    }

    /// 睫毛是**可选附件层**：同一副模子加不加睫毛都必须是同一个 `fingerprint`，
    /// 否则「男模女模互校」和「旧产物回读」全会被误判成换了模子。
    #[test]
    fn lash_layer_does_not_change_fingerprint() {
        let base = topo(UV0, &NAMES);
        assert!(!base.has_lash());
        assert_eq!(base.lash_hash, "");
        assert_eq!(base.schema(), TOPOLOGY_SCHEMA_COMPAT[0]);

        let lash = with_lash(topo(UV0, &NAMES), "lash-index-a");
        assert!(lash.has_lash());
        assert_eq!(lash.lash_hash, lash.compute_lash_hash());
        assert_ne!(lash.lash_hash, "");

        // 主指纹与 UV 指纹不变，但整模计数确实变了。
        assert_eq!(base.fingerprint, lash.fingerprint, "附件层不该进主指纹");
        assert_eq!(base.base_mesh_count(), 1);
        assert_eq!(lash.base_mesh_count(), 1, "附件层不算 base mesh");
        assert_eq!(lash.base_vertex_count(), base.vertex_count);
        assert_eq!(lash.mesh_count, 2);
        assert_eq!(lash.vertex_count, base.vertex_count + 304);
        // 用了睫毛就得升到 /4（惰性升版：**只有**睫毛层时仍写 /4，不跳到 /5）。
        assert_eq!(lash.schema(), TOPOLOGY_SCHEMA_COMPAT_LASH);
    }

    /// 建模侧加睫毛、引擎侧没加（甚至半边有半边没有）不是错误，只披露；
    /// 但两侧都有却长得不一样，必须告警。
    #[test]
    fn compare_tolerates_lash_presence_but_flags_drift() {
        let bare = topo(UV0, &NAMES);
        let lash = with_lash(topo(UV0, &NAMES), "lash-index-a");

        let issues = compare(&bare, &lash);
        assert!(
            issues.iter().any(|i| i.code == "TOPO_LASH_ONE_SIDE"),
            "{issues:?}"
        );
        assert!(
            issues.iter().all(|i| i.level != Level::Error),
            "单侧附件不得升级为 error：{issues:?}"
        );
        assert!(!issues.iter().any(|i| i.code == "TOPO_TOTAL_VERTEX"));

        let other = with_lash(topo(UV0, &NAMES), "lash-index-b");
        let issues = compare(&lash, &other);
        assert!(
            issues
                .iter()
                .any(|i| i.code == "TOPO_LASH_MISMATCH" && i.level == Level::Warn),
            "{issues:?}"
        );
        // 同样的附件层不能把 mesh 序列长度判成不一致。
        assert!(
            !issues
                .iter()
                .any(|i| i.code == "TOPO_MESH_COUNT" && i.level == Level::Error),
            "{issues:?}"
        );
    }

    /// 契约回读：`lash_hash` 必须落盘、能重算出指纹，旧 `/3` 契约要能识别出来。
    #[test]
    fn contract_roundtrips_lash_and_flags_old_schema() {
        let lash = with_lash(topo(UV0, &NAMES), "lash-index-a");
        let v = lash.to_json();
        assert_eq!(v["schema"], json!(TOPOLOGY_SCHEMA_COMPAT_LASH));
        assert_eq!(v["lash_hash"], json!(lash.lash_hash));
        // 没有眉网格就不该写 brow_hash：键存在与否是「走没走独立眉」的唯一判据。
        assert!(v.get("brow_hash").is_none(), "{v}");

        let (_, issues) = validate(&v);
        assert!(
            issues.iter().all(|i| i.level != Level::Error),
            "合法附件契约不该报错：{issues:?}"
        );
        let back = Topology::from_json(&v).expect("可回读");
        assert_eq!(back.lash_hash, lash.lash_hash);
        assert_eq!(back.fingerprint, lash.fingerprint);

        // 手改成 /3 却还带着 lash_hash：属于版本没跟上。
        let mut stale = v.clone();
        stale["schema"] = json!(TOPOLOGY_SCHEMA_COMPAT_HEAD_UV);
        let (_, issues) = validate(&stale);
        assert!(
            issues.iter().any(|i| i.code == "TOPO_SCHEMA_LASH"),
            "{issues:?}"
        );
    }

    /// 往一副已有拓扑上挂一层独立眉网格（`nh_brow`）。
    fn with_brow(mut t: Topology, index_hash: &str) -> Topology {
        t.meshes.push(MeshTopology {
            name: crate::brow_write::BROW_MESH_NAME.to_string(),
            vertex_count: 944,
            index_count: 2124,
            primitive_count: 1,
            attributes: ["JOINTS_0", "NORMAL", "POSITION", "TEXCOORD_0", "WEIGHTS_0"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            uv_sets: vec![BASE_UV_SET.to_string()],
            uv_hash: "brow-uv".into(),
            detail_uv_hash: String::new(),
            head_uv_hash: String::new(),
            morph_names: Vec::new(),
            index_hash: index_hash.into(),
        });
        t.mesh_count = t.meshes.len();
        t.primitive_count = t.meshes.iter().map(|m| m.primitive_count).sum();
        t.vertex_count = t.meshes.iter().map(|m| m.vertex_count).sum();
        t.index_count = t.meshes.iter().map(|m| m.index_count).sum();
        t.brow_hash = t.compute_brow_hash();
        t.fingerprint = t.compute_fingerprint();
        t
    }

    /// 眉毛与睫毛是**两层独立记账**的附件几何：加眉不改主指纹、也不改睫毛指纹。
    #[test]
    fn brow_layer_is_booked_separately_from_lash() {
        let base = topo(UV0, &NAMES);
        let brow = with_brow(topo(UV0, &NAMES), "brow-index-a");
        assert!(brow.has_brow());
        assert!(!brow.has_lash(), "眉层不能冒充实睫毛层");
        assert_ne!(brow.brow_hash, "");
        assert_eq!(brow.brow_hash, brow.compute_brow_hash());

        // 主指纹不动，基础口径不动（眉毛只是叠上去的几何）。
        assert_eq!(base.fingerprint, brow.fingerprint, "附件层不该进主指纹");
        assert_eq!(brow.base_mesh_count(), 1);
        assert_eq!(brow.base_vertex_count(), base.vertex_count);
        assert_eq!(brow.mesh_count, 2);
        // 眉层存在才升 /5。
        assert_eq!(brow.schema(), TOPOLOGY_SCHEMA);

        // 同时有睫毛与眉毛：两条指纹互不影响。
        let both = with_lash(with_brow(topo(UV0, &NAMES), "brow-index-a"), "lash-index-a");
        assert!(both.has_brow() && both.has_lash());
        assert_eq!(both.brow_hash, brow.brow_hash, "睫毛不该改眉指纹");
        assert_ne!(both.lash_hash, both.brow_hash, "两个域必须产出不同指纹");

        let v = both.to_json();
        assert_eq!(v["schema"], json!(TOPOLOGY_SCHEMA));
        assert_eq!(v["brow_hash"], json!(both.brow_hash));
        let (_, issues) = validate(&v);
        assert!(
            issues.iter().all(|i| i.level != Level::Error),
            "两层附件契约不该报错：{issues:?}"
        );
        let back = Topology::from_json(&v).expect("可回读");
        assert_eq!(back.brow_hash, both.brow_hash);
        assert_eq!(back.fingerprint, both.fingerprint);

        // 写 /4 却带 brow_hash：版本没跟上。
        let mut stale = v.clone();
        stale["schema"] = json!(TOPOLOGY_SCHEMA_COMPAT_LASH);
        let (_, issues) = validate(&stale);
        assert!(
            issues.iter().any(|i| i.code == "TOPO_SCHEMA_BROW"),
            "{issues:?}"
        );
    }

    /// 单侧眉只披露、两侧眉不同才告警；眉漂移不得串成睫毛告警。
    #[test]
    fn compare_treats_brow_as_recipe_difference_but_flags_drift() {
        let bare = topo(UV0, &NAMES);
        let brow = with_brow(topo(UV0, &NAMES), "brow-index-a");
        let issues = compare(&bare, &brow);
        assert!(
            issues.iter().any(|i| i.code == "TOPO_BROW_ONE_SIDE"),
            "{issues:?}"
        );
        assert!(issues.iter().all(|i| i.level != Level::Error), "{issues:?}");
        assert!(
            !issues.iter().any(|i| i.code == "TOPO_LASH_ONE_SIDE"),
            "眉层不该触发睫毛告警：{issues:?}"
        );

        let other = with_brow(topo(UV0, &NAMES), "brow-index-b");
        let issues = compare(&brow, &other);
        assert!(
            issues
                .iter()
                .any(|i| i.code == "TOPO_BROW_MISMATCH" && i.level == Level::Warn),
            "{issues:?}"
        );
        assert!(
            !issues.iter().any(|i| i.code == "TOPO_LASH_MISMATCH"),
            "眉漂移不该报成睫毛漂移：{issues:?}"
        );
    }
}
