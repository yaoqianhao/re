# glTF-Sample-Assets 方案 A 三项限制：处理方式说明

> 日期：2026-12-09　｜　对应 `docs/已完成/glTF-Sample-Assets方案A实施归档.md` §3
> 性质：说明 + 处理方案（限制 1 已验证解决、限制 2/3 已实施，见 `glTF限制2实施归档.md` / `glTF限制3实施归档.md`）

## 限制 1：视觉端到端未验证（模型不显示）— ✅ 已验证解决

### 验证结果（2026-12-09 补测）

用 CLI `--asset` 导入 + 场景引用路径**字符串完全一致**，端到端渲染成功：
- 截图：两个红色车漆球体（带斑驳质感与高光），bytes 从 8278（纯背景）→ 67602；
- 日志出现 `资产已导入: ... (id a51a2ddf) — 1 个网格 / 3072 三角形`，不再有 `数据不可用`。

准确根因是**两个独立问题叠加**：
1. **资产未预加载**：场景 `assets[]` 段在本实验中未触发加载；CLI `--asset <glb>` 是可靠入口。
2. **AssetId 路径字符串必须逐字一致**：`AssetId::from_path` 的 normalize_path 只做小写/正斜杠/去空白，**不消解 `..`**。场景引用写 `../../glTF-Sample-Assets/...`（id 417073541），CLI 导入写 `glTF-Sample-Assets/...`（id a51a2ddf），两者散列不同 → mesh_data 取不到。

### 根因（初判，不是代码 bug）

之前测试场景只写了节点引用：
```json
"objects": [{ "mesh": "asset:xxx.glb#0" }]
```
但**资产的加载必须在场景顶层 `assets[]` 段显式声明**。代码实证（`r3e-runtime/src/asset_scene.rs:116`）：
```rust
let id = AssetId::from_path(&path_str);
let Some(entry) = library.get(id) else {
    log::warn!("资产缺失：... 其节点不装配 ...");
};
```
只写 `asset:` 引用不会触发导入 → 资产库里没有该 id → 节点不装配 → 画面只有背景色。

### 处理方式（无需改代码，已验证）

方式一（推荐，已验证）：CLI 导入，路径字符串与场景引用逐字一致：
```bash
r3e.exe scene.r3e.json script.rhai --asset glTF-Sample-Assets/Models/ClearCoatCarPaint/glTF-Binary/ClearCoatCarPaint.glb
```
场景内 `"mesh": "asset:glTF-Sample-Assets/.../ClearCoatCarPaint.glb#0"`（同一个字符串）。

方式二：场景 JSON 顶层加 `assets[]` 预加载段（格式同下，但本实验未触发加载，需进一步确认）：
```json
{
  "assets": [
    { "path": "../glTF-Sample-Assets/Models/ClearCoatCarPaint/glTF-Binary/ClearCoatCarPaint.glb",
      "spawn": false,
      "position": [0,0,0], "rotation": [0,0,0], "scale": [1,1,1] }
  ],
  "objects": [
    { "mesh": "asset:../glTF-Sample-Assets/.../ClearCoatCarPaint.glb#0", ... }
  ]
}
```
两个关键点：
1. `assets[].path` 与 `asset:` 引用里的路径字符串必须能归一化到同一个 `AssetId`（`normalize_path`：小写 + 正斜杠 + 去首尾空白）；
2. 路径基准是**项目根目录**（运行时 cwd），不是场景文件所在目录——之前用 `assets/verify/gltf/` 相对场景目录的写法也不对。

`spawn: false` 表示只加载资产不自动放置，由 objects 段自己控制位置。

### 验证步骤

1. 按上面格式写场景；
2. 运行，日志里不应出现 `资产缺失` 警告；
3. 截图应能看到球体与车漆高光；
4. 用 clearcoat 开/关两版截图对比（`extras.clearcoat = 0/1`），高光叶应有差异。

## 限制 2：无校验回退只针对 .glb — ✅ 已实施

### 根因

`gltf_import.rs` 的回退条件写死了 `is_glb`：
```rust
if !is_glb || !unsupported { return Err(...); }
```
原因是当时担心 `.gltf` 文本格式的外部 `.bin` 依赖 gltf crate 的 blob。

### 实证：这个担心不成立

gltf 1.4.1 `from_slice_without_validation` 对文本 gltf 走 else 分支，`blob=None`；而当前导入器加载外部 buffer 用的是自己的 `base_dir.join(uri)`（`gltf_import.rs:229`），**不依赖 gltf crate 的 blob**：
```rust
gltf::buffer::Source::Uri(uri) => {
    let file = base_dir.join(uri);
    std::fs::read(&file) ...
}
```
图片同理（`gltf::image::Source::Uri` 自己读文件）。所以文本 gltf 回退到无校验解析完全可行。

### 处理方式（小改动，已实施）

实测中发现并修复了一个既有 bug：`decode_image` 的 URI 分支用 `std::fs::read(uri)`
（相对 cwd），文本 gltf 的外部贴图在 gltf 所在子目录 → 读不到。已改为
`base_dir.join(uri)`，并给 `import_materials` / `register_texture` / `decode_image`
贯穿 `base_dir` 参数。

1. 放宽回退条件：删掉 `!is_glb ||` 判断，只要 `unsupported` 就回退；
2. 回退分支统一用 `std::fs::read(path)` + `from_slice_without_validation(&bytes)`（对 glb 和 gltf 都适用）；
3. 文本 gltf 的 `check_glb_integrity` 前置校验本就只在 glb 上跑，无需改；
4. 加契约：取 `ClearCoatCarPaint/glTF/ClearCoatCarPaint.gltf` 导入，断言成功且 clearcoat=1（该模型 gltf 版同样带 `KHR_materials_clearcoat`）；
5. 全量测试 + 旧资产零迁移。

**规模**：小（约 10 行代码 + 1 条契约）。**验收**：ClearCoatCarPaint / SheenChair 文本 gltf 均导入成功，
贴图分别 1 / 7 张，clearcoat=1 / sheen=1；契约 4 条、双仓全量 re 2964 / Particle 301 全绿。

## 限制 3：贴图形式的扩展参数未读取

### 现状

当前只解析 factor 标量（`clearcoatFactor`、`transmissionFactor` 等）。Khronos 样例里大量参数走贴图：
- `KHR_materials_transmission` → `transmissionTexture`
- `KHR_materials_clearcoat` → `clearcoatTexture` / `clearcoatRoughnessTexture` / `clearcoatNormalTexture`
- `KHR_materials_sheen` → `sheenColorTexture` / `sheenRoughnessTexture`
- `KHR_materials_anisotropy` → `anisotropyTexture`

链路缺口（三处都要补）：
| 层 | 现状 |
|---|---|
| AIR `MaterialInfo` | 只有 4 个基础槽（baseColor/normal/roughness/occlusion），无扩展贴图槽 |
| `MaterialData` | 同上，shader 侧 `MaterialUniform` 只有现有贴图位 |
| `shader.wgsl` | 没有 `t_clearcoat` / `t_transmission` 等绑定，采样时只乘 factor |

### 处理方式（中大规模，建议分期）

**第一步：AIR 层加槽**
- `MaterialInfo` 加 `extra_textures: HashMap<String, u32>`（键用扩展贴图名，值指向 `AssetEntry::textures` 下标）；
- `gltf_import.rs` 在 `parse_pbr_extras` 时同时登记各扩展贴图（复用现有 `register_texture` 去重逻辑）。

**第二步：数据层贯通**
- `MaterialData` 加同样的 `extra_textures`；
- `texture_import::material_data` 传递；
- `SceneMaterialDecl::to_material_data` 保持中性（场景 JSON 暂无扩展贴图字段，可选后续加）。

**第三步：渲染层绑定**
- `MaterialUniform` 加扩展贴图的 handle/flags（注意 uniform 尺寸变化 → 更新字节断言）；
- `renderer/material.rs` 建 bind group 时绑定新纹理；
- 贴图槽复用现有 5 槽还是新增，取决于是否愿意改 `MaterialUniform` 布局——**推荐新增独立槽位**，避免动现有槽的语义。

**第四步：shader 采样**
- 扩展贴图各占一个 `t_*` 绑定（注意 `pbr_maps_contract` 会扫所有 `t_` 前缀纹理，新名字别用 `t_` 或同步更新契约）；
- factor × texture 采样值作为最终参数。

**规模**：大（跨 4 层、新增 uniform 字段与 shader 绑定）。

**替代方案（轻量）**：只支持 factor，贴图参数由工具离线 bake 成 factor 或写进场景 JSON 的 `extras`。适合只想跑通视觉验收、不想扩渲染管线的场景。

## 4. 优先级建议

| 限制 | 规模 | 建议 |
|---|---|---|
| 1 视觉未验证 | 零代码（改场景 JSON） | **立即做**，验证方案 A 真的端到端可用 |
| 2 .gltf 回退 | 小 | 顺手做，加 1 条契约 |
| 3 贴图参数 | 大 | 独立立项；先确认是否真的需要（多数验收场景 factor 够用） |
