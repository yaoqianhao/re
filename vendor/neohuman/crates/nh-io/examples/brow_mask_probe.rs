//! 真实参数下的擦除探针：跑一遍全流程、打印记账、把擦除后的贴图与 mask 落盘。
//!
//! 用法（release 才有参考意义，debug 会把两次 JPEG 编解码放大十倍）：
//! `cargo run --release --example brow_mask_probe -p nh-io`
use std::time::Instant;

use nh_customize::detail::{BrowShape, BrowSpec};
use nh_io::brow_apply;
use nh_io::brow_mask::{self, BrowMaskOptions};
use nh_io::GlbFile;

fn main() {
    let out_dir = std::path::Path::new("target/brow_mask_probe");
    std::fs::create_dir_all(out_dir).expect("建目录");

    // 默认用工作台的默认资产（`_facefix` 那份：`face_*` 骨朝向已与网格对齐）。
    // 裸 `mote3.glb` 的 `face_*` 骨在 -z 侧（骨与网格差 180°），拿它验擦除会得到
    // 「眉卡片贴到后脑」的假象——排查时踩过，别再用它当基准。
    let asset = std::env::var("BROW_ASSET")
        .unwrap_or_else(|_| "assets/default_male_mote3_facefix.glb".into());
    let t0 = Instant::now();
    let file = GlbFile::from_path(&asset).expect("读 mote3");
    println!(
        "载入 mote3 {:.1} ms（{} mesh / {} 材质 / {} 图）",
        t0.elapsed().as_secs_f32() * 1000.0,
        file.len("meshes"),
        file.len("materials"),
        file.len("images")
    );

    let spec = BrowSpec {
        shape: BrowShape::GentleArch,
        thickness: 0.55,
        length: 0.6,
        height: 0.5,
        tilt: 0.45,
        density: 0.5,
        erase_base: 0.8,
        ..BrowSpec::default()
    };
    let options = brow_apply::options_from_spec(&spec);
    let t1 = Instant::now();
    let plan = brow_apply::plan_brows(&file, &options).expect("规划");
    let build = plan.build_geometry(&options);
    println!(
        "规划 + 几何 {:.1} ms（{} 顶点）",
        t1.elapsed().as_secs_f32() * 1000.0,
        build.geometry.vertices.len()
    );
    println!(
        "basis front {:?} up {:?} right {:?} | ipd {:.1}mm | 脸皮 {} 顶点 / {} 三角",
        plan.basis.front,
        plan.basis.up,
        plan.basis.right,
        plan.ipd * 1000.0,
        plan.surface_vertices,
        plan.surface_triangles
    );
    for side in &plan.sides {
        let first = side.arc.samples.first().map(|s| s.position);
        let mid = side
            .arc
            .samples
            .get(side.arc.samples.len() / 2)
            .map(|s| (s.position, s.normal));
        println!(
            "  {:?} 骨 {:?} 采样 {} 丢点 {} 弧长 {:.1}mm | 首点 {:?} | 中点 {:.4?}",
            side.side,
            side.bone,
            side.sampled,
            side.dropped,
            side.arc_length() * 1000.0,
            first,
            mid
        );
    }

    // 落盘眉卡片顶点：UV 反投影的期望区域用 Python 独立复算，避免自己验自己。
    {
        use std::io::Write;
        let mut f = std::fs::File::create(out_dir.join("brow_points.txt")).expect("建点云文件");
        for v in &build.geometry.vertices {
            writeln!(
                f,
                "{:.6} {:.6} {:.6}",
                v.position.x, v.position.y, v.position.z
            )
            .expect("写点");
        }
        println!("眉卡片顶点落盘 {} 个", build.geometry.vertices.len());
    }

    let t2 = Instant::now();
    let mask_options = BrowMaskOptions {
        erase: spec.erase_base,
        emit_mask: true,
        ..BrowMaskOptions::default()
    };
    let (erased, report) = brow_mask::erase_base_brows(&file, &build, &mask_options).expect("擦除");
    println!(
        "擦除 + 重编码 {:.1} ms",
        t2.elapsed().as_secs_f32() * 1000.0
    );
    println!("{}", report.summary());
    for note in &report.notes {
        println!("  - {note}");
    }
    println!(
        "面片 mesh{}#prim{} 材质 {} → texture {} / texture {} / image {}",
        report.face_surface.0,
        report.face_surface.1,
        report.face_surface.2,
        report.source_texture,
        report.texture_index,
        report.image_index
    );

    // 落盘擦除后的贴图
    let view = erased.json["images"][report.image_index]["bufferView"]
        .as_u64()
        .expect("bufferView") as usize;
    let bv = &erased.json["bufferViews"][view];
    let off = bv["byteOffset"].as_u64().unwrap_or(0) as usize;
    let len = bv["byteLength"].as_u64().unwrap() as usize;
    let jpg = &erased.bin[off..off + len];
    std::fs::write(out_dir.join("face_erased.jpg"), jpg).expect("写擦除图");
    println!("擦除后贴图 {} KB", jpg.len() / 1024);

    // 落盘原图与 mask，方便并排看。注意取图要按 `source_texture` 追到原 `image`，
    // 直接用新文件里的 `image_index` 会越界到别的贴图（新文件比原文件多一张）。
    let orig_image = file.json["textures"]
        .get(report.source_texture)
        .and_then(|t| t.get("source"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let orig_view = file.json["images"][orig_image]["bufferView"].as_u64();
    if let Some(v) = orig_view {
        let bv = &file.json["bufferViews"][v as usize];
        let off = bv["byteOffset"].as_u64().unwrap_or(0) as usize;
        let len = bv["byteLength"].as_u64().unwrap() as usize;
        std::fs::write(out_dir.join("face_original.jpg"), &file.bin[off..off + len]).ok();
    }
    if let Some(png) = &report.mask_png {
        std::fs::write(out_dir.join("brow_mask.png"), png).expect("写 mask");
        println!(
            "mask {} KB（{}×{}）",
            png.len() / 1024,
            report.mask_size.0,
            report.mask_size.1
        );
    }

    let t3 = Instant::now();
    nh_io::glb_write::save(&erased, out_dir.join("mote3_brow_erased.glb")).expect("存 GLB");
    println!(
        "存 GLB {:.1} ms（{:.2} MB）",
        t3.elapsed().as_secs_f32() * 1000.0,
        std::fs::metadata(out_dir.join("mote3_brow_erased.glb"))
            .map(|m| m.len() as f32 / 1e6)
            .unwrap_or(0.0)
    );
    println!("总耗时 {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0);

    // ---- 端到端：规划 → 独立眉网格写盘（复用宿主 skin）→ 底图擦除，一次做完
    let t4 = Instant::now();
    let write = nh_io::brow_write::BrowWriteOptions {
        erase_base: spec.erase_base,
        ..Default::default()
    };
    let (final_glb, wrep) =
        nh_io::brow_write::brows_into_asset(&file, &options, &write).expect("眉写盘");
    println!("\n[写盘] {:.1} ms", t4.elapsed().as_secs_f32() * 1000.0);
    println!("{}", wrep.summary());
    for n in &wrep.notes {
        println!("  - {n}");
    }
    let meshes_now = final_glb.json["meshes"]
        .as_array()
        .map(|m| m.len())
        .unwrap_or(0);
    let meshes_before = file.json["meshes"].as_array().map(|m| m.len()).unwrap_or(0);
    let prims = final_glb.json["meshes"][wrep.mesh_index]["primitives"]
        .as_array()
        .map(|p| p.len())
        .unwrap_or(0);
    let attrs = &final_glb.json["meshes"][wrep.mesh_index]["primitives"][0]["attributes"];
    let skinned = final_glb.json["nodes"][wrep.node_index]
        .get("skin")
        .is_some();
    println!(
        "核对：mesh 数 {meshes_before} → {meshes_now}，眉 mesh#{} primitive {prims} 个，JOINTS_0={} WEIGHTS_0={}，节点写 skin={}（skin#{}）",
        wrep.mesh_index,
        attrs.get("JOINTS_0").is_some(),
        attrs.get("WEIGHTS_0").is_some(),
        skinned,
        wrep.skin_index
    );
    nh_io::glb_write::save(&final_glb, out_dir.join("mote3_brow.glb")).expect("存 GLB");
    println!(
        "总耗时（含写盘）{:.1} ms",
        t0.elapsed().as_secs_f32() * 1000.0
    );
}
