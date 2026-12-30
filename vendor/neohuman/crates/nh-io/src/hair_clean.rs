//! 残留毛发清除通道（`hair_clean`）：把面部贴图上**画死在鬓角侧的那片毛发**抹成肤色。
//!
//! # 问题
//!
//! `default_male_mote3_facefix` 的面部槽贴图在左右鬓角（模型 `|x| ≥ 0.056`，
//! `y ≈ 1.69..1.76`）画了一片**细条状毛发纹理**。头发一旦由几何/材质接管（换发型、
//! 摘掉头发、用短寸），贴图上这片画死的毛发就会露出来——即所谓「残留发茬」。
//! 实测：面部 UV 覆盖区 10472937 像素里，暗于 135 的有 445408（4.25%），
//! 其中 **96% 集中在 `|x| 0.060..0.082` 这一段鬓角**，其余零散落在眉/眼/唇（正常五官，
//! 绝不能动）。
//!
//! # 为什么按世界坐标划区，而不是按 UV 常量
//!
//! 同一片毛发在贴图上是左上/右上两个角，UV 常量划区换张图/换个 UV 布局就废；
//! 而且 UV 上「角落」和「脸的正面」在像素上相邻，硬按 UV 矩形裁很容易连带命中眼睛。
//! 这里把每个 UV 像素**反查回世界坐标**（三角形重心插值，与 `brow_mask` 反方向），
//! 只在「脸侧鬓角」这个 3D 盒子内动手——盒子外一个像素都不碰，睫毛、眼线、嘴唇、
//! 鼻孔阴影天然安全。
//!
//! # 填什么色
//!
//! 用**扩散填充**（由外向内逐层取已知邻居的加权平均），种子是盒子内非暗像素 +
//! 盒子外紧邻的皮肤。不用「全脸平均色」一把刷平：脸侧本身有从颊到耳根的烘焙渐变，
//! 一把刷平会留下明显色块。扩散能从边界自然长进来，边界无缝。
//!
//! # 已知代价
//!
//! - 和 `scalp_tone` 一样：整图重编码一次，旧图 bufferView 不回收；
//! - 扩散填出来的是**低频色**，抹掉毛发的同时也抹掉了该区域原有的皮肤细节纹理
//!   （毛孔、色斑）——这片区域本来被毛发盖着，原文没有可用细节，只能接受；
//! - 只认「暗于阈值」的像素：浅色/金色的残留毛发藏在肤色里分不出来，清不掉。

use nh_core::{Error, Result};
use serde_json::json;

use crate::glb::GlbFile;
use crate::lash_write::{arr, push_blob_view};
use crate::scalp_tone::{
    decode_rgba, encode_jpeg, face_skin_color, in_face_rim, luma, pick_surfaces, rasterize_world,
    read_surfaces, retarget_texture, ScalpToneOptions, DEFAULT_BAND,
};

/// 清除后新图名。
pub const HAIR_IMAGE_NAME: &str = "nh_face_base_nohair";
/// 新纹理名。
pub const HAIR_TEXTURE_NAME: &str = "nh_face_base_nohair";
/// 脸缘收敛后新图名（与清毛发同一槽、不同的图，能看出这一圈被单独修过）。
pub const RIM_IMAGE_NAME: &str = "nh_face_base_rim";
/// 脸缘收敛后新纹理名。
pub const RIM_TEXTURE_NAME: &str = "nh_face_base_rim";
/// 默认编码质量。
pub const DEFAULT_JPEG_QUALITY: u8 = 92;

/// 清除参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HairCleanOptions {
    /// 鬓角盒子的 `|x|` 下界（m）。实测暗像素 96% 落在 `|x| ≥ 0.060`，
    /// 而眉/眼都在 `|x| ≤ 0.052`，取 0.056 卡在两者之间的空档上。
    pub lateral_x: f32,
    /// 盒子的 `y` 区间（m）。
    pub y_range: (f32, f32),
    /// 盒子的 `z` 区间（m）。`+z` 为脸正面，上限卡 0.06 以避开眼/唇。
    pub z_range: (f32, f32),
    /// 判定「毛发」的亮度上限：暗于此值才算。
    pub dark_line: f32,
    /// 强度 `[0,1]`。
    pub strength: f32,
    pub quality: u8,
    /// 显式指定面部 primitive；`None` = 自动识别。
    pub face_surface: Option<(usize, usize)>,
    /// 导出一张（原图 / 结果 / 差异）三合一预览 PNG 到报告。
    pub emit_preview: bool,
}

impl Default for HairCleanOptions {
    fn default() -> Self {
        Self {
            lateral_x: 0.056,
            y_range: (1.66, 1.78),
            z_range: (-0.07, 0.06),
            dark_line: 145.0,
            strength: 1.0,
            quality: DEFAULT_JPEG_QUALITY,
            face_surface: None,
            emit_preview: false,
        }
    }
}

impl HairCleanOptions {
    pub fn active(&self) -> bool {
        self.strength.is_finite()
            && self.strength > 0.0
            && self.lateral_x.is_finite()
            && self.lateral_x > 0.0
            && self.y_range.1 > self.y_range.0
            && self.z_range.1 > self.z_range.0
    }
}

/// 清除报告。
#[derive(Clone, Debug, PartialEq)]
pub struct HairCleanReport {
    pub material_indices: Vec<usize>,
    pub face_surface: (usize, usize, usize),
    pub texture_index: usize,
    pub image_index: usize,
    pub texture_size: (u32, u32),
    /// 盒子内被判为毛发的像素数
    pub hair_pixels: usize,
    /// 占面部覆盖区的比例
    pub hair_ratio: f32,
    /// 扩散迭代到第几轮填满（越大说明这片越大/越难填）
    pub fill_rounds: usize,
    /// 盒子内毛发像素的平均亮度（前 / 后）
    pub hair_luma_before: f32,
    pub hair_luma_after: f32,
    /// 盒子外（五官区）被改动的像素数——必须为 0，非 0 说明划区漏了
    pub touched_outside: usize,
    pub strength: f32,
    pub image_bytes: usize,
    pub preview_png: Option<Vec<u8>>,
    pub notes: Vec<String>,
}

impl HairCleanReport {
    pub fn summary(&self) -> String {
        format!(
            "残留毛发清除：{} 材质切新图，清除 {} 像素（占面部 {:.2}%），\
             亮度 {:.0} → {:.0}，盒子外改动 {} 像素",
            self.material_indices.len(),
            self.hair_pixels,
            self.hair_ratio * 100.0,
            self.hair_luma_before,
            self.hair_luma_after,
            self.touched_outside
        )
    }
}

/// 清除入口。
pub fn clean_residual_hair(
    file: &GlbFile,
    options: &HairCleanOptions,
) -> Result<(GlbFile, HairCleanReport)> {
    if !options.active() {
        return Err(Error::Gltf(
            "残留毛发清除：强度为 0 或盒子非法，不该调用本通道".into(),
        ));
    }
    let surfaces = read_surfaces(file);
    if surfaces.is_empty() {
        return Err(Error::Gltf(
            "残留毛发清除：资产里没有带 baseColor 的 primitive".into(),
        ));
    }
    // 复用头皮通道的槽位识别：这里只要「面部」那一半。
    let probe = ScalpToneOptions::default();
    let (_, face_idx, _) = pick_surfaces(&surfaces, file, &probe)?;
    let face_idx = match options.face_surface {
        Some((mesh, prim)) => surfaces
            .iter()
            .position(|s| s.mesh == mesh && s.prim == prim)
            .ok_or_else(|| {
                Error::Gltf(format!(
                    "残留毛发清除：指定的面部 primitive mesh {mesh} prim {prim} 不存在"
                ))
            })?,
        None => face_idx.ok_or_else(|| {
            Error::Gltf("残留毛发清除：没识别到面部槽（资产没有独立面部 primitive？）".into())
        })?,
    };
    let face = &surfaces[face_idx];
    let (w, h, rgba) = decode_rgba(&face.blob, face.image)?;
    let (w_us, h_us) = (w as usize, h as usize);

    // 1) 每个 UV 像素反查世界坐标，同时标出「盒子内」与「待填（暗）」。
    let (world, covered) = rasterize_world(face, (w_us, h_us));
    let mut in_box = vec![false; w_us * h_us];
    let mut hair = vec![false; w_us * h_us];
    let mut hair_pixels = 0usize;
    let mut covered_pixels = 0usize;
    let mut before_sum = 0.0f64;
    for i in 0..w_us * h_us {
        if !covered[i] {
            continue;
        }
        covered_pixels += 1;
        let p = world[i];
        let inside = p.x.abs() >= options.lateral_x
            && p.y >= options.y_range.0
            && p.y <= options.y_range.1
            && p.z >= options.z_range.0
            && p.z <= options.z_range.1;
        if !inside {
            continue;
        }
        in_box[i] = true;
        let q = i * 4;
        let l = luma(rgba[q], rgba[q + 1], rgba[q + 2]);
        if l < options.dark_line {
            hair[i] = true;
            hair_pixels += 1;
            before_sum += l as f64;
        }
    }
    if hair_pixels == 0 {
        return Err(Error::Gltf(format!(
            "残留毛发清除：鬓角盒子内一个暗像素都没有（盒子设错了？|x|≥{:.3} y {:?} z {:?}）",
            options.lateral_x, options.y_range, options.z_range
        )));
    }

    // 2) 扩散填充：待填像素由外向内逐层吸收已知邻居的颜色。
    let mut px: Vec<[f32; 3]> = (0..w_us * h_us)
        .map(|i| {
            let q = i * 4;
            [rgba[q] as f32, rgba[q + 1] as f32, rgba[q + 2] as f32]
        })
        .collect();
    // `filled` 的含义是「颜色已经可信、可以拿去当种子」。初始只有**亮像素**满足：
    // 待填的毛发像素自己绝不能算种子（否则互相参考、一轮卡死），而盒外的眼睛/眼线/
    // 眉毛这些**暗**像素同样不能当种子——它们和鬓角在 UV 上一墙之隔，一旦被当成种子，
    // 抹出来的还是暗色，等于白抹（实测就是这样：填完亮度 122 → 122 一点没变）。
    let mut filled: Vec<bool> = (0..w_us * h_us)
        .map(|i| {
            if !covered[i] || hair[i] {
                return false;
            }
            let q = i * 4;
            luma(rgba[q], rgba[q + 1], rgba[q + 2]) >= options.dark_line
        })
        .collect();
    // 待填的只有毛发像素——别写成 `filled`，那批是种子。
    let mut pending: Vec<usize> = (0..w_us * h_us).filter(|i| hair[*i]).collect();
    let mut rounds = 0usize;
    let mut hair_after_sum = 0.0f64;
    while !pending.is_empty() && rounds < 256 {
        rounds += 1;
        let mut next = Vec::new();
        // 本轮真正填上的像素。**必须等整轮走完再标 filled**：边填边标会让同一轮内
        // 刚算出的色继续往下传染，填出来的色会沿扫描方向拉出条纹。
        let mut newly: Vec<usize> = Vec::new();
        for &i in &pending {
            let (x, y) = (i % w_us, i / w_us);
            let mut sum = [0.0f32; 3];
            let mut weight = 0.0f32;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w_us as i32 || ny >= h_us as i32 {
                        continue;
                    }
                    let n = ny as usize * w_us + nx as usize;
                    // 只从**已确定颜色**的邻居取色（`filled` 为真）。这里曾经写成
                    // `filled[n]` 直接跳过，等于专门去抄那些还没确定的毛发像素，
                    // 填出来一片暗色，亮度一点没变。
                    if !covered[n] || !filled[n] {
                        continue;
                    }
                    // 正上下左右给满权，斜角减半：填出来的色块更平整，不会出现斜向条纹。
                    let wgt = if dx == 0 || dy == 0 { 1.0 } else { 0.5 };
                    sum[0] += px[n][0] * wgt;
                    sum[1] += px[n][1] * wgt;
                    sum[2] += px[n][2] * wgt;
                    weight += wgt;
                }
            }
            if weight <= 0.0 {
                next.push(i);
                continue;
            }
            px[i] = [sum[0] / weight, sum[1] / weight, sum[2] / weight];
            newly.push(i);
        }
        if newly.is_empty() {
            break;
        }
        for i in newly {
            filled[i] = true;
        }
        pending = next;
    }
    // 少数孤立像素（UV 小岛、接缝上的单点）八邻域里永远没有皮肤种子，扩散填不到。
    // 这类点用「以它为圆心一圈圈放大找最近的已知皮肤」兜底；实在找不到才退全局均值。
    let isolated = pending.len();
    if isolated > 0 {
        let mut skin_sum = [0f64; 3];
        let mut skin_n = 0usize;
        for i in 0..w_us * h_us {
            if filled[i] && covered[i] {
                let q = i * 4;
                skin_sum[0] += rgba[q] as f64;
                skin_sum[1] += rgba[q + 1] as f64;
                skin_sum[2] += rgba[q + 2] as f64;
                skin_n += 1;
            }
        }
        let mean = if skin_n == 0 {
            [0.0f32; 3]
        } else {
            [
                (skin_sum[0] / skin_n as f64) as f32,
                (skin_sum[1] / skin_n as f64) as f32,
                (skin_sum[2] / skin_n as f64) as f32,
            ]
        };
        for &i in &pending {
            let (x, y) = (i % w_us, i / w_us);
            let mut picked = None;
            'rings: for r in 1i32..=64 {
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx.abs() != r && dy.abs() != r {
                            continue;
                        }
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if nx < 0 || ny < 0 || nx >= w_us as i32 || ny >= h_us as i32 {
                            continue;
                        }
                        let n = ny as usize * w_us + nx as usize;
                        if filled[n] && covered[n] {
                            picked = Some(px[n]);
                            break 'rings;
                        }
                    }
                }
            }
            px[i] = picked.unwrap_or(mean);
        }
    }

    // 2b) 调和松弛（Jacobi）：上面逐层扩散只会从边界"抄"颜色，区域一宽，中心就被
    // 边界上的暗像素拖低（实测填完 148，而脸侧皮肤 182，抹完还是灰一块）。
    // 这里对毛发区解一遍 Laplace：种子固定，其余反复取四邻域平均直到收敛，
    // 填出来的就是平滑过渡的肤色。种子天然把结果钉在周围真实皮肤上，不会跑偏。
    let hair_idx: Vec<usize> = (0..w_us * h_us).filter(|i| hair[*i]).collect();
    let mut slot = vec![u32::MAX; w_us * h_us];
    for (k, &i) in hair_idx.iter().enumerate() {
        slot[i] = k as u32;
    }
    let mut cur: Vec<[f32; 3]> = hair_idx.iter().map(|&i| px[i]).collect();
    let mut nxt = cur.clone();
    let mut relax_rounds = 0usize;
    for _ in 0..240 {
        relax_rounds += 1;
        let mut diff = 0.0f64;
        for (k, &i) in hair_idx.iter().enumerate() {
            let (x, y) = (i % w_us, i / w_us);
            let mut sum = [0.0f32; 3];
            let mut cnt = 0.0f32;
            for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx < 0 || ny < 0 || nx >= w_us as i32 || ny >= h_us as i32 {
                    continue;
                }
                let n = ny as usize * w_us + nx as usize;
                if !covered[n] {
                    continue;
                }
                let c = if slot[n] != u32::MAX {
                    cur[slot[n] as usize]
                } else {
                    px[n]
                };
                sum[0] += c[0];
                sum[1] += c[1];
                sum[2] += c[2];
                cnt += 1.0;
            }
            if cnt <= 0.0 {
                nxt[k] = cur[k];
                continue;
            }
            let v = [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt];
            diff += (v[0] - cur[k][0]).abs() as f64
                + (v[1] - cur[k][1]).abs() as f64
                + (v[2] - cur[k][2]).abs() as f64;
            nxt[k] = v;
        }
        std::mem::swap(&mut cur, &mut nxt);
        if diff / (hair_idx.len() as f64 * 3.0) < 0.02 {
            break;
        }
    }
    for (k, &i) in hair_idx.iter().enumerate() {
        px[i] = cur[k];
    }

    // 2c) 色比回拉：松弛只保证「平滑」，不保证「是皮肤的颜色」。擦除区在 UV 上贴着
    // 眼白、接缝这类低饱和小岛，扩散抄色时会把 R/G 比一并抄平——填出来是「亮度对、
    // 颜色发灰」的一块（实测擦除区 R/G 1.10，而周围皮肤 1.25，肉眼就是脸侧一抹灰）。
    // 这里逐点保留亮度、把色比换成种子（周围真实皮肤）的色比，擦除区才与脸部中央同色。
    let mut ratio_note = String::new();
    {
        let mut sum = [0f64; 3];
        let mut n = 0usize;
        for i in 0..w_us * h_us {
            if filled[i] && covered[i] && !hair[i] {
                let q = i * 4;
                sum[0] += rgba[q] as f64;
                sum[1] += rgba[q + 1] as f64;
                sum[2] += rgba[q + 2] as f64;
                n += 1;
            }
        }
        if n > 0 {
            let seed = [
                (sum[0] / n as f64) as f32,
                (sum[1] / n as f64) as f32,
                (sum[2] / n as f64) as f32,
            ];
            let seed_luma = 0.299 * seed[0] + 0.587 * seed[1] + 0.114 * seed[2];
            if seed_luma > 1.0 {
                let before = mean_rg_ratio(&px, &hair_idx);
                for &i in &hair_idx {
                    let l = 0.299 * px[i][0] + 0.587 * px[i][1] + 0.114 * px[i][2];
                    let k = l / seed_luma;
                    px[i] = [k * seed[0], k * seed[1], k * seed[2]];
                }
                let after = mean_rg_ratio(&px, &hair_idx);
                let seed_ratio = seed[0] / seed[1].max(1.0);
                ratio_note = format!(
                    "擦除区色比回拉：R/G {before:.3} → {after:.3}（周边皮肤 {seed_ratio:.3}，\
                     种子色 rgb({:.0},{:.0},{:.0})）；逐点亮度保持原样，只把颜色换成皮肤色比",
                    seed[0], seed[1], seed[2]
                );
            }
        }
    }

    // 3) 按强度混合，同时统计盒子外是否被误伤（应为 0）。
    let strength = options.strength.clamp(0.0, 1.0);
    let mut touched_outside = 0usize;
    let mut out_px = vec![0u8; w_us * h_us * 3];
    for i in 0..w_us * h_us {
        let q = i * 4;
        let dst = i * 3;
        let (r, g, b) = (rgba[q], rgba[q + 1], rgba[q + 2]);
        let write = |o: u8, n: f32| -> u8 {
            (o as f32 * (1.0 - strength) + n * strength)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        if hair[i] {
            let (nr, ng, nb) = (write(r, px[i][0]), write(g, px[i][1]), write(b, px[i][2]));
            out_px[dst] = nr;
            out_px[dst + 1] = ng;
            out_px[dst + 2] = nb;
            hair_after_sum += luma(nr, ng, nb) as f64;
        } else {
            out_px[dst] = r;
            out_px[dst + 1] = g;
            out_px[dst + 2] = b;
        }
    }
    // 校验：盒子外一个像素都不该变（除非强度<1 时盒子内外的边界像素被四舍五入带动，
    // 这里直接比原始字节，严格为 0）。
    for i in 0..w_us * h_us {
        if in_box[i] {
            continue;
        }
        let q = i * 4;
        let dst = i * 3;
        if out_px[dst] != rgba[q]
            || out_px[dst + 1] != rgba[q + 1]
            || out_px[dst + 2] != rgba[q + 2]
        {
            touched_outside += 1;
        }
    }

    let jpeg = encode_jpeg(&out_px, w, h, options.quality)?;
    let mut notes = Vec::new();
    notes.push(format!(
        "鬓角盒子 |x|≥{:.3} m，y {:?} m，z {:?} m：盒内 {} 像素，其中暗于 {:.0} 的 {} 个被判为残留毛发",
        options.lateral_x, options.y_range, options.z_range, in_box.iter().filter(|v| **v).count(),
        options.dark_line, hair_pixels
    ));
    notes.push(format!(
        "扩散 {} 轮铺初值 + 调和松弛 {} 轮收敛；填色由周围真实皮肤（种子）决定，不是全脸平均色",
        rounds, relax_rounds
    ));
    if isolated > 0 {
        notes.push(format!(
            "{isolated} 个孤立像素（UV 小岛/接缝单点）八邻域内没有皮肤种子，已用最近的已知皮肤色兜底"
        ));
    }
    if !ratio_note.is_empty() {
        notes.push(ratio_note);
    }
    notes.push("只清「暗于阈值的细条」：浅色/金色残留毛发与肤色相近，分不出来也清不掉".to_string());
    notes.push(format!(
        "整张 {}×{} 面部图重编码一次（JPEG 质量 {}），旧 image {} 的 bufferView 未回收",
        w, h, options.quality, face.image
    ));

    let preview_png = options.emit_preview.then(|| {
        // 三联预览：左 原图 / 中 结果 / 右 被改像素标红，便于一眼验收。
        let mut canvas = vec![0u8; w_us * 3 * h_us * 4];
        let mut put = |dx: usize, x: usize, y: usize, c: [u8; 3]| {
            let i = (y * w_us * 3 + dx * w_us + x) * 4;
            canvas[i] = c[0];
            canvas[i + 1] = c[1];
            canvas[i + 2] = c[2];
            canvas[i + 3] = 255;
        };
        for y in 0..h_us {
            for x in 0..w_us {
                let i = y * w_us + x;
                let q = i * 4;
                put(0, x, y, [rgba[q], rgba[q + 1], rgba[q + 2]]);
                let dst = i * 3;
                put(1, x, y, [out_px[dst], out_px[dst + 1], out_px[dst + 2]]);
                let mark = if hair[i] {
                    [255u8, 0, 0]
                } else if in_box[i] {
                    [40u8, 40, 40]
                } else {
                    [rgba[q], rgba[q + 1], rgba[q + 2]]
                };
                put(2, x, y, mark);
            }
        }
        crate::lash_write::encode_png_rgba(w * 3, h, &canvas)
    });

    // 4) 写回：新 image + 新 texture，引用旧图的材质全切过去。
    let mut out = file.clone();
    let (image_index, texture_index, materials) = {
        let json = &mut out.json;
        let bin = &mut out.bin;
        let view = push_blob_view(json, bin, &jpeg);
        let image_index = arr(json, "images").len();
        arr(json, "images").push(json!({
            "name": HAIR_IMAGE_NAME,
            "mimeType": "image/jpeg",
            "bufferView": view,
            "extras": { "generator": "neohuman::nh-io hair_clean" },
        }));
        let sampler = file.json["textures"]
            .get(face.texture)
            .and_then(|t| t["sampler"].as_u64());
        let texture_index = arr(json, "textures").len();
        let mut texture = json!({
            "name": HAIR_TEXTURE_NAME,
            "source": image_index,
            "extras": { "generator": "neohuman::nh-io hair_clean" },
        });
        if let Some(s) = sampler {
            texture["sampler"] = json!(s);
        }
        arr(json, "textures").push(texture);

        let shared: Vec<usize> = file
            .array("textures")
            .iter()
            .enumerate()
            .filter(|(_, t)| t["source"].as_u64() == Some(face.image as u64))
            .map(|(i, _)| i)
            .collect();
        let mut materials = Vec::new();
        let mat_count = json["materials"].as_array().map_or(0, |m| m.len());
        for m in 0..mat_count {
            let mut hit = false;
            if let Some(obj) = json["materials"][m].as_object_mut() {
                for (_, value) in obj.iter_mut() {
                    hit |= retarget_texture(value, &shared, face.texture, texture_index);
                }
            }
            if hit {
                materials.push(m);
            }
        }
        if materials.is_empty() {
            return Err(Error::Gltf(format!(
                "残留毛发清除：没有材质引用 texture {}，新图挂不上",
                face.texture
            )));
        }
        (image_index, texture_index, materials)
    };

    Ok((
        out,
        HairCleanReport {
            material_indices: materials,
            face_surface: (face.mesh, face.prim, face.material),
            texture_index,
            image_index,
            texture_size: (w, h),
            hair_pixels,
            hair_ratio: hair_pixels as f32 / covered_pixels.max(1) as f32,
            fill_rounds: rounds,
            hair_luma_before: (before_sum / hair_pixels as f64) as f32,
            hair_luma_after: (hair_after_sum / hair_pixels as f64) as f32,
            touched_outside,
            strength,
            image_bytes: jpeg.len(),
            preview_png,
            notes,
        },
    ))
}

// ---------------------------------------------------------------------------
// 脸缘收敛（face rim）：把发际线那一圈「擦完还偏暗」的旧毛发位拉到皮肤主色
// ---------------------------------------------------------------------------

/// 脸缘收敛参数。
///
/// 这一圈的存在不是「毛发没擦干净」，而是「擦完留下中间灰」：`clean_residual_hair`
/// 靠周围皮肤当种子做扩散，可发际线外侧本身就是贴图边界 / 头顶方向，种子偏暗，
/// 填出来停在 165~181，而脸中央是 192。肉眼看到的就是一条 U 形暗带扣在发际线上。
///
/// 收敛只在**环带内**做（[`in_face_rim`] 的世界坐标判定），眼睛、眉毛、嘴唇、
/// 耳根都不在环带里，天然不会被抹平。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceRimOptions {
    /// 偏暗到多少才开始动（亮度差，0~255）。低于它当正常皮肤明暗。
    pub dev_lo: f32,
    /// 偏暗到多少算「必须拉满」。
    pub dev_hi: f32,
    /// 收敛完成后仍保留的原始偏差比例。0 = 绝对平；0.15 = 留一点点起伏不显塑料。
    pub keep: f32,
    /// 强度 `[0,1]`。
    pub strength: f32,
    pub quality: u8,
    pub face_surface: Option<(usize, usize)>,
    pub emit_preview: bool,
}

impl Default for FaceRimOptions {
    fn default() -> Self {
        Self {
            dev_lo: 2.0,
            dev_hi: 14.0,
            keep: 0.15,
            strength: 1.0,
            quality: DEFAULT_JPEG_QUALITY,
            face_surface: None,
            emit_preview: false,
        }
    }
}

impl FaceRimOptions {
    pub fn active(&self) -> bool {
        self.strength.is_finite()
            && self.strength > 0.0
            && self.dev_lo.is_finite()
            && self.dev_hi.is_finite()
            && self.dev_hi > self.dev_lo
            && (0.0..1.0).contains(&self.keep)
    }
}

/// 脸缘收敛报告。
#[derive(Clone, Debug, PartialEq)]
pub struct FaceRimReport {
    pub material_indices: Vec<usize>,
    pub face_surface: (usize, usize, usize),
    pub texture_index: usize,
    pub image_index: usize,
    pub texture_size: (u32, u32),
    /// 环带内被改动的像素数
    pub rim_pixels: usize,
    /// 环带像素占面部覆盖区的比例
    pub rim_ratio: f32,
    /// 环带平均亮度（前 / 后）
    pub rim_luma_before: f32,
    pub rim_luma_after: f32,
    /// 目标皮肤主色，以及它的亮度
    pub target_srgb: [u8; 3],
    pub target_luma: f32,
    /// 环带外被改动的像素数——必须为 0，非 0 说明划区漏到五官上了
    pub touched_outside: usize,
    pub strength: f32,
    pub image_bytes: usize,
    pub preview_png: Option<Vec<u8>>,
    pub notes: Vec<String>,
}

impl FaceRimReport {
    pub fn summary(&self) -> String {
        format!(
            "脸缘收敛：{} 材质切新图，环带内 {} 像素（占面部 {:.2}%），\
             亮度 {:.0} → {:.0}（目标 {:.0}），环带外改动 {} 像素",
            self.material_indices.len(),
            self.rim_pixels,
            self.rim_ratio * 100.0,
            self.rim_luma_before,
            self.rim_luma_after,
            self.target_luma,
            self.touched_outside
        )
    }
}

/// 收敛入口：把发际线环带上「比皮肤主色暗」的像素按亮度差软拉回主色。
///
/// 只动亮度（按乘性增益），色比 R/G、G/B 一律保持原样：这一圈本来色比就对
/// （实测 R/G 1.26 与脸中一致），问题只在亮度低。整片乘同一个增益，色相不会漂。
pub fn converge_face_rim(
    file: &GlbFile,
    options: &FaceRimOptions,
) -> Result<(GlbFile, FaceRimReport)> {
    if !options.active() {
        return Err(Error::Gltf(
            "脸缘收敛：强度为 0 或阈值非法，不该调用本通道".into(),
        ));
    }
    let surfaces = read_surfaces(file);
    if surfaces.is_empty() {
        return Err(Error::Gltf(
            "脸缘收敛：资产里没有带 baseColor 的 primitive".into(),
        ));
    }
    let probe = ScalpToneOptions::default();
    let (_, face_idx, _) = pick_surfaces(&surfaces, file, &probe)?;
    let face_idx = match options.face_surface {
        Some((mesh, prim)) => surfaces
            .iter()
            .position(|s| s.mesh == mesh && s.prim == prim)
            .ok_or_else(|| {
                Error::Gltf(format!(
                    "脸缘收敛：指定的面部 primitive mesh {mesh} prim {prim} 不存在"
                ))
            })?,
        None => face_idx.ok_or_else(|| {
            Error::Gltf("脸缘收敛：没识别到面部槽（资产没有独立面部 primitive？）".into())
        })?,
    };
    let face = &surfaces[face_idx];
    let (w, h, rgba) = decode_rgba(&face.blob, face.image)?;
    let (w_us, h_us) = (w as usize, h as usize);

    let (world, covered) = rasterize_world(face, (w_us, h_us));
    // 目标色与头皮通道同源：同一支「皮肤主色」量出来才有整头一色。取色时已排除环带
    // 本身，否则这圈暗带会把自己的亮度算进目标里，越修越暗（旧口径 178 vs 现在 191）。
    let target = face_skin_color(face, DEFAULT_BAND)?;
    let target_luma = luma(target[0], target[1], target[2]);
    if !(target_luma > 1.0) {
        return Err(Error::Gltf(format!(
            "脸缘收敛：量出的目标皮肤色 rgb({},{},{}) 亮度近乎为 0，不敢拿来当基准",
            target[0], target[1], target[2]
        )));
    }

    let strength = options.strength.clamp(0.0, 1.0);
    let span = (options.dev_hi - options.dev_lo).max(1e-3);
    let mut out_px = vec![0u8; w_us * h_us * 3];
    let mut covered_pixels = 0usize;
    let mut rim_total = 0usize;
    let mut rim_pixels = 0usize;
    let mut before_sum = 0.0f64;
    let mut after_sum = 0.0f64;
    let mut touched_outside = 0usize;
    let mut rim = vec![false; w_us * h_us];
    for i in 0..w_us * h_us {
        let q = i * 4;
        let dst = i * 3;
        let (r, g, b) = (rgba[q], rgba[q + 1], rgba[q + 2]);
        if !covered[i] {
            out_px[dst] = r;
            out_px[dst + 1] = g;
            out_px[dst + 2] = b;
            continue;
        }
        covered_pixels += 1;
        if !in_face_rim(world[i]) {
            // 环带外一律照抄。**不在这里就地比较**：`out_px` 上一行刚被写成 `r/g/b`，
            // 拿它跟 `r/g/b` 比永远相等，得到的 `touched_outside` 会是一个恒为 0 的假指标。
            // 真正的核对在循环之后统一做（输出 vs 输入逐像素）。
            out_px[dst] = r;
            out_px[dst + 1] = g;
            out_px[dst + 2] = b;
            continue;
        }
        rim[i] = true;
        rim_total += 1;
        let l0 = luma(r, g, b);
        before_sum += l0 as f64;
        let dev = target_luma - l0;
        // 偏暗越多、拉得越满；偏暗不到 dev_lo 的（正常明暗）一点都不动。
        let t = if dev > options.dev_lo {
            ((dev - options.dev_lo) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let smooth = t * t * (3.0 - 2.0 * t);
        let alpha = (smooth * strength).clamp(0.0, 1.0);
        let (nr, ng, nb) = if alpha > 0.0 {
            // 乘性增益：R/G/B 同乘一个系数，色比不变，只把亮度抬上去。
            let gain = 1.0 + (dev.max(0.0) / l0.max(1.0)) * (1.0 - options.keep) * alpha;
            (
                (r as f32 * gain).round().clamp(0.0, 255.0) as u8,
                (g as f32 * gain).round().clamp(0.0, 255.0) as u8,
                (b as f32 * gain).round().clamp(0.0, 255.0) as u8,
            )
        } else {
            (r, g, b)
        };
        if nr != r || ng != g || nb != b {
            rim_pixels += 1;
        }
        after_sum += luma(nr, ng, nb) as f64;
        out_px[dst] = nr;
        out_px[dst + 1] = ng;
        out_px[dst + 2] = nb;
    }
    // 环带外「改了没」独立核对：拿输出跟**输入缓冲**逐像素比。这是本通道唯一的
    // 划区安全网——眼睛、眉毛、嘴唇、耳根都在环带外，一旦被顺手抬亮，肉眼几乎看不出来，
    // 只能靠这个计数兜住。
    for i in 0..w_us * h_us {
        if rim[i] {
            continue;
        }
        let (q, dst) = (i * 4, i * 3);
        if out_px[dst] != rgba[q]
            || out_px[dst + 1] != rgba[q + 1]
            || out_px[dst + 2] != rgba[q + 2]
        {
            touched_outside += 1;
        }
    }
    if rim_total == 0 {
        return Err(Error::Gltf(
            "脸缘收敛：环带内一个面部像素都没有（资产的脸不在预期高度？）".into(),
        ));
    }
    if rim_pixels == 0 {
        return Err(Error::Gltf(
            "脸缘收敛：环带内没有比皮肤主色更暗的像素，已经对齐".into(),
        ));
    }

    let jpeg = encode_jpeg(&out_px, w, h, options.quality)?;
    let mut notes = Vec::new();
    notes.push(format!(
        "环带范围（世界坐标）：y≥{:.3} m，或 |x|≥{:.3} m 且 y≥{:.3} m——即额头带 + 左右太阳穴带；\
         环带内 {rim_total} 像素，其中 {rim_pixels} 个偏暗被拉回",
        crate::scalp_tone::FACE_RIM_TOP_Y,
        crate::scalp_tone::FACE_RIM_SIDE_X,
        crate::scalp_tone::FACE_RIM_SIDE_Y
    ));
    notes.push(format!(
        "目标皮肤主色 rgb({},{},{})，亮度 {:.1}：取面部图**非环带**区的逐通道中位（环带自己是暗的，\
         不能算进样本）；环带平均亮度 {:.1} → {:.1}",
        target[0], target[1], target[2], target_luma,
        before_sum / rim_total as f64,
        after_sum / rim_total as f64
    ));
    notes.push(format!(
        "偏暗 {:.0}~{:.0} 之间按 smoothstep 加权、{:.0} 以上拉满；保留 {:.0}% 原始起伏（全抹平会像贴纸）；\
         只乘亮度增益，色比 R/G 与 G/B 保持原样",
        options.dev_lo,
        options.dev_hi,
        options.dev_hi,
        options.keep * 100.0
    ));
    notes.push(format!(
        "环带外改动 {touched_outside} 像素：眼睛、眉毛、嘴唇、耳根都不在环带内，不参与本通道"
    ));
    notes.push(format!(
        "整张 {}×{} 面部图重编码一次（JPEG 质量 {}），旧 image {} 的 bufferView 未回收",
        w, h, options.quality, face.image
    ));

    let preview_png = options.emit_preview.then(|| {
        let mut canvas = vec![0u8; w_us * 3 * h_us * 4];
        let mut put = |dx: usize, x: usize, y: usize, c: [u8; 3]| {
            let i = (y * w_us * 3 + dx * w_us + x) * 4;
            canvas[i] = c[0];
            canvas[i + 1] = c[1];
            canvas[i + 2] = c[2];
            canvas[i + 3] = 255;
        };
        for y in 0..h_us {
            for x in 0..w_us {
                let i = y * w_us + x;
                let q = i * 4;
                let dst = i * 3;
                put(0, x, y, [rgba[q], rgba[q + 1], rgba[q + 2]]);
                put(1, x, y, [out_px[dst], out_px[dst + 1], out_px[dst + 2]]);
                let changed = rgba[q] != out_px[dst]
                    || rgba[q + 1] != out_px[dst + 1]
                    || rgba[q + 2] != out_px[dst + 2];
                put(
                    2,
                    x,
                    y,
                    if changed {
                        [255u8, 0, 0]
                    } else if rim[i] {
                        [40u8, 40, 40]
                    } else {
                        [rgba[q], rgba[q + 1], rgba[q + 2]]
                    },
                );
            }
        }
        crate::lash_write::encode_png_rgba(w * 3, h, &canvas)
    });

    let mut out = file.clone();
    let (image_index, texture_index, materials) = {
        let json = &mut out.json;
        let bin = &mut out.bin;
        let view = push_blob_view(json, bin, &jpeg);
        let image_index = arr(json, "images").len();
        arr(json, "images").push(json!({
            "name": RIM_IMAGE_NAME,
            "mimeType": "image/jpeg",
            "bufferView": view,
            "extras": { "generator": "neohuman::nh-io face_rim" },
        }));
        let sampler = file.json["textures"]
            .get(face.texture)
            .and_then(|t| t["sampler"].as_u64());
        let texture_index = arr(json, "textures").len();
        let mut texture = json!({
            "name": RIM_TEXTURE_NAME,
            "source": image_index,
            "extras": { "generator": "neohuman::nh-io face_rim" },
        });
        if let Some(s) = sampler {
            texture["sampler"] = json!(s);
        }
        arr(json, "textures").push(texture);

        let shared: Vec<usize> = file
            .array("textures")
            .iter()
            .enumerate()
            .filter(|(_, t)| t["source"].as_u64() == Some(face.image as u64))
            .map(|(i, _)| i)
            .collect();
        let mut materials = Vec::new();
        let mat_count = json["materials"].as_array().map_or(0, |m| m.len());
        for m in 0..mat_count {
            let mut hit = false;
            if let Some(obj) = json["materials"][m].as_object_mut() {
                for (_, value) in obj.iter_mut() {
                    hit |= retarget_texture(value, &shared, face.texture, texture_index);
                }
            }
            if hit {
                materials.push(m);
            }
        }
        if materials.is_empty() {
            return Err(Error::Gltf(format!(
                "脸缘收敛：没有材质引用 texture {}，新图挂不上",
                face.texture
            )));
        }
        (image_index, texture_index, materials)
    };

    Ok((
        out,
        FaceRimReport {
            material_indices: materials,
            face_surface: (face.mesh, face.prim, face.material),
            texture_index,
            image_index,
            texture_size: (w, h),
            rim_pixels,
            rim_ratio: rim_total as f32 / covered_pixels.max(1) as f32,
            rim_luma_before: (before_sum / rim_total as f64) as f32,
            rim_luma_after: (after_sum / rim_total as f64) as f32,
            target_srgb: target,
            target_luma,
            touched_outside,
            strength,
            image_bytes: jpeg.len(),
            preview_png,
            notes,
        },
    ))
}

/// 一组像素的平均 R/G 比。皮肤在 1.25 上下；被填灰了会掉到 1.1 附近，肉眼即「脸侧一抹灰」。
fn mean_rg_ratio(px: &[[f32; 3]], idx: &[usize]) -> f32 {
    if idx.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for &i in idx {
        let g = px[i][1].max(1.0);
        sum += (px[i][0] / g) as f64;
    }
    (sum / idx.len() as f64) as f32
}

/// 逐像素反查世界坐标（重心插值）。未覆盖像素的世界坐标无意义，用 `covered` 区分。
#[cfg(test)]
mod tests {
    use super::*;

    fn asset() -> Option<GlbFile> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/default_male_mote3_facefix.glb");
        if !path.exists() {
            return None;
        }
        Some(GlbFile::from_path(&path).expect("读 mote3"))
    }

    /// 端到端：必须多出一张 image/texture，且原引用该图的材质都切过去。
    ///
    /// 没有新图的「清除」是假的——产出的 GLB 里还是那张带发茬的贴图。
    #[test]
    fn clean_writes_a_new_base_texture_and_retargets_materials() {
        let Some(file) = asset() else {
            return;
        };
        let images_before = file.len("images");
        let textures_before = file.len("textures");
        let (out, report) = clean_residual_hair(&file, &HairCleanOptions::default()).expect("清除");

        assert_eq!(
            out.len("images"),
            images_before + 1,
            "该多一张清完毛发的贴图"
        );
        assert_eq!(out.len("textures"), textures_before + 1);
        assert_eq!(
            out.json["images"][report.image_index]["mimeType"], "image/jpeg",
            "面部图原始是 JPEG，重编码后仍应是 JPEG"
        );
        assert!(
            !report.material_indices.is_empty(),
            "至少要有一个材质切到新图"
        );
        for m in &report.material_indices {
            let idx = out.json["materials"][*m]["pbrMetallicRoughness"]["baseColorTexture"]
                ["index"]
                .as_u64()
                .expect("材质仍有 baseColorTexture");
            assert_eq!(idx as usize, report.texture_index, "材质 {m} 没切到新图");
        }
        assert!(report.hair_pixels > 0, "一个毛发像素都没清，等于没跑");
        assert!(
            (0.001..0.2).contains(&report.hair_ratio),
            "清除比例 {:.3} 不合理（太小等于没动，太大说明盒子误吞了五官）",
            report.hair_ratio
        );
    }

    /// 划区的硬约束：盒子外一个像素都不许改。
    ///
    /// 这条一旦破，伤害的是眼睛/嘴唇——那种错误在贴图上只有几十行像素，
    /// 肉眼看预览很容易漏，必须由代码守住。
    #[test]
    fn nothing_outside_the_box_is_touched() {
        let Some(file) = asset() else {
            return;
        };
        let (_, report) = clean_residual_hair(&file, &HairCleanOptions::default()).expect("清除");
        assert_eq!(
            report.touched_outside, 0,
            "盒子外被改了 {} 个像素，划区漏了（五官会被抹）",
            report.touched_outside
        );
    }

    /// 清除必须真的变亮：填进来的要是皮肤，不是把暗像素原地抄一遍。
    #[test]
    fn hair_pixels_get_brighter_after_clean() {
        let Some(file) = asset() else {
            return;
        };
        let (_, report) = clean_residual_hair(&file, &HairCleanOptions::default()).expect("清除");
        assert!(
            report.hair_luma_after > report.hair_luma_before + 15.0,
            "清除后亮度只从 {:.0} 到 {:.0}，几乎没变——填色还是暗的",
            report.hair_luma_before,
            report.hair_luma_after
        );
        assert!(
            report.hair_luma_after > 140.0,
            "清除后平均亮度 {:.0} 仍低于判定阈值，还是有肉眼可见的发茬",
            report.hair_luma_after
        );
    }

    /// 幂等：对已经清过的资产再跑一遍，暗像素应该基本没了（甚至直接报没有可清的）。
    ///
    /// 这条防的是「每帧都跑一遍」把图越抹越糊——第二次必须无事可做。
    #[test]
    fn second_pass_finds_nothing_left_to_clean() {
        let Some(file) = asset() else {
            return;
        };
        let (once, report) =
            clean_residual_hair(&file, &HairCleanOptions::default()).expect("首次");
        assert!(report.hair_pixels > 0);
        match clean_residual_hair(&once, &HairCleanOptions::default()) {
            Err(e) => {
                let msg = format!("{e}");
                assert!(
                    msg.contains("一个暗像素都没有"),
                    "第二次应该是「没什么可清」，实际报错：{msg}"
                );
            }
            Ok((_, again)) => {
                assert!(
                    again.hair_pixels * 50 < report.hair_pixels,
                    "第二次还能清掉 {} 个（首次 {}），说明首次没清干净",
                    again.hair_pixels,
                    report.hair_pixels
                );
            }
        }
    }

    /// 强度 0 必须被挡在门外，而不是跑一遍原样返回。
    #[test]
    fn zero_strength_is_rejected() {
        let Some(file) = asset() else {
            return;
        };
        let opts = HairCleanOptions {
            strength: 0.0,
            ..Default::default()
        };
        let err = clean_residual_hair(&file, &opts).expect_err("强度 0 该报错");
        assert!(
            format!("{err}").contains("强度为 0"),
            "报错信息不明确：{err}"
        );
    }

    /// 盒子划到脸外（|x| 过大）时，不能静默返回一张没变的图，必须明说没找到毛发。
    #[test]
    fn box_that_misses_the_temple_says_so() {
        let Some(file) = asset() else {
            return;
        };
        let opts = HairCleanOptions {
            lateral_x: 0.5,
            ..Default::default()
        };
        let err = clean_residual_hair(&file, &opts).expect_err("盒子错位该报错");
        assert!(
            format!("{err}").contains("一个暗像素都没有"),
            "盒子错位时应明说没找到毛发，实际：{err}"
        );
    }

    /// 显式指定不存在的面部 primitive 必须报错，而不是偷偷退回自动识别。
    #[test]
    fn unknown_face_surface_is_an_error() {
        let Some(file) = asset() else {
            return;
        };
        let opts = HairCleanOptions {
            face_surface: Some((9, 9)),
            ..Default::default()
        };
        let err = clean_residual_hair(&file, &opts).expect_err("不存在的槽该报错");
        assert!(format!("{err}").contains("不存在"), "报错信息不明确：{err}");
    }

    /// 脸缘收敛：一条测试守住四件事——真的换图、环带外一个像素没动、
    /// 环带内真的被拉亮、拉完落在皮肤主色附近（不是「亮了一点」就算数）。
    ///
    /// 这四件必须一起断言。只看「变亮了」会放过「整体提亮」的写法（脸中过曝、
    /// 环带仍然相对偏暗）；只看「换来新图」会放过「新图和旧图一模一样」的写法。
    #[test]
    fn rim_pulls_the_hairline_band_up_to_skin_color() {
        let Some(file) = asset() else {
            return;
        };
        let images_before = file.len("images");
        let textures_before = file.len("textures");
        let (out, report) = converge_face_rim(&file, &FaceRimOptions::default()).expect("脸缘收敛");

        assert_eq!(
            out.len("images"),
            images_before + 1,
            "该多一张收敛后的面部图"
        );
        assert_eq!(out.len("textures"), textures_before + 1);
        assert_eq!(
            out.json["images"][report.image_index]["mimeType"], "image/jpeg",
            "面部图原始是 JPEG，重编码后仍应是 JPEG"
        );
        assert!(
            !report.material_indices.is_empty(),
            "至少要有一个材质切到新图"
        );
        for m in &report.material_indices {
            let idx = out.json["materials"][*m]["pbrMetallicRoughness"]["baseColorTexture"]
                ["index"]
                .as_u64()
                .expect("材质仍有 baseColorTexture");
            assert_eq!(idx as usize, report.texture_index, "材质 {m} 没切到新图");
        }

        assert_eq!(
            report.touched_outside, 0,
            "环带外被改了 {} 个像素——眼睛/眉毛/嘴唇会被顺手抹平",
            report.touched_outside
        );
        assert!(report.rim_pixels > 0, "环带内一个像素都没动，等于没跑");
        assert!(
            (0.02..0.6).contains(&report.rim_ratio),
            "环带占面部 {:.1}% 不合理：太小说明只框住了一角，太大说明整脸都被算进环带",
            report.rim_ratio * 100.0
        );
        assert!(
            report.rim_luma_after > report.rim_luma_before + 15.0,
            "环带亮度只从 {:.0} 到 {:.0}，拉得太轻——肉眼还是一条暗带",
            report.rim_luma_before,
            report.rim_luma_after
        );
        assert!(
            (report.target_luma - report.rim_luma_after).abs() < 10.0,
            "收敛后环带 {:.0} 与皮肤主色 {:.0} 差得太远，仍然对不齐",
            report.rim_luma_after,
            report.target_luma
        );
        // 目标色必须真的比环带亮：反过来说明取色被环带自己污染了（越修越暗）。
        assert!(
            report.target_luma > report.rim_luma_before + 10.0,
            "量出的皮肤主色 {:.0} 不比环带 {:.0} 亮，取色把暗带算进去了",
            report.target_luma,
            report.rim_luma_before
        );
    }

    /// 幂等：对已经收敛过的脸再跑一遍，能被判定为「已经对齐」或只剩零星像素。
    ///
    /// 防的是每帧重跑把环带反复抬亮、最后糊成一片塑料。
    #[test]
    fn second_rim_pass_finds_almost_nothing() {
        let Some(file) = asset() else {
            return;
        };
        // 默认 keep=0.15 会故意保留 15% 原始亮度起伏；幂等测试用 keep=0 的「完全拉平」
        // 口径，第二次才应该判「已经对齐」或只剩 JPEG 量化级像素。
        let options = FaceRimOptions {
            keep: 0.0,
            ..FaceRimOptions::default()
        };
        let (once, report) = converge_face_rim(&file, &options).expect("首次");
        assert!(report.rim_pixels > 0);
        match converge_face_rim(&once, &options) {
            Err(err) => {
                let msg = format!("{err}");
                assert!(
                    msg.contains("已经对齐"),
                    "第二次应该是「已经对齐」，实际报错：{msg}"
                );
            }
            Ok((_, again)) => {
                assert!(
                    again.rim_pixels * 10 < report.rim_pixels,
                    "第二次还能动 {} 个（首次 {}），说明首次没收干净",
                    again.rim_pixels,
                    report.rim_pixels
                );
            }
        }
    }
}
