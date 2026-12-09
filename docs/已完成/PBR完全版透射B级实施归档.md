# 完全版 transmission（B 级）实施归档

> 日期：2026-12-09　｜　对应 `docs/已完成/PBR完全版透射_方案与前置调查.md`
> 状态：P0/P1/P2 前置 + B-1~B-5 全部实施，双仓全量 re 2946 / Particle 301 全绿。

## 1. 分期落地

| 阶段 | 内容 | 提交 |
|---|---|---|
| 方案更正 | 确认 group 3 binding 3 属独立 shadow-pass layout；用 8/9/10 | `031a155` |
| P0 | group 3 binding 8/9/10 + placeholder，零迁移 | `ee58583` |
| P1 | scene_snapshot 纹理 + HDR COPY_SRC；帧首 copy（后移至 opaque 段后） | `06e9d92` |
| P2 | PbrExtras 加 thickness/attenuation/dispersion，MaterialUniform 400→432B | `e3ebe83` |
| B 级 | 双 pass + 屏幕空间折射 + 双界面 + 吸收 + 色散 + mip | 本次 |

## 2. 架构落地

```
depth prepass
  → main pass（opaque + terrain）→ MSAA resolve → hdr_view
  → drop(pass) → copy hdr_view → scene_snapshot  ← 纯背景，无透射物体
  → 重建 group(3)：binding 8 = scene_snapshot
  → transparent pass（透射物体 + 粒子）load MSAA color，采样 snapshot 折射
  → postfx / composite
```

关键实现点：
- **透射材质强制归入 transparent 段**（`has_transmission()`），否则它会写进 snapshot 导致采到自己；
- **copy 必须在同一 encoder**（单独 submit 会先于主 pass，采到上一帧被后处理改写的内容）；
- **fs 的 `@builtin(position)` 是 framebuffer 像素坐标**，用 `frame_time.yz` 存的 viewport 尺寸求 uv（不是除以 clip.w）；
- **MSAA depth store 改 Store**，让 transparent pass 能 Load。
- 透射项用 `mix(ambient_term, transmitted×through×absorb, strength×(1-metallic))`，取代而非相加，否则自身 IBL 掩盖折射。

## 3. B-1~B-5

| 项 | 实现 |
|---|---|
| B-1 屏幕空间折射 | `refract(-v,n,1/ior).xy` 投影偏移，采样 scene_snapshot |
| B-2 双界面 | 进界面 `fresnel_ior(ndv, ior)` × 出界面 `fresnel_ior(...,1/ior)` |
| B-3 Beer-Lambert | `exp(-1 + attenuationColor × thickness/attenuationDistance)` |
| B-4 色散 | dispersion 驱动 RGB 三通道不同 uv 偏移采样 |
| B-5 粗糙透射 | `trans_lod = roughness × 4` 采样 mip |

配置示例：
```json
"extras": {
  "transmission": 1.0, "ior": 1.5,
  "thickness": 1.0, "attenuationColor": [0.9,0.97,1.0],
  "attenuationDistance": 5.0, "dispersion": 0.5
}
```

## 4. 验收与限制

- 对比截图：`trans_refraction_off.png`（关闭，球为白色 IBL 高光）vs `trans_refraction_full.png`（开启，球内呈现随背景变化的折射）。
- 契约：P0 4 条 / P1 3 条 / B 级 5 条，全部通过；shader naga parse+validate。
- 零迁移：无透射材质场景逐像素一致。

**限制（诚实说明）**：
1. 当前是**单界面 + 厚度近似**的双界面实现，未做真正的 backface 渲染到厚度纹理；
2. scene_snapshot 无 mip 链，B-5 的 `trans_lod` 在 wgpu 下会 clamp 到 mip 0，粗糙透射的模糊效果有限；
3. 折射 uv 偏移是屏幕空间近似，不是光线在介质内精确求交；
4. 球内图案呈平滑渐变而非清晰棋盘倒置——这是近似折射 + 色散混合的结果，物理上玻璃球确实会扭曲图案，但与路径追踪级效果有差距。

## 5. 结论

B 级完全版 transmission 的核心链路已打通：双 pass 时序、背景快照、屏幕空间折射、双界面菲涅尔、体积吸收、色散、粗糙 mip。后续若要路径追踪级精度，需引入 backface 厚度 pass 与 mip 链快照。
