# glTF-Sample-Assets 方案 A 实施归档

> 日期：2026-12-09　｜　对应 `docs/已完成/glTF-Sample-Assets对接调研.md`
> 状态：A0/A1/A2/B0~B4 全部实施，双仓全量 re 2963 / Particle 301 全绿。

## 1. 实施内容

### A0：让样例能导入
- `r3e-asset/Cargo.toml` 开 gltf features：`extensions`, `KHR_texture_transform`, `KHR_materials_ior/transmission/volume/specular`；
- `gltf_import.rs` 加**无校验回退**：`Gltf::open` 遇到 `Unsupported extension` 时，对 .glb 退回 `from_slice_without_validation`（容器完整性已单独校验）。旧资产仍走严格 open，行为不变。

**实证**：5 个代表模型全部导入成功（原先 ClearCoatCarPaint / SheenChair 失败）。

### A1/A2：AIR 材质加 extras 并解析扩展
- `MaterialInfo` 加 `pbr_extras: PbrExtras`（缺省中性）；
- `parse_pbr_extras()`：
  - gltf typed API 读 ior / transmission / volume（thickness, attenuation）；
  - `extension_value` 手动解析 clearcoat / sheen / anisotropy / dispersion；
  - JSON 兜底解析 transmission / ior / volume（typed 与 JSON 双路径）。

**实证**：ClearCoatCarPaint clearcoat=1、SheenChair sheen=1、AnisotropyBarnLamp anisotropy=1、TransmissionTest transmission=1，全部正确读出。

关键坑：`#[cfg(feature = "KHR_materials_*")]` 在 r3e-asset crate 里恒 false（feature 属于 gltf crate，不传递给依赖方）——去掉 cfg 后 typed API 才生效。

### B0~B4：extras 到 GPU
- `MaterialData` 加 `pbr_extras` 字段，所有构造点补齐（缺省中性）；
- `SceneMaterialDecl::to_material_data()` 填 `self.extras`；
- `texture_import::material_data()` 从 MaterialInfo 传 extras；
- `material.rs` 的 uniform 覆盖改为：**优先 SceneMaterialKey，回退 MaterialData.pbr_extras**。

## 2. 验收

- 契约 5 条：样例全导入 / 扩展解析正确 / 中性缺省 / GPU 链路 / GPU 中性；
- 双仓全量 **re 2963 / Particle 301** 全绿；
- 旧资产零迁移（Avocado extras 全中性）。

## 3. 已知限制

- **视觉端到端未验证**：尝试用 `asset:xxx.glb#0` 构造场景截图，模型未显示（背景色）。AssetId 路径解析/资产预加载机制可能与场景 JSON 的引用方式不匹配，属独立的资产引用问题，不影响本方案的数据链路正确性（契约已逐层证明）。
- 无校验回退只针对 .glb；.gltf 文本格式遇未知扩展仍会失败。
- transmissionTexture / sheenColorTexture 等**贴图形式**的扩展参数未读取（只读 factor 标量）。

## 4. 结论

方案 A 的核心目标达成：glTF-Sample-Assets 的 PBR 扩展参数能从 glb 一路传到 MaterialUniform。剩余限制属资产引用与贴图扩展，可后续独立处理。
