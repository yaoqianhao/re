//! 体检（审计）：把 neohuman 参数表逐项对照**当前基座资产**的事实表，
//! 回答「这 63 个捏脸选项里哪些真的动了东西、哪些在基座上落空」。
//!
//! 数据来源分两层：
//! - 静态层：`nh_customize::audit_face` 逐参数给出驱动落点（骨骼 / 形态键 /
//!   材质 / 程序化）与满量程幅度，`audit_issues` 拦死滑杆空转；
//! - 资产层：读取 GLB 的 `meshes[].extras.targetNames`、skin joints、materials，
//!   判断某个驱动名在**这份模型**上是否存在，并顺手给出拓扑指纹
//!   （脸码的 `topology` 段就是它的 FNV 哈希）。

use std::collections::BTreeSet;
use std::path::Path;

use nh_customize::{FaceShapeCatalog, ParamAuditRow, ParamKind};
use nh_io::glb::GlbFile;

/// 当前基座资产的事实表（只在「体检 / 脸码」按钮点击时现读，缓存到 app）。
#[derive(Debug, Clone, Default)]
pub struct AssetFacts {
    pub path: String,
    pub morph_names: BTreeSet<String>,
    pub bone_names: BTreeSet<String>,
    pub material_names: Vec<String>,
    pub mesh_names: Vec<String>,
    /// 拓扑契约指纹哈希（`nh_customize::topology_id_from_fingerprint`）。
    pub topology_id: Option<u32>,
    pub topology_fingerprint: Option<String>,
    pub error: Option<String>,
}

impl AssetFacts {
    /// 读取 GLB 并提取形态键名 / 骨骼名 / 材质名 / 拓扑 id。
    ///
    /// 解析失败不抛错而是把原因写进 `error`：体检页照样能展示静态审计表，
    /// 只是资产级命中一栏显示「无法读取基座」。
    pub fn probe(path: &Path) -> Self {
        let mut facts = Self {
            path: path.display().to_string(),
            ..Self::default()
        };
        let file = match GlbFile::from_path(path) {
            Ok(file) => file,
            Err(error) => {
                facts.error = Some(format!("读取基座失败：{error}"));
                return facts;
            }
        };
        collect_json_facts(&file, &mut facts);
        match nh_io::topology::Topology::extract(&file) {
            Ok(topology) => {
                facts.topology_id = Some(nh_customize::topology_id_from_fingerprint(
                    &topology.fingerprint,
                ));
                facts.topology_fingerprint = Some(topology.fingerprint);
            }
            Err(error) => {
                facts.error = Some(format!("提取拓扑契约失败：{error}"));
            }
        }
        facts
    }

    pub fn bone_available(&self, bone: &str) -> bool {
        self.bone_names.contains(bone)
    }

    pub fn morph_available(&self, target: &str) -> bool {
        self.morph_names.contains(target)
    }
}

fn collect_json_facts(file: &GlbFile, facts: &mut AssetFacts) {
    for mesh in file.array("meshes") {
        if let Some(name) = mesh.get("name").and_then(|v| v.as_str()) {
            facts.mesh_names.push(name.to_owned());
        }
        if let Some(names) = mesh
            .get("extras")
            .and_then(|e| e.get("targetNames"))
            .and_then(|v| v.as_array())
        {
            for name in names {
                if let Some(name) = name.as_str() {
                    facts.morph_names.insert(name.to_owned());
                }
            }
        }
        if let Some(prims) = mesh.get("primitives").and_then(|v| v.as_array()) {
            for primitive in prims {
                if let Some(names) = primitive
                    .get("extras")
                    .and_then(|e| e.get("targetNames"))
                    .and_then(|v| v.as_array())
                {
                    for name in names {
                        if let Some(name) = name.as_str() {
                            facts.morph_names.insert(name.to_owned());
                        }
                    }
                }
            }
        }
    }
    for material in file.array("materials") {
        if let Some(name) = material.get("name").and_then(|v| v.as_str()) {
            facts.material_names.push(name.to_owned());
        }
    }
    let nodes = file.array("nodes");
    if let Some(skin) = file.array("skins").first() {
        if let Some(joints) = skin.get("joints").and_then(|v| v.as_array()) {
            for joint in joints {
                if let Some(index) = joint.as_u64() {
                    if let Some(node) = nodes.get(index as usize) {
                        if let Some(name) = node.get("name").and_then(|v| v.as_str()) {
                            facts.bone_names.insert(name.to_owned());
                        }
                    }
                }
            }
        }
    }
}

/// 一行体检结论。
#[derive(Debug, Clone)]
pub struct AuditLine {
    pub id: String,
    pub label: String,
    pub group: String,
    pub kind: &'static str,
    pub drivers: Vec<String>,
    pub asset_hits: usize,
    pub asset_total: usize,
    pub verdict: &'static str,
}

pub fn kind_label(kind: ParamKind) -> &'static str {
    match kind {
        ParamKind::Bone => "骨骼",
        ParamKind::Morph => "形态键",
        ParamKind::Material => "材质",
        ParamKind::Procedural => "程序化",
    }
}

/// 从驱动字符串（`bone:xxx(rot)` / `morph:xxx` / `mat:xxx`）拆出类型与名字。
fn driver_key(driver: &str) -> (&str, &str) {
    let (kind, rest) = driver.split_once(':').unwrap_or(("", driver));
    let name = rest.split('(').next().unwrap_or(rest);
    (kind, name)
}

/// 逐参数核对资产：驱动里骨骼 / 形态键是否存在；材质与程序化没有资产级缺失概念
/// （烘焙时按材料名 / 几何区域处理），返回可通过（`asset_total == 0`）并标注。
pub fn audit_against_asset(rows: &[ParamAuditRow], facts: Option<&AssetFacts>) -> Vec<AuditLine> {
    rows.iter()
        .map(|row| {
            let mut hits = 0usize;
            let mut total = 0usize;
            let mut missing = Vec::new();
            for driver in &row.drivers {
                let (kind, name) = driver_key(driver);
                match kind {
                    "bone" => {
                        total += 1;
                        match facts {
                            Some(f) if f.bone_available(name) => hits += 1,
                            Some(_) => missing.push(format!("骨 `{name}` 不存在")),
                            None => {}
                        }
                    }
                    "morph" => {
                        total += 1;
                        match facts {
                            Some(f) if f.morph_available(name) => hits += 1,
                            Some(_) => missing.push(format!("形态键 `{name}` 不存在")),
                            None => {}
                        }
                    }
                    _ => {}
                }
            }
            let verdict = if row.drivers.is_empty() {
                "空转（无驱动）"
            } else if total == 0 {
                "由烘焙落地"
            } else if facts.is_none() {
                "待体检"
            } else if hits == total {
                "基座命中"
            } else if hits > 0 {
                "部分命中"
            } else {
                "基座落空"
            };
            AuditLine {
                id: row.id.clone(),
                label: row.label.clone(),
                group: row.group.clone(),
                kind: kind_label(row.kind),
                drivers: if missing.is_empty() {
                    row.drivers.clone()
                } else {
                    row.drivers
                        .iter()
                        .map(|d| {
                            let (kind, _) = driver_key(d);
                            if matches!(kind, "bone" | "morph") {
                                format!("{d} ✗")
                            } else {
                                d.clone()
                            }
                        })
                        .collect()
                },
                asset_hits: hits,
                asset_total: total,
                verdict,
            }
        })
        .collect()
}

/// 静态 + 资产两级问题汇总（给体检页顶部）。
pub fn audit_summary(
    catalog: &FaceShapeCatalog,
    rows: &[ParamAuditRow],
    lines: &[AuditLine],
) -> Vec<String> {
    let mut out = Vec::new();
    let issues = nh_customize::audit_issues(rows);
    if issues.is_empty() {
        out.push("静态审计：全部参数有驱动落点（无空转滑杆）".to_owned());
    } else {
        for (id, reason) in issues {
            out.push(format!("静态问题 {id}：{reason}"));
        }
    }
    let gaps = nh_customize::requirements_gaps(catalog);
    if gaps.is_empty() {
        out.push("需求覆盖：3.1 全部条目有参数承接".to_owned());
    } else {
        for (item, reason) in gaps {
            out.push(format!("需求缺口 {item}：{reason}"));
        }
    }
    let missing: Vec<&str> = lines
        .iter()
        .filter(|line| line.verdict == "基座落空" || line.verdict == "部分命中")
        .map(|line| line.id.as_str())
        .collect();
    if !missing.is_empty() {
        out.push(format!(
            "基座未命中：{} 项（{}）",
            missing.len(),
            missing.join("、")
        ));
    }
    out
}

/// 供「体检」页按分类折叠：返回 (kind 标签, 数量)。
pub fn kind_histogram(lines: &[AuditLine]) -> Vec<(&'static str, usize)> {
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for line in lines {
        match counts.iter_mut().find(|(kind, _)| *kind == line.kind) {
            Some((_, count)) => *count += 1,
            None => counts.push((line.kind, 1)),
        }
    }
    counts
}

/// 空参数表时也能给体检页兜底。
pub fn catalog_rows(catalog: &FaceShapeCatalog) -> Vec<ParamAuditRow> {
    nh_customize::audit_face(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_covers_all_params_and_flags_dead_sliders() {
        let catalog = FaceShapeCatalog::default_human();
        let rows = catalog_rows(&catalog);
        assert_eq!(rows.len(), catalog.params().len());
        let issues = nh_customize::audit_issues(&rows);
        assert!(issues.is_empty(), "内置参数表不应有空转滑杆：{issues:?}");
        let lines = audit_against_asset(&rows, None);
        assert!(lines
            .iter()
            .all(|line| line.verdict == "由烘焙落地" || line.verdict == "待体检"));
        assert!(lines
            .iter()
            .any(|line| line.kind == "程序化" && line.verdict == "由烘焙落地"));
    }

    #[test]
    fn audit_checks_asset_hits() {
        let catalog = FaceShapeCatalog::default_human();
        let rows = catalog_rows(&catalog);
        let mut facts = AssetFacts::default();
        for row in &rows {
            for driver in &row.drivers {
                let (kind, name) = driver_key(driver);
                match kind {
                    "bone" => {
                        facts.bone_names.insert(name.to_owned());
                    }
                    "morph" => {
                        facts.morph_names.insert(name.to_owned());
                    }
                    _ => {}
                }
            }
        }
        let lines = audit_against_asset(&rows, Some(&facts));
        assert!(lines.iter().all(|line| line.verdict != "基座落空"));
        facts.bone_names.clear();
        let lines = audit_against_asset(&rows, Some(&facts));
        assert!(lines
            .iter()
            .any(|line| line.kind == "骨骼" && line.verdict == "基座落空"));
    }
}
