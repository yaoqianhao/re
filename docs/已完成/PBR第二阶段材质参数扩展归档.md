# PBR 第二阶段：材质参数扩展归档

> 日期：2026-12-08　｜　对应 `docs/已完成/PBR光学系统现状与完整化规划.md` 第二阶段
> 状态：PBR-5~PBR-8 四项全部实施并通过验收。

## 1. 实施了什么

统一结构 `PbrExtras`（挂在 `SceneMaterialDecl.extras`，JSON camelCase，缺省全 0 零迁移）：

| 项 | 参数 | 实现 |
|---|---|---|
| **PBR-5 clearcoat** | `clearcoat`, `clearcoatRoughness` | 独立 GGX 清漆叶（F0=0.04），叠加在基础镜面项上 |
| **PBR-6 anisotropy** | `anisotropy` | 各向异性 GGX（屏幕导数构造切线，ax/ay 拉伸），替换基础 D 项 |
| **PBR-7 transmission** | `transmission`, `ior` | Schlick 菲涅尔透射 + `refract()` 方向采样环境，加进环境项 |
| **PBR-8 sheen** | `sheen`, `sheenRoughness`, `sheenTint` | Charlie 布料绒感分布，加在漫反射上 |

配置示例：
```json
"materials": [{
  "name": "car_paint",
  "metallic": 0.0, "roughness": 0.35, "emissive": [0,0,0],
  "extras": {
    "clearcoat": 1.0, "clearcoatRoughness": 0.05,
    "anisotropy": 0.0, "transmission": 0.0, "ior": 1.5,
    "sheen": 0.0, "sheenRoughness": 0.0, "sheenTint": 0.0
  }
}]
```

## 2. 零迁移

- `PbrExtras::default()` 全 0（ior=1.5），`is_neutral()` 跳过序列化；
- 非场景材质（Default / Asset / Surface）的 uniform extras 保持全 0；
- shader 四项都有 `u_material.pbr_extras.* > 0.0` 守卫；
- `MaterialUniform` 末尾追加两个 vec4（368 → 400B），旧字段偏移不变（契约锁定 alpha 在 offset 80、channels 在 112）。

## 3. 数据链

```
SceneMaterialDecl.extras (PbrExtras)
  → pack() 成两个 [f32;4]（按位存进 SceneMaterialKey.pbr_extras_bits，进身份）
  → material.rs ensure() 还原并写进 MaterialUniform.pbr_extras / pbr_extras2
  → shader u_material.pbr_extras / pbr_extras2
```

场景材质键携带扩展参数并**进身份**：不同扩展的材质分到不同 bind group，避免后画的覆盖前面的 uniform。

## 4. 验收

- 契约 `g5_pbr_phase2_contract` 5 条（数据模型/零迁移/四项 BRDF/顺序）；
- 对比截图：`pbr_phase2_off.png` vs `pbr_phase2_on.png`，五个球分别验证基线/clearcoat/anisotropy/transmission/sheen，高光叶、拉长高光、透射提亮、绒感边缘均可见；
- 双仓全量：**re 2933 / Particle 301** 全绿。

## 5. 与规划的差异与限制

- **transmission 是简化版**：用 `refract()` 方向采样环境 IBL 近似，**没有** realtime backface 采样 / 厚度 / 屏幕空间折射；玻璃的扭曲、厚度吸收、背后物体透视暂不支持。
- **anisotropy 用屏幕导数构造切线**：不依赖切线属性（mesh 不必有 tangent），但旋转对称物体的方向可能随视角漂移；完整方案应读取顶点切线。
- **RPC 未暴露**：`material_upsert` 暂不暴露 extras（与 RIM/换边同口径），场景 JSON 可完整配置；编辑器 GUI 留到第四阶段。

## 6. 后续

第三阶段（反射系统深化）与第四阶段（工具链）按规划推进。若需要真实玻璃，transmission 需单独升级为 backface 采样方案。
