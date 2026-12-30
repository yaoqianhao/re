//! One-shot: stamp `extras.nh_morph_calibration = art_authored` on a finalized GLB.
//!
//! The female master's ARKit/face morphs are carried from the art asset (not rebaked
//! by `nh`), so `art_authored` is the correct basis. This tool only touches the JSON
//! metadata; geometry/bin chunks are preserved.

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let src = args.next().unwrap_or_else(|| {
        eprintln!("usage: stamp_morphs <in.glb> [out.glb] [channels=52]");
        std::process::exit(2);
    });
    let out = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("{}_stamped.glb", src.to_string_lossy())));
    let channels = args
        .next()
        .and_then(|v| v.to_string_lossy().parse::<usize>().ok())
        .unwrap_or(52);

    let mut glb = nh_io::GlbFile::from_path(&src).unwrap_or_else(|err| {
        eprintln!("read {}: {err}", src.to_string_lossy());
        std::process::exit(1);
    });
    nh_io::stamp_art_morphs(&mut glb, channels);
    nh_io::save_glb(&glb, &out).unwrap_or_else(|err| {
        eprintln!("write {}: {err}", out.display());
        std::process::exit(1);
    });
    println!(
        "stamped art_authored channels={channels}: {} -> {}",
        src.to_string_lossy(),
        out.display()
    );
}
