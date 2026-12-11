//! R1 取景与 dump 报告解析的纯函数（从 r1_capture.rs 拆出，控制文件行数）。

pub(crate) const MARGIN: f32 = 1.55;
pub(crate) const FOV_DEG: f32 = 50.0;

pub(crate) fn parse_anim_duration(log: &str) -> Option<f32> {
    let scan = |only_trs: bool| -> Option<f32> {
        let mut max_dur = 0.0_f32;
        let mut found = false;
        for line in log.lines() {
            let t = line.trim();
            // 节点动画行带"条轨道"；材质动画行带"关键帧 /"。
            // 有节点动画时优先用它，避免把颜色轨道的短时长误当周期。
            let hit = if only_trs {
                t.contains("条轨道")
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

pub(crate) fn parse_aabb(log: &str) -> Option<[f32; 6]> {
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    let mut found = false;
    for line in log.lines() {
        let t = line.trim();
        // AABB 行可能带 "尺寸: (...)" 后缀，只取第一个 ')' 之前的部分。
        for (prefix, is_min) in [("AABB min: (", true), ("AABB max: (", false)] {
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

pub(crate) fn camera_for_model(aabb: [f32; 6], back: bool) -> [f32; 7] {
    let cx = (aabb[0] + aabb[3]) / 2.0;
    let cy = (aabb[1] + aabb[4]) / 2.0;
    let cz = (aabb[2] + aabb[5]) / 2.0;
    let size = [aabb[3] - aabb[0], aabb[4] - aabb[1], aabb[5] - aabb[2]];
    let min_edge = size.iter().cloned().fold(f32::INFINITY, f32::min);
    let max_edge = size.iter().cloned().fold(0.0_f32, f32::max);
    let near_cubic = max_edge / min_edge.max(1e-4) < 1.35;
    // 盘状：两个长轴相近、明显大于第三轴（如锅 X≈Z=0.08, Y=0.049）。
    // 此时沿最短轴看会正对盘面（俯视锅口），丢失侧面轮廓——与官方斜视不符。
    let mut sorted = size;
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let disc_like =
        sorted[0] / sorted[1].max(1e-4) < 1.35 && sorted[1] / sorted[2].max(1e-4) > 1.25;
    let mut axis = 0;
    for (i, v) in size.iter().enumerate().skip(1) {
        if *v < size[axis] {
            axis = i;
        }
    }
    let mut proj = 0.0_f32;
    for (i, v) in size.iter().enumerate() {
        if i != axis {
            proj = proj.max(*v);
        }
    }
    proj = proj.max(1e-4);
    let half_fov = (FOV_DEG * std::f32::consts::PI / 180.0) / 2.0;
    let d = (proj / (2.0 * half_fov.tan()) * MARGIN).max(1.2);
    let sign = if back { -1.0 } else { 1.0 };
    let mut pos = [cx, cy, cz];
    if near_cubic || disc_like {
        // 立方体或盘状：经典 3/4 视角。
        // 盘状（锅 / 碗 / 开口容器）抬到约 46° 俯角，让开口内部大面积入画——
        // 与官方 snapshot 的高位俯视一致（旧值 0.35 只有 19°，锅口只露一条缝）。
        // 抬高俯角时按原方向长度（≈1.07d）等比收缩水平分量，保持相机距离
        // 与模型构图大小不变，只改变观察方向。
        let elev = 46.0_f32.to_radians();
        let dir_len = (0.55_f32 * 0.55 + 0.35 * 0.35 + 0.85 * 0.85).sqrt();
        let horiz_ratio = 0.55_f32.hypot(0.85);
        pos[0] += d * dir_len * elev.cos() * (0.55 / horiz_ratio) * sign;
        pos[1] += d * dir_len * elev.sin();
        pos[2] += d * dir_len * elev.cos() * (0.85 / horiz_ratio) * sign;
    } else {
        // 扁平/细长模型：沿最短轴看，投影面积最大。
        pos[axis] += d * sign;
        pos[(axis + 1) % 3] += d * 0.12;
        pos[(axis + 2) % 3] += d * 0.08;
    }
    [pos[0], pos[1], pos[2], cx, cy, cz, FOV_DEG]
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
