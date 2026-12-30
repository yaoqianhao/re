# 可选扩展包：动态头发 / 裙摆

基座仍是 **91 骨 + 93 morph**，扩展包不改变基座 `skin.joints`。

| 包 | 文件 | 骨数 | 挂点 | 说明 |
| --- | --- | ---: | --- | --- |
| 经典 A 长发 | `tifa_hair_loose_a_ext.glb` | 63 | `head` | 原版发骨 + 原版蒙皮 |
| 经典短裙 | `tifa_skirt_ext.glb` | 31 | `pelvis` | 27 根裙骨 + `pelvis`，裙网格已按裙骨重刷权重 |

每个 GLB 旁边有同名 `.json`：`nh-extension/1`，写明 `kind`、`base_parent`、`root_bone`、对齐参数与弹簧建议。

## 接入方式

1. 先加载 91 骨基座（`female_base_tifa_master.glb`）。
2. 加载扩展 GLB，得到独立 skeleton + skinned mesh。
3. 把扩展的 `root_bone` 挂到基座对应骨：
   - 头发：`unusedC_HairBase_a` → `head`
   - 裙：`pelvis` → 基座 `pelvis`
4. 对扩展网格应用对齐：
   - `scale = 1.02644`
   - `translate = (0, -0.0221, -0.0145)`
5. 如启用裙扩展，隐藏基座里同款经典短裙，避免双层。
6. 弹簧：按 parent/child 链生成，建议 stiffness 0.2–0.5、drag 0.2–0.4、gravity 0.1–0.3；头发链根为 `unusedC_HairBase_a`，裙根为 `pelvis`。

## 边界

- 扩展包是**可选**的；不加载时仍是当前 91 骨刚性头发/裙子。
- 工作台 GUI 已接入「基座」页的扩展开关：首次开启时载入，预览跟随 `head` / `pelvis`；
  真正的弹簧二次运动仍由运行时/引擎侧驱动。
- 扩展包坐标来自 .blend 原始坐标系，必须按上面的 scale/translate 对齐。
