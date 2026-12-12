//! `EXT/KHR_meshopt_compression`（B7 前半）的导入契约。
//!
//! **判据不是「能导入」而是「解出来的数据与非压缩变体一致」**。只断言「加载成功」会放过
//! 一整类错误 —— 解压出来的顶点顺序、属性偏移、滤镜反算，任何一处错了都还是「能出图」，
//! 只是图不对。两个层次分开钉：
//!
//! 1. **逐字节**：`MeshoptCubeTest` 是官方为这件事准备的资产 —— 35 个网格、顶点数与
//!    三角形数与非压缩变体**完全相同**，可以把每个字节都拿来比。它覆盖
//!    `ATTRIBUTES` × {NONE, OCTAHEDRAL 8/16, QUATERNION, EXPONENTIAL, COLOR 8/16}、
//!    `TRIANGLES` 与 `INDICES` × 步长 2 / 4，版本 0 与版本 1 的顶点流都有。
//! 2. **拓扑 + 包围盒**：`BrainStem` / `DragonAttenuation` 的 meshopt 变体经过 gltfpack
//!    重排，顶点数**合法地**与原变体不同（去重、重排顶点顺序都是压缩前的常规操作），
//!    逐顶点比一定失败。这两个资产钉住「三角形数与世界空间包围盒一致」——
//!    位置解错、差分/异或还原错、滤镜反算错，包围盒立刻散架。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry};

fn model(name: &str, variant: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(name)
        .join(variant)
        .join(format!("{name}.gltf"));
    path.is_file().then_some(path)
}

/// 三角形「旋转归一化」：每个三角形循环右移到最小索引开头。
///
/// meshopt 的索引编码器在压缩时会给每个三角形选一个旋转（`rotateTriangle` 挑出能被边
/// FIFO 复用的那个顶点），解码器如实输出旋转后的三元组。旋转不改变三角形与绕序，
/// 渲染结果逐像素相同，所以参考变体的索引不能直接逐元素比。
fn canonical_indices(indices: &[u32]) -> Vec<[u32; 3]> {
    indices
        .chunks_exact(3)
        .map(|tri| {
            let pivot = (0..3).min_by_key(|i| tri[*i]).unwrap_or(0);
            [tri[pivot], tri[(pivot + 1) % 3], tri[(pivot + 2) % 3]]
        })
        .collect()
}

/// 顶点数相同的两个变体的**逐字节**比较（只对 `MeshoptCubeTest` 用）。
fn geometry_mismatch(reference: &AssetEntry, compressed: &AssetEntry) -> Option<String> {
    if reference.meshes.len() != compressed.meshes.len() {
        return Some(format!(
            "网格数不同：{} vs {}",
            reference.meshes.len(),
            compressed.meshes.len()
        ));
    }
    for (i, (a, b)) in reference.meshes.iter().zip(&compressed.meshes).enumerate() {
        let len = |what: &str, x: usize, y: usize| {
            (x != y).then(|| format!("网格 #{i}（{}）的{what} {x} vs {y}", a.name))
        };
        if let Some(msg) = len("顶点数", a.positions.len(), b.positions.len()) {
            return Some(msg);
        }
        if let Some(msg) = len("索引数", a.indices.len(), b.indices.len()) {
            return Some(msg);
        }
        let f3 = |x: &[[f32; 3]], y: &[[f32; 3]], what: &str| {
            x.iter().zip(y).position(|(p, q)| p != q).map(|at| {
                format!(
                    "网格 #{i}（{}）的 {what} 在 #{at} 处不同：{:?} vs {:?}",
                    a.name, x[at], y[at]
                )
            })
        };
        if let Some(msg) = f3(&a.positions, &b.positions, "positions") {
            return Some(msg);
        }
        if let Some(msg) = f3(&a.normals, &b.normals, "normals") {
            return Some(msg);
        }
        if let Some(at) = a.uvs.iter().zip(&b.uvs).position(|(p, q)| p != q) {
            return Some(format!(
                "网格 #{i}（{}）的 uvs 在 #{at} 处不同：{:?} vs {:?}",
                a.name, a.uvs[at], b.uvs[at]
            ));
        }
        let (ta, tb) = (canonical_indices(&a.indices), canonical_indices(&b.indices));
        if ta != tb {
            let at = ta.iter().zip(&tb).position(|(p, q)| p != q).unwrap_or(0);
            return Some(format!(
                "网格 #{i}（{}）的第 {at} 个三角形不同：{:?} vs {:?}",
                a.name, ta[at], tb[at]
            ));
        }
    }
    None
}

fn bounds(entry: &AssetEntry) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for mesh in &entry.meshes {
        for p in &mesh.positions {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
    }
    (lo, hi)
}

/// 拓扑（三角形数）与世界空间包围盒一致 —— 用于顶点数被 gltfpack 重排过的资产。
fn topology_mismatch(reference: &AssetEntry, compressed: &AssetEntry, tol: f32) -> Option<String> {
    if reference.meshes.len() != compressed.meshes.len() {
        return Some(format!(
            "网格数不同：{} vs {}",
            reference.meshes.len(),
            compressed.meshes.len()
        ));
    }
    for (i, (a, b)) in reference.meshes.iter().zip(&compressed.meshes).enumerate() {
        let (ta, tb) = (a.indices.len() / 3, b.indices.len() / 3);
        if ta != tb {
            return Some(format!("网格 #{i}（{}）三角形数 {ta} vs {tb}", a.name));
        }
    }
    let (lo_a, hi_a) = bounds(reference);
    let (lo_b, hi_b) = bounds(compressed);
    for i in 0..3 {
        if (lo_a[i] - lo_b[i]).abs() > tol || (hi_a[i] - hi_b[i]).abs() > tol {
            return Some(format!(
                "包围盒第 {i} 轴不同：{:?}..{:?} vs {:?}..{:?}",
                lo_a[i], hi_a[i], lo_b[i], hi_b[i]
            ));
        }
    }
    None
}

fn import_pair(
    name: &str,
    reference_variant: &str,
    compressed_variant: &str,
) -> Option<(AssetEntry, AssetEntry)> {
    let (Some(reference_path), Some(compressed_path)) = (
        model(name, reference_variant),
        model(name, compressed_variant),
    ) else {
        eprintln!("跳过：缺少 {name} 的样例变体");
        return None;
    };
    let reference = import_gltf(&reference_path).expect("参考变体应能导入");
    let compressed = import_gltf(&compressed_path).expect("meshopt 变体应能导入");
    Some((reference, compressed))
}

#[test]
fn cube_test_covers_every_codec_and_filter() {
    // 这个资产是官方为 meshopt 准备的：35 个网格，ATTRIBUTES/TRIANGLES/INDICES 与
    // 四种滤镜全在这。`glTF` 变体的 fallback 缓冲是**真文件**（能直接读），
    // `glTF-Meshopt` 变体把同一批数据压掉并删掉了 fallback —— 两者解出来必须一样。
    let Some((reference, compressed)) = import_pair("MeshoptCubeTest", "glTF", "glTF-Meshopt")
    else {
        return;
    };
    if let Some(detail) = geometry_mismatch(&reference, &compressed) {
        panic!("MeshoptCubeTest: glTF-Meshopt 解出来的几何与 glTF 不一致：{detail}");
    }
}

#[test]
fn brain_stem_matches_its_uncompressed_variant() {
    // 顶点数不同（34159 → 34084）是 gltfpack 去重/重排的结果，不是解码错误；
    // 三角形数必须一致，包围盒误差来自量化往返。
    for variant in ["glTF-Meshopt", "glTF-Meshopt-EXT"] {
        let Some((reference, compressed)) = import_pair("BrainStem", "glTF", variant) else {
            return;
        };
        if let Some(detail) = topology_mismatch(&reference, &compressed, 1e-3) {
            panic!("BrainStem: {variant} 的拓扑/包围盒与 glTF 不一致：{detail}");
        }
    }
}

#[test]
fn dragon_attenuation_matches_its_uncompressed_variant() {
    for variant in ["glTF-Meshopt", "glTF-Meshopt-EXT"] {
        let Some((reference, compressed)) = import_pair("DragonAttenuation", "glTF", variant)
        else {
            return;
        };
        if let Some(detail) = topology_mismatch(&reference, &compressed, 1e-3) {
            panic!("DragonAttenuation: {variant} 的拓扑/包围盒与 glTF 不一致：{detail}");
        }
    }
}

/// 采样片段的姿态：节点下标 → 四元数。
fn sampled_pose(entry: &AssetEntry, time: f32) -> std::collections::BTreeMap<u32, [f32; 4]> {
    let Some(clip) = entry.animations.first() else {
        return Default::default();
    };
    let mut out = std::collections::BTreeMap::new();
    for track in &clip.tracks {
        if let Some(key) = track.sample(time) {
            out.insert(track.node_index, key.rotation.to_array());
        }
    }
    out
}

#[test]
fn brain_stem_animation_survives_meshopt() {
    // glTF 变体把旋转存成 f32，meshopt 变体（gltfpack）把它量化成 **归一化 i16**
    // 并挂了 `QUATERNION` 滤镜。这条判据钉的是「同一时刻的姿态一致」——
    // 反滤镜一旦把分量当无符号读，w 会恒为 0，姿态整段塌成乱麻，
    // 而包围盒/三角形数判据完全看不出来（几何是好的，只是骨骼错了）。
    //
    // 两个变体的采样时刻表不同（1309 帧 vs 1048 帧，gltfpack 重采样到 30fps），
    // 所以不比逐帧，只比同一 wall-clock 时刻的插值结果。
    let Some((reference, compressed)) = import_pair("BrainStem", "glTF", "glTF-Meshopt") else {
        return;
    };
    let duration = reference.animations[0]
        .duration
        .min(compressed.animations[0].duration);
    let mut compared = 0usize;
    for phase in [0.0f32, 0.25, 0.5, 0.75] {
        let t = duration * phase;
        let (a, b) = (sampled_pose(&reference, t), sampled_pose(&compressed, t));
        for (node, ra) in &a {
            let Some(rb) = b.get(node) else {
                // gltfpack 把常量轨道整个删掉，缺的是「本来就不动」的节点，跳过。
                continue;
            };
            let dot: f32 = (0..4).map(|i| ra[i] * rb[i]).sum();
            assert!(
                dot.abs() > 0.98,
                "节点 {node} 在 t={t:.3} 的四元数差异过大：{ra:?} vs {rb:?}（|dot|={:.4}）",
                dot.abs()
            );
            compared += 1;
        }
    }
    assert!(compared >= 40, "只比到 {compared} 组姿态，样本没覆盖到动画");
}

#[test]
fn assets_without_meshopt_are_untouched() {
    // 零迁移守卫：不带该扩展的资产走原解析路径（`expand` 返回 None），
    // 展开逻辑一行都不执行。这里用步骤数最多的 `Box` 做个最小对照。
    let Some(path) = model("Box", "glTF") else {
        eprintln!("跳过：缺少 Box 样例");
        return;
    };
    let entry = import_gltf(&path).expect("Box 应能导入");
    assert_eq!(entry.meshes.len(), 1);
    assert_eq!(entry.meshes[0].positions.len(), 24);
}
