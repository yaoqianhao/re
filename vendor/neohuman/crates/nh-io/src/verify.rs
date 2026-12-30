//! GLB 交付前体检：把「UE 能不能导进去、表情会不会错位」变成可量化断言。
//!
//! 为什么需要它：`cargo test` 只能证明代码逻辑对，证明不了「这份 GLB 是合格交付物」。
//! Maya/Blender 改一版资产、美术重导一次，就可能在无人察觉的情况下破坏
//! skin 索引、morph 名表或权重归一性——等到 UE 里才发现，排查成本极高。
//! 这里用纯只读扫描把 8 类硬指标一次跑完，输出机器可读结论 + Markdown 报告。

use crate::glb::GlbFile;
use glam::{Mat4, Vec3};
use nh_core::Result;
use serde_json::Value;

/// 问题级别。`Error` 必须修，`Warn` 建议查，`Info` 仅记录。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warn,
    Info,
}

impl Level {
    pub fn tag(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Issue {
    pub level: Level,
    pub code: &'static str,
    pub detail: String,
}

/// 单个 morph target 的形变统计——判定「表情是否只动脸」的核心依据。
#[derive(Clone, Debug)]
pub struct MorphStat {
    pub name: String,
    pub max_delta: f32,
    /// 位移超过 0.1mm 的顶点数：0 说明这个通道是死的。
    pub moved_verts: usize,
    /// 受影响顶点的质心（模型空间），用来判断形变是否落在头部。
    pub centroid: Vec3,
}

#[derive(Clone, Debug, Default)]
pub struct VerifyReport {
    pub issues: Vec<Issue>,
    pub bone_count: usize,
    pub joint_count: usize,
    pub mesh_count: usize,
    pub primitive_count: usize,
    pub morph_count: usize,
    pub anim_channels: usize,
    pub morph_stats: Vec<MorphStat>,
    /// `head` 节点的世界位置，供「表情是否在脸上」对照。
    pub head_world: Option<Vec3>,
    pub checks: usize,
    /// 因命名空间豁免而跳过「距 head 距离」判定的体型 morph 数。
    pub morph_body_exempt: usize,
    /// 同样豁免的服装 morph 数（`nh_garment_*`，本来就刷在衣服上）。
    pub morph_garment_exempt: usize,
    /// P1-3：参与头部权重分区契约核验的头部附件件数。
    pub head_attachments: usize,
    /// P2：参与软链多链契约核验的软性件数。
    pub soft_chains: usize,
    /// P2：其中实际声明了多链（groups > 1）的件数。
    pub soft_multi_chains: usize,
    /// P3-0：资产里实际存在的 `shape_*` 捏脸形态键数（对照 `nh_face::SHAPE_KEYS`）。
    pub shape_key_present: usize,
    /// P3-0 ②：morph 幅度口径判定结果（`art_asset` / `aligned` / `unaligned`）。
    pub morph_scale: &'static str,
    /// P3-0 ②：绝对毫米阈值在本文件上是否有意义（仅「后对齐口径」或「美术原资产」为真）。
    pub mm_threshold_valid: bool,
}

/// morph 幅度口径（P3-0 ②）：决定绝对毫米阈值能不能用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphScaleBasis {
    /// 美术原资产：自身就是权威口径，直接评阈值。
    ArtAsset,
    /// nh 重烘产物，且带 `extras.nh_morph_calibration` 标记：已对齐到资产量级。
    Aligned,
    /// nh 重烘产物但缺标定标记：毫米数仍是骨投影量纲，阈值不可用（Error）。
    Unaligned,
}

impl MorphScaleBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            MorphScaleBasis::ArtAsset => "art_asset",
            MorphScaleBasis::Aligned => "aligned",
            MorphScaleBasis::Unaligned => "unaligned",
        }
    }
}

/// 判定 morph 幅度口径。
///
/// `nh_baked` = 「检出 `face_*` 骨子树 + 至少一个 ARKit 通道」：这是 nh 改过资产的特征，
/// 美术原资产没有面骨子树，因此不会被误判成需要标定。但「nh 改过」不等于「nh 重烘过幅度」：
/// `emit` 只是把资产自带的 ARKit 通道搬过去，此时幅度仍是美术口径，用
/// `art_authored` 标记声明；只有真正重烘过（`bake` / `export --morphs`）才需要
/// `asset_morph_targets` 标定标记。两者都没有 = 来历不明，按未对齐处理。
pub fn morph_scale_basis(nh_baked: bool, calibration: Option<&Value>) -> MorphScaleBasis {
    if !nh_baked {
        return MorphScaleBasis::ArtAsset;
    }
    let basis = calibration
        .filter(|v| !v.is_null())
        .and_then(|v| v["basis"].as_str());
    match basis {
        Some(crate::glb_write::MORPH_BASIS_ART_AUTHORED) => MorphScaleBasis::ArtAsset,
        Some(crate::glb_write::MORPH_BASIS_ASSET_TARGETS) => MorphScaleBasis::Aligned,
        _ => MorphScaleBasis::Unaligned,
    }
}

/// 体型（body）命名空间的 morph：质心本来就该落在躯干/四肢，不能按「离 head 多远」判。
///
/// 命中规则（按 morph 通道名前缀/类别标记匹配，纯命名空间判定，不看几何距离）：
/// - `nh_body_*`：平台自身体型形态键；
/// - `body_*` / `body.*` / `Body_*`：外部资产沿用的体型命名；
/// - 名字里带独立 `body` 词段（如 `nh_body-xxx`、`morph.body.xxx`）且不在 `face` 命名空间。
fn is_body_shape_morph(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let trimmed = lower.trim_start_matches("nh_");
    if lower.starts_with("nh_body_") {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("body") {
        // `body`、`body_xxx`、`body.xxx`、`body-xxx` 视为体型；`bodyguard` 这类不算
        if rest.is_empty() {
            return true;
        }
        let first = rest.chars().next().unwrap_or(' ');
        if matches!(first, '_' | '.' | '-') {
            return true;
        }
    }
    // 词段里出现 .body. / _body_ 分隔的命名空间（如 face.morph.body.x 之外的 sub.body_xxx）
    for tag in [".body.", "_body_", ".body_", "_body."] {
        if lower.contains(tag) && !lower.contains("face") {
            return true;
        }
    }
    false
}

impl VerifyReport {
    pub fn errors(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.level == Level::Error)
            .count()
    }

    pub fn warns(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.level == Level::Warn)
            .count()
    }

    pub fn ok(&self) -> bool {
        self.errors() == 0
    }

    fn push(&mut self, level: Level, code: &'static str, detail: String) {
        self.issues.push(Issue {
            level,
            code,
            detail,
        });
    }

    /// 交付用 Markdown 报告。
    pub fn to_markdown(&self, source: &str) -> String {
        let mut s = String::new();
        s.push_str("# GLB 交付体检报告\n\n");
        s.push_str(&format!("- 源文件：`{source}`\n"));
        s.push_str(&format!(
            "- 结论：**{}**（{} 项检查 / {} error / {} warn）\n\n",
            if self.ok() {
                "可交付"
            } else {
                "不可交付"
            },
            self.checks,
            self.errors(),
            self.warns()
        ));
        s.push_str("## 结构指标\n\n| 指标 | 值 |\n| --- | --- |\n");
        s.push_str(&format!("| 骨骼节点 | {} |\n", self.bone_count));
        s.push_str(&format!("| Skin joints | {} |\n", self.joint_count));
        s.push_str(&format!(
            "| Mesh / Primitive | {} / {} |\n",
            self.mesh_count, self.primitive_count
        ));
        s.push_str(&format!("| Morph target | {} |\n", self.morph_count));
        s.push_str(&format!("| 动画通道 | {} |\n", self.anim_channels));
        if let Some(h) = self.head_world {
            s.push_str(&format!(
                "| head 世界坐标 | ({:.3}, {:.3}, {:.3}) |\n",
                h.x, h.y, h.z
            ));
        }

        s.push_str("\n## 表情形变分布（morph）\n\n");
        s.push_str(&format!(
            "- 幅度口径：`{}`（绝对毫米阈值{}）\n\n",
            self.morph_scale,
            if self.mm_threshold_valid {
                "在本口径上评估"
            } else {
                "不评估：需先对齐资产同名 target"
            }
        ));
        if self.morph_body_exempt > 0 || self.morph_garment_exempt > 0 {
            s.push_str(&format!(
                "- 通道豁免：体型 {} 条（`nh_body_*` / `body_*`）+ 服装 {} 条（`nh_garment_*`），不参与 MORPH_OFF_FACE 距离判定\n\n",
                self.morph_body_exempt, self.morph_garment_exempt
            ));
        }
        s.push_str(
            "| 通道 | maxΔ(cm) | 位移顶点 | 质心到 head 距离(cm) |\n| --- | --- | --- | --- |\n",
        );
        for st in &self.morph_stats {
            let d = self
                .head_world
                .map(|h| (st.centroid - h).length() * 100.0)
                .unwrap_or(f32::NAN);
            s.push_str(&format!(
                "| {} | {:.3} | {} | {:.2} |\n",
                st.name,
                st.max_delta * 100.0,
                st.moved_verts,
                d
            ));
        }

        s.push_str("\n## 问题清单\n\n");
        if self.issues.is_empty() {
            s.push_str("无。\n");
        } else {
            s.push_str("| 级别 | 代码 | 说明 |\n| --- | --- | --- |\n");
            for i in &self.issues {
                s.push_str(&format!(
                    "| {} | `{}` | {} |\n",
                    i.level.tag(),
                    i.code,
                    i.detail
                ));
            }
        }
        s
    }
}

pub(crate) fn node_local(node: &Value) -> Mat4 {
    if let Some(m) = node["matrix"].as_array() {
        if m.len() == 16 {
            let mut a = [0f32; 16];
            for (i, v) in m.iter().enumerate() {
                a[i] = v.as_f64().unwrap_or(0.0) as f32;
            }
            // glTF 的 matrix 是列主序，直接按列主序填即可
            return Mat4::from_cols_array(&a);
        }
    }
    let t = node["translation"]
        .as_array()
        .map(|a| {
            Vec3::new(
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
            )
        })
        .unwrap_or(Vec3::ZERO);
    let r = node["rotation"]
        .as_array()
        .map(|a| {
            glam::Quat::from_xyzw(
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
                a[3].as_f64().unwrap_or(1.0) as f32,
            )
        })
        .unwrap_or(glam::Quat::IDENTITY);
    let s = node["scale"]
        .as_array()
        .map(|a| {
            Vec3::new(
                a[0].as_f64().unwrap_or(1.0) as f32,
                a[1].as_f64().unwrap_or(1.0) as f32,
                a[2].as_f64().unwrap_or(1.0) as f32,
            )
        })
        .unwrap_or(Vec3::ONE);
    Mat4::from_scale_rotation_translation(s, r.normalize(), t)
}

/// 世界矩阵表：按 nodes 的 children 引用 DFS 累积；未被 scene 引用的节点单独兜底。
pub(crate) fn world_matrices(nodes: &[Value]) -> Vec<Mat4> {
    let mut out = vec![Mat4::IDENTITY; nodes.len()];
    let mut visited = vec![false; nodes.len()];
    // 建父索引
    let mut parent = vec![usize::MAX; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Some(ch) = n["children"].as_array() {
            for c in ch {
                if let Some(ci) = c.as_u64() {
                    if (ci as usize) < nodes.len() {
                        parent[ci as usize] = i;
                    }
                }
            }
        }
    }
    for i in 0..nodes.len() {
        // 沿父链回溯到根，再自根向下累积（避免递归与重复计算）
        if visited[i] {
            continue;
        }
        let mut chain = Vec::new();
        let mut cur = i;
        let mut guard = 0;
        while cur != usize::MAX && guard < nodes.len() + 1 {
            chain.push(cur);
            if visited[cur] {
                break;
            }
            cur = parent[cur];
            guard += 1;
        }
        chain.reverse();
        for &ci in &chain {
            if visited[ci] {
                continue;
            }
            let pl = parent[ci];
            let pm = if pl == usize::MAX {
                Mat4::IDENTITY
            } else {
                out[pl]
            };
            out[ci] = pm * node_local(&nodes[ci]);
            visited[ci] = true;
        }
    }
    out
}

/// 完整体检。只读，不修改输入。
pub fn verify_glb(file: &GlbFile) -> Result<VerifyReport> {
    let mut r = VerifyReport::default();
    let j = &file.json;
    let nodes = file.array("nodes").to_vec();
    r.bone_count = nodes.len();

    // ---------- 1. 容器版本 ----------
    r.checks += 1;
    let ver = j["asset"]["version"].as_str().unwrap_or("");
    if ver != "2.0" {
        r.push(
            Level::Error,
            "GLB_VERSION",
            format!("asset.version = {ver:?}，非 2.0"),
        );
    }

    // ---------- 2. skin / joints / IBM ----------
    let skins = file.array("skins").to_vec();
    r.checks += 1;
    if skins.is_empty() {
        r.push(
            Level::Warn,
            "NO_SKIN",
            "无 skin，UE 导入后无法作为 SkeletalMesh".into(),
        );
    }
    for (si, sk) in skins.iter().enumerate() {
        let joints = sk["joints"].as_array().cloned().unwrap_or_default();
        r.joint_count = joints.len();
        r.checks += 1;
        for (ii, jn) in joints.iter().enumerate() {
            let idx = jn.as_u64().unwrap_or(u64::MAX) as usize;
            if idx >= nodes.len() {
                r.push(
                    Level::Error,
                    "JOINT_RANGE",
                    format!(
                        "skin[{si}].joints[{ii}] = {idx} 超出 nodes 范围 {}",
                        nodes.len()
                    ),
                );
            }
        }
        // IBM 必须与 joints 等长，否则 UE 里蒙皮会整体错位
        if let Some(ibm) = sk["inverseBindMatrices"].as_u64() {
            r.checks += 1;
            let (comps, data) = file.accessor_f32(ibm as usize)?;
            if comps != 16 {
                r.push(
                    Level::Error,
                    "IBM_TYPE",
                    format!("IBM accessor 分量为 {comps}，应为 16"),
                );
            }
            if data.len() / 16 != joints.len() {
                r.push(
                    Level::Error,
                    "IBM_COUNT",
                    format!("IBM 条数 {} != joints {}", data.len() / 16, joints.len()),
                );
            }
        } else {
            r.push(
                Level::Error,
                "IBM_MISSING",
                format!("skin[{si}] 缺 inverseBindMatrices"),
            );
        }
    }

    // ---------- 3. 顶点蒙皮属性 ----------
    let meshes = file.array("meshes").to_vec();
    r.mesh_count = meshes.len();
    // mesh → skin 映射（优先取挂载节点声明的 skin），用于把 joint 索引校验
    // 卡在「该 mesh 实际引用的那条 skin」的 joints 长度上，而不是旁路取全局值。
    let mut skin_of_mesh: Vec<Option<usize>> = vec![None; meshes.len()];
    for n in nodes.iter() {
        let (Some(mi), Some(si)) = (n["mesh"].as_u64(), n["skin"].as_u64()) else {
            continue;
        };
        if let Some(slot) = skin_of_mesh.get_mut(mi as usize) {
            if slot.is_none() {
                *slot = Some(si as usize);
            }
        }
    }
    let accessors = file.array("accessors").to_vec();
    // 通道名 → (位移顶点数, 最大位移, 位移质心累加)：跨 mesh 同名通道要合并后再判
    let mut chan: std::collections::BTreeMap<String, (usize, f32, Vec3)> = Default::default();
    for (mi, m) in meshes.iter().enumerate() {
        let prims = m["primitives"].as_array().cloned().unwrap_or_default();
        for (pi, p) in prims.iter().enumerate() {
            r.primitive_count += 1;
            if let Some(ja) = p["attributes"]["JOINTS_0"].as_u64() {
                // 门禁 1：JOINTS_0 组件类型只能是 5121 / 5123（glTF 2.0 §3.7.2.1）
                r.checks += 1;
                let ct = accessors
                    .get(ja as usize)
                    .and_then(|a| a["componentType"].as_u64())
                    .unwrap_or(0);
                if !matches!(ct, 5121 | 5123) {
                    r.push(
                        Level::Error,
                        "JOINTS_COMPONENT_TYPE",
                        format!(
                            "mesh[{mi}].prim[{pi}] JOINTS_0 组件类型 {ct} 违规：glTF 2.0 只允许 5121(UNSIGNED_BYTE) 或 5123(UNSIGNED_SHORT)"
                        ),
                    );
                }
                // 门禁 2：joint 索引必须小于该 skin 的 joints 长度
                r.checks += 1;
                let (_, jd) = file.accessor_u32(ja as usize)?;
                let limit = skin_of_mesh
                    .get(mi)
                    .copied()
                    .flatten()
                    .and_then(|s| skins.get(s))
                    .map(|sk| sk["joints"].as_array().map(|a| a.len()).unwrap_or(0))
                    .unwrap_or(r.joint_count)
                    .max(1);
                let bad = jd.iter().filter(|v| **v as usize >= limit).count();
                if bad > 0 {
                    let worst = jd.iter().copied().max().unwrap_or(0);
                    r.push(
                        Level::Error,
                        "JOINT_INDEX_OVERFLOW",
                        format!(
                            "mesh[{mi}].prim[{pi}] 有 {bad} 个顶点引用了越界 joint（最大索引 {worst}，joints 长度 {limit}）"
                        ),
                    );
                }
            }
            // 门禁 3：WEIGHTS_0 每顶点权重和与 1 的偏差 ≤ 1e-4
            if let Some(wa) = p["attributes"]["WEIGHTS_0"].as_u64() {
                r.checks += 1;
                let (comps, wd) = file.accessor_f32(wa as usize)?;
                if comps != 4 {
                    r.push(
                        Level::Error,
                        "WEIGHTS_TYPE",
                        format!("mesh[{mi}].prim[{pi}] WEIGHTS_0 分量为 {comps}，应为 VEC4"),
                    );
                } else {
                    // 容差按编码步长放宽：u8 归一化权重的量化误差上限就是 1/255，
                    // 拿 1e-4 去卡等于给所有 UE 导出的 u8 权重判死刑。
                    let quantum = file.accessor_quantum(wa as usize)?;
                    let tol = (quantum * 1.05).max(1e-4);
                    let mut bad = 0usize;
                    let mut worst = 0f32;
                    for ch in wd.as_chunks::<4>().0 {
                        let sum: f32 = ch.iter().sum();
                        let dev = (sum - 1.0).abs();
                        worst = worst.max(dev);
                        if dev > tol {
                            bad += 1;
                        }
                    }
                    if bad > 0 {
                        r.push(
                            Level::Error,
                            "WEIGHT_NOT_NORMALIZED",
                            format!(
                                "mesh[{mi}].prim[{pi}] 有 {bad} 个顶点权重和与 1 偏差超过 {tol:.6}（最大偏差 {worst:.6}，编码步长 {quantum:.6}）"
                            ),
                        );
                    }
                }
            }
        }
    }

    // ---------- 4. morph 名表 / 权重 / 增量分布 ----------
    let head_world = nodes
        .iter()
        .position(|n| n["name"].as_str() == Some("head"))
        .map(|i| {
            let w = world_matrices(&nodes);
            w[i].w_axis.truncate()
        });
    r.head_world = head_world;

    for (mi, m) in meshes.iter().enumerate() {
        let prims = m["primitives"].as_array().cloned().unwrap_or_default();
        let any_targets = prims.iter().any(|p| p["targets"].is_array());
        if !any_targets {
            continue;
        }
        // targetNames 是 UE 按通道名驱动的唯一依据
        r.checks += 1;
        let names: Vec<String> = m["extras"]["targetNames"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|v| v.as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default();
        if names.is_empty() {
            r.push(
                Level::Error,
                "MORPH_NAMES_MISSING",
                format!("mesh[{mi}] 有 morph target 但缺 extras.targetNames，UE 里会退化成 MorphTarget_0..N"),
            );
        }
        let wlen = m["weights"].as_array().map(|a| a.len()).unwrap_or(0);
        if wlen != names.len() {
            r.push(
                Level::Warn,
                "MORPH_WEIGHT_COUNT",
                format!(
                    "mesh[{mi}] weights 数 {wlen} 与 targetNames 数 {} 不一致",
                    names.len()
                ),
            );
        }

        // 同一通道会分布在多个 primitive 上（身体/眼睛/牙齿分 prim），
        // 「死通道」必须按整个 mesh 聚合后判断，否则会把只动在另一半 prim 的通道误判成死。
        let n_names = names.len();
        let mut acc_moved = vec![0usize; n_names];
        let mut acc_max = vec![0f32; n_names];
        let mut acc_pos = vec![Vec3::ZERO; n_names];

        for (pi, p) in prims.iter().enumerate() {
            let tg = p["targets"].as_array().cloned().unwrap_or_default();
            if tg.len() != names.len() && !names.is_empty() {
                r.push(
                    Level::Error,
                    "MORPH_TARGET_COUNT",
                    format!(
                        "mesh[{mi}].prim[{pi}] targets 数 {} != targetNames 数 {}",
                        tg.len(),
                        names.len()
                    ),
                );
            }
            let Some(base_acc) = p["attributes"]["POSITION"].as_u64() else {
                continue;
            };
            let (_, base) = file.accessor_f32(base_acc as usize)?;
            let vcount = base.len() / 3;
            for (ti, t) in tg.iter().enumerate() {
                if ti >= n_names {
                    break;
                }
                let Some(dacc) = t["POSITION"].as_u64() else {
                    continue;
                };
                let (_, deltas) = file.accessor_f32(dacc as usize)?;
                for v in 0..vcount.min(deltas.len() / 3) {
                    let d = Vec3::new(deltas[v * 3], deltas[v * 3 + 1], deltas[v * 3 + 2]);
                    let l = d.length();
                    if l > acc_max[ti] {
                        acc_max[ti] = l;
                    }
                    if l > 1e-4 {
                        acc_moved[ti] += 1;
                        acc_pos[ti] += Vec3::new(base[v * 3], base[v * 3 + 1], base[v * 3 + 2]) + d;
                    }
                }
            }
        }

        r.morph_count += n_names;
        for ti in 0..n_names {
            let name = names[ti].clone();
            let moved = acc_moved[ti];
            let centroid = if moved > 0 {
                acc_pos[ti] / moved as f32
            } else {
                Vec3::ZERO
            };
            r.morph_stats.push(MorphStat {
                name: name.clone(),
                max_delta: acc_max[ti],
                moved_verts: moved,
                centroid,
            });
            // 同名通道会跨 mesh 重复出现（身体的 `nh_body_*` 跟着服装 mesh 一起挂），
            // 单看服装那一路几乎零位移，直接判死会把活通道误杀成「不可交付」。
            let e = chan.entry(name).or_insert((0usize, 0f32, Vec3::ZERO));
            e.0 += moved;
            e.1 = e.1.max(acc_max[ti]);
            e.2 += acc_pos[ti];
        }
    }

    // 判定统一放到全部 mesh 收完之后：按通道名只判一次，口径看全模型而不是某个 mesh。
    let mut chans: Vec<(String, (usize, f32, Vec3))> = chan.into_iter().collect();
    chans.sort_by(|a, b| a.0.cmp(&b.0));

    // ---------- 3.8 morph 幅度口径（P3-0 ②）----------
    // 绝对毫米阈值只有在「与资产同口径」时才有意义：美术原资产的 morph 就是权威口径，
    // 直接评；nh 重烘产物必须先在出口走 `nh_face::calibrate_baked_amplitudes`
    //（先按资产同名 target 对齐 → 再只对无参照通道做可见性下限）并把标定结果写进
    // 根 `extras.nh_morph_calibration`。缺标记说明毫米数还是骨投影量纲
    //（同通道 15.68mm vs 资产 5.48mm），此时阈值一律不评，直接报错。
    let arkit_channels = chans
        .iter()
        .filter(|(n, _)| nh_face::FaceChannel::from_name(n).is_some())
        .count();
    let nh_baked = arkit_channels > 0
        && nodes.iter().any(|n| {
            n["name"]
                .as_str()
                .map(|s| s.starts_with("face_"))
                .unwrap_or(false)
        });
    let calibration = crate::glb_write::read_morph_calibration(file);
    let basis = morph_scale_basis(nh_baked, calibration.as_ref());
    r.morph_scale = basis.as_str();
    r.mm_threshold_valid = basis != MorphScaleBasis::Unaligned;
    match basis {
        MorphScaleBasis::Unaligned => {
            r.checks += 1;
            r.push(
                Level::Error,
                "MORPH_SCALE_UNALIGNED",
                format!(
                    "检出 {} 个 ARKit 通道 + `face_*` 骨子树，但根 extras 无 `nh_morph_calibration` 标记：\
                     无法确认毫米幅度是美术口径还是骨投影量纲（重烘产物须写 `asset_morph_targets`、\
                     原样搬运须写 `art_authored`），MORPH_TOO_WEAK / MORPH_OVERDRIVE 不评估",
                    arkit_channels
                ),
            );
        }
        MorphScaleBasis::Aligned => {
            r.checks += 1;
            let align = calibration
                .as_ref()
                .map(|c| c["aligned"].as_u64().unwrap_or(0))
                .unwrap_or(0);
            let channels = calibration
                .as_ref()
                .map(|c| c["channels"].as_u64().unwrap_or(0))
                .unwrap_or(0);
            let floored = calibration
                .as_ref()
                .map(|c| c["floored"].as_u64().unwrap_or(0))
                .unwrap_or(0);
            r.push(
                Level::Info,
                "MORPH_SCALE_ALIGNED",
                format!(
                    "morph 幅度已按资产同名 target 对齐（{align} / {channels} 通道被标定，{floored} 通道走可见性下限），\
                     绝对毫米阈值在本口径上评估"
                ),
            );
        }
        MorphScaleBasis::ArtAsset => {
            // 只有「nh 改过但幅度原样搬自资产」的产物带 art_authored 标记，纯美术件没这条可报
            if calibration
                .as_ref()
                .and_then(|c| c["basis"].as_str())
                .is_some_and(|b| b == crate::glb_write::MORPH_BASIS_ART_AUTHORED)
            {
                r.checks += 1;
                r.push(
                    Level::Info,
                    "MORPH_SCALE_ART",
                    format!(
                        "morph 幅度原样来自美术资产（{arkit_channels} 个 ARKit 通道未经重烘标定），\
                         绝对毫米阈值按美术口径评估"
                    ),
                );
            }
        }
    }
    let mm_ok = r.mm_threshold_valid;

    // ---------- 3.9 捏脸形态键覆盖（P3-0 ③）----------
    // 门控分两层，避免误杀不该被要求建 key 的资产：
    // - 出现任一 `shape_*` 通道 = 这份资产已经在用捏脸键体系，缺键就是硬缺陷（Error）；
    // - 只有 ARKit、一个 `shape_*` 都没有 = 纯表情资产（外部游戏角色脸动捕），本就不该被
    //   要求建 20 把捏脸 key，只记 Info 说明跳过；
    // - 两者都没有 = 纯身体/服装件，直接跳过。
    let has_shape_key = chans.iter().any(|(n, _)| n.starts_with("shape_"));
    let has_arkit = chans
        .iter()
        .any(|(n, _)| nh_face::FaceChannel::from_name(n).is_some());
    if has_shape_key {
        r.shape_key_present = chans
            .iter()
            .filter(|(n, _)| n.starts_with("shape_"))
            .count();
        // 形态键库（`nh-face-library/1`）只有在资产真的带了库命名空间的键时才纳入要求：
        // 普通 `nh export --morphs` 只建 legacy 20 条，不该被 120 条库键判缺；
        // 一旦带了 `shape_global_/peri_/feat_/part_` 任一条，就必须齐「legacy + 该资产声明要的库键」。
        //
        // 「声明要的」优先读 `extras.neohuman.face_morph_library.weights`：工作台导出的是
        // **只带激活键**的产物（不是全库），拿 120 条当分母会把一份正确的瘦身产物判成
        // 缺 119 条。没有该段（`nh export --morph-lib` 的全库导出）才退回「全库都要」。
        let declared_library: Option<Vec<String>> =
            crate::extras::get(&file.json, "face_morph_library")
                .and_then(|block| block.get("weights"))
                .and_then(|weights| weights.as_array())
                .map(|weights| {
                    weights
                        .iter()
                        .filter_map(|item| item.get("name").and_then(|name| name.as_str()))
                        .filter(|name| nh_face::morph(name).is_some())
                        .map(str::to_string)
                        .collect()
                });
        let lib_present = chans.iter().any(|(n, _)| nh_face::morph(n).is_some());
        // 工作台导出的瘦身产物只有「激活的库键」+ 骨骼 rest 烘焙，本来就不含 legacy 20 条
        // （捏脸页是骨驱动）。所以当 `face_morph_library` 声明了要哪些库键时，legacy 20
        // 只在产物**已经带了**任一 legacy 键时才要求全齐 —— 不能拿一个它从没声明过的
        // 通道去判它缺。
        let declares_library = declared_library.is_some();
        let has_legacy = chans
            .iter()
            .any(|(n, _)| nh_face::SHAPE_KEYS.contains(&n.as_str()));
        let mut required: Vec<&str> = Vec::new();
        if !declares_library || has_legacy {
            required.extend(nh_face::SHAPE_KEYS);
        }
        let mut required_storage: Vec<String> = Vec::new();
        if lib_present {
            if let Some(declared) = &declared_library {
                required_storage = declared.clone();
            } else {
                required_storage = nh_face::all_morphs()
                    .filter(|m| nh_face::bakeable(m))
                    .map(|m| m.id.to_string())
                    .collect();
            }
            required.extend(required_storage.iter().map(String::as_str));
        }
        let missing: Vec<&str> = required
            .iter()
            .copied()
            .filter(|k| !chans.iter().any(|(n, _)| n == k))
            .collect();
        // 资产没有某个部件网格（mote3 没有舌头）时，该部件的库键本来就不该存在：
        // 把它们算成「缺键」会让一份正确产物永远不可交付。按节点名判断部件在不在，
        // 只在**有该网格却缺键**时才报错。
        let node_names: Vec<String> = file.json["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            // 只认挂了 mesh 的节点：骨架里的 `face_tongue_01/02` 也叫 tongue，
            // 但它们只是骨、不代表资产有舌头几何（否则「缺舌键」会被误判成存在）。
            .filter(|node| node.get("mesh").and_then(|mesh| mesh.as_u64()).is_some())
            .filter_map(|node| node["name"].as_str())
            .map(|name| name.to_lowercase())
            .collect();
        let part_present = |part: &str| -> bool {
            node_names.iter().any(|name| match part {
                "teeth" => {
                    name.contains("yachi") || name.contains("teeth") || name.contains("tooth")
                }
                "eyeball" => {
                    name.contains("eye") && !name.contains("lash") && !name.contains("brow")
                }
                "tongue" => name.contains("tongue") || name.contains("she"),
                _ => false,
            })
        };
        let (absent_parts, hard_missing): (Vec<&str>, Vec<&str>) =
            missing.iter().copied().partition(|key| {
                nh_face::morph(key)
                    .map(|def| {
                        def.target != nh_face::PartTarget::Body && !part_present(def.target.key())
                    })
                    .unwrap_or(false)
            });
        r.checks += 1;
        if hard_missing.is_empty() {
            let covered = required.len() - absent_parts.len();
            r.push(
                Level::Info,
                "SHAPE_KEY_COVERAGE",
                format!(
                    "捏脸形态键 {}/{} 全覆盖（滑杆全部有 morph 落点）",
                    r.shape_key_present, covered
                ),
            );
            if !absent_parts.is_empty() {
                let mut counts: std::collections::BTreeMap<&str, usize> =
                    std::collections::BTreeMap::new();
                for key in &absent_parts {
                    if let Some(def) = nh_face::morph(key) {
                        *counts.entry(def.target.key()).or_insert(0) += 1;
                    }
                }
                let detail: Vec<String> = counts
                    .iter()
                    .map(|(part, n)| format!("{part} {n} 条"))
                    .collect();
                r.push(
                    Level::Info,
                    "SHAPE_KEY_PART_SKIPPED",
                    format!(
                        "{} 条部件键因本资产无对应网格跳过（{}）",
                        absent_parts.len(),
                        detail.join(" / ")
                    ),
                );
            }
        } else {
            r.push(
                Level::Error,
                "SHAPE_KEY_MISSING",
                format!(
                    "资产缺 {} 个捏脸形态键：{}（对应滑杆推到底模型不动；需按 dist/shape-keys-required.md 补 key 后重导）",
                    hard_missing.len(),
                    hard_missing.join(" / ")
                ),
            );
        }
    } else if has_arkit {
        r.push(
            Level::Info,
            "SHAPE_KEYS_ABSENT",
            format!(
                "资产未启用捏脸键体系（无任何 shape_* 通道），跳过 {} 个捏脸形态键覆盖核验",
                nh_face::SHAPE_KEYS.len()
            ),
        );
    }
    for (name, (moved, max_delta, pos_sum)) in chans {
        r.checks += 1;
        let centroid = if moved > 0 {
            pos_sum / moved as f32
        } else {
            Vec3::ZERO
        };
        if moved == 0 {
            r.push(
                Level::Error,
                "MORPH_EMPTY",
                format!("通道 {name} 无任何顶点位移（死通道）"),
            );
            continue;
        }
        // 服装治理层（`nh_garment_*`）不是表情通道：外扩 / 贴合 / 重塑的位移量级
        // 天生就横跨 2mm…40cm（贴合把远处衣摆拉回体表），按表情阈值判会必然误报。
        // 它们仍参与 MORPH_EMPTY / 质心豁免统计，只是不套「表情过冲 / 太弱」两条阈值。
        let garment_layer = name.starts_with("nh_garment_");
        // 绝对毫米阈值只对「后对齐口径」或美术原资产生效（见 3.8），
        // 未对齐的骨投影量纲一律不评，避免用错口径误报/漏报。
        if mm_ok && !garment_layer && max_delta > 0.15 {
            r.push(
                Level::Warn,
                "MORPH_OVERDRIVE",
                format!(
                    "通道 {name} 最大位移 {:.1}cm，疑似表情过冲",
                    max_delta * 100.0
                ),
            );
        }
        // 「太弱」同样不可交付：UE 里根本看不出表情
        if mm_ok && !garment_layer && max_delta < 0.002 {
            r.push(
                Level::Warn,
                "MORPH_TOO_WEAK",
                format!(
                    "通道 {name} 最大位移仅 {:.2}mm，UE 里几乎不可见",
                    max_delta * 1000.0
                ),
            );
        }
        if let Some(h) = head_world {
            // 命名空间豁免：体型 morph 的形变本来就该在躯干/四肢上，
            // 按「质心离 head 多远」判会把所有体型通道误报成刷到躯干。
            if is_body_shape_morph(&name) {
                r.morph_body_exempt += 1;
            } else if name.starts_with("nh_garment_") {
                // 服装外扩层本来就刷在衣服上，离 head 181cm 是设计意图，不是刷错
                r.morph_garment_exempt += 1;
            } else {
                let dist = (centroid - h).length();
                if dist > 0.30 {
                    r.push(
                        Level::Warn,
                        "MORPH_OFF_FACE",
                        format!(
                            "通道 {name} 形变质心距 head {:.1}cm，可能刷到了躯干",
                            dist * 100.0
                        ),
                    );
                }
            }
        }
    }

    // ---------- 5. 动画通道引用 ----------
    for (ai, a) in file.array("animations").iter().enumerate() {
        let chs = a["channels"].as_array().cloned().unwrap_or_default();
        r.anim_channels += chs.len();
        r.checks += 1;
        for (ci, c) in chs.iter().enumerate() {
            let n = c["target"]["node"].as_u64().unwrap_or(u64::MAX) as usize;
            if n >= nodes.len() {
                r.push(
                    Level::Error,
                    "ANIM_NODE_RANGE",
                    format!("animations[{ai}].channels[{ci}] 指向不存在的 node {n}"),
                );
            }
        }
    }

    // ---------- 6. 面骨父链：face_* 必须挂在 head 下 ----------
    let face_nodes: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| {
            n["name"]
                .as_str()
                .map(|s| s.starts_with("face_"))
                .unwrap_or(false)
        })
        .map(|(i, _)| i)
        .collect();
    if !face_nodes.is_empty() {
        r.checks += 1;
        let mut parent = vec![usize::MAX; nodes.len()];
        for (i, n) in nodes.iter().enumerate() {
            if let Some(ch) = n["children"].as_array() {
                for c in ch {
                    if let Some(ci) = c.as_u64() {
                        if (ci as usize) < nodes.len() {
                            parent[ci as usize] = i;
                        }
                    }
                }
            }
        }
        let mut orphan = 0usize;
        for &fi in &face_nodes {
            let mut cur = fi;
            let mut ok = false;
            for _ in 0..16 {
                let p = parent[cur];
                if p == usize::MAX {
                    break;
                }
                if nodes[p]["name"].as_str() == Some("head") {
                    ok = true;
                    break;
                }
                cur = p;
            }
            if !ok {
                orphan += 1;
            }
        }
        if orphan > 0 {
            r.push(
                Level::Error,
                "FACE_BONE_ORPHAN",
                format!(
                    "{orphan}/{} 根 face_* 骨未挂在 head 下，头部运动时表情会脱节",
                    face_nodes.len()
                ),
            );
        } else {
            r.push(
                Level::Info,
                "FACE_BONE_PARENT",
                format!("{} 根 face_* 骨均挂在 head 下", face_nodes.len()),
            );
        }
    }

    // ---------- 7. 体型通道守卫（P0 硬原则：体型只走根外部缩放 + rest 烘焙 morph） ----------
    // 为什么体检要管这件事：体型只要往骨骼 TRS 写一个字节，UE 播放任何带动画 track
    // 的动作包都会把它覆写回原值（身高腿长被抹平），而且父骨非均匀缩放 + 子骨旋转会
    // 产生剪切失真。这类缺陷在编辑器里看不出来，到引擎里播动作才暴露，必须在交付前拦死。
    r.checks += 1;
    match crate::extras::get(j, "body_shape") {
        Some(bs) => {
            let bones = bs["bones"].as_array().map(Vec::len).unwrap_or(0);
            let writes = bs["bone_writes"].as_u64().unwrap_or(bones as u64);
            if bones > 0 || writes > 0 {
                let names = bs["bones"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str())
                            .take(8)
                            .collect::<Vec<_>>()
                            .join("、")
                    })
                    .unwrap_or_default();
                r.push(
                    Level::Error,
                    "BODY_BONE_WRITES",
                    format!(
                        "体型写了 {writes} 根骨骼的 TRS（{names}）；P0 原则要求体型只走根外部缩放 + rest 烘焙 morph，\
                         写骨骼会被动画 track 覆写并产生剪切失真"
                    ),
                );
            }

            let mut bad_ns = Vec::new();
            for m in bs["morphs"].as_array().into_iter().flatten() {
                let Some(n) = m["name"].as_str() else {
                    continue;
                };
                if !n.starts_with("nh_body_") {
                    bad_ns.push(n.to_string());
                }
            }
            if !bad_ns.is_empty() {
                r.push(
                    Level::Error,
                    "BODY_MORPH_NAMESPACE",
                    format!(
                        "体型 morph 未用 nh_body_ 前缀：{}（会与 ARKit 52 表情通道及 shape_* 捏脸通道撞名）",
                        bad_ns.join("、")
                    ),
                );
            }

            if let Some(root) = bs.get("root_scale") {
                let applied_by = root["applied_by"].as_str().unwrap_or("runtime");
                if applied_by != "runtime" {
                    r.push(
                        Level::Error,
                        "BODY_ROOT_APPLIED_IN_ASSET",
                        format!(
                            "root_scale.applied_by={applied_by}：身高缩放必须由宿主运行时施加，资产内写死会被动画 scale 轨道覆写"
                        ),
                    );
                }
                // root_scale 为 null = 这条资产没动身高（恒等），不是错误；
                // 一旦写了对象，factor 就必须是能用的数。
                match root["factor"].as_f64() {
                    Some(factor) => {
                        if !(0.3..=3.0).contains(&factor) {
                            r.push(
                                Level::Error,
                                "BODY_ROOT_SCALE_RANGE",
                                format!(
                                    "root_scale.factor={factor:.4} 超出 0.3..3.0，身高换算异常"
                                ),
                            );
                        }
                    }
                    None if root.is_null() => r.push(
                        Level::Info,
                        "BODY_ROOT_IDENTITY",
                        "未调整身高，根缩放为恒等（不产生 root_scale）".into(),
                    ),
                    None => r.push(
                        Level::Error,
                        "BODY_ROOT_SCALE_MISSING",
                        "root_scale 缺少 factor，宿主无法计算身高缩放".into(),
                    ),
                }
                // 资产内根节点不得带非 1 scale：一旦有，实时播放会把体型和动画缩放叠乘两次。
                for nd in nodes.iter() {
                    let nm = nd["name"].as_str().unwrap_or("");
                    if !matches!(nm, "root" | "Root" | "armature" | "Armature") {
                        continue;
                    }
                    if let Some(s) = nd["scale"].as_array() {
                        let unit = s
                            .iter()
                            .all(|v| (v.as_f64().unwrap_or(1.0) - 1.0).abs() < 1e-6);
                        if !unit {
                            r.push(
                                Level::Error,
                                "BODY_ROOT_SCALE_IN_ASSET",
                                format!("资产根节点 `{nm}` 自带非 1 scale，会与运行时身高缩放叠乘"),
                            );
                        }
                    }
                }
            }
            // 碰撞体必须跟着体型重建（M1.6）。身高走根缩放、围度走形态键之后，
            // 骨架 bbox 已经不代表最终造型，胶囊不自洽就会出现「胖的卡门框、瘦的撞空气」。
            let shaped = bs["morphs"]
                .as_array()
                .map(|v| !v.is_empty())
                .unwrap_or(false)
                || bs["root_scale"]["factor"]
                    .as_f64()
                    .map(|f| (f - 1.0).abs() > 1e-6)
                    .unwrap_or(false);
            let collision = bs
                .get("collision")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            if collision.is_null() {
                if shaped {
                    r.push(
                        Level::Warn,
                        "BODY_COLLISION_MISSING",
                        "体型已改动但没有 collision：宿主会退回骨架 bbox 生成胶囊，物理与视觉对不上"
                            .into(),
                    );
                }
            } else {
                let h = collision["height_m"].as_f64().unwrap_or(0.0);
                let rad = collision["radius_m"].as_f64().unwrap_or(0.0);
                let half = collision["half_height_m"].as_f64().unwrap_or(-1.0);
                if h <= 0.0 || rad <= 0.0 {
                    r.push(
                        Level::Error,
                        "BODY_COLLISION_DEGENERATE",
                        format!("碰撞胶囊尺寸非法：height={h:.3} radius={rad:.3}"),
                    );
                }
                if rad > 0.5 * h + 1e-6 {
                    r.push(
                        Level::Error,
                        "BODY_COLLISION_DEGENERATE",
                        format!("胶囊半径 {rad:.3} 超过半高 {:.3}，几何上不成立", 0.5 * h),
                    );
                }
                if (half - (0.5 * h - rad)).abs() > 1e-3 {
                    r.push(
                        Level::Error,
                        "BODY_COLLISION_INCONSISTENT",
                        format!(
                            "half_height_m={half:.4} 与 (height/2 - radius)={:.4} 不符",
                            0.5 * h - rad
                        ),
                    );
                }
                // 高度须与身高通道一致；底座须踩在脚底上
                if let Some(t) = bs["root_scale"]["target_height_m"].as_f64() {
                    if (h - t).abs() > (0.02 * t).max(0.02) {
                        r.push(
                            Level::Error,
                            "BODY_COLLISION_HEIGHT_MISMATCH",
                            format!("胶囊高 {h:.3}m 与目标身高 {t:.3}m 不一致"),
                        );
                    }
                }
                if let (Some(b), Some(f)) = (
                    collision["base_y_m"].as_f64(),
                    bs["field_frame"]["foot_y"].as_f64(),
                ) {
                    if (b - f).abs() > 2e-3 {
                        r.push(
                            Level::Error,
                            "BODY_COLLISION_FLOATING",
                            format!("胶囊底座 y={b:.4} 未落在脚底 y={f:.4}"),
                        );
                    }
                }
            }
            if writes == 0 {
                r.push(
                    Level::Info,
                    "BODY_CHANNEL_OK",
                    format!(
                        "体型走双通道：根外部缩放（factor {:.4}，宿主运行时施加）+ {} 条 nh_body_* morph，骨骼 TRS 零写入",
                        bs["root_scale"]["factor"].as_f64().unwrap_or(1.0),
                        bs["morphs"].as_array().map(Vec::len).unwrap_or(0)
                    ),
                );
            }
        }
        None => r.push(
            Level::Info,
            "BODY_SHAPE_ABSENT",
            "未声明 body_shape 段（该资产未做体型落地），跳过体型通道守卫".into(),
        ),
    }

    // ---------- 8. 参数声明表：id 全局唯一 + 区间自洽 ----------
    // 只在资产确实声明了 `extras.neohuman.parameters` 时执行：nh-asset/2 及更早的
    // 老资产没有该段，不能因此判不合格（向后兼容），但一旦声明就必须自洽。
    r.checks += 1;
    match crate::extras::get(j, "parameters") {
        Some(decl) => {
            let (checks, issues) = crate::params::validate(decl);
            r.checks += checks;
            let n = decl["items"].as_array().map(Vec::len).unwrap_or(0);
            for i in issues {
                r.push(i.level, i.code, i.detail);
            }
            let ok = r
                .issues
                .iter()
                .all(|i| !i.code.starts_with("PARAM_DECL") || i.level != Level::Error);
            if ok {
                r.push(
                    Level::Info,
                    "PARAM_DECL_OK",
                    format!("参数声明表 {n} 项，id 全局唯一、区间与通道自洽"),
                );
            }
        }
        None => r.push(
            Level::Info,
            "PARAM_DECL_ABSENT",
            "未声明 parameters 段（nh-asset/2 及更早资产），跳过参数声明表校验".into(),
        ),
    }

    // ---------- 9. 拓扑契约：自洽 + 与资产实际拓扑互校 ----------
    // 两件事分开做：①契约自身写得对不对（自洽）；②契约与 GLB 里真实的顶点/索引/UV/骨
    // 是否一致。第②件更关键——下游（脸码、妆容、动画重定向）把契约当验收依据，
    // 一份抄错或过期的契约比不写契约危险得多。
    r.checks += 1;
    match crate::topology::from_extras(file) {
        Some(decl) => {
            let (checks, issues) = crate::topology::validate(&decl);
            r.checks += checks;
            for i in issues {
                r.push(i.level, i.code, i.detail);
            }
            r.checks += 1;
            let declared = crate::topology::Topology::from_json(&decl);
            let actual = crate::topology::Topology::extract(file);
            match (declared, actual) {
                (Ok(d), Ok(a)) => {
                    for i in crate::topology::compare(&d, &a) {
                        r.push(i.level, i.code, i.detail);
                    }
                    // 只在「本段没有任何 TOPO 错误」时才报 OK：指纹相等不能单独作数，
                    // 伪造 vertex_count 的资产指纹字段仍可能与实测一致，而明细已不自洽。
                    let topo_err = r
                        .issues
                        .iter()
                        .any(|i| i.level == Level::Error && i.code.starts_with("TOPO"));
                    if d.fingerprint == a.fingerprint && !topo_err {
                        r.push(
                            Level::Info,
                            "TOPOLOGY_OK",
                            format!(
                                "拓扑契约与资产实测一致（{}），男女同拓扑互校可复用该指纹",
                                crate::topology::summary(&a)
                            ),
                        );
                    }
                }
                (Err(e), _) => r.push(
                    Level::Error,
                    "TOPOLOGY_DECL_UNREADABLE",
                    format!("topology 段无法解析为契约：{e}"),
                ),
                (_, Err(e)) => r.push(
                    Level::Error,
                    "TOPOLOGY_EXTRACT_FAILED",
                    format!("无法从资产实测拓扑，契约无法核验：{e}"),
                ),
            }
        }
        None => r.push(
            Level::Info,
            "TOPOLOGY_ABSENT",
            "未声明 topology 段（M2 之前的资产），跳过拓扑契约核验".into(),
        ),
    }

    // ---------- 10. 外观层契约（nh-appearance/1）：色板自洽 + 瞳色可无损解析 ----------
    // 瞳色是"参数化颜色"而非贴图（需求决策三），所以资产里唯一能承载它的就是这段契约。
    // 契约一旦与实现漂移（色板改版没升版本、hex 与 srgb 不一致、linear 用近似 gamma 算的），
    // 宿主拿到的颜色就会和美术在编辑器里看到的不是同一个色——这种错差肉眼可辨、
    // 但在 emit 成功的前提下完全无声，必须由体检拦。
    r.checks += 1;
    match crate::extras::get(j, "appearance") {
        Some(ap) => {
            let palette = nh_customize::EyePalette::builtin();
            if ap["schema"].as_str() != Some(nh_customize::APPEARANCE_SCHEMA) {
                r.push(
                    Level::Error,
                    "APPEARANCE_SCHEMA",
                    format!(
                        "appearance.schema={}，期望 {}；宿主按版本解读字段，schema 不认就整段失效",
                        ap["schema"],
                        nh_customize::APPEARANCE_SCHEMA
                    ),
                );
            }
            let pal = &ap["eye_palette"];
            let count = pal["count"].as_u64();
            let steps = pal["steps_per_family"].as_u64();
            let fams = pal["families"].as_array().map(Vec::len);
            if count != Some(palette.len() as u64) {
                r.push(
                    Level::Error,
                    "APPEARANCE_PALETTE_COUNT",
                    format!(
                        "契约声明瞳色色板 {count:?} 档，实现为 {} 档；宿主会按契约去取不存在的 id",
                        palette.len()
                    ),
                );
            }
            if count.unwrap_or(0) < 200 {
                r.push(
                    Level::Error,
                    "APPEARANCE_PALETTE_TOO_SMALL",
                    format!("瞳色色板只有 {:?} 档，需求要求 ≥200（决策三）", count),
                );
            }
            if steps != Some(nh_customize::EYE_STEPS_PER_FAMILY as u64) {
                r.push(
                    Level::Warn,
                    "APPEARANCE_PALETTE_STEPS",
                    format!(
                        "契约 steps_per_family={:?}，实现为 {}",
                        steps,
                        nh_customize::EYE_STEPS_PER_FAMILY
                    ),
                );
            }
            if fams != Some(palette.families().len()) {
                r.push(
                    Level::Error,
                    "APPEARANCE_PALETTE_FAMILIES",
                    format!(
                        "契约列了 {:?} 个色族，实现为 {} 个（{}）",
                        fams,
                        palette.families().len(),
                        palette.families().join("/")
                    ),
                );
            }
            if pal["version"].as_u64() != Some(nh_customize::EYE_PALETTE_VERSION as u64) {
                r.push(
                    Level::Warn,
                    "APPEARANCE_PALETTE_VERSION",
                    format!(
                        "色板版本 {:?} 与当前实现 v{} 不同：id 语义可能已变，色板下拉需按契约版本对齐",
                        pal["version"], nh_customize::EYE_PALETTE_VERSION
                    ),
                );
            }
            if ap["custom_color_allowed"].as_bool() != Some(true) {
                r.push(
                    Level::Error,
                    "APPEARANCE_NO_CUSTOM_COLOR",
                    "custom_color_allowed 不为 true：需求决策三要求「色板枚举 + 自由调色」两条路都在"
                        .into(),
                );
            }
            for (key, want) in [("recipe", "srgb8"), ("render", "linear")] {
                let got = ap["color_space"][key].as_str().unwrap_or("");
                if got != want {
                    r.push(
                        Level::Error,
                        "APPEARANCE_COLOR_SPACE",
                        format!(
                            "color_space.{key}={got}，期望 {want}（配方人读 sRGB，引擎取线性）"
                        ),
                    );
                }
            }

            // 瞳色本体：能反算出唯一颜色，才算"无损"。
            match ap.get("eye_color").filter(|v| !v.is_null()) {
                Some(ec) => {
                    let mut srgb = [0u8; 3];
                    let mut srgb_ok = true;
                    for (i, slot) in srgb.iter_mut().enumerate() {
                        match ec["srgb"][i].as_u64() {
                            Some(v) if v <= 255 => *slot = v as u8,
                            _ => srgb_ok = false,
                        }
                    }
                    // 供后续两处比对共用：hex 必须与 srgb 同源，色板 id 的颜色也必须落在这个值上。
                    let want_hex = format!("#{:02x}{:02x}{:02x}", srgb[0], srgb[1], srgb[2]);
                    if !srgb_ok {
                        r.push(
                            Level::Error,
                            "APPEARANCE_EYE_SRGB",
                            format!("eye_color.srgb 不是 3 个 0..255 整数：{}", ec["srgb"]),
                        );
                    } else {
                        if ec["hex"].as_str() != Some(want_hex.as_str()) {
                            r.push(
                                Level::Error,
                                "APPEARANCE_EYE_HEX",
                                format!(
                                    "eye_color.hex={:?} 与 srgb {want_hex} 不一致：宿主两处取色会打架",
                                    ec["hex"]
                                ),
                            );
                        }
                        let mut worst = 0.0f32;
                        for (i, v) in srgb.iter().enumerate() {
                            let want = nh_customize::srgb_to_linear(*v);
                            let got = ec["linear"][i].as_f64().unwrap_or(f64::NAN);
                            if !got.is_finite() {
                                worst = f32::INFINITY;
                                break;
                            }
                            worst = worst.max((got as f32 - want).abs());
                        }
                        if worst > 2e-3 {
                            r.push(
                                Level::Error,
                                "APPEARANCE_EYE_LINEAR",
                                format!(
                                    "eye_color.linear 与 srgb 的 IEC 61966-2-1 换算相差 {worst:.5}：\
                                     引擎按 linear 着色会偏色（不得用 gamma 2.2 近似）"
                                ),
                            );
                        }
                    }

                    let custom = ec["custom"].as_bool().unwrap_or(false);
                    let swatch_id = ec["swatch"]["id"].as_str();
                    match (custom, swatch_id) {
                        (true, Some(id)) => r.push(
                            Level::Error,
                            "APPEARANCE_EYE_CUSTOM_HAS_SWATCH",
                            format!("eye_color 声明 custom=true 却带色板 id `{id}`：来源必须唯一"),
                        ),
                        (false, None) => r.push(
                            Level::Error,
                            "APPEARANCE_EYE_SWATCH_MISSING",
                            format!(
                                "eye_color 未标 custom 却无色板 id（input={}）：宿主无法回显选中项",
                                ec["input"]
                            ),
                        ),
                        (false, Some(id)) => match palette.get(id) {
                            Some(sw) if srgb_ok && sw.srgb != srgb => r.push(
                                Level::Error,
                                "APPEARANCE_EYE_SWATCH_COLOR",
                                format!(
                                    "色板 `{id}` 实为 {}，契约却写 {}：颜色与 id 必须同源",
                                    sw.hex(),
                                    want_hex
                                ),
                            ),
                            Some(_) => {}
                            None => r.push(
                                Level::Error,
                                "APPEARANCE_EYE_UNKNOWN_SWATCH",
                                format!("色板里没有 `{id}`，宿主下拉会取空"),
                            ),
                        },
                        (true, None) => {}
                    }
                    if let Some(near) = ec["nearest_swatch"].as_str() {
                        if palette.get(near).is_none() {
                            r.push(
                                Level::Warn,
                                "APPEARANCE_EYE_NEAREST_UNKNOWN",
                                format!("nearest_swatch=`{near}` 不在色板内，相近色推荐会失效"),
                            );
                        }
                    }
                }
                None => r.push(
                    Level::Info,
                    "APPEARANCE_EYE_UNSET",
                    "配方未指定瞳色，宿主沿用材质自带色（不视为缺陷）".into(),
                ),
            }
        }
        None => r.push(
            Level::Info,
            "APPEARANCE_ABSENT",
            "未声明 appearance 段（M4 之前的资产），跳过外观层契约校验".into(),
        ),
    }

    // ---------- 11. rest 与绑定矩阵自洽（捏脸烘焙的验收口） ----------
    // 判据只有一个：对每个关节，B_j · IBM_j 必须等于单位阵。
    // 只要有一个关节不在容差内，资产就处在「半绑定」状态——静态靠 B·IBM 的残差硬撑形变，
    // 动画一旦把骨骼写回 rest 就整体弹回原形。这种缺陷在静态截图里完全看不出来，
    // 必须由体检卡住，否则会一路漏到引擎里。
    r.checks += 1;
    {
        let world = world_matrices(&nodes);
        let mut checked = 0usize;
        let mut worst = 0.0f32;
        let mut worst_name = String::new();
        let mut bad: Vec<String> = Vec::new();
        for sk in skins.iter() {
            let joints = sk["joints"].as_array().cloned().unwrap_or_default();
            let Some(ibm) = sk["inverseBindMatrices"].as_u64() else {
                continue;
            };
            let (comps, data) = file.accessor_f32(ibm as usize)?;
            if comps != 16 {
                continue;
            }
            for (k, jn) in joints.iter().enumerate() {
                let Some(chunk) = data.get(k * 16..k * 16 + 16) else {
                    continue;
                };
                let mut a = [0f32; 16];
                a.copy_from_slice(chunk);
                let ib = Mat4::from_cols_array(&a);
                let Some(jidx) = jn.as_u64().map(|v| v as usize) else {
                    continue;
                };
                let Some(w) = world.get(jidx) else {
                    continue;
                };
                let prod = *w * ib;
                let mut dev = 0.0f32;
                for c in 0..4 {
                    for rr in 0..4 {
                        let want = if c == rr { 1.0 } else { 0.0 };
                        dev = dev.max((prod.col(c)[rr] - want).abs());
                    }
                }
                checked += 1;
                if dev > worst {
                    worst = dev;
                    worst_name = nodes[jidx]["name"].as_str().unwrap_or("?").to_string();
                }
                if dev > 1e-3 {
                    let name = nodes[jidx]["name"].as_str().unwrap_or("?").to_string();
                    bad.push(format!("{name} ({dev:.4})"));
                }
            }
        }
        if checked == 0 {
            r.push(
                Level::Info,
                "BIND_REST_NO_JOINTS",
                "没有可核验的关节（无 skin 或无 IBM），跳过 rest 自洽核验".into(),
            );
        } else if !bad.is_empty() {
            let mut list = bad.clone();
            list.sort();
            let head: Vec<String> = list.iter().take(8).cloned().collect();
            r.push(
                Level::Error,
                "BIND_REST_MISMATCH",
                format!(
                    "{} / {checked} 个关节的 rest 与绑定矩阵不自洽（最大偏差 {worst:.4} 于 {worst_name}）：{}。\
                     说明存在未被重算绑定矩阵的骨骼偏移——静态靠残差硬撑，动画回到 rest 会整体弹回；\
                     捏脸偏移必须烘焙进 rest 并重算 IBM（见 nh_io::bake_rest_offsets）",
                    list.len(),
                    head.join("、")
                ),
            );
        } else {
            r.push(
                Level::Info,
                "BIND_REST_OK",
                format!("rest 与绑定矩阵自洽：{checked} 个关节 B·IBM 与单位阵偏差最大 {worst:.2e}（容差 1e-3）"),
            );
        }
    }

    // ---------- 12. 头部附件契约（P1-3：头发 / 发冠 / 头饰只跟头部骨链，不吃躯干体型键） ----------
    // 为什么体检要管这件事：头部附件的形变有两个独立来源 —— 蒙皮权重（跟哪根骨）
    // 与体型形态键（跟哪个参数）。头骨本身几乎不参与体型加权，所以头发只要被躯干骨
    // 或 `nh_body_*` 键带一下，就会脱离头皮：轻则发丝滑到肩上，重则发冠整体漂出头顶。
    // 这类缺陷在静态默认体型下完全看不出来，必须由契约卡死两条：
    //   ① 权重只落在「头部骨链」上（head 子树，或颈部过渡带的 neck_01，且不超过上限）；
    //   ② 躯干类形态键对头部附件顶点的位移为 0（或低于 0.1mm 阈值）。
    r.checks += 1;
    {
        const NECK_CAP: f32 = 0.35;
        const NECK_CAP_TOL: f32 = 0.02;
        const OFFCHAIN_TOL: f32 = 1e-3;
        const TORSO_DRIFT_TOL_M: f32 = 1e-4;
        const ABOVE_PIVOT_TOL_M: f32 = 1e-4;

        let mut parent = vec![usize::MAX; nodes.len()];
        for (i, n) in nodes.iter().enumerate() {
            if let Some(ch) = n["children"].as_array() {
                for c in ch {
                    if let Some(ci) = c.as_u64() {
                        if (ci as usize) < nodes.len() {
                            parent[ci as usize] = i;
                        }
                    }
                }
            }
        }
        // 头部骨链按**拓扑**取（head 子树），不认命名白名单：软骨链 nh_*_soft_*
        // 天然落在子树内，躯干/四肢骨天然落在子树外。
        let head_node = nodes
            .iter()
            .position(|n| n["name"].as_str() == Some("head"));
        let mut head_chain: std::collections::BTreeSet<usize> = Default::default();
        let mut neck_node: Option<usize> = None;
        let mut head_y = 0f32;
        if let Some(hn) = head_node {
            let mut stack = vec![hn];
            while let Some(ni) = stack.pop() {
                if !head_chain.insert(ni) {
                    continue;
                }
                for c in nodes[ni]["children"].as_array().into_iter().flatten() {
                    if let Some(ci) = c.as_u64() {
                        if (ci as usize) < nodes.len() {
                            stack.push(ci as usize);
                        }
                    }
                }
            }
            let mut cur = hn;
            for _ in 0..8 {
                let p = parent[cur];
                if p == usize::MAX {
                    break;
                }
                let name = nodes[p]["name"].as_str().unwrap_or_default();
                if name.to_ascii_lowercase().contains("neck") {
                    neck_node = Some(p);
                    break;
                }
                cur = p;
            }
            head_y = world_matrices(&nodes)[hn].w_axis.truncate().y;
        }

        let mut attachments = 0usize;
        let mut offchain_bad: Vec<String> = Vec::new();
        let mut neck_over: Vec<String> = Vec::new();
        let mut neck_above: Vec<String> = Vec::new();
        let mut drift_bad: Vec<String> = Vec::new();
        let mut worst_drift = 0f32;

        for (mi, m) in meshes.iter().enumerate() {
            let is_head = m["extras"]["nh_wardrobe"]["head_attachment"]
                .as_bool()
                .unwrap_or(false);
            if !is_head {
                continue;
            }
            attachments += 1;
            let id = m["extras"]["nh_wardrobe"]["id"]
                .as_str()
                .unwrap_or("?")
                .to_string();
            let prims = m["primitives"].as_array().cloned().unwrap_or_default();
            let names: Vec<String> = m["extras"]["targetNames"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|v| v.as_str().unwrap_or("").to_string())
                        .collect()
                })
                .unwrap_or_default();
            let wts: Vec<f32> = m["weights"]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
                .unwrap_or_default();
            // 顶点要在**节点空间**量高度：网格本地 y 与骨架不在同一坐标系
            let node_of_mesh = nodes
                .iter()
                .position(|n| n["mesh"].as_u64().map(|v| v as usize) == Some(mi));
            let world = world_matrices(&nodes);
            let node_mat = node_of_mesh
                .and_then(|ni| world.get(ni).copied())
                .unwrap_or(Mat4::IDENTITY);

            let mut offchain_v = 0usize;
            let mut neck_cap_v = 0usize;
            let mut neck_above_v = 0usize;
            let mut offchain_names: std::collections::BTreeSet<String> = Default::default();

            for p in prims.iter() {
                let Some(pos_acc) = p["attributes"]["POSITION"].as_u64() else {
                    continue;
                };
                let Some(ja) = p["attributes"]["JOINTS_0"].as_u64() else {
                    continue;
                };
                let Some(wa) = p["attributes"]["WEIGHTS_0"].as_u64() else {
                    continue;
                };
                let (_, pos) = file.accessor_f32(pos_acc as usize)?;
                let (_, jd) = file.accessor_u32(ja as usize)?;
                let (_, wd) = file.accessor_f32(wa as usize)?;
                let vcount = (pos.len() / 3).min(jd.len() / 4).min(wd.len() / 4);
                // JOINTS_0 是 skin 内的局部下标 → 换算成节点索引再判是否在头部骨链上
                let Some(si) = skin_of_mesh.get(mi).copied().flatten() else {
                    continue;
                };
                let joints: Vec<usize> = skins[si]["joints"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|v| v.as_u64().unwrap_or(u64::MAX) as usize)
                            .collect()
                    })
                    .unwrap_or_default();
                for v in 0..vcount {
                    let mut head_w = 0f32;
                    let mut neck_w = 0f32;
                    let mut other_w = 0f32;
                    for k in 0..4 {
                        let w = wd[v * 4 + k];
                        if w <= 1e-6 {
                            continue;
                        }
                        let Some(&ni) = joints.get(jd[v * 4 + k] as usize) else {
                            other_w += w;
                            continue;
                        };
                        if head_chain.contains(&ni) {
                            head_w += w;
                        } else if Some(ni) == neck_node {
                            neck_w += w;
                        } else {
                            other_w += w;
                            offchain_names.insert(
                                nodes
                                    .get(ni)
                                    .and_then(|n| n["name"].as_str())
                                    .unwrap_or("?")
                                    .to_string(),
                            );
                        }
                    }
                    if other_w > OFFCHAIN_TOL {
                        offchain_v += 1;
                    }
                    if neck_w > NECK_CAP + NECK_CAP_TOL {
                        neck_cap_v += 1;
                    }
                    let wy = (node_mat
                        * glam::Vec4::new(pos[v * 3], pos[v * 3 + 1], pos[v * 3 + 2], 1.0))
                    .y;
                    if neck_w > OFFCHAIN_TOL && wy > head_y + ABOVE_PIVOT_TOL_M {
                        neck_above_v += 1;
                    }
                    let _ = head_w;
                }
            }
            if offchain_v > 0 {
                let which: Vec<String> = offchain_names.iter().take(6).cloned().collect();
                offchain_bad.push(format!(
                    "{id}（{offchain_v} 顶点，涉及 {}）",
                    which.join("/")
                ));
            }
            if neck_cap_v > 0 {
                neck_over.push(format!("{id}（{neck_cap_v} 顶点）"));
            }
            if neck_above_v > 0 {
                neck_above.push(format!("{id}（{neck_above_v} 顶点）"));
            }

            // 躯干体型键的位移：delta × 产物里的实际权重，逐顶点取模长最大值
            for (pi, p) in prims.iter().enumerate() {
                let tg = p["targets"].as_array().cloned().unwrap_or_default();
                for (ti, t) in tg.iter().enumerate() {
                    let Some(name) = names.get(ti) else { continue };
                    if !is_body_shape_morph(name) {
                        continue;
                    }
                    let w = wts.get(ti).copied().unwrap_or(0.0);
                    if w.abs() <= 1e-6 {
                        continue;
                    }
                    let Some(dacc) = t["POSITION"].as_u64() else {
                        continue;
                    };
                    let (_, deltas) = file.accessor_f32(dacc as usize)?;
                    let mut local = 0f32;
                    for d in deltas.as_chunks::<3>().0 {
                        local = local.max(Vec3::new(d[0], d[1], d[2]).length() * w.abs());
                    }
                    worst_drift = worst_drift.max(local);
                    if local > TORSO_DRIFT_TOL_M {
                        drift_bad.push(format!(
                            "mesh[{mi}].prim[{pi}] 键 {name} 权重 {w:.3} 最大位移 {:.2}mm",
                            local * 1000.0
                        ));
                    }
                }
            }
        }

        r.head_attachments = attachments;
        if attachments == 0 {
            r.push(
                Level::Info,
                "HEAD_PARTITION_NONE",
                "未声明 head_attachment 的头部附件；跳过头部权重分区核验（当前资产仍有头发/脸部件，只是没有分区契约）".into(),
            );
        } else {
            r.checks += 1;
            if !offchain_bad.is_empty() {
                r.push(
                    Level::Error,
                    "HEAD_WEIGHT_OFFCHAIN",
                    format!(
                        "{} 件头部附件的权重落在头部骨链之外（躯干/四肢骨）：{}。\
                         说明蒙皮仍在跟躯干走，头部运动与体型变化时会脱离头皮",
                        offchain_bad.len(),
                        offchain_bad.join("；")
                    ),
                );
            }
            r.checks += 1;
            if !neck_above.is_empty() {
                r.push(
                    Level::Error,
                    "HEAD_NECK_ABOVE_PIVOT",
                    format!(
                        "{} 件头部附件在 head 枢轴**以上**仍带颈骨权重：{}。\
                         头皮/发冠必须锁死 head 子树，颈骨只允许出现在颈部过渡带",
                        neck_above.len(),
                        neck_above.join("；")
                    ),
                );
            }
            r.checks += 1;
            if !neck_over.is_empty() {
                r.push(
                    Level::Error,
                    "HEAD_NECK_OVER_CAP",
                    format!(
                        "{} 件头部附件的颈骨权重超过上限 {NECK_CAP}：{}",
                        neck_over.len(),
                        neck_over.join("；")
                    ),
                );
            }
            r.checks += 1;
            if !drift_bad.is_empty() {
                r.push(
                    Level::Error,
                    "HEAD_TORSO_DRIFT",
                    format!(
                        "{} 处头部附件仍被躯干类体型键驱动：{}（阈值 {:.2}mm）。\
                         头部附件必须与躯干形态键解耦：不注入 `nh_body_*` target、不接线权重",
                        drift_bad.len(),
                        drift_bad
                            .iter()
                            .take(6)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("；"),
                        TORSO_DRIFT_TOL_M * 1000.0
                    ),
                );
            }
            if offchain_bad.is_empty()
                && neck_over.is_empty()
                && neck_above.is_empty()
                && drift_bad.is_empty()
            {
                r.push(
                    Level::Info,
                    "HEAD_PARTITION_OK",
                    format!(
                        "{attachments} 件头部附件权重全落头部骨链（head 子树{}），\
                         躯干体型键位移最大 {:.3}mm（阈值 {:.2}mm）",
                        neck_node
                            .map(|n| format!(
                                " + 颈骨 {}",
                                nodes[n]["name"].as_str().unwrap_or("?")
                            ))
                            .unwrap_or_default(),
                        worst_drift * 1000.0,
                        TORSO_DRIFT_TOL_M * 1000.0
                    ),
                );
            }
        }
    }

    // ---- L3（H-1）安全阀：壳内侧豁免不能变成「全件免检」的通道。
    //
    // 外露面判定的前提是「大多数顶点朝外」。若某一件的豁免点占比过半，说明要么法线
    // 写反了（整体朝内），要么最近体表法向算错，判据实际上已经失效——此时
    // `inside_count == 0` 毫无意义。这里**只告警不阻断**：资产法线朝向属资产质量问题，
    // 卡在 emit 里会让整个导出失败，代价远大于收益；契约数字已逐件披露，宿主可自行裁决。
    /// 单件服装壳内侧豁免点占比上限（H-1 安全阀）：超过即告警，不阻断。
    const INNER_EXEMPT_RATIO_CAP: f64 = 0.6;
    r.checks += 1;
    if let Some(pieces) = crate::extras::get(j, "wardrobe")
        .and_then(|w| w["clearance"]["pieces"].as_array())
        .filter(|a| !a.is_empty())
    {
        let mut overloaded: Vec<String> = Vec::new();
        for p in pieces {
            let total = p["points"].as_f64().unwrap_or(0.0);
            let exempt = p["inner_exempt_points"].as_f64().unwrap_or(0.0);
            if total <= 0.0 {
                continue;
            }
            let ratio = p["inner_exempt_ratio"]
                .as_f64()
                .unwrap_or_else(|| exempt / total);
            if ratio > INNER_EXEMPT_RATIO_CAP {
                overloaded.push(format!(
                    "{}（豁免 {:.0}/{:.0} 点 = {:.1}%）",
                    p["id"].as_str().unwrap_or("?"),
                    exempt,
                    total,
                    ratio * 100.0
                ));
            }
        }
        if !overloaded.is_empty() {
            r.push(
                Level::Warn,
                "CLEARANCE_INNER_EXEMPT_OVERLOAD",
                format!(
                    "{} 件服装的壳内侧豁免点占比超过 {:.0}%：{}。\
                     豁免比例过高意味着外露面判定的前提不成立（法线整体朝内 / 最近体表法向失真），\
                     此件的 inside_count 与 min_signed 不可信，需回查资产法线朝向",
                    overloaded.len(),
                    INNER_EXEMPT_RATIO_CAP * 100.0,
                    overloaded.join("；")
                ),
            );
        } else {
            r.push(
                Level::Info,
                "CLEARANCE_INNER_EXEMPT_OK",
                format!(
                    "{} 件服装的壳内侧豁免占比均 <= {:.0}%，外表面判据成立",
                    pieces.len(),
                    INNER_EXEMPT_RATIO_CAP * 100.0
                ),
            );
        }
    }

    // ---- T3（头部附件 clearance 预算）零破坏校验。
    //
    // 头部附件（发/冠/帽）的判据和普通服装不同：它们只吃头部骨链，不吃躯干形态键，
    // 因此贴合问题几乎全落在「装配位姿 + reshape 位移」上。这里按件把两件事讲清楚：
    // ① 间隙是否够（不足 = 真问题，Warn）；② 是否靠大位移硬推兜住（超预算 = 资产
    // 质量问题，**只披露不告警**）。第 ② 条刻意停在 Info：现有基线 toufa 的
    // push_max 就有 83.55mm，升 Warn 等于让既有产物体检变色，与「零破坏」冲突。
    // 只认 `head_attachment == true`：字段缺失/非 true 的件一律跳过，不产生任何问题条目。
    /// 头部附件间隙下限（米）：与服装 clearance 闸门口径一致。
    const HEAD_MARGIN_M: f64 = 0.002;
    /// 间隙判定的浮点容差（米）：契约里 min_signed 是 round6 后的值，
    /// 留 1e-5 避免「刚好 2.0000mm」被舍入误差判成不足。
    const HEAD_MARGIN_TOL_M: f64 = 1e-5;
    /// 头部附件 reshape 单点位移预算（毫米）：超过即披露，不阻断。
    const HEAD_PUSH_BUDGET_MM: f64 = 40.0;
    r.checks += 1;
    if let Some(pieces) =
        crate::extras::get(j, "wardrobe").and_then(|w| w["clearance"]["pieces"].as_array())
    {
        let heads: Vec<&Value> = pieces
            .iter()
            .filter(|p| p["head_attachment"].as_bool() == Some(true))
            .collect();
        let mut margin_low: Vec<String> = Vec::new();
        let mut push_over: Vec<String> = Vec::new();
        let mut ok: Vec<String> = Vec::new();
        for p in &heads {
            let id = p["id"].as_str().unwrap_or("?");
            let min_signed = p["min_signed"].as_f64();
            let push_max = p["reshape"]["push_max_mm"].as_f64();
            match min_signed {
                Some(v) if v < HEAD_MARGIN_M - HEAD_MARGIN_TOL_M => margin_low.push(format!(
                    "{id}（min_signed {:.3}mm < {:.1}mm）",
                    v * 1000.0,
                    HEAD_MARGIN_M * 1000.0
                )),
                Some(_) => match push_max {
                    Some(pm) if pm > HEAD_PUSH_BUDGET_MM => push_over.push(format!(
                        "{id}（push_max {pm:.3}mm > 预算 {HEAD_PUSH_BUDGET_MM:.0}mm）"
                    )),
                    _ => ok.push(id.to_string()),
                },
                // 没有 min_signed 就无从判间隙；不臆测、也不因缺字段报问题
                None => {}
            }
        }
        if !margin_low.is_empty() {
            r.push(
                Level::Warn,
                "HEAD_ATTACHMENT_MARGIN_LOW",
                format!(
                    "{} 件头部附件的体表间隙不足 {:.1}mm：{}。\
                     头部附件不吃躯干形态键，间隙靠装配位姿与 reshape 位移兜，\
                     间隙不足会在转头/表情时直接磨到皮肤",
                    margin_low.len(),
                    HEAD_MARGIN_M * 1000.0,
                    margin_low.join("；")
                ),
            );
        }
        if !push_over.is_empty() {
            r.push(
                Level::Info,
                "HEAD_ATTACHMENT_PUSH_OVER_BUDGET",
                format!(
                    "{} 件头部附件的 reshape 位移超出 {HEAD_PUSH_BUDGET_MM:.0}mm 预算：{}。\
                     位移是约束投影的结果，超预算说明资产本身深埋、靠推开兜住（视体积会被压扁），\
                     属性能力披露，不阻断导出",
                    push_over.len(),
                    push_over.join("；")
                ),
            );
        }
        if !ok.is_empty() {
            r.push(
                Level::Info,
                "HEAD_ATTACHMENT_BUDGET_OK",
                format!(
                    "{} 件头部附件间隙 >= {:.1}mm 且位移未超 {HEAD_PUSH_BUDGET_MM:.0}mm 预算：{}",
                    ok.len(),
                    HEAD_MARGIN_M * 1000.0,
                    ok.join("、")
                ),
            );
        }
    }

    // ---------- 13. 细节层契约（nh-detail/2）：reason 记账完整 + 数值/颜色与声明自洽 ----------
    // 这一层最容易出的错不是"参数算错"，而是"层没生效却不说为什么"：宿主拿到
    // `applied:false` 且无原因的层，只能静默丢弃，美术看到的就是"我写了雀斑但脸上没有"。
    // 因此本段的红线是：每个下发的层必须带布尔 `applied` + 枚举内的 `reason.code`，
    // 且"是否生效"与"用了哪条码"必须语义一致；其次才是数值域、颜色双空间、summary 计数。
    r.checks += 1;
    // 产物里到底有没有独立细节 UV：`UvReady` 这条码的全部意义就是「通道已就位」，
    // 所以断言它必须回到字节里核对，而不是相信契约自述。
    let has_uv_set = |set: &str| -> bool {
        file.array("meshes").iter().any(|m| {
            m["primitives"]
                .as_array()
                .map(|ps| {
                    ps.iter().any(|p| {
                        p["attributes"]
                            .as_object()
                            .map(|a| a.contains_key(set))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        })
    };
    let has_detail_uv = has_uv_set(crate::DETAIL_UV_SET);
    // head 子域（`TEXCOORD_2`）是 P1 新增的第二套域：iris / brow 这类"必须在头部
    // 高分辨率子域里才画得出花纹"的层宣称 `uv_ready` 时，核对的是**这一路**，
    // 而不是全身细节域。少这一句会把正常产物判成"没有贴花通道"，逼着实现去
    // 注入一路没人采样的 `TEXCOORD_1` 来哄体检——那就是拿假证据换绿灯。
    let has_head_uv = has_uv_set(crate::HEAD_UV_SET);
    // 睫毛（`lashes`）是本仓唯一的**几何层**：契约写 `applied:true` 就等价于
    // 「产物里多了一个 `nh_lash` primitive」。因此这里所有断言都要回到字节里核对，
    // 相信自述会把「配方写了睫毛但产物没长」判成绿灯——那正是 P2 之前的状态。
    let lash_mesh = file
        .array("meshes")
        .iter()
        .position(|m| m["name"].as_str() == Some(crate::lash_write::LASH_MESH_NAME));
    let lash_mat = file
        .array("materials")
        .iter()
        .position(|m| m["name"].as_str() == Some(crate::lash_write::LASH_MATERIAL_NAME));
    let lash_prims = lash_mesh
        .and_then(|i| file.array("meshes")[i]["primitives"].as_array())
        .map(|ps| ps.len())
        .unwrap_or(0);
    // 眉毛同样是**几何层**（`route=geometry`，见 `brow_write`）：契约说已下发，
    // 就必须在字节里真有一块 `nh_brow`。眉与睫分开探测，是因为两者的降级条件不同
    // （睫要独立眼球、眉要眉骨），合并判断会让其中一层的缺口被另一层掩盖。
    let brow_mesh = file
        .array("meshes")
        .iter()
        .position(|m| m["name"].as_str() == Some(crate::brow_write::BROW_MESH_NAME));
    let brow_mat = file
        .array("materials")
        .iter()
        .position(|m| m["name"].as_str() == Some(crate::brow_write::BROW_MATERIAL_NAME));
    let brow_prims = brow_mesh
        .and_then(|i| file.array("meshes")[i]["primitives"].as_array())
        .map(|ps| ps.len())
        .unwrap_or(0);
    match crate::extras::get(j, "appearance")
        .and_then(|ap| ap.get("detail"))
        .filter(|v| !v.is_null())
    {
        Some(d) => {
            // 层清单与标量域**一律从注册表派生**，不在体检里另抄一份：
            // P0 扩四层时就踩过这个坑——契约写进了 scar / eyeshadow / eyeliner / brow，
            // 体检却按旧七层判「未知层」，把正常产物判成不可交付。
            let layers: Vec<&str> = nh_customize::DETAIL_LAYERS
                .iter()
                .map(|(k, _)| *k)
                .collect();
            // 标量域表：(层, 字段, 下界, 上界)。域外值在 emit 侧就该被夹取，
            // 这里存在域外值说明「夹取没做」，属实现缺陷而非配方问题。
            let domains: Vec<(&str, &str, f64, f64)> = nh_customize::DETAIL_FIELDS
                .iter()
                .filter_map(|f| match f.kind {
                    nh_customize::FieldKind::Unit { .. } => {
                        Some((f.layer, f.field, 0.0f64, 1.0f64))
                    }
                    nh_customize::FieldKind::Scale { min, max, .. } => {
                        Some((f.layer, f.field, min as f64, max as f64))
                    }
                    _ => None,
                })
                .collect();

            // 版本判定走兼容表：`/1` 产物（无纹身层）仍然成立，只有落在表外才致命。
            // 「读旧版不报错」是既有资产不回炉的前提——体检若在这里升级成错误，
            // 会让历史产物批量变红，而那批产物的画面其实完全正常。
            let detail_schema = d["schema"].as_str().unwrap_or_default();
            if !nh_customize::DETAIL_SCHEMA_COMPAT.contains(&detail_schema) {
                r.push(
                    Level::Error,
                    "DETAIL_SCHEMA",
                    format!(
                        "appearance.detail.schema={}，可读版本：{}；\
                         宿主按 schema 解读字段，版本不认就必须降级为「不混算细节」",
                        d["schema"],
                        nh_customize::DETAIL_SCHEMA_COMPAT.join(" / ")
                    ),
                );
            } else if detail_schema != nh_customize::DETAIL_SCHEMA {
                r.push(
                    Level::Info,
                    "DETAIL_SCHEMA_LEGACY",
                    format!(
                        "appearance.detail.schema={detail_schema} 属旧版（当前 {}）：\
                         无纹身层与 `nh_detail_uv_ready`，属预期差异，不是缺陷",
                        nh_customize::DETAIL_SCHEMA
                    ),
                );
            }

            let resolved = d["resolved"].as_object();
            let mut layer_count = 0usize;
            let mut decal_pending = 0usize;
            match resolved {
                None => r.push(
                    Level::Error,
                    "DETAIL_RESOLVED_MISSING",
                    "detail.resolved 不是对象：宿主没有任何可混算的层，这段契约等于空转".into(),
                ),
                Some(map) if map.is_empty() => r.push(
                    Level::Error,
                    "DETAIL_EMPTY",
                    "detail.resolved 为空：写了 detail 段却没有任何层——关闭态应整段省略，\
                     留空对象只会让宿主多做一次无效分支"
                        .into(),
                ),
                Some(map) => {
                    for (key, layer) in map {
                        if !layers.contains(&key.as_str()) {
                            r.push(
                                Level::Error,
                                "DETAIL_UNKNOWN_LAYER",
                                format!(
                                    "detail.resolved 含未知层 `{key}`；合法层：{}",
                                    layers.join(" / ")
                                ),
                            );
                            continue;
                        }
                        layer_count += 1;
                        let Some(applied) = layer["applied"].as_bool() else {
                            r.push(
                                Level::Error,
                                "DETAIL_APPLIED_MISSING",
                                format!("层 `{key}` 缺布尔 applied：宿主无法判断是否混算"),
                            );
                            continue;
                        };
                        let code_raw = layer["reason"]["code"].as_str().unwrap_or("");
                        let Some(code) = nh_customize::DetailReasonCode::parse(code_raw) else {
                            r.push(
                                Level::Error,
                                "DETAIL_REASON_CODE",
                                format!(
                                    "层 `{key}` 的 reason.code=`{code_raw}` 不在枚举内；\
                                     合法码：{}（未知码必须忽略而不是整段失效，故为硬错）",
                                    nh_customize::DetailReasonCode::ALL
                                        .iter()
                                        .map(|c| c.as_str())
                                        .collect::<Vec<_>>()
                                        .join(" / ")
                                ),
                            );
                            continue;
                        };
                        // 人读说明不能空：code 是给机器分支的，人排障靠 detail。
                        if layer["reason"]["detail"]
                            .as_str()
                            .map(|s| s.trim().is_empty())
                            .unwrap_or(true)
                        {
                            r.push(
                                Level::Error,
                                "DETAIL_REASON_DETAIL",
                                format!(
                                    "层 `{key}` 的 reason.detail 为空：只说码不说因，排查要翻代码"
                                ),
                            );
                        }
                        // 「是否生效」与「用哪条码」必须一致，否则契约自相矛盾。
                        let not_applied_codes = [
                            nh_customize::DetailReasonCode::NoFaceUv,
                            nh_customize::DetailReasonCode::TextureMissing,
                            nh_customize::DetailReasonCode::UnsupportedAsset,
                            nh_customize::DetailReasonCode::BlendUnverified,
                        ];
                        if applied && not_applied_codes.contains(&code) {
                            r.push(
                                Level::Error,
                                "DETAIL_REASON_INCONSISTENT",
                                format!(
                                    "层 `{key}` 声明 applied=true，却用未生效类码 `{}`：\
                                     二者必须同时成立或同时不成立",
                                    code.as_str()
                                ),
                            );
                        }
                        // `UvReady` 是「通道已就位」的生效类断言：双向都要对得上字节。
                        // 该核对哪一路由层自己声明的 `uv_set` 决定（缺省 = 全身细节域）。
                        let claimed_set = layer["uv_set"].as_str().unwrap_or(crate::DETAIL_UV_SET);
                        let uv_present = match claimed_set {
                            crate::HEAD_UV_SET => has_head_uv,
                            crate::DETAIL_UV_SET => has_detail_uv,
                            _ => false,
                        };
                        if code == nh_customize::DetailReasonCode::UvReady && !uv_present {
                            r.push(
                                Level::Error,
                                "DETAIL_UV_CLAIM_UNBACKED",
                                format!(
                                    "层 `{key}` 用 `{}` 宣称独立 UV 就绪，但产物里没有任何 \
                                     `{claimed_set}` attribute：宿主贴花会静默失败",
                                    code.as_str()
                                ),
                            );
                        }
                        if code == nh_customize::DetailReasonCode::UvReady && applied && uv_present
                        {
                            r.push(
                                Level::Info,
                                "DETAIL_UV_READY",
                                format!("层 `{key}` 已按 `{claimed_set}` 生效（独立 UV 已落地）"),
                            );
                        }
                        if !applied
                            && matches!(
                                code,
                                nh_customize::DetailReasonCode::ScalarOnly
                                    | nh_customize::DetailReasonCode::OutOfDomain
                                    | nh_customize::DetailReasonCode::UvReady
                            )
                        {
                            r.push(
                                Level::Error,
                                "DETAIL_REASON_INCONSISTENT",
                                format!(
                                    "层 `{key}` 声明 applied=false，却用「已下发」类码 `{}`：\
                                     宿主会以为参数已在生效",
                                    code.as_str()
                                ),
                            );
                        }
                        // 睫毛是几何层：没有「缺凭据就降级」的分支，出现在 resolved 里
                        // 就等于必须已经在产物里长出 `nh_lash`。逐项回到字节里对账。
                        if key == "lashes" {
                            if !applied {
                                r.push(
                                    Level::Error,
                                    "DETAIL_LASH_NOT_APPLIED",
                                    format!(
                                        "层 `{key}` 声明 applied=false：几何层没有降级分支——\
                                         不想要睫毛应当整层省略，而不是下发一层空几何"
                                    ),
                                );
                            }
                            if code != nh_customize::DetailReasonCode::LashGeometry {
                                r.push(
                                    Level::Error,
                                    "DETAIL_LASH_REASON",
                                    format!(
                                        "层 `{key}` 的 reason.code=`{}`，几何层必须是 `{}`：\
                                         写贴图类码会让宿主去 UV 域里找一条永远不存在的睫毛",
                                        code.as_str(),
                                        nh_customize::DetailReasonCode::LashGeometry.as_str()
                                    ),
                                );
                            }
                            if layer["route"].as_str() != Some("geometry") {
                                r.push(
                                    Level::Error,
                                    "DETAIL_LASH_ROUTE",
                                    format!(
                                        "层 `{key}.route`={:?}，应为 `geometry`：睫毛不落任何 \
                                         UV 域，写成 bake/decal 会误导宿主去烤贴图",
                                        layer["route"]
                                    ),
                                );
                            }
                            if layer["mesh"].as_str() != Some(crate::lash_write::LASH_MESH_NAME) {
                                r.push(
                                    Level::Error,
                                    "DETAIL_LASH_MESH",
                                    format!(
                                        "层 `{key}.mesh`={:?}，应为 `{}`：宿主按这个名字找几何",
                                        layer["mesh"],
                                        crate::lash_write::LASH_MESH_NAME
                                    ),
                                );
                            }
                            match (lash_mesh, lash_prims) {
                                (None, _) | (Some(_), 0) => r.push(
                                    Level::Error,
                                    "DETAIL_LASH_UNBACKED",
                                    format!(
                                        "层 `{key}` 已下发生效，但产物里没有 mesh `{}` 的 \
                                         primitive：宿主会去找一块不存在的东西贴上去",
                                        crate::lash_write::LASH_MESH_NAME
                                    ),
                                ),
                                (Some(_), n) => r.push(
                                    Level::Info,
                                    "DETAIL_LASH_GEOMETRY",
                                    format!(
                                        "睫毛按独立几何下发：mesh `{}`（{n} 个 primitive，\
                                         材质 `{}`），随上睑骨闭合",
                                        crate::lash_write::LASH_MESH_NAME,
                                        crate::lash_write::LASH_MATERIAL_NAME
                                    ),
                                ),
                            }
                            // 材质必须 cutout + 双面：睫毛卡片绝大头是 alpha 镂空，
                            // 少一个 MASK 就是两块实心黑片；少 doubleSided 则从内侧看直接消失。
                            match lash_mat {
                                None => r.push(
                                    Level::Error,
                                    "DETAIL_LASH_CUTOUT",
                                    format!(
                                        "层 `{key}` 已下发，但产物里没有材质 `{}`：\
                                         没有 alpha 镂空的睫毛会糊成实心黑片",
                                        crate::lash_write::LASH_MATERIAL_NAME
                                    ),
                                ),
                                Some(mi) => {
                                    let m = &file.array("materials")[mi];
                                    let mode = m["alphaMode"].as_str().unwrap_or("OPAQUE");
                                    if mode != "MASK" {
                                        r.push(
                                            Level::Error,
                                            "DETAIL_LASH_CUTOUT",
                                            format!(
                                                "材质 `{}` 的 alphaMode={mode}，应为 `MASK`：\
                                                 不裁剪就是一个不透明的深色卡片",
                                                crate::lash_write::LASH_MATERIAL_NAME
                                            ),
                                        );
                                    } else if m["alphaCutoff"].as_f64().map(|v| v > 0.0 && v < 1.0)
                                        != Some(true)
                                    {
                                        r.push(
                                            Level::Error,
                                            "DETAIL_LASH_CUTOUT",
                                            format!(
                                                "材质 `{}` 的 alphaCutoff={:?} 不在 (0,1)：\
                                                 阈值缺省按 0.5 读，显式写死等于关掉镂空",
                                                crate::lash_write::LASH_MATERIAL_NAME,
                                                m["alphaCutoff"]
                                            ),
                                        );
                                    }
                                    if m["pbrMetallicRoughness"]["baseColorTexture"]["index"]
                                        .as_u64()
                                        .is_none()
                                    {
                                        r.push(
                                            Level::Error,
                                            "DETAIL_LASH_ALPHA_TEXTURE",
                                            format!(
                                                "材质 `{}` 没有 baseColorTexture：\
                                                 镂空信息在 alpha 通道里，丢贴图即全实心",
                                                crate::lash_write::LASH_MATERIAL_NAME
                                            ),
                                        );
                                    }
                                    if m["doubleSided"].as_bool() != Some(true) {
                                        r.push(
                                            Level::Warn,
                                            "DETAIL_LASH_ONE_SIDED",
                                            format!(
                                                "材质 `{}` 未标 doubleSided=true：\
                                                 背剔会让睫毛从内侧视角整片消失",
                                                crate::lash_write::LASH_MATERIAL_NAME
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        // 眉毛几何层（A 方案后半段）：与睫毛同一套「自述必须能回到
                        // 字节」的口径，但判据是 `nh_brow`——眉挂眉骨、睫挂上睑骨，
                        // 合并判会让其中一层的缺口被另一层掩盖。
                        //
                        // 只在 `route=geometry` 时走这段：历史产物里的 `route=bake`
                        // （贴图参数化版眉）仍是合法契约，不能因路线切换就把老产物判红。
                        if key == "brow" && layer["route"].as_str() == Some("geometry") {
                            if !applied {
                                r.push(
                                    Level::Error,
                                    "DETAIL_BROW_NOT_APPLIED",
                                    format!(
                                        "层 `{key}` 声明 applied=false：几何层没有降级分支——\
                                         不要眉毛应当整层省略，而不是下发一层空几何"
                                    ),
                                );
                            }
                            if code != nh_customize::DetailReasonCode::BrowGeometry {
                                r.push(
                                    Level::Error,
                                    "DETAIL_BROW_REASON",
                                    format!(
                                        "层 `{key}` 的 reason.code=`{}`，几何层必须是 `{}`：\
                                         写贴图类码会让宿主去 UV 域里找一条不存在的眉毛",
                                        code.as_str(),
                                        nh_customize::DetailReasonCode::BrowGeometry.as_str()
                                    ),
                                );
                            }
                            if layer["mesh"].as_str() != Some(crate::brow_write::BROW_MESH_NAME) {
                                r.push(
                                    Level::Error,
                                    "DETAIL_BROW_MESH",
                                    format!(
                                        "层 `{key}.mesh`={:?}，应为 `{}`：宿主按这个名字找几何",
                                        layer["mesh"],
                                        crate::brow_write::BROW_MESH_NAME
                                    ),
                                );
                            }
                            match (brow_mesh, brow_prims) {
                                (None, _) | (Some(_), 0) => r.push(
                                    Level::Error,
                                    "DETAIL_BROW_UNBACKED",
                                    format!(
                                        "层 `{key}` 已下发生效，但产物里没有 mesh `{}` 的 \
                                         primitive：宿主会去找一块不存在的东西贴上去",
                                        crate::brow_write::BROW_MESH_NAME
                                    ),
                                ),
                                (Some(_), n) => r.push(
                                    Level::Info,
                                    "DETAIL_BROW_GEOMETRY",
                                    format!(
                                        "眉毛按独立几何下发：mesh `{}`（{n} 个 primitive，\
                                         两侧合一），材质 `{}`，逐顶点挂眉骨/head 跟随",
                                        crate::brow_write::BROW_MESH_NAME,
                                        crate::brow_write::BROW_MATERIAL_NAME
                                    ),
                                ),
                            }
                            // 材质必须 cutout + 双面：眉卡片靠 alpha 裁形，少 MASK 就是
                            // 两块实心色块；少 doubleSided 则从侧后方看直接消失。
                            match brow_mat {
                                None => r.push(
                                    Level::Error,
                                    "DETAIL_BROW_CUTOUT",
                                    format!(
                                        "层 `{key}` 已下发，但产物里没有材质 `{}`：\
                                         没有 alpha 镂空的眉毛会糊成实心色块",
                                        crate::brow_write::BROW_MATERIAL_NAME
                                    ),
                                ),
                                Some(mi) => {
                                    let m = &file.array("materials")[mi];
                                    let mode = m["alphaMode"].as_str().unwrap_or("OPAQUE");
                                    if mode != "MASK" {
                                        r.push(
                                            Level::Error,
                                            "DETAIL_BROW_CUTOUT",
                                            format!(
                                                "材质 `{}` 的 alphaMode={mode}，应为 `MASK`",
                                                crate::brow_write::BROW_MATERIAL_NAME
                                            ),
                                        );
                                    } else if m["alphaCutoff"].as_f64().map(|v| v > 0.0 && v < 1.0)
                                        != Some(true)
                                    {
                                        r.push(
                                            Level::Error,
                                            "DETAIL_BROW_CUTOUT",
                                            format!(
                                                "材质 `{}` 的 alphaCutoff={:?} 不在 (0,1)：\
                                                 阈值缺省按 0.5 读，显式写死等于关掉镂空",
                                                crate::brow_write::BROW_MATERIAL_NAME,
                                                m["alphaCutoff"]
                                            ),
                                        );
                                    }
                                    if m["doubleSided"].as_bool() != Some(true) {
                                        r.push(
                                            Level::Error,
                                            "DETAIL_BROW_ONE_SIDED",
                                            format!(
                                                "材质 `{}` 未标 doubleSided=true：\
                                                 背剔会让眉毛从侧后方整片消失",
                                                crate::brow_write::BROW_MATERIAL_NAME
                                            ),
                                        );
                                    }
                                }
                            }
                            // 擦除分工必须挂在契约里：脸皮贴图烤着旧眉，erase 缺失或强度为 0
                            // 就等于「承认会出现双层眉」——这是要披露的事，不是能默认的静默项。
                            let erase = &layer["erase"];
                            if erase["target"].as_str() != Some("brow") {
                                r.push(
                                    Level::Warn,
                                    "DETAIL_BROW_ERASE_MISSING",
                                    format!(
                                        "层 `{key}` 走几何路线但没有 `erase.target=brow`：\
                                         贴图旧眉不会被擦，网格眉边缘会露出原眉（双层眉）"
                                    ),
                                );
                            } else if erase["strength"].as_f64().unwrap_or(0.0) <= 0.0 {
                                r.push(
                                    Level::Warn,
                                    "DETAIL_BROW_ERASE_OFF",
                                    format!(
                                        "层 `{key}.erase.strength`=0：旧眉未擦除，\
                                         产物可见双层眉（若底图换成了无眉版本可忽略本条）"
                                    ),
                                );
                            }
                        }
                        let needs_decal = layer["needs_decal"].as_bool();
                        match needs_decal {
                            None => r.push(
                                Level::Error,
                                "DETAIL_NEEDS_DECAL_MISSING",
                                format!(
                                    "层 `{key}` 缺布尔 needs_decal：宿主不知道要不要自己落贴花"
                                ),
                            ),
                            Some(true) => {
                                decal_pending += 1;
                                if applied {
                                    // 标量已下发、纹理待贴花：这是合法中间态，但必须披露，
                                    // 否则会被读成"全都有了"。
                                    r.push(
                                        Level::Info,
                                        "DETAIL_PARTIAL",
                                        format!(
                                            "层 `{key}` 标量已下发但纹理需宿主贴花（needs_decal=true）：\
                                             完整外观依赖宿主 decal，本资产不含该贴图"
                                        ),
                                    );
                                }
                            }
                            Some(false) => {}
                        }
                        // 数值域 + round6 量化：域外 = 夹取漏做；非六位小数 = 产物会漂移。
                        for &(lkey, field, lo, hi) in domains.iter() {
                            if lkey != key {
                                continue;
                            }
                            let Some(v) = layer[field].as_f64() else {
                                continue;
                            };
                            if v < lo || v > hi {
                                r.push(
                                    Level::Error,
                                    "DETAIL_OUT_OF_DOMAIN",
                                    format!(
                                        "层 `{key}.{field}`={v} 越出 [{lo},{hi}]：\
                                         应在 emit 侧夹取并在 clamped[] 披露"
                                    ),
                                );
                            }
                            let scaled = v * 1e6;
                            if (scaled - scaled.round()).abs() > 1e-3 {
                                r.push(
                                    Level::Error,
                                    "DETAIL_PRECISION",
                                    format!(
                                        "层 `{key}.{field}`={v} 不是 6 位小数精度，\
                                         同一配方的产物将不可复现"
                                    ),
                                );
                            }
                        }
                        if key == "face_mark" {
                            let Some(op) = layer["opacity"].as_f64() else {
                                continue;
                            };
                            if !(0.0..=1.0).contains(&op) {
                                r.push(
                                    Level::Error,
                                    "DETAIL_OUT_OF_DOMAIN",
                                    format!("层 `face_mark.opacity`={op} 越出 [0,1]"),
                                );
                            }
                        }
                        // 区域：必须是合法枚举、去重、按枚举序——顺序不稳定会让
                        // 「同配方两次导出」字节不一致，破坏可复现承诺。
                        if let Some(regions) = layer.get("regions") {
                            match regions.as_array() {
                                None => r.push(
                                    Level::Error,
                                    "DETAIL_REGIONS",
                                    format!("层 `{key}.regions` 不是数组"),
                                ),
                                Some(arr) if arr.is_empty() => r.push(
                                    Level::Error,
                                    "DETAIL_REGIONS",
                                    format!("层 `{key}.regions` 为空数组：该细节无处可落"),
                                ),
                                Some(arr) => {
                                    let mut idx: Vec<usize> = Vec::new();
                                    for item in arr {
                                        let raw = item.as_str().unwrap_or("");
                                        match nh_customize::DetailRegion::parse(raw) {
                                            Some(rg) => idx.push(
                                                nh_customize::DetailRegion::ALL
                                                    .iter()
                                                    .position(|x| *x == rg)
                                                    .unwrap_or(0),
                                            ),
                                            None => r.push(
                                                Level::Error,
                                                "DETAIL_REGIONS",
                                                format!(
                                                    "层 `{key}.regions` 含非法值 `{raw}`；合法：{}",
                                                    nh_customize::DetailRegion::ALL
                                                        .iter()
                                                        .map(|x| x.as_str())
                                                        .collect::<Vec<_>>()
                                                        .join(" / ")
                                                ),
                                            ),
                                        }
                                    }
                                    if idx.windows(2).any(|w| w[0] >= w[1]) {
                                        r.push(
                                            Level::Error,
                                            "DETAIL_REGIONS_ORDER",
                                            format!(
                                                "层 `{key}.regions`={arr:?} 未按枚举序去重升序：\
                                                 顺序不稳会破坏同配方的字节复现"
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        // 颜色：srgb / hex / linear 三处必须同源（与瞳色同一条判据）。
                        if let Some(tint) = layer.get("tint").filter(|v| !v.is_null()) {
                            let mut srgb = [0u8; 3];
                            let mut ok = true;
                            for (i, slot) in srgb.iter_mut().enumerate() {
                                match tint["srgb"][i].as_u64() {
                                    Some(v) if v <= 255 => *slot = v as u8,
                                    _ => ok = false,
                                }
                            }
                            if !ok {
                                r.push(
                                    Level::Error,
                                    "DETAIL_TINT_SRGB",
                                    format!(
                                        "层 `{key}.tint.srgb` 不是 3 个 0..255 整数：{}",
                                        tint["srgb"]
                                    ),
                                );
                            } else {
                                let want_hex =
                                    format!("#{:02x}{:02x}{:02x}", srgb[0], srgb[1], srgb[2]);
                                if tint["hex"].as_str() != Some(want_hex.as_str()) {
                                    r.push(
                                        Level::Error,
                                        "DETAIL_TINT_HEX",
                                        format!(
                                            "层 `{key}.tint.hex`={:?} 与 srgb {want_hex} 不一致：\
                                             宿主两处取色会打架",
                                            tint["hex"]
                                        ),
                                    );
                                }
                                let mut worst = 0.0f32;
                                for (i, v) in srgb.iter().enumerate() {
                                    let want = nh_customize::srgb_to_linear(*v);
                                    let got = tint["linear"][i].as_f64().unwrap_or(f64::NAN);
                                    if !got.is_finite() {
                                        worst = f32::INFINITY;
                                        break;
                                    }
                                    worst = worst.max((got as f32 - want).abs());
                                }
                                if worst > 2e-3 {
                                    r.push(
                                        Level::Error,
                                        "DETAIL_TINT_LINEAR",
                                        format!(
                                            "层 `{key}.tint.linear` 与 srgb 的 IEC 61966-2-1 \
                                             换算相差 {worst:.5}：引擎按 linear 混算会偏色"
                                        ),
                                    );
                                }
                            }
                        }
                        // clamped 标记与 out_of_domain 码必须成对：说了夹取就要有记录，
                        // 有记录就要说是哪一层被夹了。
                        let marked = layer["clamped"].as_bool().unwrap_or(false);
                        let has_rec = d["clamped"]
                            .as_array()
                            .map(|a| {
                                a.iter().any(|c| {
                                    c["path"]
                                        .as_str()
                                        .map(|p| p.starts_with(&format!("{key}.")))
                                        .unwrap_or(false)
                                })
                            })
                            .unwrap_or(false);
                        match (code, marked) {
                            (nh_customize::DetailReasonCode::OutOfDomain, false) => r.push(
                                Level::Error,
                                "DETAIL_CLAMP_UNDISCLOSED",
                                format!(
                                    "层 `{key}` 用了 out_of_domain 码却没标 clamped=true：\
                                     上游无法反查是谁写错了配方"
                                ),
                            ),
                            (nh_customize::DetailReasonCode::OutOfDomain, true) if !has_rec => r.push(
                                Level::Error,
                                "DETAIL_CLAMP_UNDISCLOSED",
                                format!(
                                    "层 `{key}` 标了 clamped=true，但 detail.clamped[] 没有 \
                                     `{key}.*` 记录：夹取值不可追溯"
                                ),
                            ),
                            (c, true) if c != nh_customize::DetailReasonCode::OutOfDomain => r.push(
                                Level::Warn,
                                "DETAIL_CLAMP_WITHOUT_CODE",
                                format!(
                                    "层 `{key}` 标了 clamped=true，但 reason.code 不是 out_of_domain\
                                     （实为 `{}`）：夹取事实未被说明",
                                    c.as_str()
                                ),
                            ),
                            _ => {}
                        }
                    }

                    // clamped[] 的每条都必须能落到某个层上，且原值/终值都是有限数。
                    if let Some(clamps) = d["clamped"].as_array() {
                        for c in clamps {
                            let path = c["path"].as_str().unwrap_or("");
                            let owner = path.split('.').next().unwrap_or("");
                            if !map.contains_key(owner) {
                                r.push(
                                    Level::Error,
                                    "DETAIL_CLAMP_ORPHAN",
                                    format!(
                                        "detail.clamped[] 记录 `{path}` 找不到对应层：\
                                         说明该层已被省略却仍声明了夹取"
                                    ),
                                );
                            }
                            for f in ["input", "value"] {
                                if !c[f].as_f64().map(|v| v.is_finite()).unwrap_or(false) {
                                    r.push(
                                        Level::Error,
                                        "DETAIL_CLAMP_VALUE",
                                        format!("detail.clamped[] 的 `{path}.{f}` 不是有限数值"),
                                    );
                                }
                            }
                        }
                    }

                    // summary 是宿主/流水线唯一的计数来源，必须与 resolved 实测一致。
                    let sum = &d["summary"];
                    if sum["scalar_count"].as_u64() != Some(layer_count as u64) {
                        r.push(
                            Level::Error,
                            "DETAIL_SUMMARY_COUNT",
                            format!(
                                "summary.scalar_count={:?}，resolved 实际 {} 层：\
                                 计数漂移会让上游误判「细节没生效」",
                                sum["scalar_count"], layer_count
                            ),
                        );
                    }
                    if sum["decal_pending"].as_u64() != Some(decal_pending as u64) {
                        r.push(
                            Level::Error,
                            "DETAIL_SUMMARY_DECAL",
                            format!(
                                "summary.decal_pending={:?}，实测 needs_decal 层为 {decal_pending}",
                                sum["decal_pending"]
                            ),
                        );
                    }
                    if sum["decal_applied"].as_u64() != Some(0) {
                        r.push(
                            Level::Error,
                            "DETAIL_DECAL_CLAIMED",
                            format!(
                                "summary.decal_applied={:?}：本仓不产纹理、不做 CPU 合成，\
                                 声称已合成即虚假披露",
                                sum["decal_applied"]
                            ),
                        );
                    }
                    if sum["route"].as_str() != Some("param") {
                        r.push(
                            Level::Error,
                            "DETAIL_ROUTE",
                            format!(
                                "summary.route={:?}，D1 只走 param（材质参数降级）；\
                                 decal / hybrid 路线未实现，不得在契约里假称",
                                sum["route"]
                            ),
                        );
                    }
                    if layer_count > 0 {
                        r.push(
                            Level::Info,
                            "DETAIL_OK",
                            format!(
                                "细节层 {layer_count} 层全部带 reason 记账（route=param，\
                                 decal_pending={decal_pending}）"
                            ),
                        );
                    }
                }
            }
        }
        None => r.push(
            Level::Info,
            "DETAIL_ABSENT",
            "未声明 appearance.detail 段（细节层未启用），跳过细节契约校验".into(),
        ),
    }

    // 反向核对统一放在细节段之后做：`appearance.detail` 整体缺失时那段会跳过，
    // 而「写了睫毛几何却没写层」恰恰就是这种情形——并进循环等于让最该发现的情况逃检。
    verify_lash_backing(file, &mut r);
    verify_brow_backing(file, &mut r);

    verify_soft_chains(file, &nodes, &mut r);
    verify_spring_bone(file, &nodes, &mut r);

    Ok(r)
}

/// 睫毛的**反向**契约核验：从产物字节回推契约，堵住「几何在、账上没有」。
///
/// 为什么单起一段而不是并进细节层循环：`appearance.detail` 缺失时那段整体跳过，
/// 而「长了睫毛却没写层」正是这类情形；并进去等于让最该被发现的缺口逃过体检。
fn verify_lash_backing(file: &GlbFile, r: &mut VerifyReport) {
    let has_mesh = file
        .array("meshes")
        .iter()
        .any(|m| m["name"].as_str() == Some(crate::lash_write::LASH_MESH_NAME));
    if !has_mesh {
        return;
    }
    let booked = crate::extras::get(&file.json, "appearance")
        .and_then(|ap| ap.get("detail"))
        .and_then(|d| d.get("resolved"))
        .and_then(|res| res.get("lashes"))
        .is_some();
    if !booked {
        r.push(
            Level::Error,
            "DETAIL_LASH_UNBOOKED",
            format!(
                "产物含 mesh `{}`，但 appearance.detail.resolved 没有 `lashes` 层：\
                 几何没有凭据，重放时按契约合并会把睫毛抹掉",
                crate::lash_write::LASH_MESH_NAME
            ),
        );
    }
    // 拓扑指纹是「这撮睫毛长什么样」的唯一跨版本比对依据：睫毛不进基础 mesh 序列
    // （见 `OPTIONAL_MESHES`），没有指纹就无从判断两份资产的睫毛是否同款。
    let hashed = crate::topology::from_extras(file)
        .and_then(|v| v["lash_hash"].as_str().map(str::to_string))
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if hashed {
        r.push(
            Level::Info,
            "DETAIL_LASH_HASHED",
            "睫毛几何已记入拓扑指纹 `lash_hash`".into(),
        );
    } else {
        r.push(
            Level::Warn,
            "DETAIL_LASH_UNHASHED",
            format!(
                "产物含 mesh `{}`，但 topology.lash_hash 缺失：睫毛是唯一不进基础 mesh \
                 序列的附件层，缺指纹就无法判断两份资产「睫毛是否同款」",
                crate::lash_write::LASH_MESH_NAME
            ),
        );
    }
}

/// 眉毛的**反向**契约核验：从产物字节回推契约，堵住「几何在、账上没有」。
///
/// 与 `verify_lash_backing` 同构，但分开做：两层各自不进基础 mesh 序列
/// （见 `OPTIONAL_MESHES`），共用一段会把「眉有账、睫没账」的情形报成一条糊账。
fn verify_brow_backing(file: &GlbFile, r: &mut VerifyReport) {
    let has_mesh = file
        .array("meshes")
        .iter()
        .any(|m| m["name"].as_str() == Some(crate::brow_write::BROW_MESH_NAME));
    if !has_mesh {
        return;
    }
    let booked = crate::extras::get(&file.json, "appearance")
        .and_then(|ap| ap.get("detail"))
        .and_then(|d| d.get("resolved"))
        .and_then(|res| res.get("brow"))
        .is_some();
    if !booked {
        r.push(
            Level::Error,
            "DETAIL_BROW_UNBOOKED",
            format!(
                "产物含 mesh `{}`，但 appearance.detail.resolved 没有 `brow` 层：\
                 几何没有凭据，重放时按契约合并会把眉毛抹掉",
                crate::brow_write::BROW_MESH_NAME
            ),
        );
    }
    let hashed = crate::topology::from_extras(file)
        .and_then(|v| v["brow_hash"].as_str().map(str::to_string))
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if hashed {
        r.push(
            Level::Info,
            "DETAIL_BROW_HASHED",
            "眉毛几何已记入拓扑指纹 `brow_hash`".into(),
        );
    } else {
        r.push(
            Level::Warn,
            "DETAIL_BROW_UNHASHED",
            format!(
                "产物含 mesh `{}`，但 topology.brow_hash 缺失：眉毛不进基础 mesh 序列，\
                 缺指纹就无法判断两份资产「眉毛是否同款」",
                crate::brow_write::BROW_MESH_NAME
            ),
        );
    }
}

/// 软链契约核验：产物 mesh extras.nh_wardrobe 声明的多链分组，必须与骨上实际
/// 写入的 nh_soft_chain 记录逐条对齐，否则 DCC/引擎侧物理链会被静默拆错。
///
/// 只在产物确实声明了 soft_chains 时才计数（无头发/无软性件的产物不参与）。
fn verify_soft_chains(file: &GlbFile, nodes: &[Value], r: &mut VerifyReport) {
    /// 骨级软链记录：wearable → (group, groups, segments, stiffness, bone)
    use std::collections::BTreeMap;
    let mut bone_rec: BTreeMap<String, (String, u8, u8, u8, f32)> = BTreeMap::new();
    for n in nodes.iter() {
        let st = &n["extras"]["nh_soft_chain"];
        let Some(w) = st["wearable"].as_str() else {
            continue;
        };
        let Some(name) = n["name"].as_str() else {
            continue;
        };
        let g = st["group"].as_u64().unwrap_or(0) as u8;
        let gs = st["groups"].as_u64().unwrap_or(1) as u8;
        let seg = st["segments"].as_u64().unwrap_or(0) as u8;
        let stiff = st["stiffness"].as_f64().unwrap_or(0.0) as f32;
        bone_rec.insert(name.to_string(), (w.to_string(), g, gs, seg, stiff));
    }

    let meshes = file.array("meshes").to_vec();
    let mut checked = 0usize;
    let mut multi_checked = 0usize;
    for (mi, m) in meshes.iter().enumerate() {
        let ward = &m["extras"]["nh_wardrobe"];
        let Some(chains) = ward["soft_chains"].as_array() else {
            continue;
        };
        if chains.is_empty() {
            continue;
        }
        let id = ward["id"]
            .as_str()
            .or_else(|| ward["wearable"].as_str())
            .unwrap_or("?")
            .to_string();
        let declared = ward["soft_groups"]
            .as_u64()
            .map(|v| v as u8)
            .unwrap_or(chains.len() as u8);
        checked += 1;
        r.checks += 1;
        if declared as usize > 1 {
            multi_checked += 1;
        }
        if declared as usize != chains.len() {
            r.push(
                Level::Error,
                "SOFT_CHAIN_GROUP_COUNT_DRIFT",
                format!(
                    "mesh[{mi}]（{id}）声明 soft_groups = {declared}，但 soft_chains 实际有 {} 条链：\
                     分组数与链数不一致，引擎侧会少建/多建物理链",
                    chains.len()
                ),
            );
        }

        let mut seen_groups: std::collections::BTreeSet<u8> = Default::default();
        let mut seen_bones: std::collections::BTreeMap<String, u8> = Default::default();
        for (ci, c) in chains.iter().enumerate() {
            let g = c["group"].as_u64().unwrap_or(u64::MAX);
            if g > u8::MAX as u64 {
                r.push(
                    Level::Error,
                    "SOFT_CHAIN_GROUP_MISSING",
                    format!("mesh[{mi}]（{id}）soft_chains[{ci}] 未写 group 字段：多链无法归组"),
                );
                continue;
            }
            let g = g as u8;
            if !seen_groups.insert(g) {
                r.push(
                    Level::Error,
                    "SOFT_CHAIN_GROUP_DUP",
                    format!("mesh[{mi}]（{id}）soft_chains 里组号 {g} 重复：两条链会抢同一批顶点"),
                );
            }
            if g >= declared {
                r.push(
                    Level::Error,
                    "SOFT_CHAIN_GROUP_OUT_OF_RANGE",
                    format!(
                        "mesh[{mi}]（{id}）soft_chains[{ci}] 组号 {g} 超出声明分组数 {declared}"
                    ),
                );
            }
            let Some(bones) = c["bones"].as_array() else {
                r.push(
                    Level::Error,
                    "SOFT_CHAIN_EMPTY",
                    format!("mesh[{mi}]（{id}）soft_chains[{ci}] 没有 bones 数组"),
                );
                continue;
            };
            if bones.is_empty() {
                r.push(
                    Level::Error,
                    "SOFT_CHAIN_EMPTY",
                    format!("mesh[{mi}]（{id}）soft_chains[{ci}] 的 bones 为空：该组物理链不存在"),
                );
                continue;
            }
            let segs = c["segments"].as_u64().unwrap_or(bones.len() as u64);
            if segs as usize != bones.len() {
                r.push(
                    Level::Error,
                    "SOFT_CHAIN_SEGMENT_DRIFT",
                    format!(
                        "mesh[{mi}]（{id}）soft_chains[{ci}]（组 {g}）声明 segments = {segs}，\
                         实际骨数 {}：链长不一致会让摆动包络整体偏移",
                        bones.len()
                    ),
                );
            }
            for b in bones.iter() {
                let Some(name) = b.as_str() else { continue };
                if let Some(prev) = seen_bones.insert(name.to_string(), g) {
                    r.push(
                        Level::Error,
                        "SOFT_CHAIN_BONE_SHARED",
                        format!(
                            "mesh[{mi}]（{id}）骨 {name} 同时出现在组 {prev} 与组 {g}：\
                             同一根骨被两条链驱动，权重会互相拉扯"
                        ),
                    );
                }
                match bone_rec.get(name) {
                    None => r.push(
                        Level::Error,
                        "SOFT_CHAIN_BONE_MISSING",
                        format!(
                            "mesh[{mi}]（{id}）soft_chains[{ci}] 引用的骨 {name} 在 nodes 里不存在\
                             或没有 nh_soft_chain 记录：物理链会断在悬空骨骼上"
                        ),
                    ),
                    Some((w, bg, bgs, bseg, _)) => {
                        if w != &id {
                            r.push(
                                Level::Error,
                                "SOFT_CHAIN_BONE_OWNER_DRIFT",
                                format!(
                                    "mesh[{mi}]（{id}）引用的骨 {name} 记录的 wearable 是 {w}：\
                                     跨件占用骨链"
                                ),
                            );
                        }
                        if *bg != g {
                            r.push(
                                Level::Error,
                                "SOFT_CHAIN_BONE_GROUP_DRIFT",
                                format!(
                                    "mesh[{mi}]（{id}）骨 {name} 记录的组号是 {bg}，\
                                     但链 soft_chains[{ci}] 声明组 {g}：骨归属与链归属不一致"
                                ),
                            );
                        }
                        if *bgs != declared {
                            r.push(
                                Level::Error,
                                "SOFT_CHAIN_BONE_GROUPS_DRIFT",
                                format!(
                                    "mesh[{mi}]（{id}）骨 {name} 记录的 groups 是 {bgs}，\
                                     与声明的 {declared} 不一致"
                                ),
                            );
                        }
                        if *bseg as usize != bones.len() {
                            r.push(
                                Level::Error,
                                "SOFT_CHAIN_BONE_SEGMENT_DRIFT",
                                format!(
                                    "mesh[{mi}]（{id}）骨 {name} 记录的 segments 是 {bseg}，\
                                     但所在链有 {} 节",
                                    bones.len()
                                ),
                            );
                        }
                    }
                }
            }
        }

        // 组号必须从 0 连续铺满，否则中间空组说明分组依据退化（顶点分布过偏）
        if !seen_groups.is_empty() {
            let missing: Vec<u8> = (0..declared).filter(|g| !seen_groups.contains(g)).collect();
            if !missing.is_empty() {
                r.push(
                    Level::Error,
                    "SOFT_CHAIN_GROUP_GAP",
                    format!(
                        "mesh[{mi}]（{id}）声明 {declared} 组，但组 {missing:?} 没有链：\
                         多链分组未铺满（顶点分布过偏应显式回落为 1 组，不能留空组）"
                    ),
                );
            }
        }
    }

    r.soft_chains = checked;
    r.soft_multi_chains = multi_checked;
    if checked == 0 {
        // 有 VRMC_springBone 但没有 mesh 级 soft_chains 声明：软链是存在的，
        // 只是没有「多链分组」契约可核验。旧文案说「无软链声明/非软性件」
        // 会让体检结果和 SPRING_BONE_OK 自相矛盾。
        let has_spring = file
            .json
            .get("extensions")
            .and_then(|e| e.get("VRMC_springBone"))
            .is_some();
        if has_spring {
            r.push(
                Level::Info,
                "SOFT_CHAIN_SPRING_ONLY",
                "未声明 mesh 级 soft_chains；已检测到 VRMC_springBone，软链骨按 spring 契约核验，跳过多链分组核验".into(),
            );
        } else {
            r.push(
                Level::Info,
                "SOFT_CHAIN_ABSENT",
                "无软链声明（非软性件），跳过软链多链契约核验".into(),
            );
        }
    } else {
        r.checks += 1;
        if multi_checked == 0 {
            r.push(
                Level::Info,
                "SOFT_CHAIN_SINGLE_ONLY",
                format!("{checked} 件软性件全部为单链（groups = 1），多链核验仅做骨架一致性"),
            );
        }
    }
}

/// `VRMC_springBone` 契约核验（P3）。
///
/// 软链骨写进 GLB 只是「骨架有这几根骨」，引擎要它摆起来还得有物理扩展。
/// 四类病都会让头发在宿主里表现不对，且都不会在几何体检里暴露：
/// 1. 有软链骨却没有扩展 → 资产进 Unity/three.js 是静止硬壳；
/// 2. 一条 spring 里混了不同软性件/不同组的骨 → 两组摆动互相拖拽，姿态被拽平；
/// 3. 软链骨漏挂或一条骨被两条 spring 重复挂 → 漏挂的那节不动，重复挂的双倍受力；
/// 4. colliderGroups 引用越界或组内无碰撞体 → 等于没有碰撞，发梢照样穿肩。
fn verify_spring_bone(file: &GlbFile, nodes: &[Value], r: &mut VerifyReport) {
    use std::collections::{BTreeMap, BTreeSet};
    // 骨名 → (wearable, group)
    let mut bone_rec: BTreeMap<String, (String, u8)> = BTreeMap::new();
    for n in nodes {
        let st = &n["extras"]["nh_soft_chain"];
        let (Some(w), Some(name)) = (st["wearable"].as_str(), n["name"].as_str()) else {
            continue;
        };
        let g = st["group"].as_u64().unwrap_or(0) as u8;
        bone_rec.insert(name.to_string(), (w.to_string(), g));
    }
    if bone_rec.is_empty() {
        return;
    }
    r.checks += 1;
    let ext = &file.json["extensions"][crate::springbone::VRMC_SPRING_BONE];
    if ext.is_null() {
        r.push(
            Level::Error,
            "SPRING_BONE_MISSING",
            format!(
                "{} 根软链骨没有任何 VRMC_springBone 扩展：进引擎后头发是静止硬壳，\
                 动作/物理下完全不摆",
                bone_rec.len()
            ),
        );
        return;
    }
    let used_ok = file.json["extensionsUsed"]
        .as_array()
        .map(|a| {
            a.iter()
                .any(|v| v.as_str() == Some(crate::springbone::VRMC_SPRING_BONE))
        })
        .unwrap_or(false);
    if !used_ok {
        r.push(
            Level::Error,
            "SPRING_BONE_NOT_IN_USED",
            "extensions 写了 VRMC_springBone，但 extensionsUsed 未登记：\
             部分加载器会直接忽略整个扩展"
                .to_string(),
        );
    }

    let colliders = ext["colliders"].as_array().cloned().unwrap_or_default();
    let groups = ext["colliderGroups"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // colliderGroups 引用有效性
    for (gi, g) in groups.iter().enumerate() {
        let idxs = g["colliders"].as_array().cloned().unwrap_or_default();
        if idxs.is_empty() {
            r.push(
                Level::Error,
                "SPRING_COLLIDER_GROUP_EMPTY",
                format!("colliderGroups[{gi}] 为空：该组等于没有碰撞"),
            );
        }
        for c in idxs {
            let bad = c
                .as_u64()
                .map(|v| v as usize >= colliders.len())
                .unwrap_or(true);
            if bad {
                r.push(
                    Level::Error,
                    "SPRING_COLLIDER_GROUP_DANGLING",
                    format!(
                        "colliderGroups[{gi}] 引用了不存在的碰撞体 {c}（colliders 共 {} 个）",
                        colliders.len()
                    ),
                );
            }
        }
    }
    if colliders.is_empty() {
        r.push(
            Level::Error,
            "SPRING_COLLIDER_ABSENT",
            "VRMC_springBone 未写任何碰撞体：发梢会穿头穿肩".to_string(),
        );
    }

    let springs = ext["springs"].as_array().cloned().unwrap_or_default();
    if springs.is_empty() {
        r.push(
            Level::Error,
            "SPRING_ABSENT",
            "VRMC_springBone 存在但 springs 为空：物理不生效".to_string(),
        );
        return;
    }
    let mut wired: BTreeSet<String> = BTreeSet::new();
    let mut shared: BTreeSet<String> = BTreeSet::new();
    let mut owner_in_spring: BTreeMap<String, (String, u8)> = BTreeMap::new();
    for (si, sp) in springs.iter().enumerate() {
        let name = sp["name"].as_str().unwrap_or("?");
        let joints = sp["joints"].as_array().cloned().unwrap_or_default();
        r.checks += 1;
        if joints.is_empty() {
            r.push(
                Level::Error,
                "SPRING_JOINT_EMPTY",
                format!("springs[{si}]（{name}）joints 为空：该链物理不生效"),
            );
        } else if joints.len() == 1 {
            r.push(
                Level::Info,
                "SPRING_JOINT_SINGLE",
                format!(
                    "springs[{si}]（{name}）只有 1 节骨（短饰件/发饰）：可摆动但摆幅受限，符合资产形态"
                ),
            );
        }
        // 组内引用有效性
        for g in sp["colliderGroups"].as_array().cloned().unwrap_or_default() {
            if g.as_u64()
                .map(|v| v as usize >= groups.len())
                .unwrap_or(true)
            {
                r.push(
                    Level::Error,
                    "SPRING_COLLIDER_GROUP_OUT_OF_RANGE",
                    format!(
                        "springs[{si}]（{name}）引用了不存在的碰撞体组 {g}（共 {} 组）",
                        groups.len()
                    ),
                );
            }
        }
        // 同 spring 内骨必须同件同组
        let mut owners: BTreeSet<(String, u8)> = BTreeSet::new();
        for j in &joints {
            let Some(ni) = j.as_u64().map(|v| v as usize) else {
                continue;
            };
            let Some(node) = nodes.get(ni) else {
                r.push(
                    Level::Error,
                    "SPRING_JOINT_DANGLING",
                    format!("springs[{si}]（{name}）引用了不存在的节点 {ni}"),
                );
                continue;
            };
            let Some(bone) = node["name"].as_str() else {
                continue;
            };
            let Some(rec) = bone_rec.get(bone) else {
                r.push(
                    Level::Error,
                    "SPRING_JOINT_NOT_SOFT",
                    format!("springs[{si}]（{name}）挂了非软链骨 `{bone}`：物理会拽动无关骨骼"),
                );
                continue;
            };
            owners.insert(rec.clone());
            if !wired.insert(bone.to_string()) {
                shared.insert(bone.to_string());
            }
            owner_in_spring.insert(bone.to_string(), rec.clone());
        }
        if owners.len() > 1 {
            let list: Vec<String> = owners.iter().map(|(w, g)| format!("{w}/组{g}")).collect();
            r.push(
                Level::Error,
                "SPRING_JOINT_GROUP_MIXED",
                format!(
                    "springs[{si}]（{name}）把 {} 个不同软性件/组的骨串成一条链（{}）：\
                     各组摆动会互相拖拽，姿态被拽平",
                    owners.len(),
                    list.join("、")
                ),
            );
        }
    }
    if !shared.is_empty() {
        r.push(
            Level::Error,
            "SPRING_JOINT_SHARED",
            format!(
                "{} 根软链骨被多条 spring 重复挂载（例：{}）：受力翻倍，摆动幅度失真",
                shared.len(),
                shared
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("、")
            ),
        );
    }
    let uncovered: Vec<&String> = bone_rec.keys().filter(|b| !wired.contains(*b)).collect();
    if !uncovered.is_empty() {
        r.push(
            Level::Error,
            "SPRING_CHAIN_UNCOVERED",
            format!(
                "{} 根软链骨未挂进任何 spring（例：{}）：这几节在引擎里静止不动，链会被拉断",
                uncovered.len(),
                uncovered
                    .iter()
                    .take(3)
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            ),
        );
    }
    if uncovered.is_empty() && shared.is_empty() {
        let names: Vec<&str> = springs.iter().filter_map(|s| s["name"].as_str()).collect();
        r.push(
            Level::Info,
            "SPRING_BONE_OK",
            format!(
                "物理弹簧 {} 条链 / {} 根软链骨全部挂载 / {} 个碰撞体（{} 组，胶囊按骨段长派生，                 随体型自适应）；链名：{}",
                springs.len(),
                wired.len(),
                colliders.len(),
                groups.len(),
                names.join("、")
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(json: String, bin: Vec<u8>) -> Vec<u8> {
        let mut jb = json.into_bytes();
        while !jb.len().is_multiple_of(4) {
            jb.push(b' ');
        }
        let mut bb = bin;
        while !bb.len().is_multiple_of(4) {
            bb.push(0);
        }
        let total = 12 + 8 + jb.len() + 8 + bb.len();
        let mut out = Vec::new();
        out.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(jb.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
        out.extend_from_slice(&jb);
        out.extend_from_slice(&(bb.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        out.extend_from_slice(&bb);
        out
    }

    /// 3 顶点、joints=[1,2]（skin 局部索引），按给定组件类型与权重打包成最小 GLB。
    fn skinned_glb(joint_ctype: u32, joint_raw: &[u8], weights: [f32; 4]) -> GlbFile {
        let mut bin = vec![0u8; 128]; // 2×MAT4 IBM
        let j_off = bin.len();
        bin.extend_from_slice(joint_raw);
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let j_len = bin.len() - j_off;
        let w_off = bin.len();
        for _ in 0..3 {
            for w in weights {
                bin.extend_from_slice(&w.to_le_bytes());
            }
        }
        let w_len = bin.len() - w_off;
        let p_off = bin.len();
        for v in [0.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 2.0, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let p_len = bin.len() - p_off;
        let json = format!(
            r#"{{
  "asset": {{"version": "2.0"}},
  "nodes": [{{"name":"head"}}, {{"name":"j0"}}, {{"name":"j1"}},
            {{"name":"Body","mesh":0,"skin":0}}],
  "skins": [{{"joints":[1,2],"inverseBindMatrices":0}}],
  "meshes": [{{"primitives":[{{"attributes":{{"POSITION":3,"JOINTS_0":1,"WEIGHTS_0":2}}}}]}}],
  "bufferViews": [
    {{"buffer":0,"byteOffset":0,"byteLength":128}},
    {{"buffer":0,"byteOffset":{j_off},"byteLength":{j_len}}},
    {{"buffer":0,"byteOffset":{w_off},"byteLength":{w_len}}},
    {{"buffer":0,"byteOffset":{p_off},"byteLength":{p_len}}}
  ],
  "accessors": [
    {{"bufferView":0,"componentType":5126,"count":2,"type":"MAT4"}},
    {{"bufferView":1,"componentType":{joint_ctype},"count":3,"type":"VEC4"}},
    {{"bufferView":2,"componentType":5126,"count":3,"type":"VEC4"}},
    {{"bufferView":3,"componentType":5126,"count":3,"type":"VEC3"}}
  ]
}}"#
        );
        GlbFile::from_bytes(&wrap(json, bin)).expect("glb")
    }

    fn codes(r: &VerifyReport) -> Vec<&'static str> {
        r.issues.iter().map(|i| i.code).collect()
    }

    /// 只带参数声明表的最小 GLB：验证第 7 段（id 唯一性）能独立触发。
    fn decl_glb(items: serde_json::Value) -> GlbFile {
        let json = format!(
            r#"{{
  "asset": {{"version": "2.0"}},
  "nodes": [{{"name":"head"}}],
  "extras": {{"neohuman": {{"parameters": {{
    "schema": "{}",
    "count": {},
    "groups": [{{"set":"face_shape","group":"g","params":{}}}],
    "items": {}
  }}}}}}
}}"#,
            crate::params::PARAM_DECL_SCHEMA,
            items.as_array().map(Vec::len).unwrap_or(0),
            items.as_array().map(Vec::len).unwrap_or(0),
            items
        );
        GlbFile::from_bytes(&wrap(json, Vec::new())).expect("glb")
    }

    fn decl_item(id: &str, set: &str, ch: &str) -> Value {
        serde_json::json!({
            "id": id, "label": id, "set": set, "group": "g",
            "type": "float", "channel": ch,
            "min": 0.0, "max": 1.0, "default": 0.5,
        })
    }

    #[test]
    fn verify_flags_duplicate_param_ids_across_sets() {
        let file = decl_glb(serde_json::json!([
            decl_item("chin_width", "face_shape", "bone"),
            decl_item("chin_width", "body_shape", "morph"),
        ]));
        let r = verify_glb(&file).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"PARAM_DECL_DUP_ID"), "{c:?}");
        assert!(!r.ok(), "重名参数必须判不合格");
    }

    #[test]
    fn verify_accepts_unique_param_decl() {
        let file = decl_glb(serde_json::json!([
            decl_item("chin_width", "face_shape", "bone"),
            decl_item("overall_height", "body_shape", "root"),
        ]));
        let r = verify_glb(&file).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"PARAM_DECL_OK"), "{c:?}");
        assert!(!c.contains(&"PARAM_DECL_DUP_ID"), "{c:?}");
        assert_eq!(r.errors(), 0, "{:?}", r.issues);
    }

    #[test]
    fn verify_skips_param_decl_when_absent() {
        // nh-asset/2 老资产没有 parameters 段：只记 Info，不得判不合格
        let file = skinned_glb(
            5121,
            &[0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0],
            [0.5, 0.5, 0.0, 0.0],
        );
        let r = verify_glb(&file).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"PARAM_DECL_ABSENT"), "{c:?}");
        assert!(!c.contains(&"PARAM_DECL_EMPTY"), "{c:?}");
    }

    #[test]
    fn flags_float_joints_overflow_and_weight_drift() {
        // 浮点 JOINTS_0 + 索引 7 越界（joints 只有 2 个）+ 权重和 0.9
        let mut raw = Vec::new();
        for _ in 0..3 {
            for v in [7u32, 0, 0, 0] {
                raw.extend_from_slice(&(v as f32).to_le_bytes());
            }
        }
        let file = skinned_glb(5126, &raw, [0.9, 0.0, 0.0, 0.0]);
        let r = verify_glb(&file).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"JOINTS_COMPONENT_TYPE"), "{c:?}");
        assert!(c.contains(&"JOINT_INDEX_OVERFLOW"), "{c:?}");
        assert!(c.contains(&"WEIGHT_NOT_NORMALIZED"), "{c:?}");
    }

    #[test]
    fn accepts_unsigned_joints_and_normalized_weights() {
        let mut raw = Vec::new();
        for (a, b) in [(0u8, 1u8), (0, 1), (0, 1)] {
            raw.extend_from_slice(&[a, b, 0, 0]);
        }
        let file = skinned_glb(5121, &raw, [0.5, 0.5, 0.0, 0.0]);
        let r = verify_glb(&file).expect("verify");
        let c = codes(&r);
        assert!(!c.contains(&"JOINTS_COMPONENT_TYPE"), "{c:?}");
        assert!(!c.contains(&"JOINT_INDEX_OVERFLOW"), "{c:?}");
        assert!(!c.contains(&"WEIGHT_NOT_NORMALIZED"), "{c:?}");
    }

    #[test]
    fn body_namespace_morphs_are_exempt_from_off_face_check() {
        // 体型通道（nh_body_* / body_* / 词段 body）判为豁免；表情与无关命名不豁免
        for n in [
            "nh_body_height",
            "nh_body__head_size",
            "body_chest_width",
            "body.muscle",
            "Body_Fat",
            "morph.body.belly",
        ] {
            assert!(is_body_shape_morph(n), "{n} 应属体型命名空间");
        }
        for n in [
            "smile_l",
            "face_body_lift",
            "bodyguard_pose",
            "brow_down",
            "nh_face_jaw_open",
        ] {
            assert!(!is_body_shape_morph(n), "{n} 不属体型命名空间");
        }
    }

    /// 给最小 GLB 注入 `extras.neohuman.body_shape`，供体型通道守卫单测复用。
    fn with_body_shape(bs: Value) -> GlbFile {
        let file = skinned_glb(
            5121,
            &[0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0],
            [0.5, 0.5, 0.0, 0.0],
        );
        let mut json = file.json.clone();
        json["extras"] = serde_json::json!({ "neohuman": { "body_shape": bs } });
        GlbFile {
            json,
            bin: file.bin.clone(),
            version: file.version,
        }
    }

    #[test]
    fn body_bone_writes_are_fatal() {
        let r = verify_glb(&with_body_shape(serde_json::json!({
            "bones": ["thigh_l", "calf_l"],
            "bone_writes": 2,
            "root_scale": { "factor": 1.02, "applied_by": "runtime" },
            "morphs": [{ "name": "nh_body_leg_length", "weight": 0.2 }],
        })))
        .expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"BODY_BONE_WRITES"), "{c:?}");
        assert!(!r.ok(), "体型写骨骼必须判不合格");
        assert!(!c.contains(&"BODY_CHANNEL_OK"), "{c:?}");
    }

    #[test]
    fn body_bake_only_channel_is_clean() {
        let r = verify_glb(&with_body_shape(serde_json::json!({
            "bones": [],
            "bone_writes": 0,
            "root_scale": { "factor": 1.0657, "applied_by": "runtime" },
            "morphs": [{ "name": "nh_body_leg_length", "weight": 0.2 }],
        })))
        .expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"BODY_CHANNEL_OK"), "{c:?}");
        assert!(!c.contains(&"BODY_BONE_WRITES"), "{c:?}");
    }

    #[test]
    fn body_collision_must_match_shape_and_floor() {
        let ok = serde_json::json!({
            "bones": [],
            "bone_writes": 0,
            "root_scale": { "factor": 1.0657, "target_height_m": 2.08, "applied_by": "runtime" },
            "morphs": [{ "name": "nh_body_leg_length", "weight": 0.2 }],
            "field_frame": { "foot_y": -0.02 },
            "collision": {
                "height_m": 2.08, "radius_m": 0.24, "half_height_m": 0.80,
                "center_y_m": 1.02, "base_y_m": -0.02,
            },
        });
        let c = codes(&verify_glb(&with_body_shape(ok)).expect("verify"));
        for bad in [
            "BODY_COLLISION_MISSING",
            "BODY_COLLISION_DEGENERATE",
            "BODY_COLLISION_INCONSISTENT",
            "BODY_COLLISION_HEIGHT_MISMATCH",
            "BODY_COLLISION_FLOATING",
        ] {
            assert!(!c.contains(&bad), "自洽胶囊被误报 {bad}: {c:?}");
        }

        // 身高改了但胶囊没跟上 → 物理与视觉脱节，必须报错
        let stale = serde_json::json!({
            "bones": [],
            "bone_writes": 0,
            "root_scale": { "factor": 0.7277, "target_height_m": 1.42, "applied_by": "runtime" },
            "morphs": [],
            "field_frame": { "foot_y": -0.02 },
            "collision": {
                "height_m": 2.08, "radius_m": 0.24, "half_height_m": 0.80,
                "center_y_m": 1.02, "base_y_m": -0.02,
            },
        });
        let c = codes(&verify_glb(&with_body_shape(stale)).expect("verify"));
        assert!(c.contains(&"BODY_COLLISION_HEIGHT_MISMATCH"), "{c:?}");

        // 胶囊悬空 5cm：角色会浮在地面上
        let floating = serde_json::json!({
            "bones": [],
            "bone_writes": 0,
            "root_scale": { "factor": 1.0657, "target_height_m": 2.08, "applied_by": "runtime" },
            "morphs": [],
            "field_frame": { "foot_y": -0.02 },
            "collision": {
                "height_m": 2.08, "radius_m": 0.24, "half_height_m": 0.80,
                "center_y_m": 1.07, "base_y_m": 0.03,
            },
        });
        let c = codes(&verify_glb(&with_body_shape(floating)).expect("verify"));
        assert!(c.contains(&"BODY_COLLISION_FLOATING"), "{c:?}");
    }

    #[test]
    fn body_morph_namespace_and_in_asset_root_scale_are_flagged() {
        let r = verify_glb(&with_body_shape(serde_json::json!({
            "bones": [],
            "bone_writes": 0,
            "root_scale": { "factor": 1.02, "applied_by": "asset" },
            "morphs": [{ "name": "leg_length", "weight": 0.2 }],
        })))
        .expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"BODY_MORPH_NAMESPACE"), "{c:?}");
        assert!(c.contains(&"BODY_ROOT_APPLIED_IN_ASSET"), "{c:?}");
    }

    /// 同名通道会挂在多个 mesh 上（身体的 `nh_body_*` 也随服装 mesh 一起导出），
    /// 服装那一路位移常常是 0；死通道必须按通道名跨 mesh 合并后判，不能单 mesh 判死。
    #[test]
    fn verify_merges_same_channel_across_meshes() {
        let mut bin: Vec<u8> = Vec::new();
        for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0.0f32, 0.01, 0.0, 0.0, 0.02, 0.0, 0.0, 0.03, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for _ in 0..9 {
            bin.extend_from_slice(&0.0f32.to_le_bytes());
        }
        let json = r#"{
  "asset": {"version": "2.0"},
  "nodes": [{"name":"head"}, {"name":"Body","mesh":0}, {"name":"Tee","mesh":1}],
  "meshes": [
    {"name":"body","extras":{"targetNames":["nh_body_foot_length"]},
     "primitives":[{"attributes":{"POSITION":0},"targets":[{"POSITION":1}]}]},
    {"name":"tee","extras":{"targetNames":["nh_body_foot_length"]},
     "primitives":[{"attributes":{"POSITION":0},"targets":[{"POSITION":2}]}]}
  ],
  "bufferViews": [
    {"buffer":0,"byteOffset":0,"byteLength":36},
    {"buffer":0,"byteOffset":36,"byteLength":36},
    {"buffer":0,"byteOffset":72,"byteLength":36}
  ],
  "accessors": [
    {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},
    {"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"},
    {"bufferView":2,"componentType":5126,"count":3,"type":"VEC3"}
  ]
}"#;
        let file = GlbFile::from_bytes(&wrap(json.to_string(), bin)).expect("glb");
        let r = verify_glb(&file).expect("verify");
        let c = codes(&r);
        assert!(
            !c.contains(&"MORPH_EMPTY"),
            "另一 mesh 上同通道是活的，不该判死通道：{c:?}"
        );
    }

    /// 只带服装 clearance 契约的最小 GLB：验证 H-1 安全阀的告警口径。
    fn clearance_glb(pieces: Value) -> GlbFile {
        let json = format!(
            r#"{{
  "asset": {{"version": "2.0"}},
  "nodes": [{{"name":"head"}}],
  "extras": {{"neohuman": {{"wardrobe": {{"clearance": {{"pieces": {pieces}}}}}}}}}
}}"#
        );
        GlbFile::from_bytes(&wrap(json, Vec::new())).expect("glb")
    }

    fn piece(id: &str, total: f64, exempt: f64) -> Value {
        serde_json::json!({
            "id": id,
            "points": total,
            "inner_exempt_points": exempt,
            "inner_exempt_ratio": ((exempt / total) * 1e6).round() / 1e6,
        })
    }

    #[test]
    fn warns_but_never_errors_when_inner_exempt_ratio_exceeds_cap() {
        // 单件豁免占比 75%：外露面判定的前提已经失效，必须告警；但不得让导出失败。
        let r = verify_glb(&clearance_glb(serde_json::json!([
            piece("toufa_long_01", 1000.0, 750.0),
            piece("toushi_01", 1000.0, 200.0),
        ])))
        .expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"CLEARANCE_INNER_EXEMPT_OVERLOAD"), "{c:?}");
        assert!(!c.contains(&"CLEARANCE_INNER_EXEMPT_OK"), "{c:?}");
        assert!(r.ok(), "安全阀只告警，不得升级为 error：{c:?}");
        assert!(r.warns() >= 1);
        let detail = r
            .issues
            .iter()
            .find(|i| i.code == "CLEARANCE_INNER_EXEMPT_OVERLOAD")
            .map(|i| i.detail.clone())
            .unwrap_or_default();
        assert!(detail.contains("toufa_long_01"), "必须点名具体件：{detail}");
        assert!(
            !detail.contains("toushi_01"),
            "未超标的件不该被点名：{detail}"
        );
    }

    #[test]
    fn accepts_inner_exempt_ratio_within_cap() {
        let r = verify_glb(&clearance_glb(serde_json::json!([
            piece("toufa_long_01", 1000.0, 452.0),
            piece("masheng_01", 1000.0, 600.0),
        ])))
        .expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"CLEARANCE_INNER_EXEMPT_OK"), "{c:?}");
        assert!(!c.contains(&"CLEARANCE_INNER_EXEMPT_OVERLOAD"), "{c:?}");
        assert!(r.ok());
    }

    /// 头部附件件：`min_signed` 传毫米，`push_max_mm` 传毫米。
    fn head_piece(id: &str, min_signed_mm: f64, push_max_mm: f64) -> Value {
        serde_json::json!({
            "id": id,
            "head_attachment": true,
            "points": 1000,
            "min_signed": min_signed_mm / 1000.0,
            "inside_count": 0,
            "inner_exempt_points": 400,
            "inner_exempt_ratio": 0.4,
            "reshape": { "push_max_mm": push_max_mm, "push_p95_mm": 12.0, "outliers": 0 },
        })
    }

    fn detail_of(r: &VerifyReport, code: &str) -> String {
        r.issues
            .iter()
            .find(|i| i.code == code)
            .map(|i| i.detail.clone())
            .unwrap_or_default()
    }

    fn level_of(r: &VerifyReport, code: &str) -> Option<Level> {
        r.issues.iter().find(|i| i.code == code).map(|i| i.level)
    }

    // ---- H-9：第 13 段「细节层契约（nh-detail/2）」单测 ----------------------

    /// 用真实解析链造 `detail` 段：字段名/默认值与实现同源，扩层时夹具自动跟上。
    fn real_detail(input: Value) -> Value {
        let (section, unknown) = nh_customize::detail_section(&input, &|_| false).expect("解析");
        assert!(unknown.is_empty(), "夹具不应产生未知字段：{unknown:?}");
        section.expect("应生成 detail 段")
    }

    /// 合规的睫毛材质：MASK + 显式 cutoff + baseColorTexture + 双面。
    fn lash_material_ok() -> Value {
        serde_json::json!({
            "name": crate::lash_write::LASH_MATERIAL_NAME,
            "alphaMode": "MASK",
            "alphaCutoff": 0.5,
            "doubleSided": true,
            "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}},
        })
    }

    /// 在最小 GLB 上追加顶层段（`meshes` / `materials` / `extras`）。
    fn glb_with(detail: Value, extra: Value) -> GlbFile {
        let mut json = detail_glb(detail).json;
        let obj = json.as_object_mut().expect("对象");
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            obj.insert(k, v);
        }
        GlbFile::from_bytes(&wrap(json.to_string(), Vec::new())).expect("glb")
    }

    /// 睫毛几何的最小实体：一个 `nh_lash` mesh（可选配材质）。
    fn lash_mesh_extra(mat: Option<Value>) -> Value {
        let mut o = serde_json::json!({
            "meshes": [{
                "name": crate::lash_write::LASH_MESH_NAME,
                "primitives": [{"attributes": {}, "material": 0}],
            }],
        });
        if let Some(m) = mat {
            o["materials"] = serde_json::json!([m]);
        }
        o
    }

    #[test]
    fn lash_layer_backed_by_cutout_geometry_passes() {
        let d = real_detail(serde_json::json!({"lashes": {"style": "natural", "length": 0.6}}));
        let r =
            verify_glb(&glb_with(d, lash_mesh_extra(Some(lash_material_ok())))).expect("verify");
        let c = codes(&r);
        assert!(
            c.contains(&"DETAIL_LASH_GEOMETRY"),
            "应确认几何已下发：{c:?}"
        );
        assert!(!c.contains(&"DETAIL_LASH_UNBACKED"), "{c:?}");
        assert!(!c.contains(&"DETAIL_LASH_CUTOUT"), "{c:?}");
        assert!(!c.contains(&"DETAIL_LASH_UNBOOKED"), "{c:?}");
        // 没写拓扑指纹的产物必须被点名：睫毛不进基础 mesh 序列，只能靠 lash_hash 比对。
        assert_eq!(
            level_of(&r, "DETAIL_LASH_UNHASHED"),
            Some(Level::Warn),
            "{c:?}"
        );
    }

    #[test]
    fn lash_layer_without_geometry_is_error() {
        let d = real_detail(serde_json::json!({"lashes": {"style": "long"}}));
        let r = verify_glb(&glb_with(d, serde_json::json!({}))).expect("verify");
        let c = codes(&r);
        assert_eq!(
            level_of(&r, "DETAIL_LASH_UNBACKED"),
            Some(Level::Error),
            "契约说有、字节里没有，必须报红：{c:?}"
        );
        assert!(!c.contains(&"DETAIL_LASH_GEOMETRY"), "{c:?}");
    }

    #[test]
    fn lash_geometry_without_cutout_material_is_error() {
        let d = real_detail(serde_json::json!({"lashes": {"style": "doll"}}));
        let opaque = serde_json::json!({
            "name": crate::lash_write::LASH_MATERIAL_NAME,
            "alphaMode": "OPAQUE",
            "doubleSided": true,
            "pbrMetallicRoughness": {},
        });
        let r = verify_glb(&glb_with(d, lash_mesh_extra(Some(opaque)))).expect("verify");
        let c = codes(&r);
        assert_eq!(
            level_of(&r, "DETAIL_LASH_CUTOUT"),
            Some(Level::Error),
            "{c:?}"
        );
        assert_eq!(
            level_of(&r, "DETAIL_LASH_ALPHA_TEXTURE"),
            Some(Level::Error),
            "{c:?}"
        );
        assert_eq!(
            level_of(&r, "DETAIL_LASH_ONE_SIDED"),
            None,
            "双面已标，不该报背剔：{c:?}"
        );
    }

    #[test]
    fn lash_mesh_without_layer_is_unbooked() {
        // 没有 detail 段、产物却长着睫毛：正是「先做几何、后补契约」的泄漏形态。
        let r = verify_glb(&glb_with(
            Value::Null,
            lash_mesh_extra(Some(lash_material_ok())),
        ))
        .expect("verify");
        assert_eq!(
            level_of(&r, "DETAIL_LASH_UNBOOKED"),
            Some(Level::Error),
            "几何在、账上没有，必须报红：{:?}",
            codes(&r)
        );
    }

    #[test]
    fn lash_layer_reason_must_be_geometry_code() {
        let d = ok_detail(serde_json::json!({
            "lashes": ok_layer(
                serde_json::json!({
                    "style": "natural",
                    "route": "geometry",
                    "mesh": crate::lash_write::LASH_MESH_NAME,
                }),
                true, "nh_detail_scalar_only", false
            ),
        }));
        let r =
            verify_glb(&glb_with(d, lash_mesh_extra(Some(lash_material_ok())))).expect("verify");
        assert_eq!(
            level_of(&r, "DETAIL_LASH_REASON"),
            Some(Level::Error),
            "几何层用贴图类 reason.code 必须报红：{:?}",
            codes(&r)
        );
    }

    /// 只带 `appearance`（含 `detail`）契约的最小 GLB：验证细节层记账口径。
    ///
    /// `appearance` 段必须整体合法——第 10 段会独立校色板与颜色空间，
    /// 只塞一个 `detail` 键会让第 10 段全线报错，测不到第 13 段。
    fn detail_glb(detail: Value) -> GlbFile {
        let palette = nh_customize::EyePalette::builtin();
        let mut appearance = serde_json::json!({
            "schema": nh_customize::APPEARANCE_SCHEMA,
            "eye_palette": {
                "count": palette.len() as u64,
                "steps_per_family": nh_customize::EYE_STEPS_PER_FAMILY as u64,
                "families": palette.families(),
                "version": nh_customize::EYE_PALETTE_VERSION as u64,
            },
            "custom_color_allowed": true,
            "color_space": {"recipe": "srgb8", "render": "linear"},
            "eye_color": null,
        });
        if !detail.is_null() {
            appearance["detail"] = detail;
        }
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "nodes": [{"name": "head"}],
            "extras": {"neohuman": {"appearance": appearance}},
        })
        .to_string();
        GlbFile::from_bytes(&wrap(json, Vec::new())).expect("glb")
    }

    /// 一层「记账完整」的细节：字段 + applied + reason + needs_decal 四件套。
    fn ok_layer(fields: Value, applied: bool, code: &str, needs_decal: bool) -> Value {
        let mut o = fields.as_object().cloned().unwrap_or_default();
        o.insert("applied".into(), serde_json::json!(applied));
        o.insert(
            "reason".into(),
            serde_json::json!({"code": code, "detail": "测试用例：人读理由"}),
        );
        o.insert("needs_decal".into(), serde_json::json!(needs_decal));
        Value::Object(o)
    }

    /// 按 resolved 实测重算 summary 的合法段（用于构造「除被测项外全绿」的基线）。
    fn ok_detail(layers: Value) -> Value {
        let map = layers.as_object().cloned().unwrap_or_default();
        let count = map.len();
        let pending = map
            .values()
            .filter(|l| l["needs_decal"].as_bool() == Some(true))
            .count();
        serde_json::json!({
            "schema": nh_customize::DETAIL_SCHEMA,
            "resolved": Value::Object(map),
            "summary": {
                "scalar_count": count,
                "decal_applied": 0,
                "decal_pending": pending,
                "route": "param",
            }
        })
    }

    #[test]
    fn detail_contract_ok_when_every_layer_is_bookkept() {
        // 基线：皮肤纹理走标量（无贴图），面纹缺面部 UV 走 no_face_uv + 待贴花。
        let d = ok_detail(serde_json::json!({
            "skin_texture": ok_layer(
                serde_json::json!({"intensity": 0.35, "scale": 12.5, "target": "skin_basecolor"}),
                true, "nh_detail_scalar_only", false
            ),
            "mole": ok_layer(
                serde_json::json!({"size": 0.4, "side": "left"}),
                true, "nh_detail_scalar_only", true
            ),
            "face_mark": ok_layer(
                serde_json::json!({"preset": "tribal", "opacity": 0.8}),
                false, "nh_detail_no_face_uv", true
            ),
        }));
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(r.ok(), "记账完整的细节层不得出 Error：{c:?}");
        assert!(c.contains(&"DETAIL_OK"), "应给出通过结论：{c:?}");
        // 标量已下发但纹理待贴花的中间态必须披露，不能被读成「全都有了」。
        assert!(c.contains(&"DETAIL_PARTIAL"), "部分呈现必须披露：{c:?}");
        let d = detail_of(&r, "DETAIL_OK");
        assert!(d.contains("3 层"), "必须报出实测层数：{d}");
        assert!(d.contains("decal_pending=2"), "必须报出待贴花层数：{d}");
    }

    /// 注册表里的每一层，体检都必须认得：扩层时体检侧漏改一处，这条立刻红。
    ///
    /// P0 扩 scar / eyeshadow / eyeliner / brow 时就踩过——契约写得进、体检报「未知层」，
    /// 产物被判不可交付却查不出是体检自己过期。
    #[test]
    fn verify_accepts_every_registered_layer() {
        let mut map = serde_json::Map::new();
        for (key, label) in nh_customize::DETAIL_LAYERS {
            // 睫毛是几何层，「记账完整」长得和贴图层不一样：reason 必须是
            // `nh_lash_geometry`，还要自带 `route` / `mesh`，并且产物里真要有那块
            // 几何。用贴图层那套字段糊上去，测的就不是它。
            let layer = if key == "lashes" {
                ok_layer(
                    serde_json::json!({
                        "style": "natural",
                        "route": "geometry",
                        "mesh": crate::lash_write::LASH_MESH_NAME,
                    }),
                    true,
                    nh_customize::DetailReasonCode::LashGeometry.as_str(),
                    false,
                )
            } else {
                ok_layer(
                    serde_json::json!({"intensity": 0.5, "opacity": 0.5}),
                    true,
                    "nh_detail_scalar_only",
                    false,
                )
            };
            map.insert(key.to_string(), layer);
            assert!(!label.is_empty(), "层 `{key}` 缺中文名，面板会显示空标题");
        }
        let d = ok_detail(Value::Object(map));
        // 声明了睫毛就必须有几何兜底：这里连材质一起给上，测的是「体检认得这一层」，
        // 「几何缺失/cutout 缺失」各有专测，不在这条里重复。
        let extra = if d["resolved"].get("lashes").is_some() {
            lash_mesh_extra(Some(lash_material_ok()))
        } else {
            serde_json::json!({})
        };
        let r = verify_glb(&glb_with(d, extra)).expect("verify");
        let c = codes(&r);
        assert!(
            !c.contains(&"DETAIL_UNKNOWN_LAYER"),
            "体检的合法层清单必须与注册表同步：{c:?}"
        );
        assert!(r.ok(), "注册表全层的规范契约必须可交付：{c:?}");
    }

    /// 注册表里的每个标量字段，落在 [0,1] 之外都必须被体检抓住（域表也要跟着注册表走）。
    #[test]
    fn verify_domains_follow_registry() {
        let mut d = ok_detail(serde_json::json!({
            "skin_texture": ok_layer(serde_json::json!({"intensity": 0.3, "scale": 4.0}), true, "nh_detail_scalar_only", false),
        }));
        // 手工把正值改到域外：emit 侧夹取漏做时，体检要有话说。
        d["resolved"]["skin_texture"]["intensity"] = serde_json::json!(1.7);
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_OUT_OF_DOMAIN"), "{c:?}");
    }

    #[test]
    fn detail_absent_is_info_only() {
        // 未启用细节层的资产（D1 之前的产物）必须零成本通过，只出一句 Info。
        let r = verify_glb(&detail_glb(Value::Null)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_ABSENT"), "{c:?}");
        assert_eq!(level_of(&r, "DETAIL_ABSENT"), Some(Level::Info));
        assert!(r.ok(), "缺 detail 段不是缺陷：{c:?}");
    }

    #[test]
    fn detail_empty_resolved_is_fatal() {
        // 写了 detail 段却没有任何层：关闭态应整段省略，留空是契约噪音。
        let d = serde_json::json!({
            "schema": nh_customize::DETAIL_SCHEMA,
            "resolved": {},
            "summary": {"scalar_count": 0, "decal_applied": 0, "decal_pending": 0, "route": "param"},
        });
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_EMPTY"), "{c:?}");
        assert!(!r.ok(), "空 resolved 必须阻断：{c:?}");
    }

    #[test]
    fn detail_schema_drift_is_fatal() {
        let mut d = ok_detail(serde_json::json!({
            "skin_texture": ok_layer(serde_json::json!({"intensity": 0.2, "scale": 4.0}), true, "nh_detail_scalar_only", false),
        }));
        d["schema"] = serde_json::json!("nh-detail/3");
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_SCHEMA"), "{c:?}");
        assert!(!r.ok(), "schema 漂移必须阻断：{c:?}");
    }

    #[test]
    fn detail_schema_v1_still_readable() {
        // 兼容红线：`/1` 产物（无纹身层）必须照常通过，只出一句 Info。
        // 否则 D1 已交付的资产会在体检里集体变红，而那些画面完全正常。
        let mut d = ok_detail(serde_json::json!({
            "skin_texture": ok_layer(serde_json::json!({"intensity": 0.2, "scale": 4.0}), true, "nh_detail_scalar_only", false),
        }));
        d["schema"] = serde_json::json!("nh-detail/1");
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(!c.contains(&"DETAIL_SCHEMA"), "`/1` 不得判为漂移：{c:?}");
        assert!(c.contains(&"DETAIL_SCHEMA_LEGACY"), "{c:?}");
        assert!(r.ok(), "`/1` 必须可读：{c:?}");
    }

    #[test]
    fn uv_ready_code_without_texcoord1_is_fatal() {
        // `nh_detail_uv_ready` 宣称「独立 UV 已就位」：产物里没有 TEXCOORD_1 就是谎报，
        // 宿主会按独立 UV 去落贴花，结果贴花贴不上还不报错。
        let d = ok_detail(serde_json::json!({
            "tattoo": ok_layer(serde_json::json!({"preset": "tribal", "opacity": 0.8, "coverage": 0.5}), true, "nh_detail_uv_ready", true),
        }));
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_UV_CLAIM_UNBACKED"), "{c:?}");
        assert!(!r.ok(), "无 TEXCOORD_1 却宣称 UV 就绪必须阻断：{c:?}");
    }

    #[test]
    fn detail_reason_code_outside_enum_is_fatal() {
        // 「没说为什么」是红线：码不在枚举内，宿主既不能分支也不能忽略式降级。
        let d = ok_detail(serde_json::json!({
            "blush": ok_layer(serde_json::json!({"intensity": 0.4}), true, "nh_detail_because", false),
        }));
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_REASON_CODE"), "{c:?}");
        let det = detail_of(&r, "DETAIL_REASON_CODE");
        assert!(det.contains("blush"), "必须点名层：{det}");
        assert!(
            det.contains("nh_detail_scalar_only"),
            "必须列出合法码：{det}"
        );
    }

    #[test]
    fn detail_applied_with_unapplied_code_is_contradiction() {
        // 声明已生效却用「无面部 UV」这类未生效码：宿主会同时收到互相否定的两个信号。
        let d = ok_detail(serde_json::json!({
            "freckles": ok_layer(
                serde_json::json!({"density": 0.5, "size": 0.5, "asymmetry": 0.0, "regions": ["cheek"]}),
                true, "nh_detail_no_face_uv", true
            ),
        }));
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_REASON_INCONSISTENT"), "{c:?}");
        assert!(!r.ok(), "自相矛盾的层必须阻断：{c:?}");
    }

    #[test]
    fn detail_summary_count_drift_is_flagged() {
        let mut d = ok_detail(serde_json::json!({
            "lip_lines": ok_layer(serde_json::json!({"intensity": 0.6}), true, "nh_detail_scalar_only", false),
        }));
        d["summary"]["scalar_count"] = serde_json::json!(3);
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_SUMMARY_COUNT"), "{c:?}");
        let det = detail_of(&r, "DETAIL_SUMMARY_COUNT");
        assert!(det.contains("实际 1 层"), "必须报实测层数：{det}");
    }

    #[test]
    fn detail_decal_claims_are_fatal() {
        // 本仓不产纹理：声称 decal_applied>0 或 route!=param 都是虚假披露。
        let mut d = ok_detail(serde_json::json!({
            "blush": ok_layer(serde_json::json!({"intensity": 0.4, "regions": ["cheek"]}), true, "nh_detail_scalar_only", false),
        }));
        d["summary"]["decal_applied"] = serde_json::json!(1);
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_DECAL_CLAIMED"), "{c:?}");
        assert!(!r.ok(), "{c:?}");

        let mut d2 = ok_detail(serde_json::json!({
            "blush": ok_layer(serde_json::json!({"intensity": 0.4, "regions": ["cheek"]}), true, "nh_detail_scalar_only", false),
        }));
        d2["summary"]["route"] = serde_json::json!("decal");
        let r2 = verify_glb(&detail_glb(d2)).expect("verify");
        assert!(codes(&r2).contains(&"DETAIL_ROUTE"), "{:?}", codes(&r2));
    }

    #[test]
    fn detail_out_of_domain_without_clamp_record_is_flagged() {
        // 用了夹取码却没标 clamped=true，且 clamped[] 无记录：夹取不可追溯。
        let d = ok_detail(serde_json::json!({
            "mole": ok_layer(serde_json::json!({"size": 0.4, "side": "left"}), true, "nh_detail_out_of_domain", true),
        }));
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_CLAMP_UNDISCLOSED"), "{c:?}");
        let det = detail_of(&r, "DETAIL_CLAMP_UNDISCLOSED");
        assert!(det.contains("mole"), "必须点名层：{det}");
    }

    #[test]
    fn detail_clamp_record_with_same_layer_is_accepted() {
        // 正例：out_of_domain + clamped 标记 + clamped[] 记录三者对齐。
        let mut layer = ok_layer(
            serde_json::json!({"intensity": 1.0, "scale": 4.0}),
            true,
            "nh_detail_out_of_domain",
            false,
        );
        layer["clamped"] = serde_json::json!(true);
        let mut d = ok_detail(serde_json::json!({"skin_texture": layer}));
        d["clamped"] = serde_json::json!([
            {"path": "skin_texture.intensity", "input": 1.8, "value": 1.0}
        ]);
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(!c.contains(&"DETAIL_CLAMP_UNDISCLOSED"), "{c:?}");
        assert!(r.ok(), "夹取全披露应通过：{c:?}");
    }

    #[test]
    fn detail_regions_must_be_sorted_and_known() {
        // 枚举序被写反：同配方两次导出区域顺序不同，字节复现被破坏。
        let d = ok_detail(serde_json::json!({
            "freckles": ok_layer(
                serde_json::json!({"density": 0.5, "size": 0.5, "asymmetry": 0.0, "regions": ["forehead", "cheek"]}),
                true, "nh_detail_scalar_only", false
            ),
        }));
        let r = verify_glb(&detail_glb(d)).expect("verify");
        assert!(
            codes(&r).contains(&"DETAIL_REGIONS_ORDER"),
            "{:?}",
            codes(&r)
        );

        let d2 = ok_detail(serde_json::json!({
            "freckles": ok_layer(
                serde_json::json!({"density": 0.5, "size": 0.5, "asymmetry": 0.0, "regions": ["jaw"]}),
                true, "nh_detail_scalar_only", false
            ),
        }));
        let r2 = verify_glb(&detail_glb(d2)).expect("verify");
        let c2 = codes(&r2);
        assert!(c2.contains(&"DETAIL_REGIONS"), "非法区域名必须拦：{c2:?}");
        let det = detail_of(&r2, "DETAIL_REGIONS");
        assert!(det.contains("jaw"), "必须点名非法值：{det}");
    }

    #[test]
    fn detail_tint_hex_must_match_srgb() {
        // 与瞳色同一条判据：颜色三处（srgb / hex / linear）必须同源。
        let d = ok_detail(serde_json::json!({
            "blush": ok_layer(
                serde_json::json!({
                    "intensity": 0.5,
                    "regions": ["cheek"],
                    "tint": {"srgb": [200, 120, 120], "hex": "#c87879", "linear": [0.57758045, 0.184475, 0.184475]},
                }),
                true, "nh_detail_scalar_only", false
            ),
        }));
        let r = verify_glb(&detail_glb(d)).expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"DETAIL_TINT_HEX"), "{c:?}");
        let det = detail_of(&r, "DETAIL_TINT_HEX");
        assert!(det.contains("#c87878"), "必须给出由 srgb 推出的真值：{det}");
    }

    #[test]
    fn detail_precision_beyond_six_decimals_is_flagged() {
        // 未按 round6 量化：同一配方的产物将不可复现。
        let d = ok_detail(serde_json::json!({
            "lip_lines": ok_layer(serde_json::json!({"intensity": 0.1234567891}), true, "nh_detail_scalar_only", false),
        }));
        let r = verify_glb(&detail_glb(d)).expect("verify");
        assert!(codes(&r).contains(&"DETAIL_PRECISION"), "{:?}", codes(&r));
    }

    #[test]
    fn warns_when_head_attachment_margin_is_low() {
        // 1.2mm < 2mm 下限：这是真问题（会磨皮肤），必须 Warn 并点名实测值。
        let r = verify_glb(&clearance_glb(serde_json::json!([head_piece(
            "toufa_long_01",
            1.2,
            12.0
        ),])))
        .expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"HEAD_ATTACHMENT_MARGIN_LOW"), "{c:?}");
        assert!(r.warns() >= 1, "间隙不足必须告警：{c:?}");
        let d = detail_of(&r, "HEAD_ATTACHMENT_MARGIN_LOW");
        assert!(d.contains("toufa_long_01"), "必须点名件：{d}");
        assert!(d.contains("1.200mm"), "必须报出实测值：{d}");
        assert!(d.contains("2.0mm"), "必须报出下限：{d}");
    }

    #[test]
    fn push_over_budget_is_info_only_never_a_warn() {
        // 基线真实值：min_signed=2.0mm 达标，但 push_max=83.551399mm 远超 40mm 预算。
        // 这条只能出 Info —— 升 Warn 会让现有产物体检变色，破坏零破坏前提。
        let r = verify_glb(&clearance_glb(serde_json::json!([head_piece(
            "toufa_long_01",
            2.0,
            83.551399
        ),])))
        .expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"HEAD_ATTACHMENT_PUSH_OVER_BUDGET"), "{c:?}");
        assert!(!c.contains(&"HEAD_ATTACHMENT_MARGIN_LOW"), "{c:?}");
        assert!(!c.contains(&"HEAD_ATTACHMENT_BUDGET_OK"), "{c:?}");
        assert_eq!(
            level_of(&r, "HEAD_ATTACHMENT_PUSH_OVER_BUDGET"),
            Some(Level::Info),
            "超预算只能出 Info，不得升 Warn/Error：{c:?}"
        );
        assert!(r.ok(), "更不得阻断导出：{c:?}");
        let d = detail_of(&r, "HEAD_ATTACHMENT_PUSH_OVER_BUDGET");
        assert!(d.contains("toufa_long_01"), "必须点名件：{d}");
        assert!(d.contains("83.551"), "必须报出实测值：{d}");
        assert!(d.contains("40mm"), "必须报出预算：{d}");
        let issue = r
            .issues
            .iter()
            .find(|i| i.code == "HEAD_ATTACHMENT_PUSH_OVER_BUDGET")
            .expect("issue");
        assert!(matches!(issue.level, Level::Info), "级别必须是 Info");
    }

    #[test]
    fn reports_budget_ok_when_margin_and_push_are_both_fine() {
        let r = verify_glb(&clearance_glb(serde_json::json!([head_piece(
            "toushi_01",
            2.0,
            23.827826
        ),])))
        .expect("verify");
        let c = codes(&r);
        assert!(c.contains(&"HEAD_ATTACHMENT_BUDGET_OK"), "{c:?}");
        assert!(!c.contains(&"HEAD_ATTACHMENT_MARGIN_LOW"), "{c:?}");
        assert!(!c.contains(&"HEAD_ATTACHMENT_PUSH_OVER_BUDGET"), "{c:?}");
        assert_eq!(level_of(&r, "HEAD_ATTACHMENT_BUDGET_OK"), Some(Level::Info));
        assert!(detail_of(&r, "HEAD_ATTACHMENT_BUDGET_OK").contains("toushi_01"));
    }

    #[test]
    fn head_attachment_budget_skips_pieces_without_the_flag() {
        // 字段缺失 / 非 true 一律跳过：普通服装即使间隙为负也不得触发头部预算条目。
        let mut plain = piece("masheng_01", 1000.0, 500.0);
        plain["min_signed"] = serde_json::json!(-0.03);
        plain["reshape"] = serde_json::json!({ "push_max_mm": 99.0 });
        let mut flagged_false = head_piece("toushi_01", 0.0, 99.0);
        flagged_false["head_attachment"] = serde_json::json!(false);
        let r =
            verify_glb(&clearance_glb(serde_json::json!([plain, flagged_false]))).expect("verify");
        let c = codes(&r);
        for code in [
            "HEAD_ATTACHMENT_MARGIN_LOW",
            "HEAD_ATTACHMENT_PUSH_OVER_BUDGET",
            "HEAD_ATTACHMENT_BUDGET_OK",
        ] {
            assert!(!c.contains(&code), "非头部附件不得产生 {code}：{c:?}");
        }
        // 缺字段 / 非 true 的件，连 Info 都不该有；其它检查的告警与本次校验无关，
        // 这里只断言「没有因为缺字段而新增任何 HEAD_ATTACHMENT_* 条目」。
        assert!(
            !r.issues
                .iter()
                .any(|i| i.code.starts_with("HEAD_ATTACHMENT_")),
            "缺字段不得报任何级别问题：{c:?}"
        );
        assert!(!c.contains(&"CLEARANCE_INNER_EXEMPT_OVERLOAD"), "{c:?}");
        assert!(r.ok());
    }

    // ---- H-8：第 12 段「头部附件契约」三态单测 --------------------------------
    //
    // 为什么必须自己造 GLB：产线资产目前是干净的，`HEAD_WEIGHT_OFFCHAIN` 与
    // `HEAD_TORSO_DRIFT` 这两条 Error 分支在真实产物上永远走不到——它们是否还抓得住
    // 缺陷，靠产物体检验不出来。这里用三份最小 GLB 把三态各钉一遍：
    // ① 权重全在 head 子树 → 必须 `HEAD_PARTITION_OK`；
    // ② 权重挂到脊柱（躯干骨）→ 必须 `HEAD_WEIGHT_OFFCHAIN`；
    // ③ 权重没问题、但头部附件被注入了 `nh_body_*` 键且位移超阈值 → 必须 `HEAD_TORSO_DRIFT`。
    // 三态对应三个互斥的故障源（跟哪根骨 / 跟哪个形态键），任一态判错即说明这段已失效。

    /// 造一件最小头部附件：骨架固定 `root → spine_01 → neck_01 → head → hair_soft_01`，
    /// `skin.joints` 顺序 `[head, hair_soft_01, spine_01, neck_01]`。
    ///
    /// 于是 `JOINTS_0` 取 0/1 落在 head 子树内（合规），取 2 落在躯干（必须报链外），
    /// 取 3 是颈过渡带（`HEAD_NECK_MAX_SHARE` 以内允许）。网格挂 `head_attachment: true`，
    /// 否则第 12 段整段跳过、三态一个都测不到。
    ///
    /// `torso_morph` 为 `Some((键名, 权重, 单顶点最大位移 m))` 时附带一个形态键 target，
    /// 用来模拟「躯干体型键被继承进头部附件」这一路缺陷。
    fn head_attachment_glb(
        joints: [u16; 4],
        weights: [f32; 4],
        torso_morph: Option<(&str, f32, f32)>,
    ) -> GlbFile {
        let mut bin: Vec<u8> = Vec::new();
        // 4 条 joints 的单位 IBM（verify 只校验分量数与条数，单位阵足够）
        for _ in 0..4 {
            for v in [
                1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ] {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let j_off = bin.len();
        for _ in 0..3 {
            for j in joints {
                bin.extend_from_slice(&j.to_le_bytes());
            }
        }
        let j_len = bin.len() - j_off;
        let w_off = bin.len();
        for _ in 0..3 {
            for w in weights {
                bin.extend_from_slice(&w.to_le_bytes());
            }
        }
        let w_len = bin.len() - w_off;
        // 三点都在 head 枢轴（y=0）以上，避免「颈骨权重出现在枢轴之上」这条旁路干扰三态判定
        let p_off = bin.len();
        for v in [0.0f32, 0.1, 0.0, 0.0, 1.6, 0.0, 0.0, 1.7, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let p_len = bin.len() - p_off;

        let mut mesh = serde_json::json!({
            "name": "hair",
            "extras": {
                "nh_wardrobe": {
                    "schema": "nh-wardrobe/1",
                    "id": "toufa_test_01",
                    "head_attachment": true
                }
            },
            "primitives": [{
                "attributes": {"POSITION": 3, "JOINTS_0": 1, "WEIGHTS_0": 2}
            }]
        });
        let mut views = vec![
            serde_json::json!({"buffer": 0, "byteOffset": 0, "byteLength": 256}),
            serde_json::json!({"buffer": 0, "byteOffset": j_off, "byteLength": j_len}),
            serde_json::json!({"buffer": 0, "byteOffset": w_off, "byteLength": w_len}),
            serde_json::json!({"buffer": 0, "byteOffset": p_off, "byteLength": p_len}),
        ];
        let mut accessors = vec![
            serde_json::json!({"bufferView": 0, "componentType": 5126, "count": 4, "type": "MAT4"}),
            serde_json::json!({"bufferView": 1, "componentType": 5123, "count": 3, "type": "VEC4"}),
            serde_json::json!({"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC4"}),
            serde_json::json!({"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC3"}),
        ];
        if let Some((name, weight, delta)) = torso_morph {
            let d_off = bin.len();
            for _ in 0..3 {
                for v in [0.0f32, delta, 0.0] {
                    bin.extend_from_slice(&v.to_le_bytes());
                }
            }
            let d_len = bin.len() - d_off;
            views.push(serde_json::json!({"buffer": 0, "byteOffset": d_off, "byteLength": d_len}));
            accessors.push(serde_json::json!({
                "bufferView": 4, "componentType": 5126, "count": 3, "type": "VEC3"
            }));
            mesh["primitives"][0]["targets"] = serde_json::json!([{"POSITION": 4}]);
            mesh["extras"]["targetNames"] = serde_json::json!([name]);
            mesh["weights"] = serde_json::json!([weight]);
        }

        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "nodes": [
                {"name": "root", "children": [1]},
                {"name": "spine_01", "children": [2]},
                {"name": "neck_01", "children": [3]},
                {"name": "head", "children": [4]},
                {"name": "hair_soft_01"},
                {"name": "Hair", "mesh": 0, "skin": 0}
            ],
            "skins": [{"joints": [3, 4, 1, 2], "inverseBindMatrices": 0}],
            "meshes": [mesh],
            "bufferViews": views,
            "accessors": accessors
        });
        GlbFile::from_bytes(&wrap(serde_json::to_string(&json).expect("json"), bin)).expect("glb")
    }

    /// 态 ①：权重全在 head 子树（含挂在其下的软骨链）、无体型键 → 必须 OK。
    ///
    /// 顺带钉住阈值口径：躯干键位移 0.05mm 小于 0.1mm 阈值时仍算通过，
    /// 既防阈值被调宽成「任何位移都放过」，也防被调窄到产线资产直接报错。
    #[test]
    fn head_attachment_contract_ok_when_weights_stay_on_head_chain() {
        let r = verify_glb(&head_attachment_glb(
            [0, 1, 0, 0],
            [0.6, 0.4, 0.0, 0.0],
            None,
        ))
        .expect("verify");
        let c = codes(&r);
        assert_eq!(r.head_attachments, 1, "必须识别出 1 件头部附件：{c:?}");
        assert!(c.contains(&"HEAD_PARTITION_OK"), "合规件必须报 OK：{c:?}");
        for code in [
            "HEAD_WEIGHT_OFFCHAIN",
            "HEAD_TORSO_DRIFT",
            "HEAD_NECK_ABOVE_PIVOT",
            "HEAD_NECK_OVER_CAP",
        ] {
            assert!(!c.contains(&code), "合规件不得报 {code}：{c:?}");
        }
        assert!(r.ok(), "合规件不得有任何 error/warn：{c:?}");

        // 亚阈值位移：0.05mm < 0.1mm，属数值噪声，不得升级为漂移
        let below = verify_glb(&head_attachment_glb(
            [0, 1, 0, 0],
            [0.6, 0.4, 0.0, 0.0],
            Some(("nh_body_chest_girth", 1.0, 5e-5)),
        ))
        .expect("verify");
        let bc = codes(&below);
        assert!(
            !bc.contains(&"HEAD_TORSO_DRIFT"),
            "0.05mm 位移在 0.1mm 阈值内，不得报漂移：{bc:?}"
        );
        assert!(bc.contains(&"HEAD_PARTITION_OK"), "{bc:?}");
    }

    /// 态 ②：权重整条挂到脊柱（躯干骨）→ 必须报 `HEAD_WEIGHT_OFFCHAIN`，并点名骨与件。
    #[test]
    fn head_attachment_weights_on_spine_are_flagged_offchain() {
        let r = verify_glb(&head_attachment_glb(
            [2, 2, 2, 2],
            [1.0, 0.0, 0.0, 0.0],
            None,
        ))
        .expect("verify");
        let c = codes(&r);
        assert!(
            c.contains(&"HEAD_WEIGHT_OFFCHAIN"),
            "权重落在 spine 必须报链外：{c:?}"
        );
        assert!(!c.contains(&"HEAD_PARTITION_OK"), "{c:?}");
        assert_eq!(
            level_of(&r, "HEAD_WEIGHT_OFFCHAIN"),
            Some(Level::Error),
            "跟错骨是硬伤，必须 Error"
        );
        let d = detail_of(&r, "HEAD_WEIGHT_OFFCHAIN");
        assert!(d.contains("toufa_test_01"), "必须点名件：{d}");
        assert!(d.contains("spine_01"), "必须点名越界的骨：{d}");
        assert!(d.contains("3 顶点"), "必须报出受影响顶点数：{d}");
        assert!(!r.ok(), "有 error 时 ok() 必须为假");
    }

    /// 态 ③：权重完全正确，缺陷只在「头部附件被注入 `nh_body_*` 键并接了权重」。
    ///
    /// 这一态最容易漏：静态默认体型下看不出任何异常，只有换体型才会整体漂走。
    #[test]
    fn head_attachment_torso_morph_drift_is_flagged() {
        let r = verify_glb(&head_attachment_glb(
            [0, 0, 0, 0],
            [1.0, 0.0, 0.0, 0.0],
            Some(("nh_body_chest_girth", 1.0, 0.05)),
        ))
        .expect("verify");
        let c = codes(&r);
        assert!(
            c.contains(&"HEAD_TORSO_DRIFT"),
            "5cm 的躯干键位移必须报漂移：{c:?}"
        );
        assert!(
            !c.contains(&"HEAD_WEIGHT_OFFCHAIN"),
            "权重本身没错，不该误报到链外：{c:?}"
        );
        assert!(!c.contains(&"HEAD_PARTITION_OK"), "{c:?}");
        assert_eq!(
            level_of(&r, "HEAD_TORSO_DRIFT"),
            Some(Level::Error),
            "形态键漂移必须 Error"
        );
        let d = detail_of(&r, "HEAD_TORSO_DRIFT");
        assert!(d.contains("nh_body_chest_girth"), "必须点名键：{d}");
        assert!(d.contains("50.00mm"), "必须报出实测位移：{d}");
        assert!(d.contains("0.10mm"), "必须报出阈值：{d}");
        assert!(!r.ok());
    }

    /// P3-0 ②：美术原资产是权威口径，不得被要求打 nh 标定标记。
    #[test]
    fn art_asset_needs_no_calibration_stamp() {
        assert_eq!(morph_scale_basis(false, None), MorphScaleBasis::ArtAsset);
        assert_eq!(
            morph_scale_basis(false, Some(&Value::Null)),
            MorphScaleBasis::ArtAsset
        );
        assert_ne!(MorphScaleBasis::ArtAsset, MorphScaleBasis::Unaligned);
    }

    /// P3-0 ②：nh 重烘产物缺标记 = 毫米数还是骨投影量纲，必须判 Unaligned。
    ///
    /// 这是本品味最容易被绕过的一步：把 align 调用删掉、或忘记 stamp，产物里的
    /// 15.68mm 就会被当成真实幅度去过 15cm/2mm 阈值，等于用错口径下结论。
    #[test]
    fn baked_without_stamp_is_unaligned_and_mm_thresholds_do_not_apply() {
        assert_eq!(morph_scale_basis(true, None), MorphScaleBasis::Unaligned);
        assert_eq!(
            morph_scale_basis(true, Some(&Value::Null)),
            MorphScaleBasis::Unaligned,
            "null 标记等同于没打标"
        );
        // 有标记才进入「后对齐口径」，毫米阈值此时才可评
        let stamp = serde_json::json!({ "basis": "asset_morph_targets", "aligned": 47, "floored": 5, "channels": 52 });
        assert_eq!(
            morph_scale_basis(true, Some(&stamp)),
            MorphScaleBasis::Aligned
        );
        assert_ne!(MorphScaleBasis::Aligned, MorphScaleBasis::Unaligned);
    }

    /// P3-0 ②：「nh 改过资产」不等于「nh 重烘过幅度」。
    ///
    /// `emit` 只搬运源资产自带的 52 条 ARKit 通道 + 注入 face_* 骨，幅度仍是美术口径；
    /// 它打的 `art_authored` 标记必须被认成 ArtAsset（可直接评毫米阈值），而不是
    /// 被迫去对齐一遍（那会把美术已经雕好的幅度按骨投影量纲反向拉歪）。
    #[test]
    fn picked_up_art_morphs_stay_art_basis() {
        let stamp = serde_json::json!({ "basis": "art_authored", "channels": 52 });
        assert_eq!(
            morph_scale_basis(true, Some(&stamp)),
            MorphScaleBasis::ArtAsset
        );
        // 未知 basis（例如手改的 extras）= 来历不明，按未对齐处理，不许蒙混过关
        let bogus = serde_json::json!({ "basis": "trust_me", "channels": 52 });
        assert_eq!(
            morph_scale_basis(true, Some(&bogus)),
            MorphScaleBasis::Unaligned
        );
        // 标记存在但不是对象（例如空字符串）同样视为未对齐
        let scalar = Value::String("asset_morph_targets".into());
        assert_eq!(
            morph_scale_basis(true, Some(&scalar)),
            MorphScaleBasis::Unaligned
        );
    }

    /// 构造只含软链声明的极简产物：`chains` = [(组号, 声明段数, 实际骨数)]。
    /// 骨名 `nh_t_soft_g{组}_{节}`，骨上写与声明一致的 nh_soft_chain 记录。
    fn soft_chain_glb(declared: u8, chains: &[(u8, u8, u8)]) -> GlbFile {
        let mut nodes = vec![serde_json::json!({"name": "head"})];
        let mut chain_json = Vec::new();
        for (g, seg, bones_n) in chains {
            let mut bones = Vec::new();
            for k in 0..*bones_n {
                let name = format!("nh_t_soft_g{g}_{k:02}");
                nodes.push(serde_json::json!({
                    "name": name,
                    "extras": {
                        "nh_soft_chain": {
                            "wearable": "t",
                            "segment": k,
                            "segments": *seg,
                            "group": g,
                            "groups": declared,
                            "stiffness": 0.4
                        }
                    }
                }));
                bones.push(serde_json::json!(name));
            }
            chain_json.push(serde_json::json!({
                "group": g,
                "groups": declared,
                "segments": seg,
                "bones": bones,
                "stiffness": 0.4
            }));
        }
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "nodes": nodes,
            "skins": [],
            "meshes": [{
                "primitives": [{"attributes": {}}],
                "extras": {"nh_wardrobe": {
                    "schema": "nh-wearable/1",
                    "id": "t",
                    "soft_groups": declared,
                    "soft_chains": chain_json
                }}
            }],
            "accessors": [],
            "bufferViews": [],
            "buffers": []
        });
        GlbFile {
            json,
            bin: Vec::new(),
            version: 2,
        }
    }

    #[test]
    fn soft_multi_chain_contract_accepts_aligned_groups() {
        let glb = soft_chain_glb(2, &[(0, 2, 2), (1, 3, 3)]);
        let r = verify_glb(&glb).expect("verify");
        assert_eq!(r.soft_chains, 1);
        assert_eq!(r.soft_multi_chains, 1);
        assert!(
            !codes(&r).iter().any(|c| c.starts_with("SOFT_CHAIN_GROUP")
                || c.starts_with("SOFT_CHAIN_SEGMENT")
                || c.starts_with("SOFT_CHAIN_BONE")),
            "对齐的多链不应报错：{:?}",
            codes(&r)
        );
    }

    #[test]
    fn soft_chain_group_count_drift_is_fatal() {
        let glb = soft_chain_glb(3, &[(0, 2, 2), (1, 2, 2)]);
        let r = verify_glb(&glb).expect("verify");
        assert!(
            codes(&r).contains(&"SOFT_CHAIN_GROUP_COUNT_DRIFT"),
            "{:?}",
            codes(&r)
        );
        assert!(
            codes(&r).contains(&"SOFT_CHAIN_GROUP_GAP"),
            "{:?}",
            codes(&r)
        );
        assert!(!r.ok());
    }

    #[test]
    fn soft_chain_duplicate_group_is_fatal() {
        let glb = soft_chain_glb(2, &[(0, 2, 2), (0, 2, 2)]);
        let r = verify_glb(&glb).expect("verify");
        assert!(
            codes(&r).contains(&"SOFT_CHAIN_GROUP_DUP"),
            "{:?}",
            codes(&r)
        );
        assert!(
            codes(&r).contains(&"SOFT_CHAIN_BONE_SHARED"),
            "{:?}",
            codes(&r)
        );
        assert!(!r.ok());
    }

    #[test]
    fn soft_chain_segment_declaration_must_match_bones() {
        let glb = soft_chain_glb(1, &[(0, 4, 2)]);
        let r = verify_glb(&glb).expect("verify");
        assert!(
            codes(&r).contains(&"SOFT_CHAIN_SEGMENT_DRIFT"),
            "{:?}",
            codes(&r)
        );
        assert!(
            codes(&r).contains(&"SOFT_CHAIN_BONE_SEGMENT_DRIFT"),
            "骨上记录的段数也必须与链实际节数一致：{:?}",
            codes(&r)
        );
        assert!(!r.ok());
    }

    #[test]
    fn soft_chain_bone_group_drift_is_fatal() {
        let mut glb = soft_chain_glb(2, &[(0, 2, 2), (1, 2, 2)]);
        // 把组 1 的第一根骨在骨记录里标成组 0：链归属与骨归属打架
        let nodes = glb.json["nodes"].as_array_mut().expect("nodes");
        for n in nodes.iter_mut() {
            if n["name"].as_str() == Some("nh_t_soft_g1_00") {
                n["extras"]["nh_soft_chain"]["group"] = serde_json::json!(0);
            }
        }
        let r = verify_glb(&glb).expect("verify");
        assert!(
            codes(&r).contains(&"SOFT_CHAIN_BONE_GROUP_DRIFT"),
            "{:?}",
            codes(&r)
        );
        assert!(!r.ok());
    }
}
