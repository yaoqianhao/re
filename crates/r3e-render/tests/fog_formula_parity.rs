//! 雾公式三处逐字同源契约（B7c / B6 L3 结构性防漂移）。
//!
//! 场景雾与雾体积公式在三个独立 shader 里各有一份实现：
//!   - shader.wgsl      主 PBR 管线（u_camera）
//!   - terrain.wgsl     地形独立管线（camera）
//!   - gpu_particle.wgsl 粒子雾片（fog_volume_uniform）
//!
//! WGSL 没有 include 机制，历史上靠「逐字对应」的人工约定同步；
//! 改一处忘两处就会造成地形/粒子与主场景的雾观感不一致，
//! 且这类偏差在静态检查里完全看不出来。
//!
//! 本测试把三处函数体抽取出来，归一化（去注释 / 空白 / 名称别名）后逐字比对。
//! 任何一处公式被单独修改，测试立即变红，把人工约定升级为 CI 强制。
//! 本文件不改任何 shader 源码，零 GPU、零像素回归。

const MAIN: &str = include_str!("../src/shader.wgsl");
const TERRAIN: &str = include_str!("../src/terrain.wgsl");
const PARTICLE: &str = include_str!("../src/gpu_particle.wgsl");

/// 从源码中截取 `fn name(..) { ... }` 的完整函数体，用大括号配平找右边界。
fn extract_fn(src: &str, name: &str) -> String {
    let needle = format!("fn {}(", name);
    let start = src
        .find(&needle)
        .unwrap_or_else(|| panic!("源码缺少函数 {name}"));
    let brace = src[start..]
        .find('{')
        .unwrap_or_else(|| panic!("函数 {name} 缺少函数体"))
        + start;
    let mut depth = 0i32;
    let mut end = brace;
    for (i, ch) in src.char_indices() {
        if i < brace {
            continue;
        }
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = i + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    src[start..end].to_string()
}

/// 归一化：去掉行注释与全部空白，再按调用方的别名表统一命名差异。
/// 别名只处理已知的「函数名前缀 / uniform 名 / 字段名」三类差异，
/// 不掩盖任何算术、常量、分支顺序的变化——那些正是要被锁死的。
fn canon(src: &str, name: &str, aliases: &[(&str, &str)]) -> String {
    let body = extract_fn(src, name);
    let mut joined = String::new();
    for line in body.lines() {
        joined.push_str(line.split("//").next().unwrap_or(""));
    }
    let mut out: String = joined.chars().filter(|c| !c.is_whitespace()).collect();
    for (from, to) in aliases {
        out = out.replace(from, to);
    }
    out
}

#[test]
fn fog_volume_one_formula_is_shared_across_all_three_shaders() {
    let main = canon(MAIN, "fog_volume_one", &[]);
    let terrain = canon(
        TERRAIN,
        "terrain_fog_volume_one",
        &[("terrain_fog_volume_one", "fog_volume_one")],
    );
    let particle = canon(PARTICLE, "fog_volume_one", &[]);
    assert_eq!(
        main, terrain,
        "terrain.wgsl 的雾体积单体公式与主 shader 偏离"
    );
    assert_eq!(
        main, particle,
        "gpu_particle.wgsl 的雾体积单体公式与主 shader 偏离"
    );
}

#[test]
fn scene_fog_factor_formula_is_shared_between_main_and_terrain() {
    let main = canon(MAIN, "scene_fog_factor", &[]);
    let terrain = canon(
        TERRAIN,
        "terrain_scene_fog_factor",
        &[
            ("terrain_scene_fog_factor", "scene_fog_factor"),
            ("camera.", "u_camera."),
        ],
    );
    assert_eq!(main, terrain, "terrain.wgsl 的场景雾公式与主 shader 偏离");
}

#[test]
fn fog_volume_at_aggregation_is_shared_across_all_three_shaders() {
    let main = canon(MAIN, "fog_volume_at", &[]);
    let terrain = canon(
        TERRAIN,
        "terrain_fog_volume_at",
        &[
            ("terrain_fog_volume_at", "fog_volume_at"),
            ("terrain_fog_volume_one", "fog_volume_one"),
            ("camera.", "u_camera."),
        ],
    );
    let particle = canon(
        PARTICLE,
        "fog_volume_at",
        &[
            ("fog_volume_uniform.count", "u_camera.fog_volume_count"),
            ("fog_volume_uniform.volumes", "u_camera.fog_volumes"),
        ],
    );
    assert_eq!(main, terrain, "terrain.wgsl 的雾体积聚合与主 shader 偏离");
    assert_eq!(
        main, particle,
        "gpu_particle.wgsl 的雾体积聚合与主 shader 偏离"
    );
}
