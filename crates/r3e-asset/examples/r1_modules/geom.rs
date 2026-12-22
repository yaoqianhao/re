//! R1 取景与 dump 报告解析的纯函数（从 r1_capture.rs 拆出，控制文件行数）。

/// 视图集合：对**每个**样本完全相同 —— 回归不再按形状挑角度、也不再手调 margin。
///
/// 角度族覆盖官方 `screenshot` 的几类摆拍：正视（front）、等轴 3/4（iso，对应 Box 那种
/// 三面等亮的 hero 图）、高位斜俯（top，对应 PotOfCoals 那种要看得进开口的）、侧视（side）、
/// 背面（back —— 以前是「正面被剔除时再翻到 -z 重拍一次」的 fallback，现在天然就有一份）。
#[derive(Clone, Copy)]
pub(crate) struct ViewDef {
    pub(crate) name: &'static str,
    /// 从目标指向眼睛的单位方向（世界系，Y-up）。
    pub(crate) dir: [f32; 3],
}

const fn view(name: &'static str, dir: [f32; 3]) -> ViewDef {
    ViewDef { name, dir }
}

pub(crate) const VIEWS: [ViewDef; 5] = [
    view("front", [0.0, 0.0, 1.0]),
    // 等轴 3/4：仰角 atan(1/√2) ≈ 35.26°，方位 45°。
    view("iso", [0.577_350_3, 0.577_350_3, 0.577_350_3]),
    // 高位斜俯：仰角 60°、方位 0（正前上方）。刻意不取 90° —— 正俯视时 up=+Y 退化，
    // 画面会绕视线随机打转，逐帧不可复现。
    view("top", [0.0, 0.866_025_4, 0.5]),
    view("side", [1.0, 0.0, 0.0]),
    view("back", [0.0, 0.0, -1.0]),
];

pub(crate) fn view_by_name(name: &str) -> Option<ViewDef> {
    VIEWS.iter().copied().find(|v| v.name == name)
}

/// 垂直 FOV 取 glTF-Sample-Viewer 的缺省 45°（`gltf/camera.js` 里 Camera 的构造）。
pub(crate) const VIEW_FOV_DEG: f32 = 45.0;
/// AABB 八角刚好贴边时的留白：1.0 会让模型压在画幅边缘（尤其 iso 的对角），1.04 约两像素。
pub(crate) const FIT_MARGIN: f32 = 1.04;

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let len = dot(v, v).sqrt();
    if len > 1e-6 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// 某视图下的相机：方向固定，距离由「AABB 八角全部落进画幅」反解。
///
/// 对角点 `p`（相对中心），沿视线轴的距离分量 `z = p·d`，横向 `x = |p·right|`、
/// `y = |p·up|`，则要求 `D >= z + y/tan(half_y)` 且 `D >= z + x/tan(half_x)`；
/// 取所有角的折中最大值即「刚好装下」，再乘留白。与形状、朝向无关，任何视图都成立。
pub(crate) fn camera_for_view(aabb: [f32; 6], v: &ViewDef, fov_deg: f32, aspect: f32) -> [f32; 7] {
    let c = [
        (aabb[0] + aabb[3]) / 2.0,
        (aabb[1] + aabb[4]) / 2.0,
        (aabb[2] + aabb[5]) / 2.0,
    ];
    let d = unit(v.dir);
    // 屏幕基：right = Y × d，up = d × right（d 不平行 Y，故 right 不会退化）。
    let right = unit(cross([0.0, 1.0, 0.0], d));
    let up = cross(d, right);
    let tan_y = (fov_deg.to_radians() / 2.0).tan();
    let tan_x = tan_y * aspect;
    let mut dist = 0.0_f32;
    for i in 0..8 {
        let p = [
            if i & 1 == 0 { aabb[0] } else { aabb[3] } - c[0],
            if i & 2 == 0 { aabb[1] } else { aabb[4] } - c[1],
            if i & 4 == 0 { aabb[2] } else { aabb[5] } - c[2],
        ];
        let z = dot(p, d);
        let x = dot(p, right).abs();
        let y = dot(p, up).abs();
        dist = dist.max(z + y / tan_y).max(z + x / tan_x);
    }
    if !dist.is_finite() || dist <= 0.0 {
        // 退化包围盒（单点 / 全零尺寸）兜底，避免除以零后拍出空图。
        dist = 1.0;
    }
    let dist = dist * FIT_MARGIN;
    [
        c[0] + d[0] * dist,
        c[1] + d[1] * dist,
        c[2] + d[2] * dist,
        c[0],
        c[1],
        c[2],
        fov_deg,
    ]
}

pub(crate) fn parse_anim_duration(log: &str) -> Option<f32> {
    let scan = |node_driven: bool| -> Option<f32> {
        let mut max_dur = 0.0_f32;
        let mut found = false;
        for line in log.lines() {
            let t = line.trim();
            // 节点动画行带「条轨道」，权重动画行带「条权重轨」（两者都是资产自身的
            // 周期，取最大值）；材质 / UV / 灯 / 相机的 pointer 行带「关键帧 /」。
            // 有节点或权重动画时优先用它们，避免把颜色轨道的短时长误当周期。
            let hit = if node_driven {
                t.contains("条轨道") || t.contains("条权重轨")
            } else {
                t.contains("关键帧 /")
            };
            if !hit {
                continue;
            }
            for tok in t.split_whitespace() {
                if let Some(num) = tok.strip_suffix('s') {
                    if let Ok(v) = num.parse::<f32>() {
                        if v > 0.0 {
                            max_dur = max_dur.max(v);
                            found = true;
                        }
                    }
                }
            }
        }
        found.then_some(max_dur)
    };
    scan(true).or_else(|| scan(false))
}

/// 解析 `--dump-asset` 的「权重片段」段：`(片段名, 时长)`，保持报告里的顺序。
///
/// 段头是 `形变（morph）计数:`，片段行形如
/// `"Individuals"  9.33s  1 条权重轨 / 281 关键帧（覆盖 8 个目标）`。
/// 只认段内以引号开头的行，遇到段尾（空行或非引号行）即停 —— 报告后面还有
/// 扩展段与审计段，不能把别的表里的引号行当成片段。
pub(crate) fn parse_morph_clips(log: &str) -> Vec<(String, Option<f32>)> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in log.lines() {
        let t = line.trim();
        if !inside {
            if t.starts_with("形变（morph）计数") {
                inside = true;
            }
            continue;
        }
        let Some(rest) = t.strip_prefix('"') else {
            // 「权重片段:」表头、明细行、段尾空行都不带引号：段头还没出现片段时继续，
            // 已经收集过片段说明段结束。
            if out.is_empty() {
                continue;
            }
            break;
        };
        let Some(end) = rest.find('"') else {
            break;
        };
        let tail = &rest[end + 1..];
        let duration = tail
            .split_whitespace()
            .find_map(|tok| tok.strip_suffix('s').and_then(|n| n.parse::<f32>().ok()));
        out.push((rest[..end].to_string(), duration));
    }
    out
}

/// 片段名 → 文件名安全串（非字母数字一律换成 `_`，连续的下划线压成一个）。
pub(crate) fn slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

pub(crate) fn parse_aabb(log: &str) -> Option<[f32; 6]> {
    // 实例化资产（`EXT_mesh_gpu_instancing`）优先取「实例 AABB」：网格自身 AABB 不含
    // 实例 TRS，125 个实例铺开 0..10 时按方块取景只会拍到一个方块（SimpleInstancing）。
    let base = parse_aabb_prefixed(
        log,
        &[("实例 AABB min: (", true), ("实例 AABB max: (", false)],
    )
    .or_else(|| {
        // 蒙皮资产优先取 dump 报告里的「蒙皮 AABB」（含 IBM 与节点静止世界变换）：
        // 网格局部 AABB 不含关节变换，RecursiveSkeletons 这类 IBM 内嵌绑定姿态的模型
        // 局部只有 [-5..5] 而蒙皮后是 [-30..30]×[0..125.1]，用局部 AABB 定位相机会把
        // 画面放大到触边裁切。旧格式日志没有这一段时回退逐网格 AABB（静态资产逐字节不变）。
        parse_aabb_prefixed(
            log,
            &[("蒙皮 AABB min: (", true), ("蒙皮 AABB max: (", false)],
        )
    })
    .or_else(|| parse_aabb_prefixed(log, &[("AABB min: (", true), ("AABB max: (", false)]))?;
    // 形变取景盒（方案 §4.2.7）：按默认权重形变后的范围，上面三种口径都不含它。
    // 与 base **取并集**而不是整块替换 —— 蒙皮 AABB 含 IBM 位移、实例 AABB 含铺开
    // 范围，只取形变盒会把这两侧的几何裁掉；反之形变盒又是静止盒之外的位移。
    // 没有形状的资产不产出这一行，`base` 原样返回（像素逐字节不变）。
    let Some(frame) = parse_aabb_prefixed(
        log,
        &[("形变取景盒 min: (", true), ("形变取景盒 max: (", false)],
    ) else {
        return Some(base);
    };
    Some([
        base[0].min(frame[0]),
        base[1].min(frame[1]),
        base[2].min(frame[2]),
        base[3].max(frame[3]),
        base[4].max(frame[4]),
        base[5].max(frame[5]),
    ])
}

fn parse_aabb_prefixed(log: &str, prefixes: &[(&str, bool)]) -> Option<[f32; 6]> {
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    let mut found = false;
    for line in log.lines() {
        let t = line.trim();
        // AABB 行可能带 "尺寸: (...)" 后缀，只取第一个 ')' 之前的部分。
        for (prefix, is_min) in prefixes.iter().copied() {
            if let Some(rest) = t.strip_prefix(prefix) {
                let coords = rest.split(')').next().unwrap_or(rest);
                let nums: Vec<f32> = coords
                    .split(',')
                    .filter_map(|s| s.trim().parse().ok())
                    .collect();
                if nums.len() == 3 {
                    for i in 0..3 {
                        if is_min {
                            min[i] = min[i].min(nums[i]);
                        } else {
                            max[i] = max[i].max(nums[i]);
                        }
                    }
                    found = true;
                }
            }
        }
    }
    if found && min.iter().all(|v| v.is_finite()) && max.iter().all(|v| v.is_finite()) {
        Some([min[0], min[1], min[2], max[0], max[1], max[2]])
    } else {
        None
    }
}

pub(crate) fn normalize_transform(aabb: [f32; 6]) -> ([f32; 3], f32) {
    let cx = (aabb[0] + aabb[3]) / 2.0;
    let cy = (aabb[1] + aabb[4]) / 2.0;
    let cz = (aabb[2] + aabb[5]) / 2.0;
    let max_edge = (aabb[3] - aabb[0])
        .max(aabb[4] - aabb[1])
        .max(aabb[5] - aabb[2])
        .max(1e-4);
    ([cx, cy, cz], 1.0 / max_edge)
}

pub(crate) fn camera_up(cam: [f32; 7], _skinned: bool) -> String {
    let dy = (cam[1] - cam[4]).abs();
    let dx = (cam[0] - cam[3]).abs();
    let dz = (cam[2] - cam[5]).abs();
    // glTF 导入已把 Z-up 资产统一到 Y-up（见 gltf_import::is_axis_convention），
    // 角色视线沿 z（厚度轴）、up=+Y 即正视。仅当视线沿 y 时 up=+Y 退化，
    // 才改用 -z 避免 lookAt 退化导致画面旋转。
    let horiz = dx.hypot(dz);
    // 只有真正接近正上方俯视（视线几乎沿 Y，up=+Y 会退化）才换 -Z。
    // 46° 俯角的 dy≈horiz，仍用 +Y，否则画面旋转、logo 倒置。
    if dy > horiz * 3.0 {
        "[0.0, 0.0, -1.0]".to_string()
    } else {
        "[0.0, 1.0, 0.0]".to_string()
    }
}
