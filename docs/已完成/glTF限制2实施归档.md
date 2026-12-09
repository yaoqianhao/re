# glTF 限制 2 实施归档：文本 gltf 无校验回退

> 日期：2026-12-09　｜　对应 `docs/已完成/glTF-Sample-Assets三项限制处理说明.md` 限制 2
> 状态：已实施，双仓全量 re 2964 / Particle 301 全绿。

## 实施内容

1. **放宽回退条件**：`gltf_import.rs` 删除 `is_glb` 判断，只要错误含 `Unsupported extension`，.glb 与文本 .gltf 都回退到 `from_slice_without_validation`。
2. **修复既有贴图路径 bug**：`decode_image` 的 URI 分支原用 `std::fs::read(uri)`（相对 cwd），文本 gltf 的外部贴图在 gltf 所在子目录 → 读不到。改为 `base_dir.join(uri)`，并把 `base_dir` 贯穿 `import_materials` → `register_texture` → `decode_image`。

## 实证

| 模型（文本 gltf） | 导入前 | 导入后 |
|---|---|---|
| ClearCoatCarPaint | ❌ Unsupported extension | ✅ 1 材质 / 1 贴图 / clearcoat=1 |
| SheenChair | ❌ Unsupported extension | ✅ 6 材质 / 7 贴图 / sheen=1 |

## 验收

- 契约新增 `gltf_samples_text_format_import`（文本格式导入 + 贴图存在 + 扩展解析）；
- 契约 4 条、双仓全量 **re 2964 / Particle 301** 全绿；
- 旧资产仍走严格 `Gltf::open`，零迁移。

## 剩余

限制 3（贴图形式的扩展参数）仍未实施，属大工程，见处理说明文档。
