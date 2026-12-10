# RiggedFigure / CesiumMan 加载错误调查报告

> 日期：2026-12-10　｜　触发：用户报告这两个模型"加载错误"
> 结论：两个模型各有 4 个格式变体，其中 **glTF / glTF-Binary 正常**，**glTF-Draco 失败**（D3），**glTF-Embedded 曾失败但已修复**。
> 状态更新（2026-12-10）：Embedded 的 base64 data URI 解码已实现（gltf_data_uri.rs），32 个资产全部解锁；Draco 仍为阶段 D3 未实施。

---

## 1. 逐格式实测结果

| 模型/格式 | 结果 | 详情 |
|---|---|---|
| RiggedFigure/glTF | ✅ | 1 网格 / 370 顶点 / 256 三角 |
| RiggedFigure/glTF-Binary | ✅ | 同上 |
| RiggedFigure/glTF-Draco | ❌ | `KHR_draco_mesh_compression: Unsupported extension`，accessors[77..81] 缺 bufferView |
| RiggedFigure/glTF-Embedded | ❌ | 网格 `Proxy` 没有可用的顶点或索引 |
| CesiumMan/glTF | ✅ | 1 网格 / 3273 顶点 / 4672 三角 |
| CesiumMan/glTF-Binary | ✅ | 同上 |
| CesiumMan/glTF-Draco | ❌ | 同上，accessors[77..82] 缺 bufferView |
| CesiumMan/glTF-Embedded | ❌ | 网格 `Cesium_Man` 没有可用的顶点或索引 |

**注意**：用户看到的"运行结果"（R1 截图/GIF）用的是 **glTF 变体**（`_manifest.json` 的 asset 字段），它是正常的。加载错误只在回归覆盖所有格式变体时才暴露——这正是需求 1（每格式都测）要解决的。

---

## 2. 根因分析

### 2.1 glTF-Embedded（可修 bug）

`glTF-Embedded` 变体把二进制缓冲以内联 data URI 存放：

```json
"buffers": [{ "uri": "data:application/octet-stream;base64,5f5/PwAAAAD/..." }]
```

导入器 `gltf_import.rs` L228–240 读取 buffer 时：

```rust
gltf::buffer::Source::Uri(uri) if uri.starts_with("data:") => {
    log::warn!("glTF: base64 data URI 缓冲区不支持，按空缓冲处理");
    Vec::new()   // ← 直接给空缓冲
}
```

→ buffers 为空 → 顶点/索引读不到 → L693 报"网格没有可用的顶点或索引"。

**这是明确的未实现分支**，不是格式限制。修复：解析 `data:<mime>;base64,<payload>`，base64 解码后填入 buffers。注意与贴图的 data URI 处理区分——贴图在 `gltf_material.rs` L266 也是明确不支持，但那是**图片** URI，两者独立。

**影响范围**：`glTF-Sample-Assets/Models/` 下 **32 个模型**有 `glTF-Embedded` 变体且使用 data URI buffer（AnimatedTriangle / Box / BrainStem / CesiumMan / DamagedHelmet 等）。修一处解锁 32 个资产。

### 2.2 glTF-Draco（阶段 D3，未实施）

Draco 变体声明 `extensionsRequired: ["KHR_draco_mesh_compression"]`，压缩网格数据放在扩展里，标准 accessor 的 bufferView 缺失。当前严格校验失败后走 `load_after_strict_failure` 回退，但回退仍无法解码 Draco 数据 → 网格为空。

这与之前诊断的阶段 D 剩余项一致（D1 量化、D2 WebP 已做，D3 Draco / D4 KTX2 未做）。属于**引入 draco 解码库的较大工程**，不是本轮"修 bug"范畴。

---

## 3. 与需求 1 的关联

需求 1 要求"每个模型建文件夹、每个格式变体都截图/GIF 记录"——当前 R1 工具 `_manifest.json` 的 asset 字段**只指向一个变体**（优先 glTF-Binary），所以：

- 现有 R1 报告 153/153 成功，但**只覆盖了每模型的一个格式**；
- 用户看到的 RiggedFigure 是 glTF 变体（正常），而 Draco/Embedded 的失败被掩盖；
- 需求 1 落地后，这 8 个变体会暴露为 4 成功 + 4 失败，与本次实测一致。

---

## 4. 建议处置

| 项 | 建议 | 理由 |
|---|---|---|
| glTF-Embedded | **已修**（2026-12-10） | gltf_data_uri.rs 手写 base64 解码，零依赖；32 个资产全部解锁，R1 成功率 81.4%→90.7% |
| glTF-Draco | **暂缓**，登记为阶段 D3 | 需引入 draco 解码库，体积/依赖大，与之前 D 阶段"按需求取舍"的口径一致 |
| 需求 1 格式变体回归 | **实施** | 让成功率反映真实覆盖，避免失败被单变体掩盖 |

---

## 5. 关键代码位置速查

| 内容 | 位置 |
|---|---|
| data URI buffer 被当空缓冲 | `crates/r3e-asset/src/gltf_import.rs` L228–240 |
| "没有可用的顶点或索引"报错 | `crates/r3e-asset/src/gltf_import.rs` L693 |
| data URI 贴图（独立分支，本次不动） | `crates/r3e-asset/src/gltf_material.rs` L266 |
| Draco 严格校验失败回退 | `crates/r3e-asset/src/gltf_strict_repair.rs` |
| R1 单变体 asset 选择 | `crates/r3e-asset/examples/r1_capture.rs`（asset 遍历） |
| 实测 8 变体的命令 | `r3e --dump-asset <各变体路径>` |
