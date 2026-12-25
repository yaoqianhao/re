# 移动端适配与 APK 打包方案

> 目标：同一份引擎代码，桌面（Windows/Linux/macOS）与 Android 共用；手机端**触屏可玩**，并能直接产出可安装的 APK。
> 本文只给方案与改造清单，不含实现代码。与既有 `M2_PLAN` 的关系：**不占用 M2 的 commands / rpc 预算**（移动端不新增 RPC 命令），只新增一个 target 与一层平台适配。

## 0. 结论先行

| 问题 | 结论 |
|---|---|
| 能不能复用现有渲染？ | 能。wgpu 30 在 Android 走 Vulkan（主）/ GLES 3.1（兜底），`gfx::open()` 拿 `Arc<Window>` 建 surface 的路径不用改 |
| 最大工程量在哪？ | **资源路径**（APK 内 `assets/` 不能直接 `std::fs`）与**触屏输入**，不是渲染 |
| 触屏怎么做？ | 不改脚本 API：把触摸映射成既有的 `mouse_dx/dy` + 按键 + 新增「移动轴」，相机/移动逻辑与桌面共用 |
| APK 怎么打？ | `cargo-ndk` 出 `.so` → 极简 Gradle 壳（`NativeActivity`）→ APK；不引入 Java 业务代码 |
| 要不要带启动器/编辑器？ | 不带。`r3e-launcher`、`r3e-editor*`、egui 全部不进 Android 目标（包体 + 无鼠标键盘） |
| 什么时候算「适配完成」？ | 见 §8 验收：真机 3 个场景（静态/第三人称/粒子）稳定 30fps+，触屏可完成「移动 + 转视角 + 交互」 |
| 能不能直接上 TapTap？ | **不能**。本文只解决「装得上」；发行还差 Java 层、账号体系、隐私合规与资质，且会推翻本文 §3.3 的 `hasCode=false`——见 `TapTap发行接入方案.md` |

## 1. 现状盘点（已核实）

| 关注点 | 现状 | 位置 |
|---|---|---|
| winit 版本 | 0.30（mobile 生命周期齐全：`resumed` / `suspended`） | `Cargo.toml:61` |
| wgpu 版本 | 30.0，`InstanceDescriptor::new_without_display_handle()` + `create_surface(Arc<Window>)` | `r3e-render/src/gfx/backend.rs:144-151` |
| 平台枚举 | 已有 `GfxPlatform::Android`，偏好 `GfxApi::Wgpu` | `r3e-render/src/gfx/api.rs:63-84,116-120` |
| 窗口创建 | `resumed()` → `event_loop.create_window(...)`；**`suspended()` 未实现** | `r3e-runtime/src/app_eventloop.rs:6-25` |
| 输入快照 | `InputState` 有鼠标/键盘/手柄，**无触摸字段** | `r3e-core/src/input.rs:660-700` |
| 相机 | `handle_cursor_moved()` 用 `mouse_dx/dy` + 左/右键驱动 orbit / pan | `r3e-runtime/src/app_input.rs:211-262` |
| 资源根 | `find_project_root()` 依赖 cwd / exe 路径 → Android 上必然失效 | `r3e-runtime/src/cli.rs:22-46` |
| 音频 | rodio 0.23（cpal）；Android 需要 oboe 后端 | `r3e-audio/Cargo.toml:14` |
| 入口 | `r3e-app` 是唯一 bin，直接 `r3e_runtime::run(parsed, editor)` | `r3e-app/src/main.rs:10-36` |
| 既有共识 | 文档明确「适配手机」当前仅指 UI 尺寸，不含触摸/生命周期/打包 | `docs/未完成/启动器与资产预览方案.md:421-424` |

## 2. 总体架构：一层平台壳，三条适配线

```
r3e-app (bin, 桌面)                     r3e-app (cdylib, Android)
   parse(argv) → run()                     android_main(app) → mobile::bootstrap()
        │                                        │
        └──────────────┬─────────────────────────┘
                       ▼
              r3e-runtime::run()          ← 主循环、时间步（与平台无关）
                       │
        ┌──────────────┼──────────────────┬─────────────────┐
        ▼              ▼                  ▼                 ▼
  app_eventloop   app_input/app_touch   app_init        app_frame
  (winit 生命周期) (指针抽象)          (资源根)        (渲染+物理)
                       │                  │
                       ▼                  ▼
              r3e-core::InputState    r3e-asset / 纹理加载
```

三条适配线互相独立，可以分批落地：

1. **平台线**：`suspended` / surface 重建 / 日志 / 音频降级。
2. **输入线**：触摸 → 统一指针抽象（含虚拟摇杆）。
3. **打包线**：资源进 APK + 解压 + Gradle 壳 + ABI。

## 3. 平台线：winit 0.30 的 Android 生命周期

### 3.1 入口改造

`r3e-app` 同时产出 bin 与 cdylib：

```toml
# crates/r3e-app/Cargo.toml
[lib]
name = "r3e_app"
crate-type = ["rlib", "cdylib"]   # cdylib 供 APK 的 NativeActivity 加载
```

```rust
// crates/r3e-app/src/lib.rs（新增）
#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    // 1) 日志接 android_logger（release）或 env_logger（debug）
    // 2) Parsed 不再来自 argv，而是来自 mobile::config()（见 §4.2）
    // 3) EventLoop::builder().with_android_app(app).build() → run_app
}
```

> 桌面 bin 保持原样：`main()` 仍走 `parse(argv)`。两边最后都调用同一个 `r3e_runtime::run_app`，**不在 runtime 里写 `#[cfg(target_os)]` 的分叉逻辑**（唯一例外见 3.2）。

### 3.2 surface 生命周期（必须做，否则切后台回来黑屏/崩溃）

Android 在切后台时会销毁 surface，winit 会发 `suspended`。改造点集中在 `app_eventloop.rs`：

| 回调 | 现在 | 需要变成 |
|---|---|---|
| `resumed` | 建窗口 + `Renderer::new` | 同左；但先判断 `self.window.is_none()`（已具备） |
| `suspended` | **未实现** | `self.window = None; self.renderer = None;`（顺序：先 drop renderer 再 drop window，避免 surface 悬空） |
| `WindowEvent::Destroyed` | 未处理 | 同上，幂等 |
| `Resized` | `renderer.resize()` | 已有，旋转/分屏直接可用 |

`Renderer` 内部持有的 `Surface` 随 renderer drop 一起释放；`GfxContext` 的设备/队列也一并重建（Android 上重建代价约几十毫秒，可以接受；P2 再考虑只重建 surface）。

### 3.3 后端与呈现

- `descriptor.backends`：Android 上显式 `VULKAN | GL`（`R3E_WGPU_BACKENDS` 环境变量在手机上不可用，改为 `mobile.toml` 的 `gfx.backends`）。
- `PresentMode`：Android 统一 `Fifo`（`Mailbox` 在部分 Mali 上会掉帧/花屏）。
- `SurfaceConfiguration` 的 `alpha_mode` → `Opaque`；`desired_maximum_frame_latency = 2`（省电，降低输入延迟的权衡）。

### 3.4 日志与音频

- 日志：debug 用 `env_logger`（adb 能看到 stderr），release 换 `android_logger`，tag 固定 `r3e`（`adb logcat -s r3e`）。
- 音频：`r3e-audio` 在 `cfg(target_os="android")` 下打开 cpal 的 oboe 后端；**设备打开失败一律降级到现有的 `Audio::silent`**，不阻塞启动（手机上静音比闪退好）。

## 4. 资源线：APK 内资源怎么办

### 4.1 三条路线的取舍

| 方案 | 做法 | 优点 | 代价 | 建议 |
|---|---|---|---|---|
| **A. 首启动解压** | `assets/**` 打进 APK，首启用 `AssetManager` 拷到 `filesDir/r3e/assets`，之后 `find_project_root()` 返回该目录 | 全部现有 `std::fs` 代码零改动 | 首启多 1~3 秒；占双份空间 | **P0 采用** |
| B. VFS 抽象 | 给 `r3e-asset`/纹理加载加 `AssetSource::{Fs, Apk}` | 省空间、启动快 | 改动面覆盖所有读取点；`AssetManager` 只支持顺序读，`glb`/图片解码需缓冲 | P2 评估 |
| C. 混合 | 场景/脚本/RON 走 VFS，模型贴图解压到缓存 | 折中 | 两套路径，测试面翻倍 | 不建议 |

### 4.2 配置来源：`mobile.toml`

Android 没有 argv，用一个打包进 APK 的配置文件代替命令行（**只读**，不接受用户输入，无需解析容错）：

```toml
# android/app/src/main/assets/mobile.toml
[project]
scene  = "assets/scene.json"
script = "scripts/main.rhai"

[gfx]
backends   = "vulkan,gl"
msaa       = 1          # 手机默认关
render_scale = 0.75     # 分辨率缩放，帧率不够时先降这个
shadows    = "low"

[audio]
enabled = true

[touch]
look_sensitivity = 1.0
invert_y = false
stick      = { x = 0.16, y = 0.78, radius = 0.12 }   # 归一化坐标
buttons    = [ { id = "jump", x = 0.86, y = 0.80, r = 0.07 } ]
```

`mobile::bootstrap()` 把它解析成与桌面**同一个** `Parsed` 结构，`run_app` 完全不知道自己在手机上。

### 4.3 首启动解压要注意的三件事

1. **幂等 + 版本戳**：写 `filesDir/r3e/.asset_version`（APK 的 `versionCode` + 资产哈希）。版本变了才重新解压，避免每次启动都拷几百 MB。
2. **可用空间预检**：解压前算 `assets/` 总大小，不足则明确报错（`ENGINE_ERROR` 口径），不要写到一半失败留下半个资产目录。
3. **不覆盖用户数据**：`filesDir/r3e/assets`（只读资产）与 `filesDir/r3e/user`（存档/截图）分开；解压只动前者。

## 5. 输入线：触屏怎么映射到现有相机/移动

### 5.1 设计原则

**不改脚本 API**：脚本里 `input.mouse_dx` / `key_down("KeyW")` 继续可用。触摸在 app 层被「翻译」成同样的量，因此游戏逻辑、脚本、RPC 回放全部不受影响。

### 5.2 `InputState` 的最小扩展

```rust
// r3e-core/src/input.rs（新增字段，全部带默认值，不破坏既有构造）
pub struct InputState {
    // ... 既有字段不动 ...
    /// 移动轴：桌面由 WASD 合成，触屏由虚拟摇杆写入；脚本用 `input.move_axis` 读。
    pub move_axis: (f32, f32),
    /// 触摸点数（0 = 纯鼠标/手柄，>0 时 UI 应放大按钮热区）。
    pub touch_count: u8,
}
```

`mouse_dx/dy` 仍由 `handle_cursor_moved` 写入；触摸路径写**同一个** `mouse_dx/dy`，只是数据源换成 `TouchRouter`。这样 `app_input.rs:211-262` 的相机代码一行不用改。

### 5.3 手势状态机（新文件 `r3e-runtime/src/app_touch.rs`）

| 手势 | 判定 | 产生的事件 | 等价桌面操作 |
|---|---|---|---|
| 单指拖 | 1 指按下并移动 > 8dp | `mouse_dx/dy` | 左键拖 = orbit |
| 单指轻点 | < 200ms 且位移 < 8dp | 拾取射线 | 左键点击 |
| 双指平移 | 2 指同向移动 | `mouse_dx/dy` + 平移标志 | 右键拖 = pan |
| 双指捏合 | 2 指间距变化 | `camera_zoom(delta)` | 滚轮 |
| 摇杆 | 左半屏按下 | `move_axis` + 注入 `KeyW/A/S/D` | WASD |
| 按钮 | 命中按钮矩形 | 一次性按键边沿 | Space / E / Esc |

关键细节：
- **坐标系**：winit `Touch::location` 是**物理像素**，先除 `scale_factor` 再和 `screen_size()`（逻辑像素）比较，否则 UI 命中会整体偏移。
- **UI 优先**：复用 `cursor_over_ui()`；手指按在摇杆/按钮上时，不产生相机位移（与鼠标的「UI 不转视角」同一条规则）。
- **多指归属**：按 `Touch::id` 绑定「手指 → 角色（视角/摇杆/按钮）」，中途换指不抢控制权。
- **不画 egui**：摇杆/按钮用引擎自带 2D 通道（sprite + text）绘制，包体小、手势可控；egui 的 winit 集成在移动端没有多点触控支持，不引入。

### 5.4 相机接口抽一层

`app_input.rs` 里把「dx/dy → orbit/pan」抽成 `EngineApp::apply_look(dx, dy)` 与 `apply_pan(dx, dy)`，鼠标路径与触摸路径都调它。好处：灵敏度、UI 拦截规则、Y 轴反转只有一处实现。捏合缩放同理抽 `apply_zoom(delta)`（内部改 `cam.position` 与 target 的距离，不引入新相机类型）。

## 6. 打包线：从 `cargo build` 到 APK

### 6.1 工具链

| 组件 | 版本 | 说明 |
|---|---|---|
| NDK | r27（LTS） | `cc`/`ufbx`/`oboe` 都用它编 |
| SDK | 35 | `minSdk 26`（Vulkan 1.0 / GLES 3.1 覆盖主流机） |
| Rust target | `aarch64-linux-android` | 主 ABI；`armv7-linux-androideabi` 可选 |
| cargo-ndk | 3.x | 负责 `CC_*`/`AR`/linker 环境 |
| Gradle | 8.x（AGP 8.x） | 只做「打包壳」，无 Java 业务代码 |

### 6.2 目录与命令

```
android/
  settings.gradle.kts
  app/
    build.gradle.kts
    src/main/AndroidManifest.xml
    src/main/assets/            # ← APK 内资产（含 mobile.toml）
    src/main/jniLibs/arm64-v8a/libr3e_app.so   # ← cargo-ndk 产物
```

```powershell
# 1) 编 .so（release 用 --release；P0 先用 dev 验证）
cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build --release -p r3e-app

# 2) 打包
cd android; ./gradlew assembleDebug     # → app/build/outputs/apk/debug/app-debug.apk

# 3) 装 + 看日志
adb install -r app/build/outputs/apk/debug/app-debug.apk
adb logcat -s r3e
```

### 6.3 `AndroidManifest.xml` 要点

```xml
<uses-feature android:glEsVersion="0x00030001" android:required="true" />
<application android:hasCode="false" android:label="r3e">
  <activity
      android:name="android.app.NativeActivity"
      android:exported="true"
      android:screenOrientation="landscape"
      android:configChanges="orientation|keyboardHidden|screenSize|smallestScreenSize|screenLayout|uiMode">
    <meta-data android:name="android.app.lib_name" android:value="r3e_app" />
    <intent-filter>
      <action android:name="android.intent.action.MAIN" />
      <category android:name="android.intent.category.LAUNCHER" />
    </intent-filter>
  </activity>
</application>
```

`hasCode="false"` + `NativeActivity` = 零 Java 代码；`configChanges` 全给，避免旋转时 Activity 重建（重建会重新走 `android_main`，代价高）。

### 6.4 ABI 与体积

| 项 | P0 | P2 |
|---|---|---|
| ABI | `arm64-v8a` 单 ABI | 加 `armeabi-v7a`（老机）+ `x86_64`（模拟器）|
| 资产 | PNG 原图 + JSON | ASTC/ETC2（KTX2）离线转码，贴图体积降 60~75% |
| 二进制 | `strip = "symbols"`（已配） | `opt-level="z"` 的 profile 对比，或 `--split-debuginfo` |
| 分发 | 直接 APK | AAB + Play Asset Delivery（资产 > 200MB 时） |

## 7. 文件级改造清单

| # | 文件 | 改动 | 阶段 |
|---|---|---|---|
| 1 | `crates/r3e-app/Cargo.toml` | `[lib] crate-type=["rlib","cdylib"]`；Android 依赖 `android-activity` | P0 |
| 2 | `crates/r3e-app/src/lib.rs`（新） | `android_main` + `mobile::bootstrap()` → `run_app` | P0 |
| 3 | `crates/r3e-app/src/main.rs` | 抽出 `bootstrap_desktop()`，与 lib 共用 `run_app` | P0 |
| 4 | `crates/r3e-runtime/src/mobile.rs`（新） | `mobile.toml` 解析、`install_assets()`（解压 + 版本戳 + 空间预检）、`find_mobile_root()` | P0 |
| 5 | `crates/r3e-runtime/src/cli.rs` | `find_project_root()` 在 Android 返回 `filesDir/r3e`；`parse()` 增加「从配置构造」的入口 | P0 |
| 6 | `crates/r3e-runtime/src/app_eventloop.rs` | 实现 `suspended()`、`WindowEvent::Destroyed`、`Touch` 分支 | P0 |
| 7 | `crates/r3e-render/src/gfx/backend.rs` | surface 配置：Android 强制 `Fifo`、`alpha_mode=Opaque`；`backends` 可由配置覆盖 | P0 |
| 8 | `crates/r3e-audio/Cargo.toml` | Android 下 cpal 用 oboe 后端；失败降级 silent | P0 |
| 9 | `crates/r3e-runtime/Cargo.toml` | `gilrs` 在 Android 关闭（无 XInput/WGI 语义），手柄留 P3 | P0 |
| 10 | `crates/r3e-core/src/input.rs` | `move_axis`、`touch_count`（带默认值） | P1 |
| 11 | `crates/r3e-runtime/src/app_touch.rs`（新） | 手势状态机 + 虚拟摇杆 + 按钮热区 | P1 |
| 12 | `crates/r3e-runtime/src/app_input.rs` | 抽 `apply_look` / `apply_pan` / `apply_zoom`，鼠标与触摸共用 | P1 |
| 13 | `android/`（新目录） | Gradle 壳 + Manifest + assets | P1 |
| 14 | `xtask/src/main.rs` | 新增 `verify-android`：`cargo check --target aarch64-linux-android -p r3e-app` | P2 |
| 15 | `docs/ARCHITECTURE.md` | 新增「平台层」一节：生命周期、资源根、输入源 | P2 |

**明确不做**：移动端不跑启动器 / 编辑器 / 素材预览；不引入 egui；不做 iOS（另开课题）；P0 不做资产热更。

## 8. 分阶段与验收

### P0「能跑起来」

- 内容：入口 + 生命周期 + 资源解压 + 单场景渲染 + 日志。
- 验收：
  1. `cargo ndk -t arm64-v8a build -p r3e-app` 零错误；
  2. 真机安装后看到 `assets/scene.json` 的场景，`adb logcat -s r3e` 有 `GPU:` 与 `渲染器就绪` 两行；
  3. 切后台 10 秒再回前台，画面正常（不黑屏、不闪退）；
  4. 旋转屏幕不崩溃（横竖屏至少一个方向正确）。

### P1「触屏能玩」

- 内容：指针抽象 + 手势 + 摇杆 + 按钮 + 桌面回归。
- 验收：
  1. 单指拖转视角、双指捏合缩放、双指拖平移，与桌面鼠标手感一致（同样灵敏度常量）；
  2. 左摇杆推动角色沿地面移动，右按钮触发跳跃；
  3. 手指落到 UI 按钮上时相机不动；
  4. **桌面全量 `cargo xtask verify` 仍全绿**（输入改造不能把桌面拖红）。

### P2「能发版」

- 内容：Gradle 流水线、签名、体积与性能档位、`verify-android` 门禁。
- 验收：
  1. `assembleRelease` 产出签名 APK，`adb install` 可装；
  2. 中端机（如 2020 年骁龙 7 系）三个场景 30fps+；
  3. APK 体积有明确基线并在 CI 里守住（超阈值即红）；
  4. `cargo xtask verify-android` 进 CI，Android target 编译不再靠人工。

### P3（可选）

RPC over `adb forward` 做手机端调试（`r3e-cli` 直连，复用现有 106 条方法）、多 ABI、AAB。

## 9. 风险与对策

| 风险 | 影响 | 对策 |
|---|---|---|
| `wgpu` GL 后端在 Mali/Adreno 老驱动上不稳定 | 部分机器黑屏 | 默认 Vulkan，失败自动回落 GL；启动日志打 `adapter_info.backend`，真机矩阵按 GPU 型号取样 |
| `cpal`/oboe 交叉编译失败 | 音频链路拖住整个 P0 | 音频做成可选 feature，先 `Audio::silent` 跑通渲染，再单独攻音频 |
| 解压资源首启慢（>300MB 资产） | 用户以为卡死 | 首启显示进度（2D 通道画进度条）+ 版本戳避免重复解压 |
| 触摸坐标系（物理 vs 逻辑像素）错位 | 按钮点不中、视角抖动 | 统一在 `app_touch.rs` 入口除以 `scale_factor`，并在 P1 加一条「同一逻辑坐标下鼠标与触摸命中一致」的单测 |
| 帧率波动大 | 体验差 | `render_scale` + MSAA 关闭 + 阴影降档三档预设，`engine.stats` 已有的帧时间分布直接复用做降档判据 |
| 包体过大 | 无法分发 | P2 做 ASTC/ETC2 与资产裁剪；体积基线进 CI |
| 生命周期处理遗漏导致内存泄漏 | 多次切后台后 OOM | `suspended` 里 drop renderer 的顺序单测（headless 可测「drop 后重建」路径） |

## 10. 与现有契约的关系
- **门禁**：`cargo xtask verify` 的 8 条规则全部面向现有 19 个 crate，Android 只新增 target 检查（`verify-android`），不改既有阈值。
- **命令表 / RPC**：移动端不新增命令；`commands 456 / rpc 106` 不变，触屏是「同一命令的另一个输入源」。
- **脚本 API**：不新增、不改名；`move_axis` 是 `InputState` 的字段，脚本侧读法由既有 `input` 绑定透出（若脚本绑定未覆盖，P1 补一条只读访问器，仍不新增命令）。
- **replay / scene-verify**：不受影响（都不建窗口）。

### 本机工具链（已装齐，全部在 D 盘 / 系统目录）

| 组件 | 版本 | 路径 |
|---|---|---|
| Android SDK | — | `D:\Android\Sdk` |
| platform | android-35 | `D:\Android\Sdk\platforms\android-35` |
| build-tools | 35.0.0 | `D:\Android\Sdk\build-tools\35.0.0` |
| **NDK** | r27c（27.2.12479018） | `D:\Android\Sdk\ndk\27.2.12479018` |
| cmdline-tools | latest | `D:\Android\Sdk\cmdline-tools\latest` |
| platform-tools / adb | 1.0.41 | `D:\Android\Sdk\platform-tools\adb.exe` |
| **Gradle** | 8.9 | `D:\Android\Gradle\gradle-8.9` |
| JDK | 21.0.13.1 LTS | `C:\Program Files\Microsoft\jdk-21.0.13.103-hotspot` |
| cargo-ndk | 4.1.2 | `C:\Users\Nero\.cargo\bin\cargo-ndk.exe` |
| rust targets | 4 个 android target | `aarch64 / armv7 / i686 / x86_64-linux-android` |

环境变量（用户级，持久化）：`ANDROID_HOME` / `ANDROID_SDK_ROOT` = `D:\Android\Sdk`；
`ANDROID_NDK_HOME` / `ANDROID_NDK_ROOT` = `D:\Android\Sdk\ndk\27.2.12479018`；
`Path` 追加 `%JAVA_HOME%\bin`、`platform-tools`、`cmdline-tools\latest\bin`、`D:\Android\Gradle\gradle-8.9\bin`。

> SDK 原在 `D:\android sdk`（带空格）。NDK 对空格路径敏感，已迁到 `D:\Android\Sdk`。

### 出包实测（2026-12-25）

| 产物 | 体积 | 说明 |
|---|---|---|
| `android/app/build/outputs/apk/release/app-release.apk` | **413.5 MB** | 全量资源 + 双 ABI（arm64 19.8 MB / x86_64 22.9 MB，strip 后），debug 签名 |
| `android/app/build/outputs/apk/debug/app-debug.apk` | 601 MB | 未 strip 符号；仅供本机调试，不要分发 |

`cargo ndk` 首次全量交叉编译约 8 分钟（release 4m26s），增量约 40 秒；
x86_64 首次需额外 4m17s（所有依赖重新编译）。

模拟器验证（Pixel 10 AVD，x86_64）：

```powershell
adb install -r android\app\build\outputs\apk\release\app-release.apk
adb shell pm clear com.r3e.app        # 改了 assets/mobile.toml 后必须清，否则版本戳跳过解压
adb shell am start -n com.r3e.app/.MainActivity
adb logcat -s r3e
```

> `pm clear` 是必需的：资产解压用 `versionCode` 做幂等戳，只改 `mobile.toml` 而
> `versionCode` 不变时不会重新解压，配置会静默沿用旧值（第一版 `vulkan,gl` 就因此
> 多踩了一轮）。后续应在构建时递增 `versionCode`，或把配置内容哈希进版本戳。

无连接设备（`adb devices` 为空），**真机安装与触屏验收仍待做**：

```powershell
adb install -r android\app\build\outputs\apk\release\app-release.apk
adb logcat -s r3e
```

### 真机/模拟器验证（2026-12-25，Pixel 10 AVD · Android 37 · x86_64）

首次安装后闪退，逐层排查修掉 4 个问题，最终**画面正常渲染、触屏手势生效**：

| # | 现象 | 根因 | 修复 |
|---|---|---|---|
| 1 | 启动即 SIGABRT | `run()` 用 `EventLoop::new()`，Android 必须把 `android_main` 的句柄交给 builder | `mobile::set_android_app` 线程局部交接 + `lib.rs` 按 `cfg(target_os)` 分叉 |
| 2 | `Surface::configure → Invalid surface` | 图形后端变量名写错：代码写 `R3E_WGPU_BACKENDS`，`gpu_caps` 读的是 `WGPU_BACKEND`，配置静默失效后回落到 GL；而 wgpu 的 GLES 后端在 Android 上建不出可用 swapchain（`create_window_surface: BadAlloc`） | 变量名改为 `WGPU_BACKEND`；`mobile.toml` 与默认值都只钉 `vulkan` |
| 3 | 虚拟摇杆画到屏幕外 | 触摸坐标除以了 `scale_factor`，而 `screen_size()` / 鼠标 / `UiInteraction` 全是物理像素 | `handle_touch` 直接透传物理像素 |
| 4 | 边框元素完全透明 | `UiKind::Border` 的 `border_width` 默认 0（`<= 0` 不画） | `touch_rect` 显式给 `border_width = max(size*0.06, 2.0)` |
| 5 | **整个 2D UI 通道不可见**（摇杆 / 按钮 / 场景自带 UI 全没有） | `UiPass` 建纹理后**从未上传像素**：wgpu 纹理默认零初始化，采样回来是 `(0,0,0,0)`，乘上元素颜色后 alpha 恒 0。与 Android 无关，桌面同样看不见 | 拆出 `crates/r3e-render/src/ui_texture.rs`，`UiTexture::create` 里补 `queue.write_texture`（顺带把 1112 行的 `ui.rs` 降到 970 行） |
| 6 | UI 元素「设 alpha=1 仍半透明」 | 边缘抗锯齿的 SDF 距离按**顶点**插值：矩形四角 sd 全为 0，插值后恒 0，覆盖率恒 0.5 | 改为顶点传局部像素坐标，片元阶段用同一份 `edge_sd_rounded_box` 求距离（`edge_common_contract` 同步更新调用点断言） |
| 7 | **UI 图片退成纯色块 + 音频 `No such file`**（同一根因） | 引擎的资源加载约定「相对路径相对项目根」，桌面 cwd 恰是项目根所以从未暴露；Android 进程 cwd 是 `/`（部分设备 `/sdcard`），`FsUiImageProvider` 与 `Audio::play` 的相对路径全部 miss | 根本修复：`android_main` 里 `std::env::set_current_dir(project_root)`，全链路沿用桌面同一条 `std::fs` 代码；`FsUiImageProvider` 另加 `project_root` 字段作显式兜底（`EngineApp.project_root` 由 `Parsed.root` 注入）。修后 icon 正常、音频 `在播 1 / 错误 0` |
| 8 | 手柄在 Android 初始化失败 | gilrs 只有 Windows/Linux/macOS 后端，`Gilrs::new()` 在 Android 直接返回错误 | 新增 `gamepad_android.rs`：Java 侧 `dispatchKeyEvent`/`dispatchGenericMotionEvent` 拦截 `KEYCODE_BUTTON_*`/`AXIS_*`，经 JNI 写入全局快照；`poll_gamepad` 的 Android 分支读成与 gilrs 同构的 snapshot，下游边沿与暂停/重载逻辑复用。映射为纯函数，3 条桌面单测 |

**已验证**：进程稳定存活、Vulkan 设备为 `Goldfish GFXStream (VirtualGpu)`、
横屏 3D 场景（地面/圆柱/立方体/球体/阴影）正常上屏、`input swipe` 能拖动视角；
截图可见左下摇杆底盘+摇杆头、右下跳跃/暂停按钮、场景自带 UI（顶栏、真实图标、底部边框条）；
中文/英文文本正常、音频在播。

**已知遗留**：

1. **字体**：已随包携带 `assets/fonts/DroidSansFallbackFull.ttf`（AOSP，Apache-2.0，3.9 MB，
   只有汉字与符号，没有拉丁）；拉丁字形由入口层追加的系统 `/system/fonts/DroidSans.ttf`
   补齐。**不能**直接用系统 `/system/fonts/NotoSansCJK-Regular.ttc`：它是 CFF 轮廓，
   fontdue 栅格化不出位图（实测 `字形 0 / 缺字 0 / 占用 0.0%`，桌面用同一份 TTC 复现）。
2. **手柄需真机验证**：桥接代码已落地并通过桌面单测，但 AVD 不模拟手柄
   （`adb shell input` 只支持触摸/键鼠），摇杆方向与扳机行程要在实体手柄上确认。

### 踩过的坑（按发生顺序，均已修）

1. **PowerShell 5 读无 BOM 的 UTF-8 脚本**：中文注释被按 ANSI 解析，报「Unexpected token '}'」——与真实原因无关。`build-apk.ps1` 必须存 UTF-8 with BOM。
2. **`$ErrorActionPreference = "Stop"` + 原生命令**：cargo/Gradle 的进度写 stderr，被当成终止错误，编到一半就「失败」。用 `Invoke-Native` 临时切 `Continue`、只按退出码判定。
3. **`-laaudio` 链接失败**：cpal 的 Android 后端链 AAudio，而 NDK 只在 `sysroot/usr/lib/<arch>/26+` 放 `libaaudio.so`；cargo-ndk 默认按 API 21 找。加 `--platform 26` 与 `minSdk 26` 对齐。
4. **AGP 找不到 build-tools 34**：AGP 8.5 默认 34.0.0，本机只有 35.0.0。显式 `buildToolsVersion = "35.0.0"`。
5. **AGP 不知道 NDK 版本 → 不 strip**：`libr3e_app.so` 601MB 原样进包。显式 `ndkVersion = "27.2.12479018"` 后降到 17.9MB。
6. **Android 专属代码只有交叉编译才检查**：`cfg(target_os = "android")` 在桌面上被整体跳过，JNI 两处类型错误直到 `cargo ndk` 才暴露——这正是 `verify-android` 应该进 CI 的理由。

## 11. 实施状态（仓库现状，2026-12-25）

### 已落地（可编译、桌面门禁全绿）

| 项 | 位置 | 说明 |
|---|---|---|
| 移动端配置与入口 | `crates/r3e-runtime/src/mobile.rs` | `MobileConfig`（手写 TOML 子集，拼错即报行号）+ 平台无关的 `launch(root, fonts)`；无任何 `cfg(target_os)`，4 条单测 |
| 生命周期 | `crates/r3e-runtime/src/app_eventloop.rs` | 新增 `suspended()`：先 drop renderer 再 drop window，回前台由 `resumed` 重建 |
| 入口壳 | `crates/r3e-app/src/lib.rs` + `Cargo.toml` | `[lib] crate-type=["rlib","cdylib"]`，`#[no_mangle] android_main` 初始化日志后交 `r3e_platform::android::run_entry` → `mobile::launch`；这一行 cfg 是入口符号例外 |
| winit 后端 | 根 `Cargo.toml` | 打开 `android-native-activity` feature（桌面不受影响） |
| 内购契约 | `crates/r3e-core/src/store.rs` | `StoreApi` / `PurchaseUpdate` / `StoreError` + `NoopStore`（桌面明确拒绝，3 条单测） |
| Android 工程 | `android/` | `settings/build.gradle.kts`、Manifest、`MainActivity`（资产解压 + `projectRoot()`）、`R3eStore`（Noop 实现 + 替换点） |
| 出包脚本 | `scripts/build-apk.ps1` | 预检 → 复制资源 → `cargo ndk` → Gradle，一条命令 |
| 前置检查 | `cargo xtask android-preflight` | NDK / SDK / JDK / cargo-ndk / rust target / 工程完整性，缺什么列什么并给安装命令 |
| **触屏交互（P1）** | `crates/r3e-runtime/src/app_touch.rs` | 手势路由（单指视角 / 双指平移与捏合 / 摇杆 / 按钮 / 轻点）+ 虚拟控件生成，9 条单测 |
| 相机输入抽层 | `crates/r3e-runtime/src/app_input.rs` | `apply_look` / `apply_pan` / `apply_zoom`：鼠标与触屏共用同一灵敏度与轴向 |
| 移动轴 | `crates/r3e-runtime/src/app_touch.rs` | 摇杆轴由 `TouchRouter` 持有，`apply_camera_input` 与手柄左摇杆同点位叠加；core 的 `InputState` 零改动，脚本 API 不变 |
| 资源相对路径 | `crates/r3e-platform/src/os/android.rs` + `app.rs` | 平台层 `run_entry` 里 `enter_project_root`（`set_current_dir(project_root)`）让音频/UI 图片沿用桌面 `std::fs` 链路；`FsUiImageProvider` 持 `project_root` 兜底 |
| Android 手柄桥接 | `crates/r3e-platform/src/os/android/gamepad.rs` + `MainActivity.java` | Java `dispatchKeyEvent`/`dispatchGenericMotionEvent` → JNI → 全局快照 → `poll_gamepad`；gilrs 在 Android 直接跳过，3 条映射单测 |
| 事件接入 | `crates/r3e-runtime/src/app_eventloop.rs` | `WindowEvent::Touch` 分支；`scale_factor` 换算在入口统一做 |
| 虚拟控件绘制 | `scene.ui` 的 `touch.*` 节点 | 首次触摸后才出现；带缓存比较，不变就不写场景 |
| 2D UI 贴图上传 | `crates/r3e-render/src/ui_texture.rs` | `UiTexture::create` 建纹理后 `write_texture` 写像素；零初始化纹理曾让整条 UI 通道 alpha 恒 0 |
| UI 边缘抗锯齿 | `crates/r3e-render/src/ui.wgsl` | 片元阶段按局部像素坐标求 SDF（顶点插值会让覆盖率恒 0.5） |
| 字体资产化 | `crates/r3e-platform/src/os/android.rs` + `crates/r3e-core/src/text.rs` | 包内 `assets/fonts/*` 由 `bundled_fonts()` 转成 `--font`；无包内字体时回落系统字体表 |

### 平台适配层（`crates/r3e-platform`）

所有「操作系统差异」收在这一个 crate 里，上层（runtime / render / launcher）**不再出现**
`cfg(target_os = ...)`：需要平台行为就调它，需要平台身份就用 `Platform::current()`。

```
crates/r3e-platform/src/
├── lib.rs            Platform 枚举（android / ios / macos / windows / linux / web / other）
│                     + current() / from_name() / is_mobile() / is_desktop()
├── eventloop.rs      create()：桌面 EventLoop::new()，Android 走 with_android_app
├── shell.rs          open_with_system / open_directory / detach_process
└── os/
    ├── mod.rs        cfg 只在这里出现；每个平台文件必须实现同一组函数，少一个就编译失败
    ├── android.rs    run_entry 入口驱动（项目根 / 切 cwd / 包内字体 / 句柄交接 / 回调启动）、事件循环
    ├── android/gamepad.rs  KEYCODE_BUTTON_* / AXIS_* → 引擎按钮与轴（纯函数 + 3 条单测）
    ├── ios.rs        占位：签名齐全、显式返回「未支持」，文件头列出接入缺口
    ├── windows.rs    cmd /c start、explorer、DETACHED_PROCESS
    ├── macos.rs      open
    ├── linux.rs      xdg-open
    └── other.rs      兜底：不支持的能力一律显式失败，不静默降级
```

**新增一个平台**：`os/` 加一个文件（实现同名函数）→ `os/mod.rs` 的 cfg 表加一行 →
`Platform` 加一个变体（`current()` / `name()` 各一行）。上层零改动。

**刻意留在原处的两处**（都不是 OS API，是纯数据/策略）：

- 字体候选**路径表**：真源仍在 `r3e_core::text_fonts`（全平台合并一张候选表，不存在的路径由
  调用方 `exists()` 跳过，所以表里没有 `cfg`）；平台层只负责「APK 解压目录里有哪些字体」
  这类需要文件系统的部分。
- 图形后端**偏好表**：`r3e_render::GfxPlatform` 是渲染策略（哪套图形 API），
  它只把平台判定委托给 `r3e_platform::Platform`，自己的偏好表不外移。

**cfg 边界**：全仓唯一的平台 cfg 例外是 `r3e-app/src/lib.rs` 的 `android_main`（OS 入口符号
只能由最终产物 crate 导出），由 `crates/r3e-platform/tests/platform_cfg_guard.rs` 扫描源码看守。

依赖方向：`r3e-platform` 只依赖 `r3e-core`（用它的按钮/轴常量），是叶子；
`r3e-render` / `r3e-runtime` / `r3e-launcher` / `r3e-app` 都可依赖它，反向一条都不许
（`xtask/dep_rules.json` 已登记，`dep-check` 守着）。

### 本机未能验证（设备侧，非代码问题）

本机工具链已装齐（见 §10 的表），出包与模拟器安装均已跑通；仍未验证的是**设备手感类**项：

- **.so 交叉编译**与 **Gradle 打包**已在本机跑通（`.\scripts\build-apk.ps1 -Release`）；
- **真机安装/旋转/切后台**仍需设备验证（方案 §8 P0 的四条验收）；
- **触屏**：手势与归属逻辑已由 9 条单测覆盖（`app_touch::tests`），但「手感、热区大小、
  高 DPI 命中」只有真机能判，属 P1 的剩余验收项；
- **内购**：仍只有契约与 Noop 实现，真实 Billing / TapPay 待工具链与商店后台。

### 与本文方案的差异（已按实际收敛）

1. **Java 层从 `hasCode=false` 改为「`NativeActivity` 子类」**：比 `GameActivity` 少一整条
   androidx 依赖，首次出包成功率高；`MainActivity` 只做「解压资产 + 内购门面」两件事。
   若后续接 TapSDK 需要 `GameActivity`，替换点只有 Manifest 的 `android:name` 与这一层。
2. **资产解压放在 Java**（`MainActivity.installAssets`），Rust 侧继续用 `std::fs`：
   与 §4.1 的方案 A 一致，但把 `AssetManager` 的复杂度留在最擅长它的语言里。
3. **内购只落契约与 Noop 实现**：真实 Billing / TapPay 需要联网下载 AAR、且要验签与
   服务端回调，属 P1；`R3eStore.init` 是唯一替换点，Rust 侧不用改。
4. **虚拟控件默认不画**：`TouchRouter` 收到第一次触摸才生成 `touch.*` UI 节点，桌面
   纯鼠标/手柄时画面与之前逐位一致。控件先用 `UiKind::Border` + `Rect` 画边框与摇杆头，
   后续换美术贴图只改 `overlay()`，命中逻辑不动。
5. **摇杆走「移动轴」而不是注入 WASD**：摇杆轴存 `TouchRouter`（core 的 `InputState`
   一个字段都不加——它已是 lint-size 白名单里的超大文件，不能再涨），与手柄左摇杆在
   `apply_camera_input` 的同一处叠加，保留推杆幅度（模拟量），不会退化成八方向数字量；
   脚本侧的 `key_down` 读法不变。

