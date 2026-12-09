# PBR 系统查缺补漏归档

> 日期：2026-12-08　｜　范围：`E:/re` 引擎 PBR 系统
> 触发：用户问"是否已经完成了 PBR 系统开发，查缺补漏、优化代码"。
> 结论：**远未完成**。MDEX D1–D6 只是 PBR 的动态化扩展，不是 PBR 本身。

## 1. 盘点结论

对照 `docs/已完成/PBR材质系统缺口与修复方案.md` 的 G1–G7 清单逐项核查代码（不是只读文档）：

| 项 | 盘点时状态 | 本轮处理 |
|---|---|---|
| G1 金属度合并图 | ✅ 已完成 | — |
| emissive A 遮罩 / AO 合并 / normal A 视差 | ✅ 已完成 | — |
| alphaTest | ✅ 已完成 | — |
| glTF emissiveTexture 导入 | ❌ 导入层恒 None | 按用户决策**不做**（导入以 AIR 为基准） |
| G2 UV transform / 第二套 UV | ❌ 未做 | ✅ 本轮做运行时；导入不做 |
| G3 mipmap / 各向异性 | ❌ 全部 `mip_level_count=1` | ✅ 本轮完成 |
| G4 动态/区域探针 | ❌ 仍单探针 | 未做（大工程，用户未选） |
| G5 编辑器面板 | ⚠️ D6 做了 RPC 数据面 | `scene.material.remove` 未做 |
| G6 脚本批量材质 API | ❌ 只有节点内联三标量 | ✅ 本轮完成 |
| G7 内联材质贴图槽 | ⏸ 方案明确"暂不修" | 未做 |

另发现**代码质量问题**：`pbr.rs` / `shader.wgsl` 头部注释写"96 字节"，实际早已是 352B（D2 扩到 304、D5 扩到 352）——契约测试是对的，但注释误导读者。已修。

## 2. 代码优化（注释同步）

| 位置 | 旧注释 | 修正 |
|---|---|---|
| `pbr.rs:18` | 96 字节、只列到 alpha | 368 字节、补全 channels/triggers/uv_transform |
| `pbr.rs:55` | "96 字节仍是 16 字节对齐" | 去掉写死的字节数 |
| `pbr.rs:698` | "六个 vec4 = 96 字节" | 按实际字段组描述 |
| `shader.wgsl:44` | 96 字节 | 368 字节 |
| `alpha_test_contract.rs` / `pbr_maps_contract.rs` | 96B 载体 | 改为"uniform 前段" |

## 3. G6：脚本批量材质 API

在 `r3e-script/src/api/basic.rs` 注册五条：

| API | 签名 | 语义 |
|---|---|---|
| `upsert_scene_material` | (name, metallic, roughness, r, g, b) → bool | 场景材质表整行写入，走 `sanitized()` |
| `remove_scene_material` | (name) → bool | 删材质 |
| `material_decl` | (name) → Map | 只读材质声明，`found` 标志 |
| `set_material_ref` | (node, material) → bool | 给节点挂材质表引用 |
| `material_ref_of` | (node) → Map | 只读节点引用 |

全部经 `ScriptContext::write`（Document 命令层）——可撤销、推版本，与 `scene.material.upsert` RPC 同语义，不是节点内联三标量那套。

**测试**：`crates/r3e-script/tests/material_table_api.rs` 4 条——往返读写、删除、材质引用往返、越界值收敛。

## 4. G2：运行时 UV transform

### 4.1 数据链路

- `SceneMaterialDecl` 加 `uv_offset: [f32;2]` / `uv_rotation: f32`，`#[serde(default)]` 保证老场景 JSON 零迁移；
- 收敛：`uv_offset` 夹到 ±8，`uv_rotation` 夹到 ±π，非有限归零；
- `MaterialUniform` 加第 8 个 vec4 `uv_transform`（offset.xy + rotation + 保留），**352B → 368B**；
- `SceneMaterialKey` 把三者按位进身份（不同变换必须分 bind group）；
- 协议 `MaterialUpsert` 与 host `material.list` 同步 `uvOffset` / `uvRotation`；
- 真源新增原语 `mdex_uv_transform`（15 原语，双仓 parity 同步）。

### 4.2 shader 公式

```
uv' = rotate((uv - 0.5) * scale, rotation) + 0.5 + offset
uv_tiled = uv' + vec2(mdex_uv_u, mdex_uv_v)
```

绕 uv 中心 (0.5,0.5) 旋转，否则贴图会绕原点甩出去。缺省 `(0,0,0)` 时恒等——**所有贴图共用同一变换**，法线与底色不错位。MDEX 的 uv 通道偏移仍在最后叠加，与 G2 变换正交。

### 4.3 验收

- 场景 `g2_uv_transform_scene.json`（uvScale 2×、offset 0.25、rotation 0.4 rad）vs `g2_uv_identity_scene.json`（无变换），配 `g2_checker.png` 彩色棋盘。
- 截图 `g2_uv_transform.png`：棋盘格**斜向旋转**；`g2_uv_identity.png`：棋盘格横平竖直。对照清晰。
- 契约 `g2_uv_transform_identity_is_noop_and_key_distinguishes_changes`：恒等零迁移、变换进 key、uniform 写入正确。

## 5. G3：mipmap 与各向异性

### 5.1 CPU 生成 mip 链

core 新增纯函数 `generate_mip_levels(image, space)` 与 `MipColorSpace`：

| 域 | 降采样规则 |
|---|---|
| `Srgb` | sRGB→线性→平均→转回 sRGB（直接平均会让颜色偏暗） |
| `Linear` | 算术平均（粗糙度 / AO） |
| `Normal` | RGB 按向量平均后归一化，A 单独平均（否则法线失去单位长度） |

生成完整链到 1×1；奇数尺寸边缘 clamp-to-edge；非法图回空链让调用方回退单 mip。

### 5.2 渲染侧

- `TextureColorSpace` 加 `Normal` 变体，法线图上传时走它；
- `upload_texture` 生成 mip 链、逐层 `write_texture`、`mip_level_count = levels.len()`；
- 两个材质 sampler 设 `anisotropy_clamp = 4`（wgpu 30 注释明确所有后端支持各向异性，实现允许忽略该值，故无需运行时探测）。

### 5.3 验收

- core 单测：`g3_mip_chain_levels_and_sizes`（4×2→2×1→1×1 共 3 级、非法图回空）、`g3_normal_mip_stays_unit_length`（中性法线各级保持单位长度）。
- 零迁移：mip 开启后重跑 `scene_mdex_zero_legacy` 与旧基线**逐字节一致**，legacy/explicit 也一致。
- **局限**：静态截图无法证明"远景闪烁改善"——mip 的价值在运动时。CPU 单测锁住了链的正确性，实际抗闪烁效果需运行时观察。

### 5.4 wgpu 30 API 踩坑

- 各向异性字段是 `anisotropy_clamp: u16`（不是 `anisotropy` / `Option<NonZeroU32>`）；
- `max_anisotropy` limit 字段在 wgpu 30 已不存在，feature `ANISOTROPIC_FILTERING` 是内部 flag（公共 `wgpu::Features` 无此常量）；
- 结论：直接固定 clamp 4，不探测。

## 6. 门禁计数同步

G6 加 5 条脚本命令 + 2 条 RPC（D6 遗留）触发多处硬编码断言，逐一同步：

| 断言 | 旧 | 新 |
|---|---|---|
| `prefab_cmd_spec` 命令总数 | 431 | 436 |
| `xtask::EXPECTED_COMMANDS` | 431 | 436 |
| `r3e-script` 唯一命令数 | 382 | 387 |
| `r3e-script` 注册次数 | 394 | 399 |
| `r3e-script` 命令表脚本条目 | 382 | 387 |

并在 `cmd_spec/scene.rs` 补 5 条 CommandSpec（Domain::Scene，`since: PBR-G6`）。

## 7. 验证结果

- 双仓 `cargo test --workspace`（MSVC）全绿：**re 2890 / Particle 301**。
- parity：`edge_common.wgsl` 双仓逐字一致（15 原语）。
- `scene.schema.json` 已重生成（SceneMaterialDecl 加了两个字段）。
- G2/G3 视觉验收截图见 §4.3 / §5.3。

## 8. 仍未做 / 后续

- **G4** 动态环境探针 / 区域探针混合 / 平面反射：大工程，需 render pass + CameraUniform 数组。
- **G5** `scene.material.remove` RPC + 贴图列举/上传：D6 只做了 list/upsert/dynamics/setbudget。
- **glTF emissiveTexture 导入**：用户决策以 AIR 格式为基准，不做。
- **G2 导入层**（`KHR_texture_transform` / `TEXCOORD_1`）：同上，运行时能力已就绪，导入层后续接 AIR。
- **G7** 内联材质贴图槽：方案明确暂缓。

## 9. 结论

PBR 系统**未完成**——本轮补齐了 G2 运行时、G3、G6 三块，加上 D6 的编辑器数据面，PBR 的"运行时动态化 + 采样质量 + 脚本可编程 + 编辑器可配置"链路已经打通；剩下的是**导入层（按 AIR 基准重做）**和 **G4 反射系统**这两个大块。
