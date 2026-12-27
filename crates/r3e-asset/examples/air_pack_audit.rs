//! AIR 动作包审计工具（方案 §6.2 / §8.1）。
//!
//! 用法：
//! ```text
//! cargo run -p r3e-asset --example air_pack_audit -- <动作包.air.bin|.air.json> [--strict] [--no-expected]
//! ```
//!
//! * 默认按 GreatSword 合并动作包的 115 个规范动作清单检查覆盖；
//! * `--no-expected` 关闭覆盖检查（审其它动作集时用）；
//! * `--strict` 严格模式：单位声明错标未生效、覆盖缺失 / 超出、骨架关键路径缺失均以退出码 1 失败；
//! * `--motions-out <路径>` 把由 ` (2)` Root 副本离线提取的 motions 示例 JSON 写到文件（不接运行时）。

use r3e_asset::air_import;
use r3e_asset::air_pack::{audit_doc, derived_motions_json, GREATSWORD_CANONICAL_ACTIONS};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let strict = args.iter().any(|a| a == "--strict");
    let no_expected = args.iter().any(|a| a == "--no-expected");
    let mut motions_out: Option<String> = None;
    let mut path: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--motions-out" && i + 1 < args.len() {
            motions_out = Some(args[i + 1].clone());
            i += 2;
            continue;
        }
        if !args[i].starts_with("--") && path.is_none() {
            path = Some(args[i].clone());
        }
        i += 1;
    }
    let Some(path) = path else {
        eprintln!(
            "用法: air_pack_audit <文件.air.bin|.air.json> [--strict] [--no-expected] [--motions-out <路径>]"
        );
        std::process::exit(2);
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(err) => {
            eprintln!("读取失败 `{path}`：{err}");
            std::process::exit(2);
        }
    };
    let doc = match air_import::parse_bytes(&bytes) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("解析失败 `{path}`：{err}");
            std::process::exit(2);
        }
    };
    let expected: &[&str] = if no_expected {
        &[]
    } else {
        &GREATSWORD_CANONICAL_ACTIONS
    };
    let rep = audit_doc(&doc, expected);

    println!("== AIR 动作包审计 ==");
    println!("文件: {path}");
    let n = &rep.normalize;
    println!(
        "单位: 声明 {} m/unit、up {}、front {}；源 {} m/unit、up {} → {}",
        n.declared_meters_per_unit,
        n.declared_up_axis,
        n.declared_front_axis,
        n.source_native_unit_meters
            .map(|v| format!("{v}"))
            .unwrap_or_else(|| "—".into()),
        n.source_native_up_axis.as_deref().unwrap_or("—"),
        if n.unit_mismatch() {
            format!(
                "错标，按源元数据校正（模式 {:?}，轴向 {:?}，尺度 {}）",
                n.mode, n.axis, n.scale
            )
        } else if n.metadata_mismatch {
            format!(
                "声明不可信且未校正：{}",
                n.warning.as_deref().unwrap_or("—")
            )
        } else {
            "声明与源自洽，不做变换".to_string()
        }
    );
    if let Some(m) = &n.mesh_before {
        println!("  网格 AABB（校正前）: min={:?} max={:?}", m.min, m.max);
    }
    if let Some(m) = &n.mesh_after {
        println!("  网格 AABB（校正后）: min={:?} max={:?}", m.min, m.max);
    }
    if let Some(s) = &n.skeleton {
        println!("  骨架绑定 AABB: min={:?} max={:?}", s.min, s.max);
    }
    println!(
        "片段: {}（{} 基础 + {} `(n)` 副本）；Root 独占 {}；基础名带根位移 {}；副本带根位移 {}；副本零根位移 {}；根旋转非 0 {}",
        rep.clip_count,
        rep.base_count,
        rep.duplicate_count,
        rep.root_only_count,
        rep.base_with_root_motion,
        rep.duplicate_with_root_motion,
        rep.duplicate_static,
        rep.root_rotation_count,
    );
    if rep.expected_total > 0 {
        println!(
            "覆盖: {}/{}（缺失 {}，多余 {}）",
            rep.covered,
            rep.expected_total,
            rep.missing.len(),
            rep.unexpected.len()
        );
    } else {
        println!("覆盖: 未检查（--no-expected）");
    }
    println!(
        "notify / motions: {} / {}（预留通道，AIR-T01）",
        rep.notify_count, rep.motion_count
    );
    println!(
        "motions 离线示例（由 ` (2)` Root 副本根平移轨提取，不接运行时）: {} 条",
        rep.derived_motions.len()
    );
    if let Some(first) = rep.derived_motions.first() {
        println!(
            "  示例: {}（duration {:.3}s，total {:.3}m，max_speed {:.2}m/s，{} 采样点）",
            first.clip,
            first.duration,
            first.total,
            first.max_speed,
            first.samples.len()
        );
    }
    if let Some(out_path) = &motions_out {
        let json = derived_motions_json(&rep.derived_motions);
        match std::fs::write(out_path, serde_json::to_string_pretty(&json).unwrap()) {
            Ok(()) => println!("  已写出 motions 示例 JSON: {out_path}"),
            Err(err) => {
                eprintln!("写出失败 `{out_path}`：{err}");
                std::process::exit(2);
            }
        }
    }
    println!(
        "骨架关键路径: {}",
        if rep.skeleton_missing.is_empty() {
            "OK".to_string()
        } else {
            format!("缺失 {:?}", rep.skeleton_missing)
        }
    );
    println!("问题清单（{} 条）:", rep.issues.len());
    for issue in &rep.issues {
        println!("  - {issue}");
    }

    if strict {
        let failed = n.unit_mismatch()
            || n.warning.is_some()
            || (rep.expected_total > 0 && (!rep.missing.is_empty() || !rep.unexpected.is_empty()))
            || !rep.skeleton_missing.is_empty();
        if failed {
            eprintln!("严格模式：审计未通过");
            std::process::exit(1);
        }
    }
}
