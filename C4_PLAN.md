# C-4 计划：KHR_materials_scatter 体积模式屏幕空间扩散

> **状态：已实施（方案 A 落地）**。实施中发现并修复的三个关键点：
> ① LUT 目标必须 4× MSAA（主/变体管线 attachment 全是 MSAA 口径，单采样
>   目标 wgpu 判 sample count 不兼容直接崩）；
> ② 散射材质常带 transmission（骷髅 transmission=1）被分进**半透明段**，
>   LUT pre-pass 必须两段都画，只画不透明段会让 LUT 整张是空的；
> ③ 半径/强度必须从**资产库**（`mesh_cache.asset_scatter_params`）取，
>   `scene.materials` 是场景 JSON 的材质表，材质全在资产里的场景是空的。
> 判据 1：ScatteringSkull front 70261 采样点变化（max_delta 67）、iso 57074
>（max_delta 129）；ScatterAnemone front 91842 / iso 56162。
> 判据 2：Avocado/Lantern/Cube/Duck/DamagedHelmet/BoomBox 对 B4 历史基线
> 全部逐像素零变化。

## 背景与缺口

B4 已落数据面：`PbrExtras.scatter_strength / anisotropy / multiscatter_color` +
两张贴图槽（thickness G 通道链路已通）+ `sc_gate = transmission × (1-metallic)` 门 +
薄壁 BtDF/BRDF 两半球分割 + 体积 Beer-Lambert `absorb`。

缺口：**体积模式（thickness > 0）的正向散射能量从未注入**——参考实现的
屏幕空间两 pass（scatter.frag 输出正面光照 LUT + materialID → 主 shader 用
Burley 剖面卷积）在本仓没有对应 pass。表现为 ScatteringSkull 只有玻璃感透射，
没有官方红色透光。

## 参考算法链（pbr.frag / punctual.glsl 已核实）

1. Kulla-Conty `multiToSingleScatter()`：ρ_ss = (1-s²)/(1-g·s²)，
   s = clamp(4.09712 + 4.20863ρ − √(9.59217 + 41.6808ρ + 17.7126ρ²))，
   ρ_ms = multiscatterColor × scatterStrength。
2. `getVolumeSingleScattering()`：沿折射射线 16 步 ray march，
   Henyey-Greenstein 相位 + Beer-Lambert 双程透过率 exp(−σ_t·t·(1+cosRay))。
3. `getSubsurfaceScattering()`：屏幕空间 Burley 剖面卷积——
   `burley_setup(radius, albedo)`：s = 1.9 − albedo + 3.5(albedo−0.8)²、
   l = 0.25/π·radius、d = l/s；`burley_eval(d, r)` = (exp(−r/3d)³ + exp(−r/3d))/4d；
   采样点按 materialID 过滤（只混合同材质）；散射距离 =
   attenuationDistance × mix(ρ_ms·strength, ρ_ss, |g|)；半径 < 1 像素返回中心值。

## 方案表（先结论）

| 方案 | 画质 | 性能 | 工程量 | 兼容性 | 结论 |
|---|---|---|---|---|---|
| A. 散射材质独立 pre-pass（unlit 输出 散射色+ID）+ 全屏 Burley 卷积 pass，合成进 postfx 链 | ★★★（接近参考） | 只画散射材质 + 半分辨率可选；非散射场景整个 pass 跳过 | 中（新 WGSL + draw_group_range 加过滤参数 + frame.rs 编排） | 零迁移（无散射材质时走原路径） | **采用** |
| B. 主 shader 内直接采样 snapshot 卷积（无独立 LUT） | ★（snapshot 含镜面/IBL，卷积会重复计光） | 每像素 16~32 次采样常驻 | 小 | 高 | 弃：能量不守恒 |
| C. 16 步折射 ray march 体积单散射 | ★★ | 每 pixel 16 步常驻 | 大（需折射射线重建） | 高 | 弃：成本高，参考实现也只作 LUT 输入 |

结论 = 方案 A：两 pass，pre-pass 只画 `scatter_strength > 0 && thickness > 0` 的
材质分区，输出 RGB = multiscatterColor × 正面漫反射近似、A = materialID+strength
打包；卷积 pass 在 postfx 链中（复用 snapshot 时机）对 LUT 做 Burley 卷积，
按 materialID 过滤后叠加到主色。

## 判据（全部落地才提交）

1. ScatteringSkull 前视角像素相对基线显著变化（出现红色透光扩散）。
2. 非散射模型（Avocado 等）像素与历史基线逐像素一致（零迁移）。
3. 厚度贴图（G 通道）链路保持既有语义：经 B4 的 `sc_vol` Beer-Lambert 吸收
   影响透光度（不透光区不透光）；本 pass 卷积半径对齐参考实现 =
   attenuationDistance × scatterStrength（半径不随厚度变化，厚度只影响透过率）。
4. materialID 过滤：相邻不同材质不互相渗透（用双材质测试场景或 LUT A 通道断言）。
5. `sc_gate = transmission × (1-metallic)` 语义不变；非透射材质不进 pre-pass。
6. lint-size 800 行内（新增文件独立，不顶爆 instancing.rs 797 行）。
7. `cargo fmt` + `clippy -D warnings` 全绿；全工作区测试 `-j 2` 0 失败。
8. 新 WGSL 无伪代码，全部可编译（build 时 naga 校验即判据）。

## 实施步骤

1. `mesh_cache.rs`：加 `mesh_scatter_volume()`（仿 `mesh_transmission` 逐材质判定
   `scatter_strength > 0 && thickness_min > 0`）。
2. `pass.rs::draw_group_range`：加 `only_scatter: bool` 过滤参数（默认路径传 false，
   行为不变）。
3. 新建 `scatter_lut.wgsl`：pre-pass 着色器，输出打包 LUT。
4. 新建 `scatter_convolve.wgsl`：全屏卷积 pass（Burley setup/eval + materialID 过滤 +
   <1px 早退）。
5. `frame.rs`：主 pass 不透明段后、snapshot copy 附近插入两 pass；无散射材质网格时
   整段跳过。
6. 合成：卷积结果在 postfx composite 前叠加（additive，乘 sc_gate 权重已含在 LUT）。
7. 判据测试 + 像素回归（R1 双模型）+ 门禁全套 → 提交。

## 已知失效场景（预先声明）

- 散射体跨屏边缘：LUT 无屏幕外信息，边缘扩散被截断（参考实现同此局限）。
- 半透明段中的散射材质：pre-pass 只画不透明段归属的网格，BLEND 材质暂不参与。
- 非散射场景：pass 跳过，无任何额外开销。
