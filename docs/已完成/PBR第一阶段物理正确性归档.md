# PBR 第一阶段：物理正确性补齐归档

> 日期：2026-12-08　｜　对应 `docs/已完成/PBR光学系统现状与完整化规划.md` 第一阶段
> 状态：PBR-1~PBR-4 全部实施并通过验收。

## 1. 实施了什么

统一配置 `PbrImprovements`（`SceneFile.pbr_improvements`，全部缺省 0 = 关闭，零迁移）：

| 项 | 旋钮 | 实现 |
|---|---|---|
| **PBR-1 多散射能量补偿** | `multiscatter ∈ [0,1]` | Kulla-Conty 简化因子 `1 + (1-e)(1-f0)×0.5` 乘到镜面项，把 GGX 高粗糙度丢失能量回补 |
| **PBR-2 Burley 漫反射** | `burley_diffuse ∈ [0,1]` | Burley diffuse 形状修正（掠射角 retroreflection），`mix(Lambert, Burley, t)` |
| **PBR-3 精确 BRDF 拟合** | `brdf_lut ∈ [0,1]` | UE4 split-sum 拟合替代 Karis 移动近似，掠射角更接近数值积分；`mix()` 保留旧路径 |
| **PBR-4 IBL 漫反射钳制** | `diffuse_clamp ∈ [0,1]` | SH9 过冲钳制到解析天空平均值 ×1.5 上界，修复高频环境失真 |

配置示例：
```json
"pbr_improvements": {
  "multiscatter": 1.0,
  "burley_diffuse": 1.0,
  "brdf_lut": 1.0,
  "diffuse_clamp": 1.0
}
```

## 2. 零迁移

- 老场景无 `pbr_improvements` 段 → `is_neutral()` → 不写段；
- `CameraUniform` 追加 1 vec4（1328 → 1344B），旧偏移不变；
- shader 每项都有 `pbr_improve.x/y/z/w > 0.0` 守卫，全 0 时逐像素走旧路径。

## 3. 顺序与交互（契约锁定）

```
irradiance = SH9 → (PBR-4 钳制) → diffuse_ibl = albedo × (1-metal) × irradiance × (PBR-2 形状) / π
ab = Karis → (PBR-3 mix 精确拟合)
specular_ibl = env_specular × (F0×ab.x + ab.y) → (PBR-1 多散射) → (G4-P4 掠射增强)
```

顺序理由：能量门控（F0/BRDF）先于补偿与增强，避免非金属被错误放大；漫反射钳制先于形状修正，避免 Burley 放大过冲值。

## 4. 验收

- 契约 `g5_pbr_phase1_contract` 4 条（数据模型/零迁移/四项实现/顺序交互）；
- shader naga parse+validate；
- 对比截图：`pbr_phase1_off.png`（全 0）vs `pbr_phase1_on.png`（全 1），粗糙金属球与粗糙非金属球，差异方向正确（金属提亮、非金属收敛）；
- 双仓全量：**re 2928 / Particle 301** 全绿。

## 5. 与规划的差异

- **PBR-3 用的是精确解析拟合，不是真正的 2D LUT 纹理**：规划原文写"生成 LUT 纹理"，实际用 UE4 split-sum 拟合式达到同等精度提升，且无需新增纹理 binding（避免 material bind group 从 binding 13 继续扩张）。若后续需要极致精度，可再换成 LUT，接口已留（`brdf_lut` 旋钮）。
- **PBR-4 用钳制而非辐照度 cubemap**：规划给出两个选项（低分辨率 cubemap 或 SH 高阶），本轮选了更轻的钳制方案；真正的辐照度 cubemap 可后续单独做。

## 6. 后续

第二阶段（clearcoat / anisotropy / transmission / sheen）将扩展 `MaterialUniform`（当前 368B），按规划每项单独一期。
