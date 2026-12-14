//! `KHR_xmp_json_ld` 的导入契约（2026-12-14）。
//!
//! 这个扩展**不影响任何像素**，所以它最容易被「反正看不出来」当成已支持。
//! 这里钉的是数据面的四件事：
//!
//! | 断言 | 防的是什么 |
//! |---|---|
//! | 包表数量 + 属性摊平 | 只会读 `packets[0]` / 把 RDF 结构原样塞成 JSON 串 |
//! | 引用表（元素 → 包） | 只存包、丢掉「挂在谁身上」，信息展示时无从对应 |
//! | 越界 `packet` 只告警 | 坏元数据让整份资产导入失败（元数据不该有这种权力） |
//! | 无 XMP 的资产报告不多一段 | 397 项像素回归的 dump 基准输出被噪声污染 |
//!
//! 另有一条**旧名等价**：`KHR_xmp` 与 `KHR_xmp_json_ld` 的结构相同，不能只认新名。

use std::path::{Path, PathBuf};

use r3e_asset::extensions::{render_report, XmpPacket};
use r3e_asset::{dump_asset, import_gltf};

fn temp_dir(tag: &str) -> PathBuf {
    // 用 `CARGO_TARGET_TMPDIR`（target/tmp）：`std::env::temp_dir()` 在受限沙箱里
    // 会被拒绝写盘，那是环境问题，不该让契约测试红。
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("xmp_{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

fn write_gltf(dir: &Path, name: &str, json: &str) -> PathBuf {
    let path = dir.join(format!("{name}.gltf"));
    std::fs::write(&path, json).expect("写 gltf");
    path
}

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

/// 两个包 + 节点 / 材质各引用一处；第二包只有标题（对应官方样例的 mesh 元数据）。
fn two_packet_gltf(extension: &str) -> String {
    format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "r3e-test" }},
  "extensionsUsed": ["{extension}"],
  "extensions": {{
    "{extension}": {{
      "packets": [
        {{
          "@context": {{ "dc": "http://purl.org/dc/elements/1.1/", "rdf": "http://www.w3.org/1999/02/22-rdf-syntax-ns#" }},
          "@id": "",
          "dc:title": {{ "@type": "rdf:Alt", "rdf:_1": {{ "@language": "en-us", "@value": "Sample glTF with XMP metadata" }} }},
          "dc:creator": {{ "@list": ["CreatorName", "CreatorEmail@email.com"] }},
          "dc:format": "model/gltf+json"
        }},
        {{
          "dc:title": {{ "@type": "rdf:Alt", "rdf:_1": {{ "@language": "en-us", "@value": "My Cube Mesh" }} }}
        }}
      ]
    }}
  }},
  "materials": [
    {{ "name": "m", "extensions": {{ "{extension}": {{ "packet": 1 }} }} }}
  ],
  "nodes": [
    {{ "name": "n", "extensions": {{ "{extension}": {{ "packet": 0 }} }} }}
  ],
  "scenes": [ {{ "nodes": [0] }} ],
  "scene": 0
}}"#
    )
}

#[test]
fn packets_flatten_rdf_structure_into_text() {
    let dir = temp_dir("flatten");
    let path = write_gltf(&dir, "xmp", &two_packet_gltf("KHR_xmp_json_ld"));
    let entry = import_gltf(&path).expect("带 XMP 的资产应能导入");

    assert_eq!(entry.extensions.xmp_packets.len(), 2);
    let first = &entry.extensions.xmp_packets[0];
    // `rdf:Alt` 取第一项的语言值；`@context` / `@id` 不进属性表。
    assert_eq!(first.title(), Some("Sample glTF with XMP metadata"));
    assert_eq!(
        first.get("dc:creator"),
        Some("CreatorName; CreatorEmail@email.com"),
        "`@list` 集合按 `; ` 连接"
    );
    assert_eq!(first.get("dc:format"), Some("model/gltf+json"));
    assert!(
        !first.values.contains_key("@context") && !first.values.contains_key("@id"),
        "结构键不进属性表"
    );
    assert_eq!(
        entry.extensions.xmp_packets[1].title(),
        Some("My Cube Mesh")
    );
}

#[test]
fn refs_point_back_to_the_declaring_elements() {
    let dir = temp_dir("refs");
    let path = write_gltf(&dir, "xmp", &two_packet_gltf("KHR_xmp_json_ld"));
    let entry = import_gltf(&path).expect("导入");
    let mut refs: Vec<(String, usize)> = entry
        .extensions
        .xmp_refs
        .iter()
        .map(|r| (r.target.clone(), r.packet))
        .collect();
    refs.sort();
    let mut expected = vec![("materials/0".to_string(), 1), ("nodes/0".to_string(), 0)];
    expected.sort();
    assert_eq!(refs, expected);
}

#[test]
fn legacy_khr_xmp_name_parses_the_same_way() {
    let dir = temp_dir("legacy");
    let path = write_gltf(&dir, "legacy", &two_packet_gltf("KHR_xmp"));
    let entry = import_gltf(&path).expect("旧名资产应能导入");
    assert_eq!(entry.extensions.xmp_packets.len(), 2);
    assert_eq!(entry.extensions.xmp_refs.len(), 2);
    assert_eq!(
        entry.extensions.xmp_packets[0].title(),
        Some("Sample glTF with XMP metadata")
    );
}

#[test]
fn out_of_range_packet_is_ignored_not_fatal() {
    let dir = temp_dir("oob");
    let json = r#"{
  "asset": { "version": "2.0" },
  "extensionsUsed": ["KHR_xmp_json_ld"],
  "extensions": { "KHR_xmp_json_ld": { "packets": [ { "dc:title": "only one" } ] } },
  "nodes": [
    { "extensions": { "KHR_xmp_json_ld": { "packet": 0 } } },
    { "extensions": { "KHR_xmp_json_ld": { "packet": 7 } } }
  ],
  "scenes": [ { "nodes": [0, 1] } ],
  "scene": 0
}"#;
    let path = write_gltf(&dir, "oob", json);
    let entry = import_gltf(&path).expect("越界引用不该让导入失败");
    assert_eq!(entry.extensions.xmp_packets.len(), 1);
    assert_eq!(
        entry.extensions.xmp_refs.len(),
        1,
        "只有 packet 0 那条保留，packet 7 被丢弃"
    );
    assert_eq!(entry.extensions.xmp_refs[0].target, "nodes/0");
}

#[test]
fn dump_report_has_xmp_section_only_when_present() {
    let dir = temp_dir("dump");
    let with = write_gltf(&dir, "with", &two_packet_gltf("KHR_xmp_json_ld"));
    let entry = import_gltf(&with).expect("导入");
    let report = render_report(&entry).expect("有扩展时必须出报告段");
    assert!(report.contains("XMP 元数据（KHR_xmp_json_ld）: 2 包，引用 2 处"));
    assert!(report.contains("首包标题: Sample glTF with XMP metadata"));
    assert!(report.contains("nodes/0 → packet 0"));

    let plain = write_gltf(
        &dir,
        "plain",
        r#"{ "asset": { "version": "2.0" }, "nodes": [], "scenes": [ { "nodes": [] } ], "scene": 0 }"#,
    );
    let plain_entry = import_gltf(&plain).expect("普通资产应能导入");
    assert!(
        render_report(&plain_entry).is_none(),
        "没有任何扩展时报告不能多出「扩展:」段（像素回归的 dump 基准）"
    );
    let text = dump_asset(&plain).expect("dump 应成功");
    assert!(!text.contains("XMP"), "无 XMP 的 dump 一个字都不许多");
}

#[test]
fn official_sample_exposes_two_packets() {
    let Some(path) = sample("XmpMetadataRoundedCube") else {
        eprintln!("跳过：缺少 XmpMetadataRoundedCube 样例");
        return;
    };
    let entry = import_gltf(&path).expect("官方样例应能导入");
    assert_eq!(entry.extensions.xmp_packets.len(), 2);
    // 官方样例的两处引用：资产级 `asset`（packet 0）+ 网格级 `meshes/0`（packet 1）。
    assert!(
        entry
            .extensions
            .xmp_refs
            .iter()
            .any(|r| r.target == "asset" && r.packet == 0),
        "资产级引用必须被记下，实际：{:?}",
        entry.extensions.xmp_refs
    );
    assert!(
        entry
            .extensions
            .xmp_refs
            .iter()
            .any(|r| r.target == "meshes/0" && r.packet == 1),
        "网格级引用必须被记下，实际：{:?}",
        entry.extensions.xmp_refs
    );
    assert_eq!(
        entry.extensions.xmp_packets[0].title(),
        Some("Sample glTF with XMP metadata")
    );
    assert_eq!(
        entry.extensions.xmp_packets[1].title(),
        Some("My Cube Mesh")
    );
}

/// 属性表的键必须排序稳定（同一份资产两次 dump 逐字节相同）。
#[test]
fn packet_values_are_stably_ordered() {
    let packet = XmpPacket {
        values: [
            ("b".to_string(), "2".to_string()),
            ("a".to_string(), "1".to_string()),
        ]
        .into_iter()
        .collect(),
    };
    let keys: Vec<&String> = packet.values.keys().collect();
    assert_eq!(keys, vec!["a", "b"]);
}
