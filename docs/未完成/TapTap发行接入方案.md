# TapTap 发行接入方案（差距清单）

> 前提：本仓已完成「移动端适配与 APK 打包」的方案（见 `移动端适配与APK打包方案.md`）。
> 本文只回答一件事：**在那份方案之上，要让 TapTap 能收、审核能过、玩家能登录，还差什么。**
>
> 口径：技术项以本仓代码为准（附文件位置）；政策项以 TapTap 开发者中心 / 国家新闻出版署 / 工信部现行规定为准，**政策会变，提交前必须逐条核对官方文档**，本文标注为「待核对」的项不当作结论。

## 0. 结论先行：两条腿，缺一条都上不了架

| 维度 | 现状 | 差距性质 |
|---|---|---|
| **合规/发行** | 无版号、无软著、无备案、无隐私政策、无实名与防沉迷 | 非技术，但**卡死一切**：没有这些，包做得再好也只能进「篝火测试」 |
| **客户端技术** | APK 能跑（P0 方案），但**零 Java 层**、无账号、无网络、无隐私流程 | 技术，且**推翻上一份方案的 `hasCode=false` 决定** |
| **运营工具** | 无统计、无崩溃上报、无渠道更新 | 技术，影响留存与审核期排障 |

一句话：**上一份方案解决的是「装得上」，TapTap 要的是「收得下」——中间隔着一层 Java、一套账号，和一堆资质。**

## 1. 硬门槛（非技术，先确认再动工）

| # | 事项 | 说明 | 现状 |
|---|---|---|---|
| 1 | TapTap 开发者认证 | 个人或企业；企业需营业执照，签约与结算走对公 | 无 |
| 2 | **软件著作权** | 上架必备；可用受理通知书先提审 | 无 |
| 3 | **游戏版号（ISBN）** | 含内购/联网运营的正式上架必需；无版号只能「篝火测试 / 预约」形态，且**不得含任何付费** | 无 |
| 4 | **APP 备案** | 工信部要求，2024 年起未备案不得提供服务；需主体 ICP 备案 + 应用备案号，上架时填写 | 无 |
| 5 | 隐私政策 + 第三方 SDK 清单 | 必须有可访问的 URL；TapSDK 自身会收集设备/网络信息，须逐项披露 | 无 |
| 6 | 适龄提示 | 启动画面展示 8+/12+/16+ 分级图标（团体标准），渠道审核项 | 无 |
| 7 | 版号/备案信息展示 | 有版号的游戏须在启动页或加载页展示版号与备案号 | 无 |
| 8 | 实名认证 + 防沉迷 | 联网/付费产品必须接入国家新闻出版署系统；TapTap 提供「合规认证」能力承接 | 无 |
| 9 | 未成年人保护（时段/时长/充值） | 与第 8 项同源，需在客户端做时段限制与提示 | 无 |

**发行路径二选一，直接决定后面所有技术取舍：**

- **路径 A（有版号，正式上架）**：全套合规 + 付费能力 + 正式商店分发。技术侧必须接实名/防沉迷/支付。
- **路径 B（无版号，篝火测试）**：单机、免费、无内购、无联网账号体系。技术侧**可以砍掉**支付、云存档、实名，但隐私与适龄提示仍必须做。

> 建议：先按路径 B 把包做出来验证留存，同时并行申请软著与版号；技术方案按「B 可裁剪、A 可增量」设计（见 §8）。

## 2. 客户端技术缺口（逐项对照代码）

| # | 缺口 | 现状（代码事实） | 需要变成 |
|---|---|---|---|
| 1 | **必须引入 Java 层** | 上一份方案定的是 `hasCode="false"` + `NativeActivity`，零 Java | **已改**：当前落地为「`NativeActivity` 子类 + Java 资产解压 + `R3eStore` 内购门面」（`android/app/src/main/java/com/r3e/app/`），TapSDK 可直接挂在这一层；若 TapSDK 要求 `GameActivity`，替换点集中在 Manifest 与 `MainActivity` |
| 2 | **JNI 双向桥** | 仓库无 `jni` / `ndk-context` 依赖 | Rust → Java：登录、云存档、TapDB 事件、更新检查；Java → Rust：登录结果、生命周期回调 → `mpsc` 回主循环 |
| 3 | **线程模型** | `android_main` 跑在非 UI 线程 | TapSDK 必须在 UI 线程调用 → `runOnUiThread` 包一层，结果异步回主循环（与现有 `EditorService` 的「每帧取请求」同构） |
| 4 | **启动流程要重排** | 现在「启动即建窗口跑场景」（`r3e-runtime/src/lib.rs:80` `run()`） | 必须先「隐私弹窗 → 用户同意 → 才初始化引擎与任何 SDK」，否则隐私检测直接违规 |
| 5 | **无账号概念** | 无用户、无存档归属；`SceneArchive`（`r3e-core/src/scene_stack.rs`）只是本地存档 | 加 `ProfileStore`（openid/昵称/头像）+ 云存档双向同步（冲突策略：本地 mtime 优先 / 云端版本号） |
| 6 | **无网络层** | RPC 是本地 TCP，无 HTTP 客户端 | 引入 HTTPS（Rust `ureq`+`rustls`，或直接复用 Java 侧 OkHttp 走 JNI，后者省交叉编译风险） |
| 7 | **`panic = "abort"`** | `Cargo.toml:117` 全局 abort | 发行版需要 `panic` hook 写文件 + JNI 上报，否则审核期崩溃无迹可查（abort 后 hook 仍执行，但需在 `abort` 前落盘） |
| 8 | **脚本热重载要关** | `r3e-script/src/lib.rs:272` `reload_if_changed()` 按 mtime 重载 | 政策禁止「通过热更新改变核心功能」；发行版关闭热重载，脚本作为只读资产打包 |
| 9 | **返回键未映射** | `app_eventloop.rs` 只处理 `CloseRequested` | 返回键 → 暂停菜单 → 二次确认退出（Android 审核体验项，也防误触退出） |
| 10 | **音频焦点/中断** | cpal 无焦点处理 | 来电/切后台暂停音频；失焦时降音量，回来恢复 |
| 11 | **权限声明为零** | Manifest 无 `<uses-permission>` | `INTERNET`、`ACCESS_NETWORK_STATE`；截图分享需按 Android 13+ 用 `READ_MEDIA_IMAGES` / 或走 `FileProvider` 免权限 |
| 12 | **无渠道标识** | 无 `versionCode`/渠道字段 | `versionCode` 与 CHANGELOG 对齐；渠道写入 `BuildConfig` 或 `mobile.toml`，供统计与更新判断 |
| 13 | **签名** | 无 release keystore | v2/v3 签名；密钥进 CI secret，禁止入库 |
| 14 | **32 位兜底** | 上一份方案只 `arm64-v8a` | TapTap 机型跨度大，评估加 `armeabi-v7a`（GLES 路径必须可用） |
| 15 | **中文字体** | UI 走 2D 通道 | 字体子集化 + 许可确认（包体与合规双重） |

## 3. TapSDK：接哪些、怎么接

| 组件 | 路径 A（有版号） | 路径 B（篝火） | 说明 |
|---|---|---|---|
| TapTap 登录 | 必须 | 可选 | 无账号则无云存档、无跨设备 |
| 合规认证（实名/防沉迷） | 必须 | 不需要 | 依赖版号，B 路径下不得联网实名 |
| 云存档 | 建议 | 不需要 | 复用 `SceneArchive` 作为载荷 |
| 成就 / 好友 | 可选 | 不需要 | 运营向 |
| 内嵌动态（TapMoment） | 可选 | 不需要 | 提升社区活跃 |
| TapDB（统计） | 建议 | 建议 | 留存/漏斗，审核期也用它看崩溃率 |
| Tap 更新 | 建议 | 不需要 | 引导渠道内更新，避免用户装到旧包 |

**最小可用集（B 路径）**：TapDB + 适龄提示 + 隐私流程。**A 路径**：登录 + 合规认证 + 云存档 + TapDB + 更新。

集成形态：

```
Java (GameActivity)
  ├─ onCreate: 读取 mobile.toml → 弹隐私政策（未同意则什么都不初始化）
  ├─ 同意后: TapTapSdk.init(...) / TapDB.init(...)
  ├─ 登录: TapTapLogin.login(activity) → onActivityResult
  └─ JNI ↓↑
Rust (r3e-app cdylib)
  ├─ jni + ndk-context：拿 VM / GlobalRef / 静态方法 ID
  ├─ bridge 线程：把 Java 回调转成 mpsc 消息
  └─ 主循环：每帧 poll 一次（与 EditorService 同构）
```

## 4. 启动状态机（这是流程级改造，不是加个弹窗）

现在：`main → run() → 建窗口 → 跑场景`。

需要变成：

```
BOOT
 └─ 读 mobile.toml / 渠道信息
 └─ 隐私政策（未同意 → 只展示政策，不初始化 wgpu / SDK / 网络）
     └─ 同意 → 适龄提示（8+/12+/16+，展示 2s 或点击继续）
         └─ 引擎初始化（window / renderer / audio）
             └─ [A 路径] 登录 → 实名 → 防沉迷时段校验 → 进入
             └─ [B 路径] 直接进入
                 └─ PAUSED（返回键 / 失焦）↔ RUNNING
```

要点：
- 「隐私同意前不初始化任何会收集信息的组件」是审查红线——连 `wgpu` 的 GPU 信息读取都应推迟到同意之后。
- 适龄提示与版号信息必须是**原生画面**（Java 或引擎 2D 通道均可），不能是网页。
- 防沉迷时段校验要在**进入游戏前**，且每次回到前台重新校验（跨零点、时长耗尽）。

## 5. 崩溃与可观测性

| 项 | 现状 | 缺口 |
|---|---|---|
| Rust panic | `panic = "abort"`，无 hook | `std::panic::set_hook` 写 `filesDir/crash/*.log`；`abort` 前 flush |
| Java 崩溃 | 无 | `Thread.setDefaultUncaughtExceptionHandler` |
| 日志 | 桌面 `env_logger` 写 stderr | Android release 走 `android_logger`，tag `r3e`，级别 info |
| 性能 | `engine.stats` 有帧时间分布 | 上报 p50/p95 到 TapDB；低帧自动降 `render_scale` |
| 用户反馈 | 无 | 崩溃时保存「最近 N 条日志 + 场景名 + GPUs 型号」，引导分享 |

## 6. 发布流水线与工程缺口

| # | 项 | 缺口 |
|---|---|---|
| 1 | 版本号单一真源 | `Cargo.toml` version ↔ `versionCode` ↔ CHANGELOG 三处对齐，脚本生成 |
| 2 | 渠道包 | 渠道标识编译期注入（`--cfg channel="taptap"` 或 `mobile.toml`） |
| 3 | 签名与密钥 | release keystore 进 CI secret；本地不入库 |
| 4 | 体积基线 | APK 体积进 CI（超阈值红）；贴图先转 ASTC/ETC2 |
| 5 | 真机矩阵 | 至少 Mali / Adreno / PowerVR 各一台；`adapter_info.backend` 打日志 |
| 6 | 提审材料 | icon（多尺寸）、截图（≥4 张）、宣传视频、简介、隐私政策 URL、SDK 清单、软著/版号扫描件 |
| 7 | 合规自检 | 用工信部/渠道的隐私合规检测工具跑一遍（SDK 提前收集、频繁索权、超范围收集） |
| 8 | 自动化 | `verify-android`（交叉编译）+ 一条「隐私流程截图比对」的冒烟 |

## 7. 与上一份移动端方案的冲突点（必须改口径）

| 上一份方案的结论 | 现在必须改成 | 原因 |
|---|---|---|
| `hasCode="false"` + `NativeActivity`，零 Java | **`GameActivity` + Java 源集**（Application/Activity/JNI 桥） | TapSDK 是 AAR；登录要 Activity 回调；隐私弹窗要原生 UI |
| 「P0 = 起窗口出画面」 | **P0 = 隐私流程跑通 + 出画面** | 同意前初始化即违规 |
| 「桌面/Android 共用 `run()`」 | 增加 `mobile::bootstrap()` 状态机，`run()` 只负责 RUNNING 阶段 | 启动前有多步合规闸门 |
| 未提渠道 | 新增 `channel` 维度（TapTap 专用包） | 统计、更新、审核材料都要 |
| 未提崩溃 | `panic` hook + 文件落盘 + 上报 | 审核期排障刚需 |

## 8. 分阶段（B 路径先跑通，A 路径增量）

### T0「合规起步」（不改玩法）

- 隐私政策 + 原生隐私弹窗 + 适龄提示 + 版号位占位；
- `panic` hook + 日志落盘；返回键 → 暂停菜单；
- `versionCode` 单一真源；release 签名；
- 验收：隐私检测工具无高危项；审阅版 APK 可由 TapTap 内部安装验证。

### T1「TapTap 壳」（最小 Java 层）

- `GameActivity` 替换 `NativeActivity`；Java 侧 `Application` 初始化 TapDB；
- JNI 桥（单向：Rust 发事件 → Java）；
- 渠道标识 + `mobile.toml` 注入；
- 验收：TapTap 测试包能装、能上报启动/崩溃事件、能引导更新。

### T2「账号与云存档」（仅 A 路径）

- TapTap 登录 + 合规认证 + 实名/防沉迷时段校验；
- 云存档（`SceneArchive` 作为载荷，冲突策略 + 手动覆盖）；
- 验收：两台设备同一账号进度一致；未成年账号被时段拦截。

### T3「提审」

- 材料齐套（软著/版号/备案/隐私/SDK 清单/适龄提示素材）；
- 体积与兼容性达标（64 位 + 可选 32 位，三档 GPU 真机通过）；
- 验收：TapTap 审核通过，正式商店可见。

## 9. 与既有契约的关系

- **门禁不变**：`cargo xtask verify` 8 条规则照旧；Android 只加 `verify-android`（交叉编译检查）。
- **命令表不变**：不新增 `commands`/`rpc`，账号与统计走平台桥，不进 RPC 方法表（避免把发行依赖塞进协议层）。
- **存档格式不变**：云存档复用 `SceneArchive`，`ARCHIVE_VERSION` 不因云端而升。
- **replay/headless 不受影响**：合规闸门只在移动入口，桌面与 CI 路径不经过。

## 10. 待核对（政策项，提交前逐条查官方）

1. 无版号游戏在 TapTap 的现行可分发形态（篝火测试/预约）与限制；
2. TapTap 对 `targetSdk`、ABI、包体上限的当期要求；
3. 实名/防沉迷是否强制走 TapTap 合规认证，还是允许自建对接国家系统；
4. 内购分成与支付通道（TapPay）资质要求；
5. 适龄提示素材规格与展示时长；
6. APP 备案在游戏类应用的具体材料清单。
