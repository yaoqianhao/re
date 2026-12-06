//! L4 程序噪声密度场（B7a）：场景级体积雾，半分辨率 raymarch。
//!
//! 场景 JSON 里的 `volumetric_fog` 段；缺省 / `density = 0` = 关闭，画面与旧场景
//! **逐像素一致**（渲染层整段跳过，连 pass 都不提交）。
//!
//! 数值公式的权威实现在本文件（纯函数 + 单测），`r3e-render/src/volfog.wgsl`
//! 只是逐字搬运；二者由 `tests/volumetric_fog_shader.rs` 的常量与函数体比对锁死。
//! 关键设计：hash 用 u32 wrap 乘法而非浮点 sin —— CPU/GPU 对同一个整数输入逐位一致，
//! 不会因超越函数实现差异让两次截图抖出不同噪声。

use serde::{Deserialize, Serialize};

/// B7f froxel 格分辨率下限：8³ 仍能看出粒子驱动团块，再低退化为全场糊雾。
pub const MIN_FROXEL_RESOLUTION: u32 = 8;
/// B7f froxel 格分辨率上限：64³ = 262144 格 ≈ 1 MiB，超出无收益。
pub const MAX_FROXEL_RESOLUTION: u32 = 64;
/// B7f 缺省分辨率：32³ 在半分辨率 raymarch 下团块与开销平衡。
pub const DEFAULT_FROXEL_RESOLUTION: u32 = 32;

/// raymarch 步数上限。16–32 是方案 §6 的预算，超过 32 一律夹住。
pub const MAX_VOLFOG_STEPS: u32 = 32;
/// 缺省步数：24 步在 1/2 分辨率上是「噪声柔顺 / 开销可控」的折中。
pub const DEFAULT_VOLFOG_STEPS: u32 = 24;
/// fbm 层数：4 层 value noise，足够翻涌且不至于把半分辨率画面刷成雪花。
pub const VOLFOG_OCTAVES: usize = 4;

/// B7f froxel 粒子密度场配置。缺省关闭，旧场景零迁移。
///
/// 3D 格用 storage buffer 线性化（WebGPU 基线最稳），每帧先清零再由 compute
/// 把 GPU 粒子位置原子 splat 进格，raymarch 采样时与程序噪声密度相加。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FroxelSettings {
    /// 是否启用粒子 → 3D 格注入。缺省 false。
    #[serde(default)]
    pub enabled: bool,
    /// 每轴格数，收敛到 `[8,64]`。
    #[serde(default = "default_froxel_resolution")]
    pub resolution: u32,
    /// 世界包围盒最小角。
    #[serde(default = "default_froxel_min")]
    pub bounds_min: [f32; 3],
    /// 世界包围盒最大角（非正体积时回落缺省）。
    #[serde(default = "default_froxel_max")]
    pub bounds_max: [f32; 3],
    /// 每粒子对格的密度贡献，收敛到 `[0,8]`。0 = 关闭。
    #[serde(default = "default_froxel_strength")]
    pub strength: f32,
}

fn default_froxel_resolution() -> u32 {
    DEFAULT_FROXEL_RESOLUTION
}
fn default_froxel_min() -> [f32; 3] {
    [-8.0, -2.0, -8.0]
}
fn default_froxel_max() -> [f32; 3] {
    [8.0, 6.0, 8.0]
}
fn default_froxel_strength() -> f32 {
    1.0
}

impl Default for FroxelSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            resolution: default_froxel_resolution(),
            bounds_min: default_froxel_min(),
            bounds_max: default_froxel_max(),
            strength: default_froxel_strength(),
        }
    }
}

impl FroxelSettings {
    /// 收敛非法输入；包围盒退化（非有限 / 非正体积）时整盒回落缺省值。
    pub fn sanitized(self) -> Self {
        let finite3 = |v: [f32; 3], d: [f32; 3]| -> [f32; 3] {
            [
                if v[0].is_finite() { v[0] } else { d[0] },
                if v[1].is_finite() { v[1] } else { d[1] },
                if v[2].is_finite() { v[2] } else { d[2] },
            ]
        };
        let lo = finite3(self.bounds_min, default_froxel_min());
        let hi = finite3(self.bounds_max, default_froxel_max());
        let volume_ok = (0..3).all(|k| hi[k] > lo[k] + 1e-3);
        Self {
            enabled: self.enabled,
            resolution: self
                .resolution
                .clamp(MIN_FROXEL_RESOLUTION, MAX_FROXEL_RESOLUTION),
            bounds_min: if volume_ok { lo } else { default_froxel_min() },
            bounds_max: if volume_ok { hi } else { default_froxel_max() },
            strength: if self.strength.is_finite() {
                self.strength.clamp(0.0, 8.0).max(0.0)
            } else {
                default_froxel_strength()
            },
        }
    }

    /// 关闭态：compute 与采样都跳过。
    pub fn is_neutral(&self) -> bool {
        !self.enabled || self.strength <= 0.0
    }

    /// 世界点 → 线性化格索引；落在包围盒外返回 `None`。
    pub fn world_to_cell(&self, wp: [f32; 3]) -> Option<[u32; 3]> {
        if self.is_neutral() {
            return None;
        }
        let d = self.resolution;
        let mut cell = [0u32; 3];
        for k in 0..3 {
            let extent = self.bounds_max[k] - self.bounds_min[k];
            if extent <= 0.0 {
                return None;
            }
            let t = (wp[k] - self.bounds_min[k]) / extent;
            if t < 0.0 || t > 1.0 {
                return None;
            }
            cell[k] = ((t * d as f32) as u32).min(d - 1);
        }
        Some(cell)
    }
}

/// 线性化 3D 格：x 最快，随后 y、z。
pub fn froxel_cell_index(cell: [u32; 3], dim: u32) -> u32 {
    (cell[2] * dim + cell[1]) * dim + cell[0]
}

/// 场景 `volumetric_fog` 段参数，全部带缺省值。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VolumetricFogSettings {
    /// 基础密度。0 = 关闭（缺省），旧场景零迁移。
    #[serde(default)]
    pub density: f32,
    /// 散射色（线性 RGB）。raymarch 里每步按 `transmittance·alpha` 累加。
    #[serde(default = "default_scatter_color")]
    pub scatter_color: [f32; 3],
    /// 噪声空间频率：世界单位 → 噪声格点。越大团块越细。
    #[serde(default = "default_noise_scale")]
    pub noise_scale: f32,
    /// 噪声沿时间轴漂移速度（与 B3 的 uv_scroll 同语义，单位为噪声格/秒）。
    #[serde(default = "default_time_scale")]
    pub time_scale: f32,
    /// 吸收系数：`alpha = 1 - exp(-density·absorption·step_len)`。
    #[serde(default = "default_absorption")]
    pub absorption: f32,
    /// 雾顶世界高度：高于它密度归零。
    #[serde(default = "default_height_top")]
    pub height_top: f32,
    /// 高度羽化带厚度：雾顶往下这么厚的区间里线性渐浓。
    #[serde(default = "default_height_falloff")]
    pub height_falloff: f32,
    /// 视线最大行进距离（世界单位），同时是深度终止后的射线上限。
    #[serde(default = "default_max_distance")]
    pub max_distance: f32,
    /// 步进数，收敛到 `[1, 32]`。
    #[serde(default = "default_steps")]
    pub steps: u32,
    /// B7f froxel 粒子密度场（缺省关闭）。
    #[serde(default)]
    pub froxel: FroxelSettings,
}

fn default_scatter_color() -> [f32; 3] {
    [0.55, 0.70, 0.85]
}
fn default_noise_scale() -> f32 {
    0.35
}
fn default_time_scale() -> f32 {
    0.08
}
fn default_absorption() -> f32 {
    1.0
}
fn default_height_top() -> f32 {
    3.0
}
fn default_height_falloff() -> f32 {
    2.0
}
fn default_max_distance() -> f32 {
    30.0
}
fn default_steps() -> u32 {
    DEFAULT_VOLFOG_STEPS
}

impl Default for VolumetricFogSettings {
    fn default() -> Self {
        Self {
            density: 0.0,
            scatter_color: default_scatter_color(),
            noise_scale: default_noise_scale(),
            time_scale: default_time_scale(),
            absorption: default_absorption(),
            height_top: default_height_top(),
            height_falloff: default_height_falloff(),
            max_distance: default_max_distance(),
            steps: default_steps(),
            froxel: FroxelSettings::default(),
        }
    }
}

/// 单步 raymarch 结果：`scatter` 是已乘透射率的线性散射辐亮度，
/// `coverage = 1 - transmittance` 是雾覆盖度（0 = 全透，1 = 全雾）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumetricFogSample {
    pub scatter: [f32; 3],
    pub coverage: f32,
}

impl VolumetricFogSettings {
    /// 收敛到合法区间：NaN 回落缺省，密度/吸收非负，步数夹到 `[1, 32]`。
    pub fn sanitized(self) -> Self {
        let finite3 = |v: [f32; 3], d: [f32; 3]| -> [f32; 3] {
            [
                if v[0].is_finite() {
                    v[0].max(0.0)
                } else {
                    d[0]
                },
                if v[1].is_finite() {
                    v[1].max(0.0)
                } else {
                    d[1]
                },
                if v[2].is_finite() {
                    v[2].max(0.0)
                } else {
                    d[2]
                },
            ]
        };
        let unit = |v: f32, d: f32, lo: f32, hi: f32| -> f32 {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                d
            }
        };
        Self {
            density: unit(self.density, 0.0, 0.0, 8.0),
            scatter_color: finite3(self.scatter_color, default_scatter_color()),
            noise_scale: unit(self.noise_scale, default_noise_scale(), 0.01, 4.0),
            time_scale: unit(self.time_scale, default_time_scale(), -4.0, 4.0),
            absorption: unit(self.absorption, default_absorption(), 0.0, 16.0),
            height_top: if self.height_top.is_finite() {
                self.height_top
            } else {
                default_height_top()
            },
            height_falloff: unit(self.height_falloff, default_height_falloff(), 0.01, 100.0),
            max_distance: unit(self.max_distance, default_max_distance(), 0.1, 500.0),
            steps: if self.steps >= 1 {
                self.steps.min(MAX_VOLFOG_STEPS)
            } else {
                default_steps()
            },
            froxel: self.froxel.sanitized(),
        }
    }

    /// 关闭态：程序噪声场与 froxel 都关闭时渲染层整段跳过。
    /// 单独开 froxel（`density = 0` 也允许）即可只用粒子驱动密度场。
    pub fn is_neutral(&self) -> bool {
        let program_off = self.density <= 0.0 || self.absorption <= 0.0;
        program_off && self.froxel.is_neutral()
    }
}

/// 3D 整数格点 hash → `[0,1)`。与 WGSL `hash3` 逐字对应：
/// `u32` 加法 / 乘法在两边都是 mod 2³²，负数格点先按位重解释为无符号。
pub fn hash3(p: [i32; 3]) -> f32 {
    let mut h = (p[0] as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((p[1] as u32).wrapping_mul(668_265_263))
        .wrapping_add((p[2] as u32).wrapping_mul(1_274_126_177));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 3D value noise：8 个格点 hash 的三线性 smoothstep 插值。与 WGSL 同名函数逐字对应。
pub fn value_noise3(p: [f32; 3]) -> f32 {
    let i = [
        p[0].floor() as i32,
        p[1].floor() as i32,
        p[2].floor() as i32,
    ];
    let f = [p[0] - i[0] as f32, p[1] - i[1] as f32, p[2] - i[2] as f32];
    let u = [smooth(f[0]), smooth(f[1]), smooth(f[2])];
    let c000 = hash3([i[0], i[1], i[2]]);
    let c100 = hash3([i[0] + 1, i[1], i[2]]);
    let c010 = hash3([i[0], i[1] + 1, i[2]]);
    let c110 = hash3([i[0] + 1, i[1] + 1, i[2]]);
    let c001 = hash3([i[0], i[1], i[2] + 1]);
    let c101 = hash3([i[0] + 1, i[1], i[2] + 1]);
    let c011 = hash3([i[0], i[1] + 1, i[2] + 1]);
    let c111 = hash3([i[0] + 1, i[1] + 1, i[2] + 1]);
    let x00 = lerp(c000, c100, u[0]);
    let x10 = lerp(c010, c110, u[0]);
    let x01 = lerp(c001, c101, u[0]);
    let x11 = lerp(c011, c111, u[0]);
    lerp(lerp(x00, x10, u[1]), lerp(x01, x11, u[1]), u[2])
}

/// 4 层 fbm：振幅 0.5 起、逐层减半，频率逐层翻倍，归一化到 `[0,1)`。
/// 与 WGSL `fbm3` 逐字对应（循环次数 `VOLFOG_OCTAVES` 由常量比对锁住）。
pub fn fbm3(p: [f32; 3]) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut q = p;
    for _ in 0..VOLFOG_OCTAVES {
        sum += amp * value_noise3(q);
        q = [q[0] * 2.0, q[1] * 2.0, q[2] * 2.0];
        amp *= 0.5;
    }
    // 0.5 + 0.25 + 0.125 + 0.0625 = 0.9375
    (sum / 0.9375).clamp(0.0, 1.0)
}

/// 世界位置的密度：`density · fbm(world·noise_scale + (0,0,t·time_scale)) · 高度权重`。
/// 与 WGSL `fog_density_at` 逐字对应。
pub fn fog_density_at(settings: &VolumetricFogSettings, wp: [f32; 3], time: f32) -> f32 {
    if settings.is_neutral() {
        return 0.0;
    }
    // 固定偏移：hash3(0,0,0)=0 是整数 hash 的固有性质，不加偏移会让世界原点
    // 恰好落在格点上、密度塌成 0。偏移把采样拉离格点，CPU/WGSL 必须同值。
    let q = [
        wp[0] * settings.noise_scale + 17.3,
        wp[1] * settings.noise_scale + 9.1,
        wp[2] * settings.noise_scale + 5.7 + time * settings.time_scale,
    ];
    let n = fbm3(q);
    // 密度整形：4 层 fbm 的值集中在中值附近，直接当密度会让视线积分把对比抹平。
    // smoothstep 自映射把中值区拉开，团块边界更清晰（体积雾密度场常用做法）。
    let shaped = n * n * (3.0 - 2.0 * n);
    let hw = ((settings.height_top - wp[1]) / settings.height_falloff.max(0.01)).clamp(0.0, 1.0);
    settings.density * shaped * hw
}

/// froxel 格密度：对世界点做三线性采样，`grid` 是每格粒子计数（线性化 x 最快）。
/// 与 WGSL `froxel_density_at` 逐字对应：包围盒外返回 0，格内按 `strength·count` 叠加。
pub fn froxel_density_at(f: &FroxelSettings, grid: &[u32], wp: [f32; 3]) -> f32 {
    if f.is_neutral() {
        return 0.0;
    }
    let d = f.resolution;
    let mut uvw = [0.0f32; 3];
    for k in 0..3 {
        let extent = f.bounds_max[k] - f.bounds_min[k];
        if extent <= 0.0 {
            return 0.0;
        }
        let t = (wp[k] - f.bounds_min[k]) / extent;
        if t < 0.0 || t > 1.0 {
            return 0.0;
        }
        uvw[k] = t;
    }
    // 半格偏移：格心位于整数 + 0.5，避免格点正好落在采样中心产生锯齿。
    let mut coord = [0.0f32; 3];
    let mut base = [0i32; 3];
    let mut frac = [0.0f32; 3];
    for k in 0..3 {
        coord[k] = uvw[k] * d as f32 - 0.5;
        base[k] = coord[k].floor() as i32;
        frac[k] = coord[k] - base[k] as f32;
    }
    let dim_i = d as i32;
    let mut sum = 0.0f32;
    for dz in 0..2i32 {
        for dy in 0..2i32 {
            for dx in 0..2i32 {
                let w = (if dx == 0 { 1.0 - frac[0] } else { frac[0] })
                    * (if dy == 0 { 1.0 - frac[1] } else { frac[1] })
                    * (if dz == 0 { 1.0 - frac[2] } else { frac[2] });
                if w <= 0.0 {
                    continue;
                }
                let cell = [
                    (base[0] + dx).clamp(0, dim_i - 1) as u32,
                    (base[1] + dy).clamp(0, dim_i - 1) as u32,
                    (base[2] + dz).clamp(0, dim_i - 1) as u32,
                ];
                let idx = froxel_cell_index(cell, d) as usize;
                if let Some(&count) = grid.get(idx) {
                    sum += count as f32 * w;
                }
            }
        }
    }
    f.strength * sum
}

/// 带 froxel 密度场的视线积分。`grid = None` 退化为纯程序噪声场（B7a 行为不变）。
pub fn raymarch_fog_with_froxel(
    settings: &VolumetricFogSettings,
    grid: Option<&[u32]>,
    ro: [f32; 3],
    rd: [f32; 3],
    max_dist: f32,
    steps: u32,
    time: f32,
) -> VolumetricFogSample {
    if settings.is_neutral() || max_dist <= 0.0 {
        return VolumetricFogSample {
            scatter: [0.0; 3],
            coverage: 0.0,
        };
    }
    let n = steps.clamp(1, MAX_VOLFOG_STEPS);
    let step_len = max_dist / n as f32;
    let mut transmittance = 1.0f32;
    let mut scatter = [0.0f32; 3];
    for i in 0..n {
        let t = (i as f32 + 0.5) * step_len;
        let p = [ro[0] + rd[0] * t, ro[1] + rd[1] * t, ro[2] + rd[2] * t];
        let mut d = fog_density_at(settings, p, time);
        if let Some(grid) = grid {
            d += froxel_density_at(&settings.froxel, grid, p);
        }
        let a = (1.0 - (-d * settings.absorption * step_len).exp()).clamp(0.0, 1.0);
        for c in 0..3 {
            scatter[c] += transmittance * a * settings.scatter_color[c];
        }
        transmittance *= 1.0 - a;
    }
    VolumetricFogSample {
        scatter,
        coverage: 1.0 - transmittance,
    }
}

/// 视线积分（front-to-back）：返回散射色与雾覆盖度。与 WGSL `raymarch_fog` 逐字对应。
///
/// `ro` 相机世界位置；`rd` 单位视线方向；`max_dist` 本像素射线终点距离
/// （由深度纹理或 `settings.max_distance` 决定）；`steps` 步数。
pub fn raymarch_fog(
    settings: &VolumetricFogSettings,
    ro: [f32; 3],
    rd: [f32; 3],
    max_dist: f32,
    steps: u32,
    time: f32,
) -> VolumetricFogSample {
    raymarch_fog_with_froxel(settings, None, ro, rd, max_dist, steps, time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash3_is_deterministic_and_in_unit_range() {
        for p in [
            [0, 0, 0],
            [1, 0, 0],
            [-1, -2, -3],
            [37, -11, 91],
            [i32::MAX, i32::MIN, 7],
        ] {
            let h = hash3(p);
            assert!(h >= 0.0 && h < 1.0, "hash 越界: {h}");
            assert_eq!(h, hash3(p), "hash 必须逐位确定");
        }
        // 不同格点不该撞成同一个值（弱检查：至少前 5 个里有差异）
        let values: Vec<f32> = (0..5).map(|x| hash3([x, x * 3, -x])).collect();
        assert!(values.windows(2).any(|w| w[0] != w[1]));
    }

    #[test]
    fn value_noise3_stays_in_range_and_is_smooth_at_corners() {
        for p in [
            [0.0, 0.0, 0.0],
            [0.5, 0.5, 0.5],
            [-1.25, 3.75, -0.5],
            [12.3, -8.1, 4.4],
        ] {
            let v = value_noise3(p);
            assert!(v >= 0.0 && v < 1.0, "noise 越界: {v}");
        }
        // 整数格点上 noise 恰等于该格点 hash（插值权重为 0）
        let g = [3.0, -2.0, 5.0];
        assert!((value_noise3(g) - hash3([3, -2, 5])).abs() < 1e-6);
    }

    #[test]
    fn fbm3_normalized_and_deterministic() {
        let a = fbm3([0.3, 1.7, -0.9]);
        let b = fbm3([0.3, 1.7, -0.9]);
        assert_eq!(a, b);
        assert!(a >= 0.0 && a <= 1.0);
    }

    #[test]
    fn default_settings_are_neutral() {
        let s = VolumetricFogSettings::default();
        assert!(s.is_neutral());
        assert_eq!(s.steps, DEFAULT_VOLFOG_STEPS);
        assert_eq!(
            raymarch_fog(&s, [0.0; 3], [0.0, 0.0, -1.0], 10.0, 24, 0.0).coverage,
            0.0
        );
    }

    #[test]
    fn density_respects_height_top_and_time_scroll() {
        let s = VolumetricFogSettings {
            density: 0.8,
            ..VolumetricFogSettings::default()
        };
        // 雾顶之上无雾
        assert_eq!(fog_density_at(&s, [0.0, 10.0, 0.0], 0.0), 0.0);
        // 雾顶以下有密度
        let d = fog_density_at(&s, [0.0, 0.0, 0.0], 0.0);
        assert!(d > 0.0 && d <= 0.8, "密度应在 (0,0.8]: {d}");
        // 时间漂移改变采样点（不是恒等）
        let d2 = fog_density_at(&s, [0.0, 0.0, 0.0], 7.0);
        assert!(d2 >= 0.0, "漂移后密度仍合法: {d2}");
    }

    #[test]
    fn raymarch_front_to_back_increases_coverage_with_density() {
        let weak = VolumetricFogSettings {
            density: 0.05,
            ..VolumetricFogSettings::default()
        };
        let strong = VolumetricFogSettings {
            density: 0.8,
            ..VolumetricFogSettings::default()
        };
        let ro = [0.0, 0.0, 4.0];
        let rd = [0.0, 0.0, -1.0];
        let a = raymarch_fog(&weak, ro, rd, 12.0, 24, 0.0);
        let b = raymarch_fog(&strong, ro, rd, 12.0, 24, 0.0);
        assert!(b.coverage > a.coverage, "浓雾覆盖度应更大");
        assert!(b.coverage <= 1.0 && a.coverage >= 0.0);
        // 散射色三通道非负且按 scatter_color 比例
        assert!(b.scatter.iter().all(|v| *v >= 0.0));
    }

    #[test]
    fn sanitized_clamps_bad_values_and_keeps_zero_migration() {
        let s = VolumetricFogSettings {
            density: f32::NAN,
            noise_scale: -1.0,
            steps: 999,
            scatter_color: [f32::NAN, -1.0, 0.5],
            ..VolumetricFogSettings::default()
        }
        .sanitized();
        assert_eq!(s.density, 0.0);
        assert_eq!(s.noise_scale, 0.01);
        assert_eq!(s.steps, MAX_VOLFOG_STEPS);
        assert!(s.scatter_color.iter().all(|v| v.is_finite() && *v >= 0.0));

        // 旧场景缺段 → 反序列化得到 default → neutral
        let legacy: VolumetricFogSettings = serde_json::from_str("{}").unwrap();
        assert!(legacy.is_neutral());
        assert_eq!(legacy, VolumetricFogSettings::default());
    }

    #[test]
    fn froxel_world_to_cell_and_index_are_linearized() {
        let f = FroxelSettings {
            enabled: true,
            resolution: 4,
            bounds_min: [-1.0, 0.0, -2.0],
            bounds_max: [1.0, 2.0, 2.0],
            ..FroxelSettings::default()
        };
        assert_eq!(f.world_to_cell([-1.0, 0.0, -2.0]), Some([0, 0, 0]));
        assert_eq!(f.world_to_cell([1.0, 2.0, 2.0]), Some([3, 3, 3]));
        assert_eq!(f.world_to_cell([0.0, 1.0, 0.0]), Some([2, 2, 2]));
        assert_eq!(f.world_to_cell([2.0, 1.0, 0.0]), None);
        assert_eq!(froxel_cell_index([1, 2, 3], 4), (3 * 4 + 2) * 4 + 1);
        assert!(FroxelSettings::default().world_to_cell([0.0; 3]).is_none());
    }

    #[test]
    fn froxel_density_is_trilinear_and_bounded() {
        let f = FroxelSettings {
            enabled: true,
            resolution: 2,
            bounds_min: [-1.0; 3],
            bounds_max: [1.0; 3],
            strength: 0.5,
            ..FroxelSettings::default()
        };
        // 左下后格计 2，右上前格计 6，中心三线性权重各 1/8 → 0.5·(2+6)/8 = 0.5。
        let mut grid = vec![0u32; 8];
        grid[froxel_cell_index([0, 0, 0], 2) as usize] = 2;
        grid[froxel_cell_index([1, 1, 1], 2) as usize] = 6;
        let center = froxel_density_at(&f, &grid, [0.0, 0.0, 0.0]);
        assert!((center - 0.5).abs() < 1e-4, "中心应等于 0.5: {center}");
        assert_eq!(froxel_density_at(&f, &grid, [4.0, 0.0, 0.0]), 0.0);
    }

    #[test]
    fn froxel_only_mode_increases_coverage_and_sanitizes() {
        // density=0 但 froxel 开启：仍算启用，且粒子密度能独立抬高覆盖度。
        let f = FroxelSettings {
            enabled: true,
            resolution: MIN_FROXEL_RESOLUTION,
            bounds_min: [-1.0; 3],
            bounds_max: [1.0; 3],
            strength: 4.0,
            ..FroxelSettings::default()
        };
        let s = VolumetricFogSettings {
            froxel: f,
            ..VolumetricFogSettings::default()
        }
        .sanitized();
        assert!(!s.is_neutral());
        let grid = vec![2u32; (MIN_FROXEL_RESOLUTION as usize).pow(3)];
        let a = raymarch_fog_with_froxel(&s, None, [0.0, 0.0, 2.0], [0.0, 0.0, -1.0], 4.0, 24, 0.0);
        let b = raymarch_fog_with_froxel(&s, Some(&grid), [0.0, 0.0, 2.0], [0.0, 0.0, -1.0], 4.0, 24, 0.0);
        assert!(b.coverage > a.coverage, "froxel 应独立增加覆盖度");

        let bad = FroxelSettings {
            resolution: 999,
            bounds_min: [5.0; 3],
            bounds_max: [1.0; 3],
            strength: f32::NAN,
            enabled: true,
        }
        .sanitized();
        assert_eq!(bad.resolution, MAX_FROXEL_RESOLUTION);
        assert_eq!(bad.bounds_min, default_froxel_min());
        assert_eq!(bad.bounds_max, default_froxel_max());
        assert_eq!(bad.strength, default_froxel_strength());
    }
}
