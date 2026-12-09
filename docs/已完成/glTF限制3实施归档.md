# glTF 限制 3 实施归档：扩展贴图参数

> 日期：2026-12-09　｜　对应 `docs/已完成/glTF-Sample-Assets三项限制处理说明.md` 限制 3
> 状态：**部分实施**（transmissionTexture 全链路打通，其余三类受 GPU 绑定上限限制未接），双仓全量 re 2968 / Particle 301 全绿。

## 1. 实施了什么

**transmissionTexture 全链路**：
| 层 | 改动 |
|---|---|
| AIR | `MaterialInfo` 加 4 个扩展贴图槽（transmission / thickness / anisotropy / clearcoat）；`gltf_import` 解析 typed API + extension_value JSON 双路径 |
| 数据 | `MaterialData` 加同样的 4 槽；`texture_import::material_data` 从 info 映射 |
| 渲染 | `MaterialUniform` 加 `ext_map_flags: vec4`（432→448B）；group1 binding 14 绑 `t_ext_transmission`；shader 用 `ext_tex_factor(flag, tex, uv)` 乘进 transmission strength |
| GPU | `MaterialCache` 复用 `resolve_pbr_map` + white 兜底，零迁移 |

**腾槽**：wgpu 默认 `max_sampled_textures_per_shader_stage=16`，加 1 个扩展贴图变 17 超限。删除从未采样的死绑定 `group3 binding9 scene_depth_tex`（含 layout / bind group / ShadowBindInputs 字段与所有传参），恰好回到 16。

## 2. 为什么只接了 transmissionTexture

样例库扩展贴图频次：transmissionTexture 27 / thicknessTexture 21 / anisotropyTexture 19 / clearcoatTexture 18。

理论上 4 类都加了解析，但 GPU 侧只接了 transmissionTexture：
- 加 4 个 binding → sampled textures 20 > 16，wgpu 校验失败；
- 加 1 个 + 删死绑定 → 16，可行；
- 提高 device limit 会破坏 `device_descriptor` 的零迁移契约并降低设备兼容性；
- 合并 4 张 planar 反射为 texture_2d_array 可腾 3 槽，但改动面大、风险高，未在本次做。

其余三类（thickness / anisotropy / clearcoat）仍只用 factor 标量；AIR/数据层的槽已备好，后续腾出绑定槽即可接上。

## 3. 验收

- 实证：TransmissionTest 多张材质解析出 transmissionTexture；端到端 glb 场景渲染成功（24003 bytes），无 GPU 校验错误；
- 零迁移：无透射场景逐字节一致；
- 契约 4 条（AIR 解析 2 + GPU 链路/shader 2）、双仓全量 **re 2968 / Particle 301** 全绿。

## 4. 剩余

若要接齐 4 类扩展贴图，需把 4 张 planar 反射纹理合并为 texture_2d_array 腾出 3 个 sampled texture 槽，或提高 device required_limits。这是独立的渲染架构改动。
