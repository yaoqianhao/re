# DiffuseTransmissionPlant 双缺陷归因与修复

日期：2026-12-11
模型：`glTF-Sample-Assets/Models/DiffuseTransmissionPlant`
现象：R1 抓帧里花盆只剩一个"环"，正面像被切掉；土壤与叶片整体飘在花盆左上方。

两个现象是**两个互不相关的缺陷**，各自都有独立的决定性证据。

---

## 一、现象归属先厘清

一开始把两件事都归到"花盆被切开"上，走了不少弯路。实测拆开是：

| 观察 | 真实原因 |
|---|---|
| 土壤/叶片飘在花盆左上方 | 挂到骨架节点时**双变换** |
| 花盆正面一片黑斑、看着像缺口 | glTF UV 被**水平翻转**，图集材质采到别区 |

---

## 二、缺陷 A：无蒙皮挂载的双变换

### 归因链

1. 渲染图里 `dirt`/`leaves` 整体偏向花盆左上方，位移方向与节点 `translation` 一致。
2. 顶点在导入期已烘焙资产世界变换（`gltf_import` 的 `bake_transform`），
   网格节点自己是独立根、TRS 为单位。
3. `attach_unskinned_meshes` 把网格节点挂到对应骨架节点下，并把局部 TRS 归单位 ——
   于是骨架节点那一份 TRS 被再乘一次。
4. 用临时开关跳过挂载做对照：土壤立刻回到盆里。

量化：`leaves` 节点 `translation = [-0.0029, 0.3053, 0.0007]`，
`dirt` 节点 `translation = [-0.1286, 0.3175, -0.1336]`，与画面偏移量吻合。

### 修复

局部 TRS 取「关节世界⁻¹ × 挂载前网格世界」：

```rust
let local = joint_world.inverse() * mesh_world;
let (scale, rotation, position) = local.to_scale_rotation_translation();
```

静止时两者相消（画面与不挂载逐位一致），动画推进时网格仍随关节走。

**必须先 `update_world_transforms()`**：`node.world` 是缓存矩阵，spawn 之后还没算过，
不刷就会拿到陈旧值，补偿退化成单位、双变换照旧。

### 落点

- `crates/r3e-runtime/src/asset_attach.rs`（新建，算挂载计划）
- `crates/r3e-runtime/src/asset_scene.rs`（写回，`&mut Scene` 不外泄）
- 契约：`tests/attach_compensation_contract.rs`（3 条）

拆文件的原因：`asset_scene.rs` 已到 817 行，超 800 行门禁；把 `&mut Scene`
留在原文件也避开了 doc-gate 规则 2。

---

## 三、缺陷 B：glTF UV 被水平翻转

### 归因链（这一步绕了很久）

现象是花盆正面全黑，但**几何、绕序、法线都是对的**：

- 原始 glb：`pot` 3696 三角，绕序与法线同向 3696/3696，法线朝外 3504/3696；
- 导入后：同上，一模一样；
- `doubleSided = false`、材质 `metallicFactor = 0 / roughnessFactor = 0.75`，都正常。

排查被排除的项（每项都有实验）：

| 假设 | 实验 | 结论 |
|---|---|---|
| 正面被剔除 | 关 `cull_mode` + shader 输出 `front_facing` | 盆身**没有**背面像素，全是正面 → 不是剔除 |
| AO 错 | `img6.jpg` 全涂白 | 黑斑不变 → 不是 AO |
| 法线错 | `img3.jpg` 换成平面法线 | 黑斑不变 → 不是法线 |
| 阴影 | `light.shadow.enabled = false` | 黑斑不变 → 不是阴影 |
| 别的网格穿出 | 只渲染 `pot` 一个网格 | **黑斑依旧** → 是 pot 自己 |
| baseColor 错 | `img2.jpg` 全涂品红 | 盆身品红 + 黑斑 → 黑斑不吃 baseColor |

关键一步是**把贴图当"区域标注图"用**：`img2.jpg` 是图集，上半是土壤颗粒、
下半是陶罐展开。把它涂成"上半纯红 / 下半纯绿"后，盆身显示**绿色** ——
说明 UV 落在下半区，方向本身没错。

再把这批 UV 点画回图集上看（`pot` 的平均采样色是 `(172, 110, 75)`，暗像素 0%），
确认**原始 UV 精确落在陶罐区**。

那渲染为什么黑？——只剩一个变量：**导入器改过 UV**。

`gltf_import.rs` 里有一行 `let uv = [1.0 - uv[0], uv[1]];`（提交 `0c819ad`）。
它把每个资产的 UV 在 atlas 上水平镜像：贴图是整张环绕的独立图时看不出问题，
但图集材质会把网格搬到图集里的另一块区域 —— `pot` 的盆身就搬到了右侧的
黑圆/黑环区，于是"黑斑"。

### 判据：官方参考图

不靠推理，用 Khronos 官方截图对照：

| 模型 | 翻 `u` | 不翻 |
|---|---|---|
| `BoxTextured` | Cesium logo 白点跑到中间、山谷形变山峰形 ✗ | 白点在左上、山谷形 ✓ |
| `DiffuseTransmissionPlant` | 花盆正面黑斑 ✗ | 完整均匀棕陶罐 ✓ |

glTF 的纹理坐标原点（左上、u 向右、v 向下）与引擎一致，导入本不该做任何变换。
`0c819ad` 当时是为了让 `KHRONOS` 字样"看起来正向"，那是一次误判。

### 修复

删掉那一行。FBX 那边原点在左下，`v' = 1 - v` 保留不动。

契约：`tests/gltf_uv_import.rs`（2 条）—— 不对称 UV 必须原样保留；
源码级禁止 `1.0 - uv[0]` 之类的翻转，防止旁路再加一次。

---

## 四、验收

- R1 `DiffuseTransmissionPlant`：花盆完整均匀棕色、土壤在盆口内、叶片从土中长出，
  与官方 `screenshot.jpg` 构图一致。
- `cargo xtask verify` 全绿。

---

## 五、附：这次用到的手法

1. **只渲染单个网格**（临时按名字过滤 spawn）—— 把"是不是别的网格挡住/穿出"一次性排除。
2. **region-labelled 贴图**（把图集涂成红/绿分区）—— 直接读出 UV 落在图集哪一块，
   比逐张贴图替换快得多。
3. **shader 里输出 `front_facing`**——区分"被剔除"与"画出来但是黑的"。
   注意：`cull=Back` 时背面根本不进光栅化，必须先关剔除再染色才有意义。
4. **以官方参考图为判据**，不以"看起来顺眼"为判据 —— 缺陷 B 的根就是当初
   凭"字样看起来正向"下的结论。
