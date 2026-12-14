# C-8 方案：相机动画（`KHR_animation_pointer` → `/cameras/N/…`）（2026-12-14）

> 来源：`glTF剩余未接入项.md` §4 C-8——「KHR_animation_pointer 的相机侧通道未接
> （材质侧、节点可见性侧都已接）」。样本 0 命中，验收走自建夹具。

## 0. 一句话

`KHR_animation_pointer` 可以指向 `cameras[]` 定义表里的投影参数（`yfov` / `znear` /
`zfar` / `aspectRatio` / `xmag` / `ymag`）。本批把这条通道接通，与灯强度动画
（`gltf_intensity_anim.rs`）**完全同构**：轨道挂在**相机定义下标**上（不是节点下标），
运行时展开成「所有引用该定义的已接管相机」。

## 1. 现状盘点（HEAD = `7951cc9c`）

| 层 | 现状 | 位置 |
|---|---|---|
| 相机导入 | ✅ `cameras[]` 按节点展开成 `CameraAsset`（含投影参数） | `r3e-asset/src/gltf_cameras.rs` |
| 相机登记 | ✅ `Scene::asset_cameras: Vec<SceneCamera>`，`apply_asset_camera` 显式接管 | `r3e-core/src/scene/camera_assets.rs` |
| pointer 通道 | ✅ 四条已接：材质颜色 / UV / 可见性 / 灯强度；**相机侧 0 条** | `gltf_color_anim` / `gltf_uv_anim` / `gltf_visibility_anim` / `gltf_intensity_anim` |
| 每帧推进 | ✅ `Scene::advance_pointer_anims`（anim.rs）里四条轨道依次采样写回 | `r3e-core/src/scene/anim.rs` |
| 位置/朝向动画 | ✅ 节点 TRS 动画已覆盖（相机挂在节点上，节点动了相机跟着动） | `gltf_anim.rs` |

**样本影响面**：345 变体 `/cameras/` pointer 0 命中。R1 零迁移由构造保证
（无轨道时 `camera_anims` 为空，推进循环早退）。

## 2. 设计

### 2.1 数据层（r3e-core）：`CameraTrack` + `CameraAnimInstance`

```rust
/// 相机投影参数关键帧（C-8）。值域按属性分：yfov 角度制、znear/zfar 距离、
/// xmag/ymag 半尺寸、aspect 比例——全部标量，一时刻一值。
pub struct CameraKey { pub time: f32, pub value: f32 }

/// 一条相机投影动画轨道。
pub struct CameraTrack {
    /// 被驱动的相机在 `cameras[]` 定义表里的下标（不是节点下标）。
    pub camera_index: u32,
    /// 被驱动的属性（`yfov` / `znear` / `zfar` / `aspect` / `xmag` / `ymag`）。
    pub prop: CameraProp,
    pub step: bool,
    pub keys: Vec<CameraKey>,
}
pub enum CameraProp { YFov, ZNear, ZFar, Aspect, XMag, YMag }
```

实例（场景级）：

```rust
pub struct CameraAnimInstance {
    pub name: String,
    pub track: Arc<CameraTrack>,
    /// 被驱动的**已接管**相机名（`asset_cameras` 的 name 字段）。
    /// 相机不接管不动画——与「登记不启用」口径一致。
    pub camera_names: Vec<String>,
    pub time: f32, pub speed: f32, pub looping: bool, pub playing: bool,
}
```

### 2.2 导入层（r3e-asset）：`gltf_camera_anim.rs`

- `camera_of_pointer("/cameras/N/<prop>")` → `(N, CameraProp)`；
- 只认六种属性后缀；`/nodes/…`、`/materials/…`、`/extensions/…` 一律 `None`；
- `AssetEntry.camera_animations: Vec<CameraTrack>` 新字段（其余 10 处构造点补空 vec）；
- 采样器处理与 `gltf_intensity_anim` 逐字同构：STEP 保语义、CUBICSPLINE 加密（Hermite
  区间内插，端点保持）、单关键帧跳过。

### 2.3 运行时（r3e-runtime）：`asset_camera_anim.rs`

- `register_camera_anims`：灯强度同构——先拼 key（`{路径}@{tag}#{相机名}`），
  只登记真的落进场景的相机；找不到落点记 dangling warning；
- 相机 key 与灯 key 不同：`SceneCamera.name` 在 `register_asset_camera` 时已带
  `{stem}/{相机名}` 前缀（重名加 `#N`），所以直接按 `entry.cameras[i].name` 对位展开，
  不需要灯那种「定义 → 引用节点」的二次寻址——**一个定义多个节点引用**在相机导入层
  已经按节点展开成多个 `CameraAsset`（各自带 `node_index`）。

### 2.4 每帧推进（r3e-core `scene/anim.rs`）

`advance_pointer_anims` 末尾（可见性之后）加相机段：采样 → 按 `camera_names` 找
`asset_cameras` 条目 → 写投影参数。**只写已接管相机**：`asset_cameras` 是清单，
真正渲染的是 `scene.camera`；动画写清单条目，`apply_asset_camera` 每帧后不重放——

**修正**：`apply_asset_camera` 是一次性拷贝。动画若只写 `asset_cameras` 清单，
`scene.camera` 不会动。两个方案：

- **方案 A（采用）**：动画直接写 `scene.camera` 的对应字段——但前提是这台相机
  「正在被动画驱动」。装配期登记实例时记下「该资产相机是否已被 apply」不可靠
  （apply 发生在装配后任意时刻）。
- **方案 B**：推进循环里同时写 `asset_cameras` 清单条目 **和** `scene.camera`
  （当 `scene.camera` 是从该资产相机接管而来时）。

**采用方案 B 的简化版**：实例登记时记 `applied: bool`（装配期恒 false），
推进循环采样后：先写清单条目（清单是「这份动画在驱动哪台相机」的真源），
再查 `scene.camera` 是否与该清单条目的**接管时刻快照**一致——太复杂。

**最终采用**：实例直接持有 `camera_names`（清单名），推进循环：
1. 采样得标量值；
2. 按 prop 写 `asset_cameras` 里对应条目的对应字段（yfov→fov_deg、znear→znear、
   zfar→zfar、aspect→aspect、xmag/ymag→orthographic）；
3. **若 `scene.camera` 当前正由这台清单相机接管**（判定：`apply_asset_camera` 时在
   `Scene` 上记 `applied_asset_camera: Option<String>`——新字段，`None` = 用户手动
   设过相机或从未接管），同步写 `scene.camera` 对应字段。

### 2.5 能力面（脚本）

`Scene::apply_asset_camera` 记录 `applied_asset_camera: Option<String>`；
脚本侧不新增函数——相机动画是资产自描述行为（与节点动画一致，场景 JSON 的
`anim` 声明驱动播放），不需要脚本 API。C-8 命令表 **+0**。

## 3. 判据（验收面）

| # | 判据 | 落点 | 测试名 |
|---|---|---|---|
| 1 | pointer 解析：`/cameras/0/yfov` → (0, YFov)；六属性全认；`/nodes/0/translation`、`/cameras/0/color`（不存在属性）→ None | `r3e-asset/src/gltf_camera_anim.rs` | `camera_pointer_parses_all_six_props` |
| 2 | 导入：一相机一定义 + pointer 通道 → `camera_animations` 1 条，camera_index/prop/step/keys 全对 | `r3e-asset/tests/gltf_camera_anim.rs` | `linear_camera_track_lands_on_definition` |
| 3 | 同族不串：`/cameras/0/znear` 通道不落 YFov 轨道；多属性多轨道各归各 | `r3e-asset/tests/gltf_camera_anim.rs` | `sibling_props_do_not_cross` |
| 4 | CUBICSPLINE 加密保端点：9 帧、首末 = 顶点值、单调 | `r3e-asset/tests/gltf_camera_anim.rs` | `cubic_is_densified_keeping_vertices` |
| 5 | 零迁移：无 pointer 相机通道的资产 `camera_animations` 为空；推进循环对空表早退 | `r3e-runtime` 测试 | `old_assets_have_no_camera_anims` |
| 6 | 运行时注册：接管 + 轨道 → 实例 1 条，camera_names 指向清单名；未接管（无相机）→ dangling 不建实例 | `r3e-runtime` 测试 | `camera_anim_registers_only_applied_cameras` |
| 7 | 推进：yfov 轨道推进后 `scene.camera.fov_deg` 跟着变（已接管）；清单条目同步更新 | `r3e-core` 测试 | `camera_anim_drives_applied_camera_fov` |
| 8 | xmag/ymag 轨道推进后 `scene.camera.projection` 的 Orthographic 半尺寸跟着变 | `r3e-core` 测试 | `camera_anim_drives_orthographic_mags` |
| 9 | 未接管相机：清单条目更新、`scene.camera` 不动 | `r3e-core` 测试 | `camera_anim_leaves_unapplied_camera_alone` |
| 10 | `applied_asset_camera` 记账：apply 时记名；从未 apply 时为 None | `r3e-core` 测试 | `applied_camera_bookkeeping` |

## 4. 明确不做

1. **相机位置 / 朝向动画**（`/nodes/N/translation` 驱动相机节点）：节点 TRS 动画已覆盖，
   不重复接。
2. **正交 ↔ 透视切换动画**：pointer 没有这种语义（属性级动画只动标量）。
3. **脚本 API**：+0，见 §2.5。
4. **编辑器面板**：与 D-1b 同口径，后续再说。

## 5. 机械口径

- `AssetEntry` 字段 +1（`camera_animations`），10 处构造点补空 vec；
- `Scene` 字段 +2（`camera_anims: Vec<CameraAnimInstance>`、
  `applied_asset_camera: Option<String>`），不进场景文件 / state_hash（与
  `asset_cameras` 同性质）；state_hash 测试若受影响按既有口径更新；
- 命令表 +0；schema 不动（`AssetEntry` 不进场景 JSON schema）；
- 门禁全套 + `cargo test --workspace`；R1 构造性零迁移，不跑像素轮。

## 6. 收口记录（待填）
