# GreatSword 角色控制器规范工程方案

- 状态：**方案稿 v4（已拍板定稿；P0–P4 全部收口）**
- 日期：2026-12-26
- 主资产：`assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin`（合并动作包，**80,945,612 B ≈ 80.9 MB**，**本地未入仓**）
- 前置基线：M2 F08–F15 已收口，`cargo xtask verify` 全绿（tests 3727、回放金标 `385482eb033d2964`、脚本命令 406 唯一名 / 420 次注册、RPC 106）
- 既有样例：`scenes/greatsword_course.r3e.json` + `.rhai`（F11–F15 综合巡检，保留不动）

> **v4 拍板记录（2026-12-26）**
> - 全部决策已定（见 §11）：FP1=A、FP2=A（+ **角色数据计算接口预留**）、FP3=A（+ **键位可配置预留**）、FP4=A、**FP5=B（场景级相机输入接管，更完善方案）**、FP6=A（+ 角色数据计算接口预留）、FP7=A、FP8=A。
> - 新增三份设计：**§6.5 场景级相机输入接管（FP5-B）**、**§6.6 角色数据接口预留（FP2/FP6）**、**§6.7 键位可配置预留（FP3）**。
> - 影响：引擎改动仍为「AIR 规范化 + canonical/前缀 + `character_step` 5 参重载 + 场景 `input.camera` 字段与输入门控」；脚本侧新增 `hero_data` 角色数据表与 `keymap` 声明式键位表（零命令面变更）。
>
> **v3 修订（相对 v2）：动作包已更新，新增 13 个 Common 动作**
> 1. 包从 166 片段 → **192 片段**：**115 个规范动作 + 77 个 ` (2)` Root 副本**（原 102/64 各 +13）。
> 2. 新增 **Common 标准移动套件**：`Common_Idle`（全程第一个 Idle）、`Common_Walk_{Start,Loop,End}`、`Common_Run_{Start,Loop,End}`、`Common_Sprint`、`Common_Jump_{Start,Loop,End}`，以及 **`Equip` / `Unarm`**（拔剑 / 收剑）。基础名均为 Inplace，` (2)` 为 Root 版（实测根位移）。
> 3. 方案随之调整：**默认自由移动改用 Common 套装（走路/跑步带 Start→Loop→End 起停三段 + 真 Idle）**；`Strafe_*` 八向改为**战斗锁定/侧移模式**（P3 扩展）；跳跃默认改用 `Common_Jump_*`（落地收势仅 0.483 s）；新增 `Equip/Unarm` 过渡状态；「无 Idle」缺口消除。
> 4. 其余机制（AIR 单位校正、canonical 片段 ID、notify/motion 预留、`character_step` 5 参重载、双节点控制器）沿用 v2 结论；pack 单位/轴向声明仍错标、仍无 notify/motion 字段（重新实测确认）。

## 0. 一句话

以更新后的 `WeaponMaster_GreatSword.air.bin`（192 片段 / 115 规范动作）为唯一动作来源，把 115 个规范动作接入既有角色控制器，做一个用户能用键盘 / 鼠标 / 手柄直接操控的**规范工程**（场景 + 伴生脚本 + 接入契约 + 审计工具 + 可自动验收探针）；AIR 接入层对同动作集的其他打包产物通用，并在 AIR / 资产 / 运行时三层为 **notify / motion** 预留数据链路。

## 1. 现状实测（先于设计的事实）

### 1.1 合并动作包实测（2026-12-26 更新后版本）

用仓库现有 `air_probe` 加载（debug 构建）成功，**563 ms**（v2 的 166 片段版为 474 ms）：

- 容器：AIRB v1 / `air_version: 2`，generator `ai-ide asset3d 0.4.0`，来源 `E:\asset3d\assets\greatsword\WeaponMaster_GreatSword.FBX`；meta JSON 79,754,816 B + 几何 blob 1,190,776 B。
- 内容与 v2 一致：**75 节点**（`node0/WeaponMaster_GreatSword/root/pelvis/...`，含 UE4 辅助骨 `ik_foot_root/ik_foot_l/ik_foot_r/ik_hand_root/ik_hand_gun/ik_hand_l/ik_hand_r`；`weapon_l/weapon_r` 为无动画轨挂点；武器 `GreatSword01_M` 与胸标节点挂在节点 3、走 skin 0）；**3 网格**（16844 顶点 / 20626 三角形）；**1 蒙皮** 70 关节；3 材质（纯色 base_color）；0 贴图。
- **片段 192 个**：每个仍固定 204 条轨道（68 节点 × TRS）；根节点**旋转**：109 条无变化，6 条有根旋转（`Turn_{L90,R90,L180,R180}` 90°/180°、`Attack_Executed2`/`Attack_Execution2` 180°，基础名与 `(2)` 同步；P0 实测修正，详见 §14.1）。
- **命名与重复**：`GreatSword_<Action>`；192 = **115 个基础名（规范动作）** + **77 个 ` (2)` 重复名**。所有 ` (2)` 副本是 **Root 版**（含根位移；其中 `Jump_Loop/Jump_End/Defense_Loop/Falldown_*_Loop/Common_Jump_Loop/Common_Jump_End/Common_Idle/Equip` 等循环/收势片段本身根位移为 0）。38 个 Root 独占动作（连招 / 蓄力 / 旋风 / SP / 处决 / 冲刺等）没有 ` (2)` 副本。
- **基础名 Inplace 约定**：移动/闪避/滑步/跳跃/转向/受击/防御/死亡/倒地/Common 全套/Equip/Unarm 的基础名根平移均为 0（`Slide_B` 例外：基础名 `Slide_B` 0.917 s 自带 3.50 m 根位移，`Slide_F/L/R` 为 0.683 s 且根位移 0；统一由控制器 wish 驱动位移）。Root 独占的 38 个战斗动作没有 ` (2)` 副本，基础名本身就是 Root 版、自带根位移；基础名带根位移的共 35 条，完整清单见 §14.2。
- **无 notify / motion 字段**（重新扫描 meta JSON 无 `notifies/notify/motions/motion/dash/curve`）；`docs/ASSETS.md` AIR-T01 仍未做。
- **单位 / 轴向声明仍错标**：`units = { meters_per_unit: 1.0, up_axis: "+Y", front_axis: "+Z" }`，实际仍是厘米、+Z 向上（`pelvis.z = 96.75`；`M_UE4Man_Body` AABB z ∈ [0, 182.53]；`air_probe` 原样输出 `aabb_min=[-69.253, -14.799, -0.038] aabb_max=[69.253, 21.961, 182.530]`）；`source.native_unit_meters = 0.01 / native_up_axis = "+Z"` 与数据一致；引擎仍不消费 `units` → G1 修复仍是 P1 第一件事。

**新增 13 个动作实测（基础名 = Inplace，` (2)` = Root 版；根位移为规范化后米制 = 原始 ÷ 100）**

| 规范动作（canonical） | 时长 s | 循环/分段 | ` (2)` 根位移净量 m | 推出速度 | 备注 |
|---|---:|---|---:|---:|---|
| `Common_Idle` | 2.017 | 循环 | 0 | — | **首个 Idle**；基础与 `(2)` 均原地 |
| `Common_Walk_Start` | 0.817 | 单次 | 1.16 | 1.42 m/s | 起步过渡 |
| `Common_Walk_Loop` | 1.017 | 循环 | 2.22 | **2.18 m/s** | 标准前进走 |
| `Common_Walk_End` | 0.683 | 单次 | 0.32 | 0.47 m/s | 收步过渡 |
| `Common_Run_Start` | 0.483 | 单次 | 2.37 | 4.90 m/s | 起步爆发 |
| `Common_Run_Loop` | 0.817 | 循环 | 4.04 | **4.95 m/s** | 标准前进跑 |
| `Common_Run_End` | 1.383 | 单次 | 2.93 | 2.12 m/s | 收步（偏长，可被 Idle/Walk 提前取消） |
| `Common_Sprint` | 0.550 | 循环 | 5.92 | **10.76 m/s** | 冲刺（仅循环段，无起停） |
| `Common_Jump_Start` | 0.883 | 单次 | 净 0（**垂直弧**：顶点 2.59 m / 路径 5.18 m） | 峰值 23.49 m/s | 起跳（只有 Start 带根运动，且是垂直方向；P0 实测修正，见 §14.1） |
| `Common_Jump_Loop` | 2.417 | 循环 | 0 | — | 滞空循环（长） |
| `Common_Jump_End` | 0.483 | 单次 | 0 | — | 快速落地收势（v2 旧 `Jump_End` 为 0.85 s） |
| `Equip` | 1.517 | 单次 | 0 | — | 拔剑/装备过渡 |
| `Unarm` | 1.617 | 单次 | 0.11（`(2)`） | — | 收剑/卸装过渡 |

**v2 已有动作关键时长/根位移（未变，摘录）**：`Strafe_Walk_F` 1.150 s / 2.00 m（1.74 m/s）；`Strafe_Run_F` 0.817 s / 4.33 m（5.30 m/s）；`Run_Sprint` 0.617 s / 5.00 m（8.10 m/s）；`Jump_Start/Loop/End` 0.850/0.817/0.850 s；`Dodge_F` 1.350 s / 5.50 m；`Slide_F` 0.683 s / 3.00 m；`Slide_Start/Loop/End` 0.450/1.217/0.650 s；`Turn_L90` 1.017 s；`Combo_Attack01/02/03` 0.880/0.922/2.708 s（01 根位移 1.34 m）；`Defense_Start` 0.208 s；`Die_1` 1.583 s；处决 3.758–4.258 s。

### 1.2 动作包 115 个唯一动作清单

| 组 | 规范动作（canonical，去掉 `GreatSword_` 前缀） | 数量 |
|---|---|---:|
| **待机（新）** | `Common_Idle` | 1 |
| **标准移动·走（新）** | `Common_Walk_{Start,Loop,End}` | 3 |
| **标准移动·跑（新）** | `Common_Run_{Start,Loop,End}` | 3 |
| **标准移动·冲刺（新）** | `Common_Sprint` | 1 |
| **标准移动·跳（新）** | `Common_Jump_{Start,Loop,End}` | 3 |
| **拔剑 / 收剑（新）** | `Equip`、`Unarm` | 2 |
| 移动·八向循环 | `Strafe_Walk_{F,FR,R,BR,B,BL,L,FL}`、`Strafe_Run_{F,FR,R,BR,B,BL,L,FL}` | 16 |
| 移动·八向起停 | `Strafe_Walk_{F,B,L,R}_{Start,End}`、`Strafe_Run_F_{Start,End}` | 10 |
| 转向 | `Turn_{L90,R90,L180,R180}` | 4 |
| 战斗跳 | `Jump_{Start,Loop,End}`（旧组；与 `Common_Jump_*` 并存） | 3 |
| 滑铲·阶段 | `Slide_{Start,Loop,End}` | 3 |
| 滑铲·方向 | `Slide_{F,B,L,R}`（独立动作，非重复） | 4 |
| 闪避·方向 | `Dodge_{F,B,L,R}` | 4 |
| 冲刺（Root 独占） | `Run_Sprint` | 1 |
| 连招 | `Combo_Attack01..08`、`Combo_Attack12`、`Combo_Attack03_1`、`03_2`、`05_1`、`06_1` | 13 |
| 蓄力 | `FocusEnergy_L_{Loop,Enhance,Attack01}`、`FocusEnergy_R_{Loop,Enhance,Attack01..03}` | 8 |
| 旋风 | `Whirlwind_{Start,Loop,End,PowerEnd1,PowerEnd2}` | 5 |
| SP 连段 | `SP_Combo_1`、`SP_Combo_1_1`、`SP2` | 3 |
| 防御 | `Defense_{Start,Loop,Hit,End,Broken}` | 5 |
| 受击 | `Hit_{F,B,L,R}`、`Large_Hit` | 5 |
| 死亡 | `Die_1..4` | 4 |
| 倒地 | `Falldown_{F,B}_{Start,Loop,End}` | 6 |
| 处决 | `Attack_{Ambush,Ambushed,Executed1..3,Execution1..3}` | 8 |
| **合计** | 基础名 115 个；另有 77 个 ` (2)` Root 副本不绑控制状态机 | **115** |

> canonical ID 保留 `Common_` 前缀：`Common_Idle`、`Common_Walk_Loop`…；与 `Strafe_*`、`Jump_*` 区分。

### 1.3 引擎可复用能力（逐项核实过代码）

| 能力 | 入口 / 位置 | 已核实事实 | 对本工程的意义 |
|---|---|---|---|
| AIR 载入 | `r3e-asset/src/air_import.rs`、`asset_import.rs`、`scene_material_import.rs` | `.air.bin` 走内容嗅探 `load_air` 回退；`air_probe` 563 ms 读通 192 片段；`to_asset_entry` 不做单位/轴向转换 | 场景 `assets[].path` 可直接写 `.air.bin`；需先补规范化 |
| AIR 多片段登记 | `r3e-runtime/src/asset_scene.rs::spawn_asset_anim` | `entry.animations` 全部以 `<prefix>/<原始片段名>` 登记进 `scene.anim_clips`；同文件单骨架下标一致 | 单资产即得全部 192 片段；`set_anim_clip_fade` 直接可用 |
| 前缀派生 | 同上 + `asset_material_anims.rs` | `Path::file_stem()`：`WeaponMaster_GreatSword.air.bin` → `WeaponMaster_GreatSword.air` | 需去 `.air` 尾巴 |
| `find_anim_clip` | `r3e-core/src/scene/anim.rs` | 只对实例前缀下**原始片段名**忽略大小写精确匹配；`Strafe_Walk_F` 找不到 `GreatSword_Strafe_Walk_F` | 需补 canonical 片段 ID 解析 |
| 实例定位 | `scene/anim.rs::anim_instance` | 空串取第一个动画实例 | 脚本换包不硬编码实例名 |
| 输入 | `r3e-core/src/input.rs`、`r3e-script/src/api/input.rs`、`app_input.rs`、`app_touch.rs` | 键鼠 / 手柄三态齐全；触屏摇杆只进内置相机、不进 InputState；触屏按钮 0 注入 `Space` | 键鼠 + 手柄零改动；触屏仅跳跃可用 |
| 角色控制器 | `r3e-character`、`r3e-script/src/api/character.rs` | `character_create/config/step/state/teleport/stats/mode/hover/flight`；`move_speed=4.5`、`jump_speed=6.0`、`gravity=-20.0` 固定；`character_step` 不写回节点且 `jump` 恒 `false`；`set_pos/move_by` 走 `nudge`（不抬台阶、不吸附） | 双节点模型；跳跃见 FP2 |
| 动画切换 / 事件 / IK | `scene/anim_play.rs`、`api/anim_events.rs`、`anim_event.rs`、`anim_ik.rs` | `set_anim_clip_fade`、`anim_time/anim_playing/anim_info`、`anim_events`（帧号、`clip` 过滤、`name/payload`）、`anim_ik_set_chain/clear/stats` | 状态机基线全用现成 API |
| 资产可选扩展容器 | `r3e-asset/src/asset_types.rs::AssetExtensions`（集中 `Default`） | `AnimClip` 字面量全仓 57 处 | notify/motion 落 `AssetExtensions`，不动 `AnimClip` |
| 质量探针 | `r3e-runtime/src/quality_probe.rs` | 每 30 帧 F13 穿透（`ik_*` 已过滤；`weapon_l/weapon_r` 当 `WeaponTip`）+ F15 HUD | 大剑贴墙挥剑会命中武器点，验收分状态 |
| 启动器 | `r3e-launcher/src/scenes.rs`、`jobs.rs` | 自动扫 `<root>/scenes` 并透传同名 `.rhai` | 规范工程放 `scenes/` 一键启动 |

### 1.4 待解决缺口

| 编号 | 缺口 | 证据 | 首版处理 |
|---|---|---|---|
| G1 | **AIR 单位 / 轴向声明不可信**：声明米制 +Y，实际厘米 +Z；引擎忽略 `units` | §1.1 实测 | 引擎自检 + 按 `source.native_*` 校正（§6.1，FP7） |
| G2 | `.air.bin` 资产前缀残留 `.air` | `file_stem("X.air.bin")="X.air"` | 统一 stem 规则（§6.2） |
| G3 | 片段名绑死 `GreatSword_` 前缀与 ` (2)` 重复名，会话换包即坏 | `find_anim_clip` 精确匹配 | canonical 片段 ID 解析（§6.2） |
| G4 | notify / motion 无数据契约与通道 | 新包实测仍无字段；ASSETS.md AIR-T01 未做 | AIR 顶层数组 + 镜像 + `AssetExtensions` + notify 自动进事件表（§6.3，FP8） |
| G5 | 脚本 `character_step` 不能起跳（`jump` 恒 `false`）、不写回节点 | `api/character.rs` | 5 参重载（§6.4，FP2） |
| G6 | 内置相机输入在脚本之后执行（WASD / 鼠标拖拽 / 滚轮 / 摇杆 / 触屏都会写相机）；触屏摇杆脚本读不到；`Space` 暂停、`E/Q` 推相机 | `app_frame.rs`、`app_touch.rs` | FP5-B：场景 `"input": { "camera": "script" }` 关闭全部内置相机输入，脚本独占相机（§6.5）；触屏摇杆并入脚本输入列 B2 预留；`Space/E/Q` 继续避让 |
| G7 | 状态化 IK 与移动时序：Common / Strafe 多套步态 `ground_offset` 需逐条标定；`Common_Jump_Start` 0.883 s 与物理滞空 0.6 s 不匹配（落地收势 `Common_Jump_End` 0.483 s 较短）；`Dodge` 1.35 s、`Common_Run_End` 1.383 s 等长片段需按窗口裁剪；`Slide_B` 基础名自带 3.5 m 根位移；剑网格大易触发 F13 武器点 | §1.1 实测 + 前序课程经验 | 状态化 IK、按 `grounded`/时间窗裁剪、验收分状态 |
| G8 | `Equip` / `Unarm` 的武器语义待确认：`weapon_l/weapon_r` 无动画轨，武器网格 `GreatSword01_M` 挂节点 3 走 skin 0；引擎无「按骨隐藏网格 / 换挂点」能力 | §1.1 节点/轨道实测 | 首版只作单次过渡动作演示（不改武器可见性）；P0 播放确认收剑是否只是手势；显隐/挂点列后续 |

## 2. 目标与范围

### 2.1 目标

1. **规范工程**：`scenes/greatsword_controller.r3e.json` + 伴生脚本 `scenes/greatsword_controller.rhai`，启动器直接启动；键鼠 / 手柄操控持大剑角色在课程地图（平地、16.7° 坡、三级台阶、静态桥面、障碍墙）上待机、起步走、跑、冲刺、跳、闪、滑铲、转向、连招、防御受击、倒地/死亡、拔剑/收剑；HUD 显示状态 / 片段 / 位置 / 探针。
2. **基于更新后的合并包**：场景只声明 `WeaponMaster_GreatSword.air.bin` 一个资产；115 个规范动作全部可播可绑定（核心状态先绑，余下 P3 补全并支持调试浏览）；77 个 ` (2)` Root 副本仅作标定 / 未来 motion 数据源。
3. **同动作集其他打包产物顺利接入**：AIR 规范化 + canonical 片段 ID + 接入契约 + 审计工具；脚本不硬编码动作集前缀、文件前缀、实例名，换同动作集 `.air.bin` 只改场景 `assets[].path`。
4. **notify / motion 预留**：AIR、`AssetEntry`、运行时三层打通；notify 立即接入 `anim_events`；motion 只落数据/校验/审计，不接位移执行（F07）。
5. **可验收**：Rust 集成测试（输入注入 + 替身控制器驱动参考脚本）+ 真资产 headless 巡检 + `air_pack_audit` 报告 + `cargo xtask verify` 全绿。

### 2.2 非目标

- 不做战斗命中判定 / 伤害 / 敌人 AI（仅静止训练桩）；不做布娃娃、联机、存档。
- 不恢复根运动驱动位移（F07 / §18.14）；不消费 `motions` 做运行时位移。
- 不改 AIR 既有字段语义 / 不升 `AIR_VERSION`；不新增 RPC / 不改 `CharacterSpec`；不提交 80.9 MB 动作包。
- 不在本仓库修改外部插件 `ai-ide asset3d`；不为 `Equip/Unarm` 做武器网格显隐/换挂点（G8，列后续）。

## 3. 总体设计

### 3.1 双节点模型：控制代理 + 视觉实体

```
hero_ctrl（空节点，注册角色控制器）             WeaponMaster_GreatSword（AIR 资产根：70 关节骨架 + 3 网格蒙皮）
  character_create(...)                          assets[].path = .../WeaponMaster_GreatSword.air.bin
  character_step(wx, wz, [jump], dt)             192 片段登记为 <prefix>/<raw>，canonical 解析
       │ 返回脚底 position / grounded / blocked        set_pos(资产根, 脚底位置) / set_rot(根, 0, yaw, 0)
       └──────────────────────────────────────────────┘  脚本每帧 camera() 跟随
```

- `hero_ctrl` 只做碰撞 / 坡 / 台阶 / 重力 / 跳跃求解；AIR 资产根是可见实体与位置权威，只由脚本从控制器 DTO 写入（避免对同一在册角色再 `set_pos` 触发 `nudge` 二次扫掠）。
- 前缀（§6.2 修复后）`WeaponMaster_GreatSword`；实例名 `WeaponMaster_GreatSword/GreatSword_Common_Idle`；脚本从 `anims()[0]` 取 `/` 前的前缀作为根节点名、用 `""` 定位唯一动画实例，**不硬编码文件名 / 动作集前缀**。
- 角色几何：身高约 1.83 m；胶囊 `radius 0.45 / height 1.8`（P0 复测定稿）。
- 资产缺失处理沿用既有缺失资产告警；文档显著标注本地 80.9 MB 依赖。

### 3.2 移动模式与相机

- **第三人称跟随相机**由脚本每帧 `camera(...)`：yaw 由鼠标横向 `mouse_dx()` 与手柄右摇杆 `pad_axis("right_x")` 累积，pitch 限位；不用鼠标 dy / 左键拖拽转视角（避让攻击点击）。
- **默认自由移动模式（Common 套装）**：移动输入相机相对；视觉 yaw 平滑朝向移动方向；走/跑带起停三段（`Common_Walk_Start→Loop→End`、`Common_Run_Start→Loop→End`），静止用 `Common_Idle`（真正的待机循环）。松手不立刻硬切：Run→Walk/Idle 或播 `End` 后回 Idle。
- **战斗锁定 / 侧移模式（P3）**：按锁定键 `F` 切换，角色保持面向（跟随相机 yaw），移动改用 `Strafe_{Walk,Run}_{F,FR,R,BR,B,BL,L,FL}` 八向 + 起停 + `Turn_*`，防御中侧移也走这套。
- **相机输入接管（FP5-B，已拍板）**：场景声明 `"input": { "camera": "script" }`，引擎关闭全部内置相机输入（`apply_camera_input`、鼠标拖拽环绕/平移、滚轮缩放、触屏相机手势/摇杆），鼠标位移与滚轮仍写入输入快照供脚本读取（`mouse_dx/dy`、`scroll()`）；脚本相机完全独占 `camera(...)`，**无 1 帧偏移、无双倍灵敏度**；引擎全局快捷键（`Space` 暂停、`F2/F5/Esc`、手柄 `Start/Back`）仍由引擎处理。详见 §6.5。

### 3.3 动画驱动原则

1. **单资产单实例**：一个 `AnimInstance` 承载 115 规范动作（+77 调试副本）；状态切换 `set_anim_clip_fade`，canonical ID 寻址（`Common_Run_Loop`、`Dodge_F` 等）。
2. **位移只来自控制器**：Root 片段根平移采样期恒置零（F07）；走/跑/冲刺速度按 §1.1 根位移实测匹配 wish 与 `set_anim_speed`；攻击/闪避/滑铲推进用 P0 速度表给 wish。
3. **状态化 IK**：Idle + Common 走/跑/冲刺 + Strafe 移动态启用双腿链（`ground_offset` 逐片段标定：Walk 0.13 / Run 0.22 起，Common 套与 Idle 由 P0 扫描）；跳跃 / 闪避 / 滑铲 / 攻击 / 防御 / 受击 / 倒地 / 装备清空或置 0；切回移动态 `anim_ik_set_chain` 恢复。
4. **事件驱动窗口**：连招取消/命中优先来自 AIR `notifies`（§6.3 打通后与场景 `events` 同通道）→ `anim_events(inst)`；未标注片段退化为 `anim_time / 时长` 比例。
5. **交叉淡入基线**：普通状态 0.18–0.25 s，攻击起手 0.08–0.12 s，受击 0.05 s；起停段（Start/End）优先真实过渡，片段过长时（如 `Common_Run_End` 1.383 s）允许被输入提前取消。

## 4. 输入映射

| 动作 | 键盘 / 鼠标 | 手柄（Xbox 命名） | 触屏 |
|---|---|---|---|
| 移动（相机相对，角色转向移动方向） | `W A S D` / 方向键 | 左摇杆（模拟量） | 虚拟摇杆（首版脚本读不到，G6） |
| 走 / 跑 | 默认走（`Common_Walk_Loop`，wish 0.48 ≈ 2.18 m/s 零脚滑）；按住 `Shift` 跑（`Common_Run_Loop`，wish 1.0 = 4.5 m/s，动画速率 0.91） | 默认走；按住 `RB` 跑 | — |
| 冲刺（`Common_Sprint`，P3 可选） | 按住 `V`（首版受 4.5 上限，见 FP6） | 按下左摇杆 `L3` | — |
| 锁定侧移模式（P3） | `F` 切换 → `Strafe_*` 八向 + `Turn_*` | 按下右摇杆 `R3` | — |
| 视角 yaw / pitch | 鼠标横向移动（`mouse_dx`） | 右摇杆 `right_x/right_y` | 右侧拖动（引擎内置） |
| 跳跃（`Common_Jump_*`） | `J` | `A` | 右下按钮（注入 `Space`，脚本读 `key_down("space")`） |
| 闪避（四向） | `K`（配合移动方向；无方向=后撤） | `B` | — |
| 滑铲（按住，阶段片段） | `C` | `LB` | — |
| 方向滑铲（`Slide_{F,B,L,R}`） | `X` + 移动方向（P3 绑定） | 十字键左 | — |
| 轻攻击（连招推进） | 鼠标左键单击 / `U` | `X` | — |
| 防御（按住） | 鼠标右键按住 / `I` | `LT`（轴 > 0.5） | — |
| 重攻 / 蓄力（FocusEnergy） | `O`（按住蓄力，松开释放） | `Y` | — |
| 拔剑 / 收剑（`Equip` / `Unarm`） | `R` 切换（开局默认已拔剑；P0 核对语义） | 十字键下 | — |
| 特殊演示（Whirlwind / SP / 处决 / 受击 / 倒地 / 死亡） | `1`–`6`（P3） | 十字键右循环 | — |
| 远程剑气斩（SwordQi，状态 53） | `Z`（或隐藏节点 `hero_skill.x > 0.5` 外部请求） | — | — |
| 调试浏览（115 规范动作步进） | `Tab` / `Backspace` | 十字键上 / 下 | — |
| 暂停 / 重载脚本 / 退场（引擎内置，不改） | `Space` / `F5` / `Esc` | `Start` / `Back` | 右上按钮 |

- 上表为默认键位；脚本用声明式 `keymap()` 表 + `action_down/pressed/released/axis(name)` 动作抽象接入，状态机不写物理键名（改键 = 改表，§6.7）。
- 边沿（跳 / 闪 / 攻）用 `pressed`；按住类（防 / 滑 / 跑 / 冲刺）用 `down`；`wish` 长度钳到 1，长度同时承载手柄模拟量。
- 避让内置键：`Space`、`E`、`Q`、`F2`、`F5`、`Esc`、手柄 `Start/Back` 均不绑游戏动作；相机由场景 `"input": { "camera": "script" }` 接管（§6.5），鼠标左/右键拖动与滚轮不再改相机，脚本用 `mouse_dx/dy` + `scroll()` 驱动视角与距离缩放。

## 5. 动作状态机

### 5.1 状态表（首版核心 + 扩展）

状态不存脚本顶层变量（Rhai 限制 + 热重载无残留）：每帧从 `anim` 查询 / 输入重算；累计量（连招段数、循环计数）放隐藏节点坐标。

| 状态 | 片段（canonical） | 循环 | 进入条件 | 位移（控制器 wish） | 淡入 | IK |
|---|---|---|---|---|---|---|
| Idle | `Common_Idle`（2.017 s） | 循环 | 无移动输入且无高优状态 | 0 | 0.20 | Idle 标定（≈0.13，P0 定） |
| Walk | `Common_Walk_Start`（0.817）→ `Common_Walk_Loop`（1.017）→ `Common_Walk_End`（0.683）→ Idle | 分段 | 有输入，走档 | 方向 × 2.18 m/s（wish 0.48；动画速率 1.0 零脚滑） | 0.18 / End 0.20 | Walk 标定 |
| Run | `Common_Run_Start`（0.483）→ `Common_Run_Loop`（0.817）→ `Common_Run_End`（1.383，可提前取消） | 分段 | Shift/满幅输入，跑档 | 方向 × 4.5 m/s（片段 4.95，动画速率 0.91） | 0.15 / End 0.20 | Run 标定 |
| Sprint | `Common_Sprint`（0.550） | 循环 | 冲刺键（P3；速度匹配见 FP6） | 方向 × 4.5 m/s（片段 10.76，速率 0.42） | 0.18 | 跑标定 |
| Strafe（P3） | `Strafe_{Walk,Run}_{F,FR,R,BR,B,BL,L,FL}` + 起停 F + `Turn_*` | 分段/循环 | 锁定模式 `F` | 方向 × 对应步态速度 | 0.18 | Walk/Run 标定 |
| Jump | `Common_Jump_Start`（0.883）→ `Common_Jump_Loop`（2.417）→ `Common_Jump_End`（0.483）→ Locomotion/Idle | 分段 | 地面按跳（FP2 真跳跃） | 起跳帧 `jump=true`；空中保留水平 wish（物理滞空 0.6 s、顶点 0.9 m） | 0.10 | 关 |
| Slide | `Slide_Start`（0.450）→ `Slide_Loop`（1.217，按住）→ `Slide_End`（0.650） | 分段 | 移动中按滑铲键 | 沿朝向 4.5 m/s，持续到松开或约 0.68 s | 0.12 | 关 |
| Dodge | `Dodge_{F,B,L,R}`（1.350 s，无输入=B） | 单次 | 按闪避键 | 沿闪避方向 4.5 m/s，只取前 0.35 s（约 1.5 m） | 0.08 | 关 |
| Turn（P3） | `Turn_{L90,R90,L180,R180}` | 单次 | 站立改 yaw 超阈值（锁定模式） | 0（只改视觉 yaw 与相机 yaw） | 0.12 | 关 |
| Equip / Unarm | `Equip`（1.517）/ `Unarm`（1.617） | 单次 | `R` 切换（P2 基础演示） | 0 | 0.12 | 关 |
| Attack（连招） | `Combo_Attack01 → 02 → 03 → …`（派生 `03_1/03_2`、`05_1`、`06_1`、`04..08`、`12`） | 单次 | 轻攻；取消窗内再按推进 | 按 P0 速度表（如 01 全程 1.34 m / 0.88 s）或 0 | 0.10 | 关 |
| Focus（蓄力，P3） | `FocusEnergy_{L,R}_Loop`（按住）→ `Enhance` → `Attack01..03` | 分段 | 重攻按住 | 0 | 0.12 | 关 |
| Whirlwind（P3） | `Whirlwind_{Start → Loop → End}`（或 `PowerEnd1/2`） | 分段 | 特殊键 | 0 | 0.12 | 关 |
| SwordQi（combat_verify） | `Whirlwind_Start`（0.542 s）→ Idle | 单次 | `Z` / 外部请求 `hero_skill.x > 0.5`，地面 | 0（不请求运动动作） | 0.10 | 关 |
| Defense | `Defense_Start`（0.208）→ `Defense_Loop`；受击 `Defense_Hit`；破防 `Defense_Broken → Defense_End` | 分段 | 防御按住 | 可慢走（0.2 幅度）或 0 | 0.10 | 关 |
| HitReact | `Hit_{F,B,L,R}` / `Large_Hit` | 单次 | 演示键 / 训练桩 | 0（Root 版位移不驱动） | 0.05 | 关 |
| Falldown（P3） | `Falldown_{F,B}_{Start → Loop → End}` | 分段 | 演示键 | 0 | 0.10 | 关 |
| Dead | `Die_1..4`（单次）→ 锁定，按重置键复活 | 单次 | 演示键 | 0 | 0.08 | 关 |
| Execution（P3） | `Attack_{Ambush,Execution1..3,Executed1..3}` | 单次 | 演示键 | 0 | 0.10 | 关 |
| DebugBrowse | 115 个规范动作（`Tab/Backspace` 步进；` (2)` Root 副本单独可选） | 按片段 | 调试键 | 0 | 0.05 | 关 |

> 旧 `Jump_*`（0.850/0.817/0.850）与 `Run_Sprint`（8.10 m/s）保留为 P3 备选/调试（战斗跳、独立冲刺片段）；`Slide_{F,B,L,R}` 方向滑步 P3 绑定（注意 `Slide_B` 基础名时长 0.917 s 且自带 3.50 m 根位移，位移仍由控制器给 wish，不读根平移）。

### 5.2 优先级、取消与时序修正

- 优先级：`Dead > HitReact/Falldown > Dodge/Execution > Equip/Unarm > Slide/Jump > Attack/Focus/Whirlwind > Defense > Sprint/Walk/Run/Idle`（Equip/Unarm 只允许在 Idle 态触发或先被移动取消，P2 定）。
- 取消：攻击仅在自己的取消窗内被下一段/闪避/防御打断；受击打断一切非死亡态；死亡锁定；跳跃期间首版不可闪避；`Common_Run_End`（1.383 s）与 `Common_Walk_End`（0.683 s）可被新移动输入/跳跃提前取消。
- **跳跃时序**：物理滞空 0.6 s（`jump_speed 6 / gravity 20`）短于 `Common_Jump_Start`（0.883 s）：起跳 0.3 s 或到达顶点切 `Common_Jump_Loop`；**落地以 `grounded` 为权威**立即切 `Common_Jump_End`（0.483 s 快速收势）→ 回 Locomotion/Idle；不做多段跳。
- 攻击取消窗口 / 命中点：优先消费 `anim_events`（AIR `notifies` 或场景 `events`）；P3 逐片段标定。
- 演出 notify（`combat_verify.r3e.json` 的 `assets[0].anim.events` 示例）：`trail_on` / `trail_off` 驱动武器刀光剑影窗口、`aura_pulse` 触发能量环绕脉冲 0.45s（脚本另认 `aura_on` / `aura_off` / `aura_toggle`）；由 `combat_verify.rhai` 每帧读 `anim_events()` 消费，不介入控制器状态机；AIR 包 notifies 仍为 0，后续接入同名 AIR notifies 后脚本零改动。控制器侧 SwordQi 状态机在脚本内部自洽（不依赖场景 notify 事件），便于独立场景与集成测试。

### 5.3 IK、探针与验收分档

- 仅 Idle / 走 / 跑 / 冲刺 / Strafe 移动态启用 IK；`ground_offset` 用 P0 扫描值（Walk 0.13 / Run 0.22 起，Common 套 + Idle 逐条扫）。
- F13 把 `weapon_l/weapon_r` 当 `WeaponTip` 且剑网格大（规范化后约 1.8 m × 1.2 m × 1.5 m）→ 贴墙挥剑必然命中；验收：移动段三类违约必须为 0；战斗段空旷区测，贴墙攻击只记录。
- 探针仍每 30 帧采样；HUD 与 `[GSC]` 日志可检索。

### 5.4 首版覆盖面

- **核心绑定（P2，约 34 条）**：`Common_Idle` + `Common_Walk_{Start,Loop,End}` + `Common_Run_{Start,Loop,End}` + `Common_Sprint`（8）+ `Equip`/`Unarm`（2）+ `Common_Jump_{Start,Loop,End}`（3）+ `Dodge_{F,B,L,R}`（4）+ `Slide_{Start,Loop,End}`（3）+ `Combo_Attack01/02/03`（3）+ `Defense_*`（5）+ `Hit_{F,B,L,R}`/`Large_Hit`（5）+ `Die_1`（1）。
- **扩展绑定（P3，补全至 115）**：Strafe 八向 16 + 起停 10 + `Turn_*` 4 + 旧 `Jump_*` 3 + `Slide_{F,B,L,R}` 4 + `Run_Sprint` + 连招派生 10 + `FocusEnergy_*` 8 + `Whirlwind_*` 5 + `SP_*` 3 + `Die_2..4` 3 + `Falldown_*` 6 + `Execution_*` 8。
- **调试浏览**：115 规范动作 + 可选 77 ` (2)` Root 副本，验证整包完整可播。

## 6. 引擎侧改动清单（最小集）

> 原则：旧资产 / 旧场景行为不变；不新增命令名与 RPC；AIR 扩展遵守 `docs/ASSETS.md` §28.2.1 四条规则（只加可选字段、顶层数组、未消费即忽略、双仓同批）。

### 6.1 G1 AIR 单位 / 轴向自检与规范化（P1，核心）

- 新模块 `r3e-asset/src/air_normalize.rs`（守 800 行），`to_asset_entry` 单入口调用：
  1. **自检判据（声明 vs 包自带源元数据是否自洽，不按绝对身高裁定，避免误伤大/小体型角色）**：用 `source.native_unit_meters` 推算源尺度，与 `units.meters_per_unit` 声明换算后的 AABB 尺度对比——二者数量级明显不符（换算比偏离 1 超过一个数量级）且几何 AABB 与源尺度吻合 → 判定「声明未生效」；轴向方面，数据最长跨度方向、声明 `up_axis` 与 `source.native_up_axis` 三者不一致 → 判定「声明不可信」。身高区间（1.2–2.5 m）只作审计报告提示，不参与硬判定。
  2. **不一致时按源元数据校正**：判为不可信且 `source.native_unit_meters / native_up_axis + front_axis` 能产出自洽结果 → 采用源元数据；`log::warn!` + 审计记 `unit_mismatch` 事实；两者都不可信 → 保持原值 + 审计错误项（不编造）。
  3. **统一变换**到引擎约定（+X right / +Y up / +Z front，米）：本包 ×0.01、cm/+Z-up → `(x, y, z) → (x, z, -y)`，作用于节点 TRS、网格位置/法线/切线、动画平移（旋转四元数基底变换）、逆绑定矩阵、morph 增量、soft collider tail；根位移 -Y 前向映射 +Z。
  4. 规范化后重算 AABB / stats 审计数值；`AirDoc` 原始数据不改，只转产物。
- 对同动作集其他包：带 `source.native_*` 的错标包自动校正；声明正确的旧 AIR 不改（回归测试锁定）；打包插件修好后自动走声明正确路径。
- 测试：正确声明不变；cm/Z-up 校正（节点/网格/动画/IBM/tail 数值断言）；异常只告警不崩；旧 AIR fixture 不变。

### 6.2 G2/G3 资产前缀与 canonical 片段 ID（P1）

- **前缀**：统一 `asset_display_stem(path)` 助手（`asset_scene.rs`、`asset_material_anims.rs` 等所有 `file_stem` 处）：`.air.json` / `.air.bin` 去掉 `.air` → `WeaponMaster_GreatSword`；普通 `.fbx/.gltf` 不变。
- **canonical 片段 ID**：`find_anim_clip` 解析顺序：
  1. 原始片段名精确（忽略大小写）优先；
  2. canonical 化后再比：去掉末尾 ` (n)` 重复标记、去掉首个 `_` 前的前缀（动作集单 token 约定 `<ActionSet>_<Action>`），忽略大小写；
  3. 多候选：优先无 ` (n)` 的基础名；仍多义 → 返回 `None`（不猜）。
  - 效果：脚本/场景写 `Common_Run_Loop` 命中 `GreatSword_Common_Run_Loop`；写 `Common_Idle` 命中 `GreatSword_Common_Idle`；换 `WeaponMaster_LongSword_Common_Run_Loop` 同样命中；原始名（含 ` (2)`）仍可直达。
  - `anim_clips(prefix)` 仍返回原始片段名列表（兼容）；审计工具输出 canonical 视图。
- 测试（`r3e-core`）：前缀剥离、` (n)` 重复歧义优先基础名、大小写、精确优先、多义 `None`。

### 6.3 G4 动作 notify / motion 预留（P1b）

**AIR 数据契约（顶层可选数组，v2 不升版本；空不序列化；旧消费方忽略）**

| 层级 | 字段 | 类型 | 语义 |
|---|---|---|---|
| `AirDoc` | `notifies` | `Vec<AirNotify>` | 动作通知（实现 ASSETS.md AIR-T01） |
| `AirNotify` | `clip` / `time` / `name` / `payload?` | `String` / `f32` 秒 / `String` / `Option<String>` | 所属片段（原始名，可 canonical 解析）、触发时间、名称、载荷 |
| `AirDoc` | `motions` | `Vec<AirMotion>` | 位移/运动曲线元数据（对齐 §18.14 dash_curve） |
| `AirMotion` | `clip` / `space` / `unit` / `duration` / `total?` / `max_speed?` / `loop_safe?` / `cancel_policy?` / `samples` | 见 §18.14.3 | `space ∈ {entity_forward, entity_world, root_local}`，`unit == "meter"`，`samples: [{t, d:[f32;3]}]`，`t` 单调 |

- 引擎镜像 `air_types.rs` 同批新增（`#[serde(default, skip_serializing_if = "Vec::is_empty")]`）；`validate_doc` 校验 `clip` 存在、`time ∈ [0, duration]`、`motions` 单位/枚举/samples 单调有限；旧 AIR 无字段照常（兼容 + 未知字段忽略测试）。
- **数据落点**：`AssetExtensions` 新增 `anim_notifies: Vec<AnimNotifyClip>`、`anim_motions: Vec<AnimMotionClip>`（`is_empty()` 纳入），AIR 转换填充；`AnimClip` 与 57 处字面量零改动；FBX/glTF 交白卷。
- **运行时**：
  - notify 即插即用：`spawn_asset_anim` 把 notify 按 `decl.fps`（默认值 P1b 核实，场景可覆盖）把 `time` 四舍五入为整数帧，转成 `AnimEventDecl { clip: 原始片段名, frame, name, payload }` 并入实例事件表，现有 `anim_events(inst)` 直接可读；与手写 `assets[].anim.events` 合并（手写优先；同片段同帧同名去重）。参考脚本的取消窗/命中帧走这条通道。
  - motion 只落数据：`AssetExtensions.anim_motions` 供工具/未来执行层读取；审计打印计数与概要；**不接运行时位移**（F07 / §18.14）。P0 离线提取的速度表先以脚本/场景常量落地，后续可迁入 `AIR.motions` 无缝替换。
- **双仓同批**：`docs/ASSETS.md` 28.2 记录 AIR-T01→已做、新增 motions 预留；插件 `ai-ide asset3d` 同批输出（外部依赖；引擎侧先用 fixture 锁契约）。注意：更新后的 80.9 MB 包仍**无**这两段字段，fixture 由仓库自建。
- 测试：AIR JSON fixture（含 notify + motion）解析/校验/映射；旧 fixture 无字段兼容；未知字段忽略；非法拒载；运行时合成 AIR（1 片段 + 1 notify）→ 脚本 `anim_events` 在目标帧收到 `name/payload`；motion 进 `AssetExtensions` 且审计计数正确。

### 6.4 G5 脚本 `character_step` 5 参重载（P2，FP2 批准后做）

- 新增重载 `character_step(name, wish_x, wish_z, jump: bool, dt: f64) -> Map`；4 参版与 RPC `character.step` 不动。
- 影响：唯一命令名不变（406），注册次数 420 → 421；更新 `crates/r3e-script/tests/cmd_spec_contract.rs` 计数/注释与 `cmd_spec/character.rs` 文档；不改回放金标。
- 测试：替身 `CharacterHost` 断言 5 参透传 `jump=true`、4 参仍 `false`。

### 6.5 G9 场景级相机输入接管（FP5-B，已拍板，P2）

**目标**：让参考工程（以及任何需要脚本相机 / 过场 / 触屏玩法的场景）能声明「相机由脚本接管」，彻底消除内置相机输入与脚本 `camera(...)` 叠加造成的一帧偏移、双倍灵敏度与拖拽扰动。

- **声明**：`SceneFile` 新增顶层可选字段 `input: Option<InputSettings>`（`serde(default, skip_serializing_if = "Option::is_none")`，旧场景无该字段逐字节不变）：
  ```json
  "input": { "camera": "script" }
  ```
  `camera` 枚举 `engine`（默认）/ `script`；`Scene` 增加运行期字段 `input_settings`（不直接序列化 / 不进 `state_hash`，但 `Scene::to_scene_file` 原样写回，保证 round-trip 不丢配置；热重载场景时随文件更新）。`r3e-doc` 校验枚举值、拒绝未知取值（未知键告警或拒绝按既有 schema 口径）。
- **门控清单（`camera == "script"` 时全部禁用，同时保留输入快照供脚本读取）**：
  1. `app_frame.rs` 跳过 `apply_camera_input(dt)`：不再消费 WASD / 方向键 / `E/Q` 平移、手柄摇杆/扳机、触屏摇杆轴。
  2. `app_input.rs::handle_cursor_moved`：仍更新 `mouse_x/y` 与 `mouse_dx/dy` 快照；跳过左键环绕、右键平移两段相机写入。
  3. `app_input.rs` 滚轮缩放：仍更新 `input.scroll`（脚本 `scroll()` 可读）；跳过相机距离缩放。
  4. `app_touch.rs`：触屏手势不再驱动相机（`apply_camera_input` 已跳过；触摸路由仍处理虚拟按钮 0=Space 跳跃、按钮 1=暂停）。
  5. 引擎全局快捷键不变：`Space` 暂停、`F2` 保存、`F5` 重载、`Esc` 退出、手柄 `Start/Back`（与 FP3=A 一致）。
- **脚本相机（参考工程实现）**：`rhai` 每帧根据 `mouse_dx/dy`、手柄右摇杆（`pad_axis("right_x/right_y")`）、`scroll()`（距离缩放）、`pad_down("right_stick")` 重置等维护 yaw / pitch / distance，计算目标点（角色胸口高度）后调 `camera(pos, target, ...)`；无碰撞回弹，pitch 限位 [-35°, 65°]。`on_start` 与每帧对相机完全拥有所有权。
- **验收**：`camera="script"` 场景中按 WASD/方向键/摇杆/拖拽鼠标/滚轮，画面相机只随脚本逻辑变化（移动本身不再推相机，`camera()` 输出与脚本计算逐帧一致）；`mouse_dx/dy`、`scroll()` 读数正常；`camera="engine"` 或缺省时行为与旧场景逐像素一致。
- **测试（约 +4）**：`r3e-doc` schema 校验（合法 `script`/缺省、非法值拒绝）；`r3e-core` round-trip 保留 `input` 字段且不进 `state_hash`；`r3e-runtime` 门控单测/集成（script 模式下 WASD/鼠标拖拽/滚轮/摇杆不写相机、快照仍更新；engine 模式仍写相机）。
- **B2 预留（本次不做，接口先定）**：触屏摇杆 / 触屏视角拖动暴露给脚本，二选一方案：
  - 方案 1（推荐，零新命令）：`camera="script"` 时由 runtime 把触屏摇杆轴合成到 `InputState.pad` 的左轴（`pad_axis("left_x/left_y")`），鼠标式触摸拖动合成到新的只读快照字段，脚本现有 `pad_axis` 即能读；需文档说明 `pad_connected/name` 语义与合成优先级（物理手柄优先）。
  - 方案 2（新命令）：脚本输入 API 增 `touch_move_x/y`、`touch_look_dx/dy`（+4 唯一命令，需更新 `cmd_spec` / `capabilities.json` / 契约计数）。
  - 本次仅在 `InputState` / `TouchRouter` 预留数据出口与注释，不实现合成、不改命令面。

### 6.6 角色数据计算接口预留（FP2/FP6，已拍板，P2）

**目标**：跳跃、速度匹配、动画速率、位移窗全部从**角色数据**计算得出，而不是散落的魔法数；本次用「脚本侧单一数据表」落地，并为未来引擎 `CharacterSpec` / AIR `motions` 驱动预留接口边界。

- **`hero_data` 单一数据源（参考脚本内，声明式表）**：唯一入口 `fn hero_data()`（或由场景隐藏节点/后续场景字段注入，P2 用脚本函数表），字段与语义：

  | 分组 | 字段 | 本次取值来源 | 未来来源（预留） |
  |---|---|---|---|
  | 几何 | `radius` / `height` / `slope_limit_deg` / `step_height` / `snap_distance` | P0 定稿（0.45 / 1.8 / 45 / 0.35 / 0.30） | 角色数据配置 / `CharacterSpec` |
  | 求解器基准 | `solver.move_speed` / `solver.jump_speed` / `solver.gravity` | 与 `CharacterConfig::default()` 对齐（4.5 / 6.0 / -20.0），标 `source: solver_default` | `CharacterSpec` 暴露后直接映射（P4 后可选） |
  | 移动速度 | `speeds.walk` / `run` / `sprint` / `strafe_walk` / `strafe_run` / `run_sprint` / `slide` / `dodge` / `combo_01..` | P0 根位移实测（2.18 / 4.95 / 10.76 / 1.74 / 5.30 / 8.10 / 4.39 / 4.07 / 1.52 …） | AIR `motions.total / duration` 自动生成并校验 |
  | 跳跃 | `jump.apex` / `jump.air_time` | 求解公式 `jump_speed²/(2·gravity)`、`2·jump_speed/gravity`（0.9 m / 0.6 s）推导，不手填 | 同上 |
  | 片段速率 | `clip_rate(clip) = min(1, desired / clip_speed)`（不自动由表硬编码） | 状态机统一用 `wish_mag = desired / solver.move_speed`、`anim_rate = desired / clip_speed` 计算 | 同上 |
  | 动作窗口 | 取消/命中/位移窗（先手标，P3 用 AIR `notifies`） | 场景 `events` / 脚本表 | AIR `notifies` / `motions` |

- **脚本计算规范**：状态机与输入映射**只读 `hero_data`**，不出现字面量速度/时长；`wish_mag = (desired_speed / solver.move_speed).min(1)`，`anim_rate = desired_speed / clip_speed`；跳跃时序由 `solver` 推导的 `apex/air_time` 与实际 `grounded` 共同决定（`Jump_Start` 切 Loop 的时刻由 `air_time/2` 推导）。换角色数据或调整动作包时只改表。
- **引擎接口边界（预留，不新增字段）**：
  - 本次 `character_step(name, wx, wz, jump, dt)` 仍由 `CharacterConfig::default()` 求解；脚本传的是**归一化意图**（wish 方向+幅度、jump 布尔），不依赖求解器内部数值 —— 未来 `CharacterSpec` 增加 `move_speed / jump_speed / gravity / air_control` 时，脚本的 `desired_speed` 与求解器基准都来自同一张 `hero_data`（把 `solver.*` 改为从角色数据读取即可），状态机零改动。
  - 5 参重载保留扩展空间：后续如需「数据驱动重载」（如 `character_create_data(name, Map)` 或 `character_step` 6 参），在现有签名旁追加，不改 4/5 参行为。
  - AIR `motions`（§6.3 预留）字段口径与 `hero_data.speeds` 对齐（`clip` + `total`/`duration`/`max_speed`），P3 可由审计/生成器从 `(2)` Root 片段产出 `motions` 并校验脚本表，未来由 M3 位移执行层直接消费。
- **测试（约 +2，`r3e-script`）**：改 `hero_data`（假数据）后速度匹配/跳跃窗口随之变化（同段脚本两套数据出现预期的 `anim_rate` / `wish_mag` 差异）；确认状态机路径无硬编码速度常量（以两套数据的差异断言代替源码扫描）。

### 6.7 键位可配置预留（FP3，已拍板，P2 落地脚本侧、引擎级留方案）

**目标**：本次实现推荐键位（`Space` 保留暂停、跳跃 `J` 等），同时把键位从状态机里剥离成**声明式映射**，改键只需改一张表；并为后续「用户可重绑 / 场景级键位配置」预留数据格式与引擎接口方案。

- **本次（P2，零命令面变更）——脚本侧声明式键位表**：
  - 脚本提供 `fn keymap()` 返回 `Map`：动作名 → 绑定令牌列表（字符串，统一语法，复用现有键名/手柄名解析）：
    ```text
    move_left:  ["key:key_a", "key:left", "pad_axis:left_x"]
    move_right: ["key:key_d", "key:right", "pad_axis:left_x"]
    move_up:    ["key:key_w", "key:up", "pad_axis:left_y"]
    move_down:  ["key:key_s", "key:down", "pad_axis:left_y"]
    jump:       ["key:j", "pad:a", "key:space"]   # space 供触屏按钮 0 注入
    dodge:      ["key:k", "pad:b"]
    slide:      ["key:c", "pad:lb"]
    run:        ["key:left_shift", "pad:rb"]
    sprint:     ["key:v", "pad_axis:left_stick_click"]
    ...
    ```
  - 动作抽象函数 `action_down(name)` / `action_pressed(name)` / `action_released(name)` / `action_axis(name)`（轴支持键盘 -1/0/+1 与手柄模拟量叠加、钳到 [-1,1]；`move_x/move_y` 由两条轴合成）；状态机、HUD 只使用动作名，**任何地方不直接写物理键名**。
  - `on_start` 校验表：令牌语法、重复物理绑定（同一按键绑到互相冲突的两个动作时 `log` 告警并在 HUD 标出）、未知设备；HUD 显示当前键位摘要，便于调试。
  - 表本身是普通 Rhai Map，改键 = 改一段字面量；P2 的默认值即 §4 键位表。
- **后续（预留，本次不做）——引擎级键位配置方案**：
  - **数据格式（与脚本表同构，可直接迁移）**：场景顶层可选 `input.bindings`（或独立 `input.json` 项目配置 + 用户配置叠加，优先级 默认 < 项目 < 用户）：
    ```json
    "input": {
      "camera": "script",
      "bindings": {
        "jump":  [ { "device": "key", "token": "j" }, { "device": "pad", "token": "a" } ],
        "move_x": [ { "device": "key", "token": "a", "scale": -1 }, { "device": "pad_axis", "token": "left_x" } ]
      }
    }
    ```
  - **运行时动作层**：`r3e-core` 输入模块按 `bindings` 每帧把物理快照归并为 `InputActions`（复用现有 `parse_key/parse_mouse_button/parse_pad_button/parse_pad_axis`）；`r3e-script` 暴露 `action_down/pressed/released/axis(name)`（**新增 4 个唯一命令 → 406→410，需同步 `cmd_spec`、`capabilities.json`、契约计数与基线**；另一个零命令方案是把绑定解析后以只读 JSON 暴露给脚本自行解析，但需额外命令读取，收益更低）。
  - **重绑定 UI/存档**：启动器/编辑器设置页读写用户配置（冲突检测、恢复默认、设备热插拔重连）；`action_*` 命中失败返回 false/0；旧场景无 `input.bindings` 时动作表为空，脚本原语 API 不受影响。
  - **迁移路径**：P2 脚本 `keymap()` 的「动作名 → 令牌列表」与 `input.bindings` 一一对应，未来把 `keymap()` 换成引擎动作表后，`action_*` 调用点与状态机零改动。

### 6.8 明确不改

- 不加新脚本命令名 / 新 RPC / 不改 `CharacterSpec` / 不改 `state_hash` 口径 / 不改 F11–F15 语义。
- 不改 `AirAnimation`/`AirTrack`；不改旧 AIR 夹具结果；不恢复根运动驱动；不做武器网格显隐/换挂点（G8）。
- 本次不实现引擎级键位动作层（`input.bindings` / `action_*` 命令）、不实现触屏摇杆并入输入（B2）、不把 `motions` 接入运行时位移；只落地脚本侧 `keymap` / `hero_data` 与 §6.5 相机接管。
- 不动 `scenes/greatsword_course.*` 与回放金标 `385482eb033d2964`；启动器无需改动。

## 7. 规范工程产物与复现

### 7.1 文件清单

| 文件 | 作用 | 阶段 |
|---|---|---|
| `crates/r3e-asset/src/air_normalize.rs`（新） | 单位/轴向自检与规范化（§6.1） | P1 |
| `crates/r3e-asset/src/air_types.rs`、`air_import.rs` | `notifies` / `motions` 镜像、校验、转换填充 `AssetExtensions` | P1b |
| `crates/r3e-asset/src/air_pack.rs`（新）+ `examples/air_pack_audit.rs` | 动作包审计：单位判定、骨架关键路径、115 规范动作覆盖、重复/Root 识别、notify/motion 计数 | P1/P1b |
| `crates/r3e-asset/src/asset_types.rs` | `AssetExtensions.anim_notifies / anim_motions` | P1b |
| `crates/r3e-core/src/scene/anim.rs` | `find_anim_clip` canonical 解析 | P1 |
| `crates/r3e-runtime/src/asset_scene.rs`、`asset_material_anims.rs` | 前缀去 `.air`；notify → 实例事件自动注入 | P1/P1b |
| `crates/r3e-script/src/api/character.rs`、`crates/r3e-core/src/cmd_spec/character.rs` | `character_step` 5 参重载（FP2） | P2 |
| `crates/r3e-core/src/scene.rs`、`r3e-doc` 校验、`r3e-runtime/src/app_input.rs`、`app_frame.rs`、`app_touch.rs` | 场景 `input.camera = "script"` 相机输入接管门控（§6.5，FP5-B） | P2 |
| `crates/r3e-script/tests/greatsword_controller.rs`（新） | 注入输入 + 替身控制器驱动真实参考脚本；`hero_data` / `keymap` 行为测试 | P2 |
| `scenes/greatsword_controller.r3e.json` | 可交互规范场景：课程地形 + `WeaponMaster_GreatSword.air.bin` 单资产 + `hero_ctrl` + 训练桩 + HUD 节点 + `"input": { "camera": "script" }` | P2 |
| `scenes/greatsword_controller.rhai` | 伴生脚本：`keymap` 声明式键位表 + `hero_data` 角色数据表 → 动作抽象 → 状态机（Common 走跑起停 / Idle / 跳跃 / 战斗…）→ 控制器步进 → 视觉同步 → 脚本相机（独占）/ HUD / 日志 | P2–P3 |
| `scenes/greatsword_controller_auto.r3e.json` | 仅 headless 巡检：主场景 + 隐藏节点 `auto_pilot`（x=1 开启自动演示），由主场景生成不手改 | P2 |
| `docs/ASSETS.md` | AIR 单位口径、动作包接入契约、AIR-T01 状态、`motions` 预留 | P1b |
| `xtask/tests_baseline.json` | 各阶段新增测试回写 | 各阶段 |

### 7.2 运行方式

1. **启动器（推荐）**：启动器 → 场景下拉选 `greatsword_controller` → 启动引擎（自动带入伴生脚本），按 §4 键位操作，HUD 显示状态 / 片段 / 位置 / 探针。
2. **命令行（真窗口）**：

```powershell
.\target\debug\r3e.exe scenes/greatsword_controller.r3e.json scenes/greatsword_controller.rhai --window-size 1280x720
```

3. **headless 自动巡检**（`auto_pilot` 触发内置序列：待机 → 起步走 → 跑 → 坡 → 台阶 → 桥 → 撞墙滑行 → 跳 → 闪 → 连招 → 防御受击 → 倒地/起身）：

```powershell
.\target\debug\r3e.exe scenes/greatsword_controller_auto.r3e.json scenes/greatsword_controller.rhai --headless-frames 1800
```

4. **动作包审计**：

```powershell
cargo run -p r3e-asset --example air_pack_audit -- assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin
```

> **资产依赖**：主资产 80.9 MB 本地未入仓（`assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin`）；缺失沿用告警，验收前确认存在。

## 8. 验收与测试预算

### 8.1 自动化测试

| 测试 | crate | 断言要点 | 数量（约） |
|---|---|---|---:|
| AIR 单位/轴向规范化 | `r3e-asset` | 正常声明不变；cm/Z-up 按 `source.native_*` 校正（节点/网格/动画/IBM/tail）；异常告警不崩；旧夹具不变 | +5 |
| AIR `notifies` / `motions` 契约 | `r3e-asset` | 解析/校验/映射 `AssetExtensions`；旧文件兼容；未知字段忽略；非法拒载 | +5 |
| 动作包审计 `air_pack` | `r3e-asset` | canonical 115 覆盖、77 重复识别、根位移统计、问题清单 | +3 |
| canonical 片段解析 | `r3e-core` | 前缀剥离 / ` (n)` 重复 / 大小写 / 精确优先 / 多义 None | +4 |
| `.air.bin` 前缀 + notify 自动事件 + 换包（第二前缀）canonical 切换 | `r3e-runtime` | 前缀 `WeaponMaster_GreatSword`；notify 目标帧进入 `anim_events`；两套前缀合成包同一脚本命中 | +4 |
| `character_step` 5 参重载（若批准） | `r3e-script` | `jump=true/false` 透传；4 参不变 | +2 |
| 参考脚本驱动（输入注入 + 替身控制器 + 合成 clip 表） | `r3e-script` | Idle=`Common_Idle`；W→`Common_Walk_Start→Loop`，松手→`Common_Walk_End→Idle`；Shift→`Common_Run_Start→Loop`；跳→`Common_Jump_Start→Loop→End`（按 `grounded` 落地）；闪→`Dodge_*` 位移窗；三连攻推进；防御切换；`R`→`Equip`/`Unarm` 回 Idle；无非法跳转 | +9 |
| `hero_data` / `keymap`（§6.6/§6.7） | `r3e-script` | 换一套 `hero_data` 假数据后 `wish_mag` 与 `anim_rate` 按预期变化（无硬编码）；改 `keymap` 令牌即换键并生效；重复绑定在 `on_start` 告警 | +2 |
| 场景相机接管 `input.camera`（§6.5，FP5-B） | `r3e-doc` / `r3e-core` / `r3e-runtime` | schema 校验（缺省/`script`/非法值）；场景 round-trip 保留字段且不进 `state_hash`；`camera="script"` 时 WASD/鼠标拖拽/滚轮/摇杆不写相机，`mouse_dx/dy` 与 `scroll()` 仍更新；`engine` 模式行为不变 | +4 |

合计约 **+38**（按阶段实际新增回写 `xtask/tests_baseline.json`）。

### 8.2 真资产巡检判据（`greatsword_controller_auto`，headless 1800 帧）

- 姿态与尺度：角色约 1.83 m 高、Y-up 站立；AABB 合理；无 NaN。
- 路径与状态：`Common_Idle` 待机 → 起步走/跑（含 Start→Loop→End）→ 16.7° 坡 → 三级台阶 → 静态桥面 → 撞墙（F14 滑行 + `blocked` 计次）→ 跳跃（`Common_Jump_*`，落地由 `grounded` 切 End）→ 闪避 / 连招 / 防御各 ≥1 次 → `Equip`/`Unarm` 各 1 次；日志含首尾帧号与状态序列。
- 质量探针：移动态与 Idle 的 `clamped = 0`、`max_error < 0.02`、`foot_error_over_limit = 0`、F13 穿透命中 = 0；空闲/战斗段记录不判失败（贴墙挥剑命中武器点属预期，单列）。
- 片段库：登记 192（或按 FP1 裁剪后数量）；115 规范动作调试浏览一轮（Tab 115 次）切换无失败；`air_pack_audit` 输出 115/115 覆盖。
- 换包测试：场景 `assets[].path` 换为另一前缀合成包，脚本照常运行（不硬编码前缀/实例/根节点名/动作集名）。

### 8.3 门禁与预算

| 门禁 | 预算 / 变化 |
|---|---|
| `cargo xtask verify` | 每阶段收口全绿（fmt / clippy / tests / 回放金标 / doc-gate / check-tests / lint-size / invariants） |
| 脚本命令 / RPC | **不变**：406 唯一名 / 106 RPC；FP2 批准仅 `character_step` 重载 +1 注册（420→421），`cmd_spec_contract.rs` 同步；`docs/capabilities.json` 不变 |
| `xtask/tests_baseline.json` | 按 §8.1 分阶段 +N 回写 |
| `lint-size` | 新增文件 ≤ 800 行；不新增 `size_debt`、不抬阈值；`air_import.rs` 改动拆新模块控制 |
| 文档 | `docs/ASSETS.md` AIR 章节更新（单位契约、AIR-T01 状态、`motions` 预留）；本方案补阶段收口记录 |
| 回放金标 `385482eb033d2964` | 不变（新逻辑只在 AIR 错标/新字段路径生效；场景 `input` 字段缺省不序列化、不进 `state_hash`） |

## 9. 分阶段实施顺序

| 阶段 | 内容 | 退出条件（可验收） |
|---|---|---|
| **P0 勘测与标定（只读 + 临时脚本）** | 用 `air_probe` + 临时脚本导出《动作标定表》：115 规范动作时长 / 轨数 / 根位移净量与峰值速度 / ` (2)` Root 识别；Idle + Common 走/跑/冲刺/Strafe 各向 `ground_offset` 扫描；整场景（AIR 包 + 地形 + 控制器）启动耗时 / 内存；核对 `Slide_B` 基础名根位移、`Equip/Unarm` 武器语义（G8）、F13 武器点、跳跃时序 | 标定表与审计基线成文；零代码改动；临时脚本清理 |
| **P1 AIR 接入规范化与契约（G1+G2+G3）** | `air_normalize.rs` 单位/轴向自检校正；前缀去 `.air`；`find_anim_clip` canonical 解析；`air_pack` 审计 + `air_pack_audit` 示例；`docs/ASSETS.md` 契约章节；测试 +12 | `air_pack_audit` 输出「校正 cm/Z-up→m/Y-up、192 片段（115 基础 + 77 `(2)`）、覆盖 115/115、notify/motion 0（预留）」；引擎加载角色 ~1.83 m Y-up；旧 AIR 回归不变；`verify` 全绿 |
| **P1b 动作元数据预留（G4）** | AIR `notifies`/`motions` 镜像与校验；`AssetExtensions` 落点；notify 自动转帧事件；审计输出计数；夹具与测试 +5；文档更新 AIR-T01 / `motions` | 含 notify/motion 的合成 AIR 通过审计并在目标帧触发 `anim_events`；无字段旧包兼容；`verify` 全绿 |
| **P2 控制器与输入（规范工程主体）** | `greatsword_controller` 场景（AIR 单资产 + `"input": { "camera": "script" }`）+ 脚本：`keymap` 声明式键位表 + 动作抽象、`hero_data` 角色数据表、`Common_Idle`、Walk/Run 起停三段、Sprint、Jump（Common + FP2 5 参重载）、Dodge、Slide、Attack 基础、Defense、Hit、Die_1、Equip/Unarm 基础、双节点控制器、脚本独占相机（§6.5）、HUD；集成测试 +13~15；auto 巡检场景 | 启动器一键可玩；`camera="script"` 下无内置相机偏移（拖拽/滚轮/摇杆不写相机，鼠标/滚轮读数正常）；headless 巡检日志与探针达标；集成测试通过；`verify` 全绿 |
| **P3 动作全量化与 notify 实用化** | 补全 115 规范动作：Strafe 八向锁定模式 + Turn、旧 `Jump_*`、`Slide_{F,B,L,R}`、`Run_Sprint`、连招派生全链、Focus、Whirlwind、SP、处决、受击/倒地/死亡扩展；取消与命中窗口由 notify/事件驱动；从 ` (2)` Root 片段离线提取 `motions` 示例数据（验证数据链路，不接运行时）；可选 2D 混合空间 / 层遮罩增强 | 115/115 可播可绑；事件窗口正确；`air_pack_audit` 展示 motions 预留数据；`verify` 全绿 |
| **P4 收口** | 文档收口（方案状态、实施记录、ASSETS.md）；可选增强另立项（B2 触屏摇杆并入输入、引擎级 `input.bindings` + `action_*` 命令与重绑定 UI、FP6-B 速度字段、G8 武器挂点/显隐）；清理临时夹具 | 文档与 `scenes/` 一致；`verify` 全绿 |

## 10. 风险与回滚

| 风险 | 表现 | 缓解 / 回滚 |
|---|---|---|
| 单位/轴向自动校正误伤正常包 | 正常 AIR 被缩放/旋转 | 只在「声明与源元数据不自洽且源元数据可自洽解释几何」时校正；旧 fixture 逐字节回归；大/小体型角色按尺度比判定不按绝对身高 |
| 校正公式手性错误（前向镜像） | 角色镜像 / 剑在左手 | 用 `Strafe_Walk_F` 根位移朝 +Z、`thigh_l` 在 +X、身高 ≈1.83 m 硬断言锁定；P0 先离线验证 |
| `.air.bin` 前缀改动破坏既有引用 | 旧场景找不到节点 | 只对 `.air.json/.air.bin` 去 `.air`；普通扩展名不动；老场景回归 |
| canonical 解析歧义（含新增 `Common_*`） | 命中错误片段 | 精确名优先；` (n)` 副本不作 canonical 首选；多义返回 `None`；测试锁定 |
| 192 片段注册 / 切换性能与内存 | 启动卡顿 / 切片段慢 | `air_probe` 实测 563 ms；P0 复测整场景内存；超标由 FP1-B 裁剪 ` (2)` |
| notify 自动注入与手写 events 冲突 | 同帧重复触发 | 手写 `events` 优先；同片段同帧同名去重；测试锁定；审计列来源 |
| 双仓漂移（插件未出 notify/motions/正确 units） | 更新后的包仍错标且无预留段 | 引擎自检兜底 + 审计告警 + 契约文档；插件侧更新列为外部并行事项 |
| IK 标定 / Common 起停时序 / 长片段 | 脚滑、穿地、动作卡住 | P0 全量标定（Idle/Common/Strafe）；按 `grounded` 与窗口裁剪；非移动态清 IK |
| `Equip`/`Unarm` 不改变武器外观（G8） | 收剑后剑仍在手 | 首版仅作过渡演示并文档说明；P0 确认实际动作内容；显隐/换挂点另立项 |
| F13 武器点贴墙误报 | 战斗段穿透命中 | 验收分状态：移动/Idle 段必须干净，战斗段空旷区测，贴墙只记录 |
| 相机接管门控漏路径 | `camera="script"` 下仍有拖拽/滚轮/触屏残留偏移 | §6.5 门控清单逐项单测：`apply_camera_input`、`handle_cursor_moved` 环绕/平移、滚轮缩放、触屏手势；鼠标快照仍更新 |
| `hero_data` / `keymap` 脚本约束 | Rhai 函数内取表成本 / 冲突绑定 | `hero_data`、`keymap` 结构简单、每帧调用开销可忽略；`on_start` 做令牌语法与冲突校验并日志告警；两套假数据测试锁定依赖方向 |
| Rhai 限制（无模块、函数内看不到顶层变量、复杂度上限） | 维护难 / 报错 | 状态每帧从场景/输入重算；累计量放隐藏节点；字符串拼接拆段；脚本函数化 |
| 资产未入仓导致他机不可复现 | 场景空壳 | 沿用 D5=A：缺失告警 + 文档标注；交互逻辑用替身 clip 测试，真资产巡检本地留档 |

## 11. 拍板结论（2026-12-26 已定稿）

| 编号 | 议题 | 决定 | 补充要求 / 落地方式 |
|---|---|---|---|
| **FP1** | 192 片段导入策略 | **A 全量导入**（192 全登记；77 个 ` (2)` Root 副本不绑状态机，供标定/未来 motion 源） | 按推荐；P0 实测整场景内存超标时退 B（仅改导入过滤一处） |
| **FP2** | 跳跃实现 | **A `character_step` 5 参重载**（`jump`），用求解器现成抛物线（顶点 0.9 m / 滞空 0.6 s） | **保留「用游戏角色数据计算」接口**：求解器常量、速度、跳跃参数统一收进 `hero_data`（§6.6），5 参重载保留后续数据驱动重载的扩展位；`Common_Jump_*` 按 `grounded` 切 End |
| **FP3** | 键盘键位 | **A `Space` 保留引擎暂停，跳跃用 `J`**（触屏按钮注入 `Space` 脚本同时认） | **预留键位可配置**：P2 用声明式 `keymap()` 表 + `action_down/pressed/released/axis(name)` 动作抽象，状态机不写物理键名；引擎级 `input.bindings` + `action_*` 的方案见 §6.7（本次不实现） |
| **FP4** | 首版动作覆盖 | **A 核心约 34 条先跑通**（Common 待机/走跑起停/冲刺/跳 + Equip/Unarm + 闪避/滑铲 + 基础连招/防御/受击/死亡），P3 补全 115 | 按推荐；调试浏览键在 P2 覆盖全量 115 可播性 |
| **FP5** | 内置相机输入耦合 | **B 场景级相机输入接管**（改选，更完善更全面）：场景声明 `"input": { "camera": "script" }`，关闭全部内置相机输入（`apply_camera_input` / 鼠标拖拽环绕平移 / 滚轮缩放 / 触屏相机手势与摇杆），输入快照（`mouse_dx/dy`、`scroll()`）仍供脚本读取；脚本独占 `camera(...)`，无 1 帧偏移、无双倍灵敏度 | 详见 §6.5：字段默认缺省不序列化、不进 `state_hash`、round-trip 保留；门控含 `app_frame/app_input/app_touch`；触屏摇杆并入脚本输入列 B2 预留（方案 1 零新命令：合成到 `pad` 轴；方案 2 新命令，本次不做）；引擎全局快捷键不变（与 FP3=A 一致） |
| **FP6** | 速度匹配 | **A 接受 `move_speed=4.5` 上限 + wish/`set_anim_speed` 匹配**：Walk 2.18（wish 0.48 零脚滑）、Run 4.5（片段 4.95，速率 0.91）、Sprint 4.5（片段 10.76，速率 0.42，首版作可选展示档） | **保留「用游戏角色数据计算」接口**：`desired_speed`、`clip_speed`、`anim_rate = desired/clip_speed`、`wish_mag = desired/solver.move_speed` 全部由 `hero_data`（§6.6）推导；未来 `CharacterSpec` 暴露 `move_speed/jump_speed/gravity` 或 AIR `motions` 自动生成时状态机零改动 |
| **FP7** | 错标单位包的处理 | **A 引擎自检 + 按 `source.native_*` 校正 + 审计告警**（判据是声明与源元数据/几何是否自洽，不按绝对身高；保证同批打包直接可用） | 按推荐；打包插件后续同批修正 `units`；审计提供严格模式供 CI |
| **FP8** | AIR notify 与场景事件的关系 | **A `notifies` 自动按 `fps` 转帧事件并入实例事件表**，与手写 `events` 合并（手写优先、同帧同名去重） | 按推荐；新包仍无 notify 字段，P1b 用 fixture 锁契约，P3 用其驱动取消/命中窗口 |

> **未提及项（FP1/FP4/FP7/FP8）均按原推荐执行。** 全部决定对应的引擎改动为 4 处：AIR 规范化（含 notify/motion 预留）、canonical 片段解析 + `.air` 前缀、`character_step` 5 参重载、场景 `input.camera` 字段与输入门控；脚本侧新增 `hero_data` 与 `keymap` 两张声明式表。唯一命令名 406 不变、RPC 106 不变、回放金标不变、不改 `CharacterSpec`。

## 12. 明确不做（本工程范围外）

- 不改引擎全局快捷键（FP3=A：`Space` 仍暂停）；触屏摇杆 / 触摸视角并入脚本输入本次不做（B2 预留，§6.5）；不做网络 / 存档 / 多角色 / AI 战斗。
- 不新增 RPC、不改 `commands` 面结构、不扩充 `CharacterSpec`（FP6=A；未来扩展路径见 §6.6）。本次不实现引擎级键位动作层（`input.bindings` / `action_*` 新命令 / 重绑定 UI），只在 P2 落地脚本侧声明式 `keymap` 并保留 §6.7 方案。
- 不改 `AirAnimation` / `AirTrack` 既有签名；不升 `AIR_VERSION`；不消费 `motions` 做运行时位移（留给 M3 位移执行层，遵守 F07 / §18.14）。
- 不修改外部插件 `ai-ide asset3d`（D 盘仓库）；不提交 `assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin`（本地 80.9 MB 资产）。
- 不为 `Equip/Unarm` 做武器网格显隐 / 换挂点（G8）；不动 `scenes/greatsword_course.*` 与 F11–F15 探针口径；不把 77 个 ` (2)` Root 副本绑进控制状态机。

## 13. 决策项详解（背景 / 各选项收益与弊端 / 推荐理由）

> **说明**：本节是拍板前的分析存档，**最终结论以 §11 为准**。与推荐不同的只有 **FP5 已改选 B**；FP2/FP3/FP6 在推荐 A 基础上补充了预留设计要求（§6.6 / §6.7）；其余按推荐。文末小结表已同步为最终决定。

### FP1 192 片段导入策略（全量 / 过滤 ` (2)` / 懒加载）

**背景**：最新包 192 片段 = 115 规范动作 + 77 个 ` (2)` Root 副本；`air_probe` debug 实测解析 + 转换 563 ms（不含场景 spawn 与内存峰值，P0 复测）。Root 副本不进控制状态机，但它是各动作根位移曲线的原始数据源（未来 `motions` 提取、Inplace 对照校验；新增 Common 套也是靠 `(2)` 才拿到精确步速 2.18 / 4.95 / 10.76 m/s）。

- **A 全量导入（推荐）**
  - 收益：一次导入持有全部数据，P0 标定、`motions` 提取、Inplace/Root 对照都无需再读原包；审计可展示 192 全量与 115 规范视图；不会出现过滤规则误删未来数据；实现最简单（现有 `spawn_asset_anim` 不变）。
  - 弊端：片段数多 77（+67%），内存与注册量更大（P0 实测超标转 B）；`anim_clips` 调试列表混入含空格括号的 ` (2)` 名（含新增 `Common_* (2)`）；canonical 解析须处理重复名（§6.2 已设计）。
- **B 导入期过滤 ` (2)`（仅 115 条）**
  - 收益：内存/注册量降约 40%；`anim_clips` 即规范动作表；canonical 无重复歧义；调试浏览不会误点 Root 副本。
  - 弊端：P0 标定与 `motions` 提取要绕开引擎另读原包（离线脚本/审计工具可直接读 AIR JSON，可接受）；过滤规则写死在导入期，若别的包用 ` (n)` 表非重复含义会被误删；将来要放开 Root 数据/玩法需再加开关；需改转换路径并向用户解释「包有 192 为何登记 115」。
- **C 懒加载**
  - 收益：启动只解析少量片段，首屏最快。
  - 弊端：需新按需机制（可能牵动命令面/场景配置），首次切片段卡顿；对 563 ms 的导入成本属过度设计。

**推荐 A**：563 ms 已被实测证明可接受；保留 Root 数据（标定、未来 `motions`）价值大；P0 内存超标再退 B（只改一处过滤）。

### FP2 跳跃实现（5 参重载 / flight+hover / 不做）

**背景**：求解器支持 `MoveIntent.jump`（`jump_speed=6.0`、`gravity=-20.0` → 顶点 0.9 m、滞空 0.6 s），但脚本层 [api/character.rs](file:///e:/re/crates/r3e-script/src/api/character.rs) 把 `jump` 硬编码为 `false`，现有脚本 API 起不了跳；新包默认跳 `Common_Jump_Start` 0.883 s 比物理滞空长，落地收势 `Common_Jump_End` 0.483 s 较短。

- **A `character_step` 5 参重载（推荐）**
  - 收益：复用完整跳跃物理（起跳、空中水平控制、落地与坡/台阶/桥面/静态支撑交互全走同一控制器端口）；4 参版与 RPC 不动，唯一命令名不变（406），仅注册 420→421 + 文档计数/测试；落地时序天然由 `grounded` 驱动 `Common_Jump_End`。
  - 弊端：需动 `r3e-script` + `cmd_spec/character.rs` + `cmd_spec_contract.rs` 计数；跳跃高度/滞空固定（除非 FP6-B）；`Common_Jump_Start` 0.883 s 需脚本提前切 Loop（0.3 s/顶点），不能盲播。
- **B 复用 `character_mode("flying")` + `character_hover`**
  - 收益：零命令面改动；hover 还能顺带做浮空/二段跳/飞行。
  - 弊端：弹簧升降而非重力抛物线，手感飘；模式切换有过渡混合，飞行语义与坡/贴地不同，落地切回 walking 易沉降穿插；脚本要维护模式状态机，复杂度更高且挡住后续真跳跃需求。
- **C 首版不做物理跳跃**
  - 收益：范围最小，P2 更快闭环。
  - 弊端：`Common_Jump_*` 三个动作无法真实表现（原地播或跳过），按跳无位移反馈；后续补要回头改状态机、测试、巡检与键位。

**推荐 A**：收益最大、改动可控（一行透传 + 文档计数），物理语义可供后续所有动作包复用。

### FP3 键盘键位（`Space` 保留暂停 + 跳跃 `J` / 暂停改 `P`）

**背景**：`app_input.rs::handle_key` 硬编码 `Space` 暂停、`F2` 保存、`F5` 重载、`Esc` 退出，手柄 `Start` 暂停、`Back` 重载；触屏按钮 0 直接把 `Space` 注入键盘表（不走快捷键），脚本 `key_down("space")` 能读到。

- **A `Space` 保留暂停，跳跃 `J`（推荐）**
  - 收益：不动引擎全局行为，既有场景/文档/习惯/测试零影响；触屏跳跃按钮自然可用（脚本同时认 `space` 与 `J`）；`J/K/C/U/I/O/R/V/F/1-6/Tab` 与移动、鼠标、`E/Q`、`F2/F5`、手柄内置键全错开。
  - 弊端：键盘用户按直觉按 `Space` 会暂停而非跳跃，需 HUD 提示；「触屏 Space=跳、键盘 Space=暂停」语义不同，要文档解释；键位不完全符合主流默认。
- **B 全局暂停挪到 `P`，`Space` 让给跳跃**
  - 收益：符合直觉，键盘/触屏统一为「Space=跳」。
  - 弊端：改引擎级全局快捷键，影响所有场景/启动器/文档/习惯/测试，还要排查 `P` 是否与其他工具冲突；触屏按钮 1 的暂停逻辑仍独立；跨项目行为变更的回归/沟通成本大于收益。

**推荐 A**：不为单个样例去改全局行为；若未来做专门的「游戏输入模式」，再整体规划快捷键重映射。

### FP4 首版动作覆盖（核心约 34 条 / 一次全绑 115 条）

**背景**：更新后 115 条规范动作里，新增 Common 套已把「待机 + 走/跑起停 + 冲刺 + 跳」标准移动闭环补齐；其余大量为 0.2–4.3 s 独立战斗动作，每条要定义进入条件、位移窗口、取消窗口、IK 策略、探针预期；Rhai 还有无模块、函数内不可见顶层变量、表达式复杂度上限等限制。

- **A 核心约 34 条先跑通，P3 补全 115（推荐）**
  - 收益：P2 即交付完整可玩闭环（`Common_Idle` → Walk/Run 起停三段 → 跳/闪/滑 → 基础连招/防御/受击/死亡 → Equip/Unarm），把状态机架构、起停切换、跳跃时序、IK 切换风险前置暴露；测试与巡检范围可控，容易在 P2 收口打绿 `verify`；其余动作在架构稳定后本质是数据表扩展。
  - 弊端：Strafe 八向锁定模式、Turn、旧 `Jump_*`、方向滑铲、`Run_Sprint`、连招派生、Focus/Whirlwind/SP/处决/倒地/其余死亡要到 P3 才绑键，P2 阶段体验不完整；需要 P3 再投入一轮；若验收要求「一次性 115 条全可玩」需等 P3。
- **B 一次绑全 115 条**
  - 收益：一次交付全量可玩，无需二次迭代；键位表/事件表一次定义完。
  - 弊端：P2 工作量与调参面成倍增加（长动作的取消窗、位移窗、命中帧、IK、F13 期望逐条定）；核心闭环问题与长尾动作问题混杂难定位；脚本更臃肿（Rhai 限制）；若 P2 中跳跃/相机方案需调整，返工面大。

**推荐 A**：先保证架构闭环 + 门禁全绿；调试浏览键在 P2 已能验证 115 条全部可播；但如果你更看重「打开就能玩到八向侧移/全部连招」，也可选 B（P2 工期与测试范围相应扩大）。

### FP5 内置相机输入耦合（接受偏移 / 加场景级开关）——**已拍板改选 B**

> **最终决定**：B（场景级相机输入接管，完善版：关闭全部内置相机输入路径 + 输入快照仍可读 + 触屏 B2 预留），设计见 §6.5；下述 A 的分析保留作对比。

**背景**：每帧顺序「脚本 `on_update` → `apply_camera_input`」，内置相机输入会读 WASD / 方向键 / 左摇杆 / 触屏摇杆 / 右摇杆 / 扳机 / E/Q，把平移或环绕叠加到当前相机；脚本每帧 `camera(...)` 重设后残留一帧（约 `6 m/s × 1/60 ≈ 0.10 m`，不累积）；右摇杆会让相机比脚本设定略快；触屏摇杆能推相机但脚本读不到（角色不动）。

- **A 接受，首版不加开关（推荐）**
  - 收益：零引擎/命令面改动，风险最低、落地最快；相机跟随/缩放/俯仰仍由脚本全控；偏移约 10 cm 不累积，不影响穿行与探针判据。
  - 弊端：WASD 移动时镜头轻微前偏；右摇杆视角略快（脚本可降灵敏度近似抵消）；鼠标左/右键拖动有一帧扰动；触屏摇杆「画面动角色不动」的割裂仍在。
- **B 新增场景级开关关闭内置 `apply_camera_input`**
  - 收益：脚本完全接管相机输入，无偏移/无双倍；可顺带把触屏摇杆/右摇杆语义让给脚本（为触屏移动铺路）；语义干净可复用。
  - 弊端：动 `SceneFile`/`Scene` 字段（schema、文档、校验、默认不进 state_hash / 回放金标兼容）、`app_frame` 分支与测试，影响面从脚本扩到核心场景模型与输入层；首版收益仅为消除 0.1 m，性价比低。

**推荐 A**：先接受已量化的轻微偏移并写入文档；P4 或出现明确 3C 需求再考虑 B。

### FP6 速度匹配（接受 4.5 上限 + 动画速率 / 扩展 `CharacterSpec`）

**背景**：求解器 `move_speed` 固定 4.5 m/s，脚本只能用 wish 幅度降速不能超速。本次更新后根位移实测：`Common_Walk_Loop` 2.18 m/s、`Common_Run_Loop` 4.95 m/s、`Common_Sprint` 10.76 m/s、`Strafe_Walk_F` 1.74、`Strafe_Run_F` 5.30、`Run_Sprint` 8.10、`Slide_F` 4.39、`Dodge_F` 均 4.07、`Combo_Attack01` 1.52。

- **A 接受 4.5 上限，用 wish + `set_anim_speed` 匹配（推荐）**
  - 收益：零引擎/schema/命令改动，不碰 `CharacterSpec`、`state_hash`、回放；Common 走档 wish 0.48 = 2.18 m/s **零脚滑且动画原速**；Common 跑档 4.5 / 4.95 → 动画速率 0.91（只慢 9%，几乎贴合，零脚滑）；Sprint 4.5 / 10.76 → 速率 0.42 仍然无脚滑，但推进比设计慢 58%，观感偏慢，首版可降级为「可选展示档/调试」，主线用走/跑两档；倍率集中在脚本一张表，换包只重标。
  - 弊端：Sprint（以及后续 `Run_Sprint`）达不到设计速度，速度感打折；换用不同步频的动作包需要重标速率表；做不出 2.18 / 4.95 / 10.76 的明显三档差。
- **B 扩展 `CharacterSpec` 暴露 `move_speed`（可选含 `jump_speed`）**
  - 收益：三档精确等于动作设计值（2.18 / 4.95 / 10.76），动画原速零脚滑，手感最还原；可做配置表复用于其他动作包。
  - 弊端：牵动核心数据模型（`CharacterSpec` 字段 + 校验 + 文档 + `character_create` 参数或新命令 → 命令面/能力计数/cmd_spec/capabilities.json/RPC 编辑器接口全部联动）；可能影响 `state_hash` 与回放金标；10.76 m/s 对台阶/障碍/胶囊半径/穿透判据都要重新标定，回归面最大；属独立小项目。

**推荐 A**：跑档差距已缩到 9%（动画速率 0.91 解决），走档零差距；唯一明显的是 Sprint，首版按可选展示档处理；若验收明确要求真实冲刺速度，再把 B 立项。

### FP7 错标单位包的处理（引擎校正+告警 / 拒载重导）

**背景**：更新后的包仍声明 `meters_per_unit=1.0 / up_axis=+Y / front_axis=+Z`，实际数据是厘米 +Z-up（前向 -Y），`source.native_unit_meters=0.01 / native_up_axis=+Z` 与数据一致；引擎当前不消费 `units`；同批「使用这一套动作」的其他打包产物大概率同病。

- **A 引擎自检 + 按 `source.native_*` 校正 + 审计告警（推荐）**
  - 收益：当前包与后续同批包**无需重导即可直接进引擎**，契合「其他打包完成的顺利接入」；判据只读包内自带元数据与几何是否自洽（声明尺度 vs `source` 尺度、最长跨度方向 vs `up_axis`/`native_up_axis`），不依赖绝对身高，不会误伤 20 m 大型或 0.5 m 小型角色；审计明示 `unit_mismatch`，不静默；插件修好后自动走声明正确路径。
  - 弊端：引擎多一段容错逻辑与坐标变换（缩放 × 轴/手性旋转要作用到节点、网格、法线/切线、动画平移与旋转四元数、IBM、tail、morph），实现与验证成本集中在 P1；手性/前向公式写错会镜像或背向，需硬断言锁死（`thigh_l` 在 +X、`Strafe_Walk_F` 根位移朝 +Z、身高 ≈1.83 m、AABB 合理）；数据源头的正确 `units` 仍需插件同批输出（外部依赖不消失但不阻塞）。
- **B 拒载，要求打包工具重导**
  - 收益：引擎语义最纯，不隐式修正，符合「宁可报错也不猜」；强制数据源头毕业。
  - 弊端：当前包与同批已打包产物全部无法直接用，接入被外部插件更新阻塞；错误提示对用户不友好；「保证其他打包完成的顺利接入」落空，P1/P2 都要等重导；以后出现类似错配仍无防线。

**推荐 A**：确定性自检（非猜测）+ 硬断言 + 审计告警，兼顾兼容与可解释；B 的严格性可作为审计工具的严格模式供 CI 使用。

### FP8 AIR notify 与场景事件的关系（自动并入事件表 / 只落数据）

**背景**：现有事件通道是 `assets[].anim.events`（帧号 + 名称 + payload + `clip` 过滤）→ `anim_events(inst)`；AIR 侧预留 `notifies`（clip + 秒 + 名称 + payload）。新包仍无 notify 字段，P1b 用 fixture 落契约；P3 真正靠它驱动连招取消/命中点。

- **A 自动按 `fps` 转帧事件并入实例事件表（推荐）**
  - 收益：零新命令，`anim_events` 即插即用；动作包自带的取消窗口/命中点直接驱动脚本，换包无需重写事件表；P3 不用手算帧号；预留数据立刻有真实用途；与手写 `events` 合并（手写优先、同片段同帧同名去重）兼顾灵活。
  - 弊端：秒→整数帧按 `decl.fps` 四舍五入有 ≤0.5 帧误差（亚帧判定需求未来给事件加可选秒字段）；合并/去重规则要写清并有测试；事件表变大（遍历量仍小）；事件来自两处，HUD/审计要能区分来源；`decl.fps` 配错会错帧（测试/文档约束）。
- **B 只落数据，不自动触发**
  - 收益：运行时行为零变化、风险最低；数据层独立可测；未来可自由设计消费方式。
  - 弊端：参考工程里 notify 用不起来（脚本无法读 `AssetExtensions`，除非新增命令/RPC，反而扩大范围）；P3 仍要手写场景 `events` 帧号表；「预留」退化为只存不用，后续补转换仍要动同一段代码。

**推荐 A**：成本是确定的转换 + 合并规则，收益是 notify 预留立刻可验证、可复用且不新增命令面。

### 最终决定与影响面小结（已拍板）

| 选择 | 决定 | 直接成本 | 影响范围 |
|---|---|---|---|
| FP1 | A 全量导入 192 | P0 实测内存；已测 563 ms 解析 | 无额外改动（现有行为） |
| FP2 | A 5 参重载 + `hero_data` 数据接口 | +1 注册 + 文档计数 + 2 测试；脚本数据表 | `r3e-script`、`cmd_spec`（唯一命令名不变）；§6.6 |
| FP3 | A `Space` 暂停 + `J` 跳 + `keymap` 可配置预留 | 脚本声明式键位表 + 动作抽象；引擎级方案只入文档 | 无引擎改动；§6.7 |
| FP4 | A 核心约 34 条先闭环 | P3 补 81 条绑定 | 脚本数据表 + 测试 |
| FP5 | **B 场景级相机输入接管**（`input.camera="script"`） | 场景字段 + 三类输入门控 + 测试 +4；B2 触屏预留只入方案 | `r3e-core` 场景模型、`r3e-doc`、`r3e-runtime` 输入层；§6.5 |
| FP6 | A 速率匹配 + `hero_data` 数据接口 | 脚本速度/速率表 + P0 标定 | 无引擎改动；§6.6 |
| FP7 | A 引擎校正 + 告警 | `air_normalize.rs` + 全项变换测试 | `r3e-asset`（独立模块） |
| FP8 | A notify 自动进事件表 | 转帧 + 合并规则 + 测试 | `r3e-asset`、`r3e-runtime`（无新命令） |

最终引擎改动为四处：**AIR 规范化（含 notify/motion 预留）**、**canonical 片段解析 + 前缀**、**`character_step` 5 参重载**、**场景 `input.camera` 字段与输入门控（FP5-B）**；脚本侧新增 `hero_data` 与 `keymap` 两张声明式表；命令唯一名 406 不变、RPC 106 不变、回放金标不变、不改 `CharacterSpec`。测试预算约 +38。

## 14. P0 勘测与标定表（2026-12-26 实测，已完成）

> **方法**：离线只读解析 `WeaponMaster_GreatSword.air.bin`（AIRB v1 / air v2；meta JSON 79.7 MB + 几何 blob 1.19 MB）：节点本地 TRS 沿父链 FK、蒙皮从 blob 解出（顶点/关节槽/权重）、动画根轨与腿链按 **60 Hz** 采样（每片段 ≥8 采样点）。源空间 `(cm, +Z-up, 前向 -Y)` → 引擎约定 `(m, +Y-up, +Z front)` 的换算为 `(x, y, z) → (x, z, -y) × 0.01`。临时脚本已清理，零代码改动。

### 14.1 实测事实（修正 v4 §1.1 三处表述）

1. **根旋转并非全程不变**：`Turn_L90/R90` 根旋转 90°、`Turn_L180/R180` 180°、`Attack_Executed2` / `Attack_Execution2` 180°（共 6 个 canonical，基础名与 ` (2)` 同步）；其余 109 条 root 旋转变化 ≤0.1°。→ P3 接入 `Turn_*` / 处决 180° 片段时，需决定脚本 yaw 与动画根旋转的叠加/接管（基础名 `Turn_*` 根位移为 0，旋转在 root 骨上）。
2. **`Common_Jump_Start` / `Jump_Start` 的 ` (2)` 根运动是垂直弧**：水平净位移 0；`Common_Jump_Start (2)` 垂直路径 5.18 m（顶点约 2.59 m、净 0、峰值 23.49 m/s），`Jump_Start (2)` 路径 3.67 m、峰值 21.79 m/s。基础名原地版因此保留深蹲（`pelvis` 世界 y 最低 0.52 m）与 0.18–0.44 s 脚底低于局部原点（脚踝最低 -0.21 m、脚掌最低 -0.37 m）——起跳动画本身假设根的垂直抬升；物理跳跃 0.6 s / 0.9 m 弧线在 0.15 s 已抬升 0.68 m、0.3 s 达顶点 0.90 m，足以覆盖该下沉；跳跃期 IK 关闭（§5.3）不校正脚底。
3. **基础名自带根位移确认**：除 `Slide_B`（0.917 s / 3.500 m 后退 / 峰值 8.61 m/s）外，Root 独占的 38 个战斗动作（连招/蓄力/旋风/SP/处决/`Run_Sprint`）基础名即 Root 版、自带根位移；其余移动/闪避/滑步/跳跃/转向/受击/防御/死亡/倒地/Common 全套/Equip/Unarm 的基础名根位移为 0。基础名带水平根位移共 **35 条**，` (2)` 77 条中 64 条带水平根位移、13 条水平根位移 ≈0（其中 9 条完全静止、4 条仅有垂直 / 小幅摆动路径：`Common_Jump_Start`、`Defense_Hit`、`Jump_Start`、`Turn_L180`）。
4. **片段/轨道**：192 = 115 基础名 + 77 ` (2)`；每条 204 轨（68 节点 × TRS）。7 个无轨道节点：0（匿名根）、1/3（资产根）、46 `weapon_l`、52 `weapon_r`、73 胸标、74 剑网格。`weapon_l/r` 绑定位置 `(0.566, 1.117, ∓0.003)` m，与 `hand_l/r` 重合（挂点偏移 < 1 mm）。
5. **绑定姿态与几何（引擎约定）**：身高 **1.8253 m**（人体网格 y 0.000–1.825）；脚踝 y **0.1347 m**；脚掌厚度 **0.1350 m**（F09 口径：`foot` 关节权重 >0.5 顶点最低 y = -0.0004）；脚掌球部 y 0.0281 m；腿长（thigh→calf→foot 世界距离和）**0.8277 m**；人体网格 AABB `x ±0.693 / y 0–1.825 / z -0.220..0.148`；大剑网格 AABB `x -0.992..0.844 / y 0.755..2.299 / z -0.911..0.282`（≈1.84 × 1.54 × 1.19 m，自右手向左后上方伸出）。`thigh_l` 绑定世界 x ≈ **+0.09 m（+X）**、`pelvis` y 0.968 m。
6. **单位/轴向的真实落点（P1 设计依据）**：节点 0 已自带 `scale=(0.01,0.01,0.01)`、`rotation=(-√½,0,0,√½)`（绕 X -90°），所以**节点层级、动画局部 TRS、逆绑定矩阵经节点链已是引擎约定（m / +Y up / +Z front；节点 0 局部空间仍是源 cm/Z-up）**；但**网格顶点/法线/morph/AABB 仍停在源空间 cm、Z-up、前向 -Y**（原始 AABB z∈[-0.038,182.53]）。P1 规范化按「骨架世界 vs 网格几何自洽」判定：本包只需对网格几何施加 `S:(x,y,z)→(x,z,-y)×0.01`（顶点/法线/morph/AABB），节点/动画/IBM 不再重复变换；对未烘焙 node0 换算的同批包则骨架侧与网格侧同乘 S。硬断言：校正后身高 ≈1.825 m、AABB 合理、`thigh_l` 在 +X、`Strafe_Walk_F (2)` 根位移 +Z、`Common_Walk_Loop (2)` 根位移 +Z 2.217 m。
7. **加载耗时**：debug `air_probe`（热缓存）**322 ms** 读通 192 片段（冷启动曾测 563 ms）；整场景（AIR + 地形 + 控制器）启动耗时与进程内存于 P2 真场景巡检实测记录。
8. **Equip / Unarm 武器语义（G8 确认）**：全部动画仅有 `translation/rotation/scale` 三类轨道（无网格可见性轨道）；`Equip` / `Unarm` 的 204 轨不含 `weapon_l/r`、`weapon_r`、剑网格节点与资产根；剑网格 `GreatSword01_M` 恒随 skin 0 变形显示（挂节点 3）。→ `Equip/Unarm` 只是姿态手势；P2 只作单次过渡动作演示，不做武器显隐/换挂点（沿用 §6.8）。
9. **F13 武器点**：`weapon_l/r` 与手部重合，但剑网格自手部伸出 1.5 m+；探针把 `weapon_l/r` 记 WeaponTip 并采样蒙皮极值顶点 → 贴墙挥剑必命中；验收按 §5.3 分档（移动/Idle 必须 0，战斗段空旷测）。
10. **跳跃时序**：求解器 `jump_speed=6.0 / gravity=-20.0` → 顶点 0.9 m、滞空 0.6 s（`t_apex=0.3 s`）；`Common_Jump_Start` 0.883 s、`Common_Jump_Loop` 2.417 s、`Common_Jump_End` 0.483 s。P2 规则：起跳当帧 `jump=true`；`t ≥ 0.3 s`（顶点）切 Loop；`grounded` 为权威立即切 End；旧 `Jump_*`（0.850/0.817/0.850）留 P3。`Common_Jump_End` 基础名脚底最高 0.27/0.65 m（收势有单脚后摆），落地帧由 `grounded` 控制。

### 14.2 全量 115 规范动作标定表

> 列说明：`基础名根位移` = 基础（Inplace）片段 root 轨水平净位移（m）；`(2)` 四列为 ` (2)` Root 版水平净位移 / 总路径 / 峰值速度；`Root 独占` = 无 ` (2)` 副本（基础名本身为 Root 版）；`垂直根运动` = 水平净 0 但有垂直弧（`Common_Jump_Start`、`Jump_Start`）。

| 规范动作（canonical） | 时长 s | 基础名根位移 m | `(2)` 根净位移 m | `(2)` 路径 m | `(2)` 峰值 m/s | 备注 |
|---|---:|---:|---:|---:|---:|---|
| `Attack_Ambush` | 2.925 | 0.877 | — | — | — | 基础名自带根位移；Root 独占 |
| `Attack_Ambushed` | 2.925 | 1.058 | — | — | — | 基础名自带根位移；Root 独占 |
| `Attack_Executed1` | 4.175 | 5.802 | — | — | — | 基础名自带根位移；Root 独占 |
| `Attack_Executed2` | 4.258 | 5.172 | — | — | — | 根旋转 180°；基础名自带根位移；Root 独占 |
| `Attack_Executed3` | 3.758 | 1.662 | — | — | — | 基础名自带根位移；Root 独占 |
| `Attack_Execution1` | 4.175 | 1.231 | — | — | — | 基础名自带根位移；Root 独占 |
| `Attack_Execution2` | 4.258 | 1.970 | — | — | — | 根旋转 180°；基础名自带根位移；Root 独占 |
| `Attack_Execution3` | 3.758 | 1.963 | — | — | — | 基础名自带根位移；Root 独占 |
| `Dodge_B` | 1.350 | 0.000 | 5.527 | 5.605 | 8.15 | 均速 4.15 m/s |
| `Dodge_F` | 1.350 | 0.000 | 5.496 | 5.501 | 14.92 | 均速 4.07 m/s |
| `Dodge_L` | 1.350 | 0.000 | 4.337 | 4.386 | 11.63 | 均速 3.25 m/s |
| `Dodge_R` | 1.350 | 0.000 | 4.353 | 4.508 | 12.03 | 均速 3.34 m/s |
| `Slide_B` | 0.917 | 3.500 | 3.500 | 3.509 | 8.61 | 基础名自带根位移；均速 3.83 m/s |
| `Slide_F` | 0.683 | 0.000 | 3.000 | 3.062 | 8.95 | 均速 4.48 m/s |
| `Slide_L` | 0.683 | 0.000 | 2.980 | 2.986 | 9.89 | 均速 4.37 m/s |
| `Slide_R` | 0.683 | 0.000 | 3.000 | 3.010 | 8.28 | 均速 4.40 m/s |
| `Jump_End` | 0.850 | 0.000 | 0.000 | 0.000 | 0.00 |  |
| `Jump_Loop` | 0.817 | 0.000 | 0.000 | 0.000 | 0.00 |  |
| `Jump_Start` | 0.850 | 0.000 | 0.000 | 3.665 | 21.79 | 垂直根运动 |
| `Slide_End` | 0.650 | 0.000 | 1.945 | 1.947 | 7.08 | 均速 2.99 m/s |
| `Slide_Loop` | 1.217 | 0.000 | 9.000 | 9.000 | 7.50 | 均速 7.40 m/s |
| `Slide_Start` | 0.450 | 0.000 | 2.894 | 2.896 | 10.32 | 均速 6.44 m/s |
| `Strafe_Run_B` | 0.817 | 0.000 | 3.000 | 3.000 | 3.75 | 均速 3.67 m/s |
| `Strafe_Run_BL` | 0.817 | 0.000 | 3.000 | 3.000 | 3.75 | 均速 3.67 m/s |
| `Strafe_Run_BR` | 0.817 | 0.000 | 3.000 | 3.000 | 3.75 | 均速 3.67 m/s |
| `Strafe_Run_F` | 0.817 | 0.000 | 4.333 | 4.333 | 5.42 | 均速 5.31 m/s |
| `Strafe_Run_FL` | 0.817 | 0.000 | 4.243 | 4.243 | 5.30 | 均速 5.20 m/s |
| `Strafe_Run_FR` | 0.817 | 0.000 | 4.243 | 4.243 | 5.30 | 均速 5.20 m/s |
| `Strafe_Run_F_End` | 0.950 | 0.000 | 0.711 | 0.744 | 4.29 | 均速 0.78 m/s |
| `Strafe_Run_F_Start` | 0.683 | 0.000 | 2.999 | 3.022 | 5.99 | 均速 4.42 m/s |
| `Strafe_Run_L` | 0.817 | 0.000 | 4.000 | 4.000 | 5.00 | 均速 4.90 m/s |
| `Strafe_Run_R` | 0.817 | 0.000 | 4.000 | 4.000 | 5.00 | 均速 4.90 m/s |
| `Strafe_Walk_B` | 1.150 | 0.000 | 2.000 | 2.001 | 1.89 | 均速 1.74 m/s |
| `Strafe_Walk_BL` | 1.150 | 0.000 | 2.000 | 2.000 | 1.76 | 均速 1.74 m/s |
| `Strafe_Walk_BR` | 1.150 | 0.000 | 2.000 | 2.000 | 1.76 | 均速 1.74 m/s |
| `Strafe_Walk_B_End` | 0.850 | 0.000 | 0.605 | 0.622 | 1.22 | 均速 0.73 m/s |
| `Strafe_Walk_B_Start` | 0.283 | 0.000 | 0.505 | 0.505 | 2.01 | 均速 1.78 m/s |
| `Strafe_Walk_F` | 1.150 | 0.000 | 2.000 | 2.001 | 1.89 | 均速 1.74 m/s |
| `Strafe_Walk_FL` | 1.150 | 0.000 | 2.000 | 2.000 | 1.76 | 均速 1.74 m/s |
| `Strafe_Walk_FR` | 1.150 | 0.000 | 2.000 | 2.000 | 1.76 | 均速 1.74 m/s |
| `Strafe_Walk_F_End` | 0.817 | 0.000 | 0.609 | 0.735 | 2.27 | 均速 0.90 m/s |
| `Strafe_Walk_F_Start` | 0.983 | 0.000 | 1.428 | 1.498 | 2.08 | 均速 1.52 m/s |
| `Strafe_Walk_L` | 1.150 | 0.000 | 1.995 | 1.996 | 1.93 | 均速 1.74 m/s |
| `Strafe_Walk_L_End` | 0.717 | 0.000 | 0.372 | 0.427 | 1.00 | 均速 0.60 m/s |
| `Strafe_Walk_L_Start` | 0.850 | 0.000 | 1.218 | 1.227 | 2.04 | 均速 1.44 m/s |
| `Strafe_Walk_R` | 1.150 | 0.000 | 2.000 | 2.001 | 1.93 | 均速 1.74 m/s |
| `Strafe_Walk_R_End` | 0.883 | 0.000 | 1.039 | 1.075 | 1.92 | 均速 1.22 m/s |
| `Strafe_Walk_R_Start` | 0.517 | 0.000 | 0.773 | 0.774 | 2.40 | 均速 1.50 m/s |
| `Turn_L180` | 1.017 | 0.000 | 0.000 | 0.658 | 2.31 | 根旋转 180°；垂直根运动 |
| `Turn_L90` | 1.017 | 0.000 | 0.075 | 0.378 | 0.87 | 根旋转 90°；均速 0.37 m/s |
| `Turn_R180` | 1.017 | 0.000 | 0.006 | 0.306 | 0.70 | 根旋转 180°；均速 0.30 m/s |
| `Turn_R90` | 1.017 | 0.000 | 0.004 | 0.383 | 0.95 | 根旋转 90°；均速 0.38 m/s |
| `Combo_Attack01` | 0.880 | 1.345 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack02` | 0.922 | 1.064 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack03` | 2.708 | 1.314 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack03_1` | 3.008 | 3.273 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack03_2` | 1.246 | 1.787 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack04` | 1.013 | 1.233 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack05` | 3.275 | 3.095 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack05_1` | 1.779 | 3.162 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack06` | 2.708 | 1.624 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack06_1` | 1.221 | 1.695 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack07` | 2.275 | 3.306 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack08` | 2.375 | 3.571 | — | — | — | 基础名自带根位移；Root 独占 |
| `Combo_Attack12` | 2.835 | 2.897 | — | — | — | 基础名自带根位移；Root 独占 |
| `FocusEnergy_L_Attack01` | 2.675 | 1.648 | — | — | — | 基础名自带根位移；Root 独占 |
| `FocusEnergy_L_Enhance` | 1.008 | 0.000 | — | — | — | Root 独占 |
| `FocusEnergy_L_Loop` | 1.008 | 0.000 | — | — | — | Root 独占 |
| `FocusEnergy_R_Attack01` | 2.075 | 2.152 | — | — | — | 基础名自带根位移；Root 独占 |
| `FocusEnergy_R_Attack02` | 2.675 | 0.753 | — | — | — | 基础名自带根位移；Root 独占 |
| `FocusEnergy_R_Attack03` | 3.642 | 2.449 | — | — | — | 基础名自带根位移；Root 独占 |
| `FocusEnergy_R_Enhance` | 1.008 | 0.000 | — | — | — | Root 独占 |
| `FocusEnergy_R_Loop` | 1.008 | 0.000 | — | — | — | Root 独占 |
| `SP2` | 3.175 | 2.727 | — | — | — | 基础名自带根位移；Root 独占 |
| `SP_Combo_1` | 0.947 | 5.239 | — | — | — | 基础名自带根位移；Root 独占 |
| `SP_Combo_1_1` | 2.975 | 4.044 | — | — | — | 基础名自带根位移；Root 独占 |
| `Whirlwind_End` | 1.742 | 1.797 | — | — | — | 基础名自带根位移；Root 独占 |
| `Whirlwind_Loop` | 0.342 | 1.768 | — | — | — | 基础名自带根位移；Root 独占 |
| `Whirlwind_PowerEnd1` | 2.008 | 3.121 | — | — | — | 基础名自带根位移；Root 独占 |
| `Whirlwind_PowerEnd2` | 2.442 | 1.643 | — | — | — | 基础名自带根位移；Root 独占 |
| `Whirlwind_Start` | 0.542 | 0.604 | — | — | — | 基础名自带根位移；Root 独占 |
| `Run_Sprint` | 0.617 | 5.000 | — | — | — | 基础名自带根位移；Root 独占 |
| `Defense_Broken` | 1.517 | 0.000 | 3.420 | 3.505 | 9.03 | 均速 2.31 m/s |
| `Defense_End` | 0.508 | 0.000 | 0.121 | 0.144 | 0.66 | 均速 0.28 m/s |
| `Defense_Hit` | 0.850 | 0.000 | 0.000 | 0.401 | 2.27 |  |
| `Defense_Loop` | 2.017 | 0.000 | 0.000 | 0.000 | 0.00 |  |
| `Defense_Start` | 0.208 | 0.000 | 0.121 | 0.124 | 0.92 | 均速 0.60 m/s |
| `Die_1` | 1.583 | 0.000 | 1.548 | 1.563 | 2.68 | 均速 0.99 m/s |
| `Die_2` | 3.750 | 0.000 | 1.641 | 2.185 | 5.11 | 均速 0.58 m/s |
| `Die_3` | 1.350 | 0.000 | 2.884 | 2.974 | 16.04 | 均速 2.20 m/s |
| `Die_4` | 1.250 | 0.000 | 1.721 | 1.885 | 9.29 | 均速 1.51 m/s |
| `Falldown_B_End` | 1.517 | 0.000 | 0.059 | 0.521 | 1.18 | 均速 0.34 m/s |
| `Falldown_B_Loop` | 1.683 | 0.000 | 0.000 | 0.000 | 0.00 |  |
| `Falldown_B_Start` | 0.750 | 0.000 | 3.594 | 3.596 | 31.07 | 均速 4.79 m/s |
| `Falldown_F_End` | 1.450 | 0.000 | 0.419 | 0.592 | 1.34 | 均速 0.41 m/s |
| `Falldown_F_Loop` | 2.017 | 0.000 | 0.000 | 0.000 | 0.00 |  |
| `Falldown_F_Start` | 0.917 | 0.000 | 5.528 | 5.531 | 19.54 | 均速 6.03 m/s |
| `Hit_B` | 1.183 | 0.000 | 1.410 | 1.428 | 13.36 | 均速 1.21 m/s |
| `Hit_F` | 1.183 | 0.000 | 1.432 | 1.510 | 4.86 | 均速 1.28 m/s |
| `Hit_L` | 1.183 | 0.000 | 1.424 | 1.563 | 5.20 | 均速 1.32 m/s |
| `Hit_R` | 1.183 | 0.000 | 1.399 | 1.468 | 6.32 | 均速 1.24 m/s |
| `Large_Hit` | 2.283 | 0.000 | 4.733 | 5.598 | 8.50 | 均速 2.45 m/s |
| `Common_Idle` | 2.017 | 0.000 | 0.000 | 0.000 | 0.00 |  |
| `Common_Jump_End` | 0.483 | 0.000 | 0.000 | 0.000 | 0.00 |  |
| `Common_Jump_Loop` | 2.417 | 0.000 | 0.000 | 0.000 | 0.00 |  |
| `Common_Jump_Start` | 0.883 | 0.000 | 0.000 | 5.182 | 23.49 | 垂直根运动 |
| `Common_Run_End` | 1.383 | 0.000 | 2.931 | 2.971 | 6.52 | 均速 2.15 m/s |
| `Common_Run_Loop` | 0.817 | 0.000 | 4.045 | 4.045 | 5.57 | 均速 4.95 m/s |
| `Common_Run_Start` | 0.483 | 0.000 | 2.368 | 2.372 | 6.89 | 均速 4.91 m/s |
| `Common_Sprint` | 0.550 | 0.000 | 5.920 | 5.920 | 11.10 | 均速 10.76 m/s |
| `Common_Walk_End` | 0.683 | 0.000 | 0.325 | 0.347 | 1.68 | 均速 0.51 m/s |
| `Common_Walk_Loop` | 1.017 | 0.000 | 2.217 | 2.217 | 2.22 | 均速 2.18 m/s |
| `Common_Walk_Start` | 0.817 | 0.000 | 1.159 | 1.170 | 1.92 | 均速 1.43 m/s |
| `Equip` | 1.517 | 0.000 | 0.000 | 0.000 | 0.00 |  |
| `Unarm` | 1.617 | 0.000 | 0.119 | 0.444 | 0.74 | 均速 0.27 m/s |

### 14.3 IK `ground_offset` 扫描表

> 口径（F09 后）：IK 目标脚踝高度 = 地表 + 脚掌厚度（本包 0.1350 m）+ `ground_offset`；`ground_offset` 只做微调。**推荐列** = 60 Hz 采样下、脚踝目标不低于「腿长 0.8277 m − IK_REACH_EPS 1e-4」所需的最小微调量（左右脚取大、向上取 0.01），使 `clamped = 0` 且脚底不扎地。对照：旧课程样例 `Strafe_Walk_F=0.13` / `Strafe_Run_F=0.22` 与本表同族片段推算 0.00 / 0.20 一致量级；Common 套：Idle 0.02、Walk_Start 0.07 / Loop 0.09 / End 0.02、Run_Start 0.31 / Loop 0.29 / End 0.05、Sprint 0.41；跳跃/闪避/滑铲/攻击/防御/受击/倒地/装备 IK 关闭（不适用）。P2 以 `clamped=0`、`foot_error_over_limit=0`、`max_error<0.02` 为准；若实拍脚底偏高，可按片段下调并在巡检中确认仍满足 0 夹紧。

| 规范动作 | 时长 s | 左脚踝 y 范围 m | 右脚踝 y 范围 m | 推荐微调量 `ground_offset` m | 0.9999L 处超伸帧 L/R |
|---|---:|---|---|---:|---|
| `Common_Idle` | 2.017 | 0.149–0.150 | 0.149–0.149 | 0.02 | 122 / 122 |
| `Common_Walk_Start` | 0.817 | 0.149–0.331 | 0.149–0.199 | 0.07 | 18 / 15 |
| `Common_Walk_Loop` | 1.017 | 0.146–0.324 | 0.153–0.344 | 0.09 | 23 / 16 |
| `Common_Walk_End` | 0.683 | 0.144–0.274 | 0.148–0.253 | 0.02 | 15 / 14 |
| `Common_Run_Start` | 0.483 | 0.149–0.676 | 0.149–0.479 | 0.31 | 10 / 2 |
| `Common_Run_Loop` | 0.817 | 0.144–0.667 | 0.143–0.665 | 0.29 | 11 / 8 |
| `Common_Run_End` | 1.383 | 0.142–0.662 | 0.142–0.230 | 0.05 | 6 / 8 |
| `Common_Sprint` | 0.550 | 0.139–0.708 | 0.138–0.708 | 0.41 | 4 / 4 |
| `Common_Jump_Start` | 0.883 | -0.209–0.527 | -0.159–0.795 | 0.20 | 7 / 2 |
| `Common_Jump_Loop` | 2.417 | 0.272–0.287 | 0.648–0.658 | 0.13 | 5 / 0 |
| `Common_Jump_End` | 0.483 | 0.134–0.272 | 0.138–0.648 | 0.13 | 3 / 2 |
| `Jump_Start` | 0.850 | 0.100–0.437 | 0.136–0.661 | 0.16 | 5 / 1 |
| `Jump_Loop` | 0.817 | 0.221–0.236 | 0.592–0.601 | 0.07 | 0 / 0 |
| `Jump_End` | 0.850 | 0.137–0.221 | 0.143–0.592 | 0.07 | 0 / 0 |
| `Strafe_Walk_F` | 1.150 | 0.145–0.308 | 0.146–0.276 | 0.00 | 0 / 0 |
| `Strafe_Walk_FR` | 1.150 | 0.148–0.320 | 0.149–0.309 | 0.00 | 0 / 0 |
| `Strafe_Walk_R` | 1.150 | 0.151–0.261 | 0.150–0.302 | 0.03 | 0 / 0 |
| `Strafe_Walk_BR` | 1.150 | 0.147–0.292 | 0.148–0.294 | 0.02 | 0 / 0 |
| `Strafe_Walk_B` | 1.150 | 0.148–0.309 | 0.148–0.277 | 0.01 | 0 / 0 |
| `Strafe_Walk_BL` | 1.150 | 0.142–0.287 | 0.143–0.287 | 0.02 | 0 / 0 |
| `Strafe_Walk_L` | 1.150 | 0.143–0.253 | 0.143–0.295 | 0.01 | 0 / 0 |
| `Strafe_Walk_FL` | 1.150 | 0.146–0.307 | 0.147–0.320 | 0.00 | 0 / 0 |
| `Strafe_Run_F` | 0.817 | 0.156–0.472 | 0.137–0.473 | 0.20 | 9 / 7 |
| `Strafe_Run_FR` | 0.817 | 0.156–0.472 | 0.137–0.473 | 0.20 | 8 / 7 |
| `Strafe_Run_R` | 0.817 | 0.156–0.464 | 0.140–0.479 | 0.21 | 3 / 0 |
| `Strafe_Run_BR` | 0.817 | 0.145–0.334 | 0.142–0.388 | 0.13 | 0 / 0 |
| `Strafe_Run_B` | 0.817 | 0.143–0.402 | 0.146–0.306 | 0.10 | 0 / 0 |
| `Strafe_Run_BL` | 0.817 | 0.148–0.388 | 0.143–0.341 | 0.07 | 0 / 0 |
| `Strafe_Run_L` | 0.817 | 0.139–0.299 | 0.123–0.362 | 0.06 | 0 / 0 |
| `Strafe_Run_FL` | 0.817 | 0.156–0.472 | 0.137–0.473 | 0.20 | 8 / 7 |
| `Strafe_Walk_F_Start` | 0.983 | 0.148–0.307 | 0.138–0.272 | 0.03 | 0 / 0 |
| `Strafe_Walk_F_End` | 0.817 | 0.142–0.272 | 0.146–0.202 | 0.00 | 0 / 0 |
| `Strafe_Walk_B_Start` | 0.283 | 0.148–0.303 | 0.144–0.149 | 0.02 | 0 / 0 |
| `Strafe_Walk_B_End` | 0.850 | 0.147–0.303 | 0.142–0.194 | 0.00 | 0 / 0 |
| `Strafe_Walk_L_Start` | 0.850 | 0.141–0.229 | 0.145–0.269 | 0.02 | 0 / 0 |
| `Strafe_Walk_L_End` | 0.717 | 0.142–0.229 | 0.145–0.152 | 0.00 | 0 / 0 |
| `Strafe_Walk_R_Start` | 0.517 | 0.143–0.253 | 0.149–0.175 | 0.02 | 0 / 0 |
| `Strafe_Walk_R_End` | 0.883 | 0.147–0.237 | 0.144–0.274 | 0.00 | 0 / 0 |
| `Strafe_Run_F_Start` | 0.683 | 0.146–0.472 | 0.136–0.451 | 0.20 | 5 / 5 |
| `Strafe_Run_F_End` | 0.950 | 0.141–0.380 | 0.144–0.226 | 0.00 | 0 / 0 |

### 14.4 审计基线（P1 `air_pack_audit` 期望输出）

- 单位判定：声明 `meters_per_unit=1.0 / +Y / +Z` vs `source.native_unit_meters=0.01 / +Z` → `unit_mismatch`；校正 `cm/Z-up → m/Y-up`（本包网格侧）；校正后身高 1.825 m、AABB 合理。
- 片段：192 = 115 基础 + 77 ` (2)`；canonical 去重后 115；Root 独占 38；` (2)` 带水平根位移 64 / 水平零位移 13（其中完全静止 9）；基础名带水平根位移 35；根旋转非 0 的片段 10（6 个 canonical：Turn_L90/R90/L180/R180 与 Attack_Executed2/Execution2，Turn 系含副本共 10 条）。
- 元数据：`notifies 0 / motions 0`（预留）；colliders 0、soft_chains 0、morph_sets 0、morph_animations 0、garment_groups 0；meshes 3（16844 顶点 / 20626 三角）、材质 3、贴图 0、节点 75、蒙皮 1（70 关节）。
- 骨架关键路径：`root/pelvis/thigh_l/calf_l/foot_l`、`root/pelvis/thigh_l/calf_l/foot_l/ball_l`、左右手 `.../hand_l/weapon_l`；辅助骨 `ik_*` 7 个。

## 15. P1 / P1b 收口记录（2026-12-26）

### 15.1 代码改动

| 文件 | 改动 |
|---|---|
| `crates/r3e-asset/src/air_normalize.rs`（新） | 单位/轴向自检与校正计划 `AirNormalizePlan`：声明 vs `source.native_*` 自洽判定（`sizes_aligned` 各轴 10 倍内）、`NormalizeMode::{None,GeometryOnly,SkeletonAndGeometry}`、`AxisFix::ZUpToYUp`、点/方向/四元数/边界/几何/morph/节点矩阵/IBM/局部 TRS/碰撞胶囊尾变换、`log_report` 告警 |
| `crates/r3e-asset/src/air_import.rs` | `to_asset_entry` 单入口 `analyze` + `log_report`；`convert_meshes/nodes/skins/animations/colliders` 带 plan；`validate_doc` 末尾调 `air_metadata::validate`；`extensions` 填充；1159→1151 行（债务回写） |
| `crates/r3e-asset/src/air_types.rs` | `AirDoc.notifies / motions`（`#[serde(default, skip_serializing_if = "Vec::is_empty")]`）；`AirNotify / AirMotion / AirMotionSample` |
| `crates/r3e-asset/src/anim_ext_types.rs`（新） | `AnimNotifyClip / AnimMotionSample / AnimMotionClip`（从 `asset_types.rs` 拆出守 800 行；`r3e-asset` 根同名再导出） |
| `crates/r3e-asset/src/air_metadata.rs`（新） | `validate(doc)`：notify 片段可解析、`time ∈ [0, dur+1e-3]`、name 非空；motion 的 space/unit/duration/total/max_speed/cancel_policy/samples 单调有限校验；`extensions(doc)` 镜像 |
| `crates/r3e-asset/src/air_pack.rs`（新）+ `examples/air_pack_audit.rs`（新） | 审计：单位判定、skeleton 关键路径 7 项、`GREATSWORD_CANONICAL_ACTIONS` 115 覆盖、` (2)` 重复/静止/根位移/根旋转统计、notify/motion 计数、问题清单；示例支持 `--strict` / `--no-expected` |
| `crates/r3e-core/src/anim_canonical.rs`（新）+ `scene/anim.rs` | canonical 解析（精确名 → 去 `_` 前缀与 ` (n)` → 多 token 后缀回退；无 ` (n)` 优先；多义 `None`；单 token 不做后缀回退），`find_anim_clip` 接入 |
| `crates/r3e-asset/src/lib.rs` / `asset_types.rs` | 注册新模块；`pub use` 合并后回到 796 / 773 行；`AssetExtensions.anim_notifies / anim_motions` 并纳入 `is_empty()` |
| `crates/r3e-runtime/src/asset_stem.rs`（新）等 6 处 | `asset_display_stem` 去 `.air` 尾巴（`asset_scene` / `asset_material_anims` / `asset_cameras` / `asset_camera_anim` / `asset_intensity_anim` / `asset_visibility_anim`） |
| `crates/r3e-runtime/src/asset_air_events.rs`（新）+ `asset_scene.rs` | `pick_decl_clip`（`decl.clip` 支持 canonical，回落 `default_animation()`）与 `merge_events`（AIR notify 按 `decl.fps` 默认 30 四舍五入为帧事件，覆盖全部原始片段名，`clip: Some(raw)`，手写优先、按 `(clip,frame,name)` 去重） |
| `docs/ASSETS.md` | 新增 §28.1.8 单位/轴向与片段命名契约、§28.1.9 notify/motions 通道；AIR-T01 状态更新 |
| `xtask/tests_baseline.json` | r3e-asset 320→333、r3e-core 1025→1030、r3e-runtime 200→205、合计 3727→3750 |
| `xtask/size_debt.json` | `air_import.rs` 1159→1151；`asset_scene.rs` 793 ≤800 删条（23→22 项） |

### 15.2 测试与审计

- 新增测试：`r3e-asset` `air_normalize` 5 / `air_pack` 3 / `air_metadata` 5（共享构造器在 `tests/air_test_doc/mod.rs`）；`r3e-core` `anim_canonical` 5；`r3e-runtime` `asset_air_scenes` 4。
- 真包审计（`cargo run -p r3e-asset --example air_pack_audit -- assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin`）：192 片段（115 + 77）；Root 独占 38；基础带根位移 35；副本水平位移 64 / 零 13（完全静止 9）；根旋转 10（canonical 6）；覆盖 115/115；notify/motions 0/0；关键路径 OK；单位错标 → `GeometryOnly + ZUpToYUp`，校正后身高 1.825 m；issues 2 条（`unit_mismatch` 与预期提示），非严格模式退出 0，`--strict` 退出 1（设计如此）。
- `cargo xtask verify`（2026-12-26）：全部通过——fmt / clippy / tests 3750 / 回放金标 `385482eb033d2964` / lint-size（908 文件、白名单 22 项持平）/ check-tests / doc-gate / dep-check / gen-capabilities（456 命令 / 106 RPC / 350 脚本独有）/ invariants 三源一致 / scene-verify。

## 16. P2 收口记录（2026-12-26）

### 16.1 代码与场景改动

| 文件 | 改动 |
|---|---|
| `crates/r3e-script/src/api/character.rs` | `character_step` 增 5 参重载 `(name, wish_x, wish_z, jump, dt)`（与 4 参共用 `step_with`），唯一命令名不变、注册数 420→421；4 参 `jump=false` 行为不变 |
| `crates/r3e-core/src/cmd_spec/character.rs` / `crates/r3e-script/tests/cmd_spec_contract.rs` | 文档补 5 参重载说明；契约测试注册数 421、唯一命令名 406 不变 |
| `crates/r3e-core/src/scene_input.rs`（新）+ `scene.rs` / `lib.rs` / `scene/new.rs` / `scene/io.rs` | `InputSettings { camera: CameraInputMode::{Engine,Script} }`（缺省 Engine）；`SceneFile.input` 可选、缺省不落盘；`Scene.input_settings` 运行期字段；`scene.rs` 拆出守 800 行 |
| `crates/r3e-runtime/src/app_input.rs` / `app_eventloop.rs` / `app_frame.rs` | `builtin_camera_input_enabled` 门控：`camera="script"` 时手柄/键鼠/触屏/指针拖拽/滚轮/缩放均不写 `Scene.camera`；`CameraInputFrame` 快照与滚轮/指针快照照常进 `InputState` 供脚本读；`apply_camera_frame` 收口 |
| `crates/r3e-runtime/src/app/camera_input_tests.rs`（新） | 3 测试：script 模式屏蔽手柄/键鼠/触屏相机快照、屏蔽指针拖拽与滚轮写入、输入快照仍可读（`r3e_doc::parse_scene` 构造） |
| `crates/r3e-core/tests/scene_schema.rs` / `scene/tests_save.rs` / `assets/scene.schema.json` | schema 新增 `input.camera` 枚举（oneOf const）与非法值拒绝测试；往返保存/缺省省略测试；schema 重新导出 |
| `crates/r3e-doc/src/state_hash.rs` + `tests/input_settings.rs`（新） | `input_settings` 不参与 `state_hash`（文档表注记 + 2 测试） |
| `scenes/greatsword_controller.r3e.json` / `scenes/greatsword_controller_auto.r3e.json`（新） | 规范工程场景：复用 `greatsword_course` 地形/物理/相机/灯；单 AIR 资产 + 训练桩 + 隐藏节点（`hero_ctrl`/`hero_prev`/`hero_ik`/`hero_state`/`hero_face`/`hero_cam`/`auto_pilot`）；`input.camera="script"`；auto 版开启 auto_pilot |
| `scenes/greatsword_controller.rhai`（新，约 1900 行） | `hero_data()` 单一事实源（几何/求解器基准/速度/时长/clip_speed/ground/fade/窗口/相机/出生点）；`keymap()` 18 动作声明式键位（Space 留给暂停、跳 J）；动作抽象层 + `validate_keymap` 冲突告警；状态机核心 34 条；脚本相机完全独占（FP5-B）；`character_step` 5 参跳跃；`auto_pilot` 无头巡检序列 |
| `crates/r3e-script/tests/greatsword_controller.rs`（新）+ `tests/greatsword_controller_support/mod.rs`（新） | 15 集成测试（全文加载参考脚本 + 合成 34 片段表 + `FakeChar` 替身），夹具拆文件守 800 行 |
| `xtask/tests_baseline.json` | r3e-core 1030→1032、r3e-doc 193→195、r3e-runtime 205→208、r3e-script 185→200，合计 3750→3772 |
| `docs/已完成/M1_PLAN.md` §5 | 写点台账 `r3e-script` 159→160（夹具 `Document::write` 注册合成片段表）、合计 291→292；`r3e-doc` 保持 64（测试改走 JSON 构造，不增写点） |

### 16.2 真场景实测与口径调整

- **启动/性能**（debug 构建，Windows；`r3e.exe scenes\greatsword_controller_auto.r3e.json scenes\greatsword_controller.rhai --headless-frames N`）：1800 帧（30 s 模拟）墙钟约 0.97–1.08 s，物件 91；18000 帧（300 s 模拟）墙钟 6.66 s，进程峰值内存 RSS ≈190.2 MB（工作集峰值 179.9 MB）。
- **状态覆盖**：1800 帧巡检出现 33 次状态切换——Walk 起停 → Run 起停 → Jump（5 参起跳/Loop/落地 End）→ Dodge_B → Combo_Attack01→02→03 → Defense Start/Loop/Hit/End → 重置回出生点 → Run → Slide Start/Loop/End → Large_Hit → Unarm → Equip → Die_1 → 重置复活；Sprint 速率封顶/防御破防/受击/死亡锁定等由 15 条集成测试覆盖。
- **探针（HUD 每 30 帧采样）**：全程 `clamped = 0`、`foot_error_over_limit = 0`、`max_error ≈ 6e-8 m`（<0.02）；移动段（Idle/Walk/Run 含 16.7° 坡、三级台阶、桥面）穿透命中 0。跳跃起势 2 帧出现 0.0157 m 脚底轻触（§14.1 第 2 条已载明 `Common_Jump_Start` 基础名脚底低于局部原点、跳跃 IK 按 §5.2 关闭）；Dodge/Slide/Attack/Defense/Hit/Die 等非移动态按 §5.2 关闭 IK，累计 142 次脚/膝接触（峰值 0.1724 m），按 §5.3 战斗/动作段记录不判失败。
- **实拍校准（相对 §14.3 推荐值）**：平地单片段探测显示 `Common_Walk_Start` 0.07 / `Common_Walk_Loop` 0.09 在 60 Hz 下 F13 脚趾仍穿透（峰值 0.014–0.043 m），`Common_Walk_Loop` 0.13 与 `Common_Run_*` 0.31 为 0 穿透；`hero_data.ground` 定为 Idle 0.02 / Walk 0.13 / Run 0.31 / Sprint 0.41。坡面/台阶上控制器脚底按 M2-B03「前缘对齐」（高于中心地表约 0.15 m），原偏移会把下坡侧腿拉直超限（0.11–0.23 m）：脚本改为行进在不平地形（坡度 >0.06）及其后 0.35 s 内给 IK 偏移加 0.36 m 补偿，停在不平地形上关闭 IK（`hero_ik` 记冷却计时/当前偏移，`hero_prev` 记上一帧脚底）。
- **auto_pilot 路线修正**：防御段后（f=972）重置回出生点，避免一路向右走出 `terrain_b` 右缘（x>24 无地形）坠入虚空；重置点后各动作均落在平台/缓坡上。
- **已知口径限制（本阶段不改）**：M6 对齐探针按「蒙皮 AABB 中心 − 实体原点」比较，角色转向（yaw 90°）后偏移向量随之旋转，产生 0.05–0.46 m 的固定漂移告警（原课程样例不转向故为 0）；非 §5.3 判据，留待探针侧按旋转口径修正。
- **FP3 键位可配置预留**：`keymap()` 声明式表 + 令牌解析（`key:*`/`pad:*`/`pad_axis:*`/`mouse:*`）+ `validate_keymap` 冲突/非法告警已落地，改键即改表；引擎级 `input.bindings`（用户配置覆盖层）方案保留在 §6.7，本阶段未实现。

### 16.3 验证

- `cargo xtask verify`（2026-12-26）：全部通过——fmt / clippy / tests 3772（+22）/ 回放金标 `385482eb033d2964` / lint-size（913 文件、白名单 22 项全部未上涨）/ check-tests 3772=3772 / doc-gate（292 写点已登记；`camera_input_tests` 改走 `r3e_doc::parse_scene`）/ dep-check / gen-capabilities（456 命令 / 106 RPC / 350 脚本独有，唯一命令名 406 不变）/ invariants 三源一致 / scene-verify（7 夹具）。

## 17. P3 收口记录（2026-12-26）

### 17.1 代码与场景改动

| 文件 | 改动 |
|---|---|
| `scenes/greatsword_controller.rhai` | 补齐 115 规范动作：`hero_data` 扩展全部新片段时长/片段均速/连招表（13 段）/Strafe 八向与起停时长/转向/方向滑铲/Falldown/Focus/Whirlwind/SP/Execution/Die 表；`keymap()` 增 P3 演示键（`jump_combat=N`、`slide_dir=X`、`run_sprint=7`、`lock=F`、`focus=O`、`whirlwind=1`、`sp=2`、`execution=3`、`hit=4`、`falldown=5`、`die=6`、`large_hit=H`）；`collect_input` 增同名动作字段；隐藏状态节点 `hero_lock`（锁定/蓄力侧/cancel latch）与 `hero_demo`（连招段/死亡序号/处决序号）；状态 id 29–52 标签；连招 13 段链（`cancel_ready` 事件优先、比例 0.35 兜底、queued 只在窗内缓存）；锁定侧移八向（Strafe_Walk Start/Loop/End + 斜向 Loop、Strafe_Run F 起停与各向 Loop、wish 按 `hero_data` 均速并在 4.5 上限处压速）；Turn_{L90,R90,L180,R180}（按相机 yaw 阈值 45°/135° 触发、结束朝向贴相机）；旧 `Jump_*`（N）；`Slide_{F,B,L,R}`（X + 移动方向）；`Run_Sprint`（7，8.10 m/s 压到 4.5、速率 4.5/8.10）；Focus L/R 8 片段（按住 O/左移选侧，松开走 Enhance→Attack 链）；Whirlwind 5 片段（按住 1，松开按 Loop 时长选 End/PowerEnd1/PowerEnd2）；SP 3 段（2，取消窗事件/比例双通道）；Execution 8 段（3 轮换，`Attack_Execution2`/`Attack_Executed2` 结束叠加 180° 朝向）；Falldown F/B 6 片段（5 按住，S 同时按 = B）；Hit_F/B/L/R + Large_Hit + `Die_1..4` 轮换；调试浏览过滤 ` (2)` 副本；`update_event_latch` 消费 `anim_events()` 的 `cancel`/`hit` 事件（事件置 latch、比例兜底、`to_idle`/新段清 latch） |
| `scenes/greatsword_controller.r3e.json` / `scene_auto.r3e.json` | 新增隐藏节点 `hero_lock` / `hero_demo`；`assets[0].anim.events` 增 26 条手写事件（13 条连招 × cancel/hit，`clip` 锁原始片段名 `GreatSword_Combo_Attack*`；cancel 帧均早于 `0.35 × 时长`，hit 帧取中段），与脚本 lat 窗联动 |
| `crates/r3e-asset/src/air_pack.rs` | 新增 `DerivedMotion` / `derive_motions` / `derived_motions_json`：遍历 ` (2)` Root 副本根平移轨，按 `source.native_unit_meters` / `native_up_axis` 换算米 / Y-up，输出 `motions[]` 同 schema（`root_local`、`meter`、`freeze`、`loop_safe=false`）；`AirPackReport.derived_motions` 汇总 |
| `crates/r3e-asset/examples/air_pack_audit.rs` | 新增 `--motions-out <path>`：打印离线示例条数与首条样例，可写出 pretty JSON |
| `crates/r3e-asset/tests/air_pack.rs` | 新增 1 条：`Walk (2)` 根平移派生 / 无平移轨跳过 / 基础名不入候选 / `derived_motions_json` 重新解析后通过 `air_metadata::validate` |
| `crates/r3e-script/tests/greatsword_controller_support/mod.rs` | 夹具增 `hero_lock`/`hero_demo` 节点；`ALL_115` 全量片段表、`TEST_EVENTS`（Attack01 30 fps 第 6 帧 cancel = 0.200 s、第 15 帧 hit = 0.500 s）；`fixture_with_clips` / `fixture_full` / `fixture_events`；`Fixture::tick` 在脚本后调 `update_animations` 推帧（与运行时同帧序，事件下一帧可读）；`facing()` / `lock()` / `demo()` 读取辅助 |
| `crates/r3e-script/tests/greatsword_controller.rs` | P2 测试按键随键位更新（受击 1→4、重受击 2→H、死亡 3→6）；测试数 15 不变 |
| `crates/r3e-script/tests/greatsword_controller_p3.rs`（新） | 6 条 P3 集成测试：事件驱动取消窗（0.2 s 事件早于 0.308 s 比例窗、早按不缓存、新段清 latch）；锁定侧移八向 + 走档起停 + 跑档压速 + Turn 四向；连招 13 段全链；旧跳/方向滑铲四向/Run_Sprint/Focus L+R/Whirlwind 三种收势/SP 三段/Execution 八段含 180°/Falldown F+B；Hit 四向 + Large_Hit + Die_1..4 轮换；全量 115 调试浏览（去重计数 115、回绕、过滤 ` (2)`） |
| `xtask/tests_baseline.json` | r3e-asset 333→334、r3e-script 200→206，合计 3772→3779（零删减） |
| `docs/已完成/M1_PLAN.md` §5 | 写点台账 `r3e-script` 160→161（`Fixture::tick` 借 `Document::write` 推帧触发动画事件），合计 292→293 |
| `docs/ASSETS.md` §28.1.9 | 补 motions 离线示例派生口径与 `--motions-out` 说明（仅数据链路、不接运行时） |

### 17.2 真资产实测与口径

- **115/115 可播可绑**：真资产场景 + 临时探针脚本（TEMP，仅把 `auto_intent` 改为每 6 帧 `browse_next`）headless 800 帧：调试浏览日志 132 次（115 条一轮 + 回绕 17 次），去重片段 115 条、` (2)` 副本 0 条、`缺少片段` 0 次；`anim_clips` 115 规范动作全部解析成功。
- **P2 自动巡检回归（真资产）**：`r3e.exe scenes/greatsword_controller_auto.r3e.json scenes/greatsword_controller.rhai --headless-frames 1800`：物件 93（91 + 2 隐藏状态节点），状态切换 33 次不变；动画 HUD 全程 `clamped=0`、`foot_error=0`、`超限 0`，脚本 `ik_err ≈ 5.96e-8 m`；手写事件在真资产上实拍触发：`Attack01/02/03` 各 1 次 `cancel` + 1 次 `hit`（共 3 + 3 条 `[GSC] event` 日志）。
- **事件窗口**：夹具实拍 `GreatSword_Combo_Attack01` 30 fps 第 6 帧（0.200 s）cancel 事件先于比例窗 `0.880 × 0.35 = 0.308 s` 置 latch；0.167 s 前按攻击不缓存、0.250 s 按攻击命中缓存并在段末推进到 Attack02；`to_idle`/新段清 latch。无事件动作（其余连招与 SP）回落比例窗 0.35。
- **motions 离线示例**：`air_pack_audit --motions-out <path>`（写工作区 `out/`，`TEMP` 受环境写权限拒绝）输出 **77 条**（77 个 ` (2)` 副本全部有根平移采样），示例 `GreatSword_Dodge_B (2)`：duration 1.350 s、total 5.527 m、max_speed 8.15 m/s、82 采样点；JSON 经 `air_metadata::validate` 通过（`space=root_local` / `unit=meter` / `cancel_policy=freeze` / `loop_safe=false`）。仅验证数据链路，不接运行时位移（遵守 F07）。
- **键位可配置预留**：P3 新动作全部走 `keymap()` 动作名 + `action_*` 抽象，无物理键名硬编码；改键即改 `keymap()` 表；引擎级 `input.bindings` 方案仍保留在 §6.7（本次不实现）。
- **已知限制 / 口径说明**：① `Execution` 的 180° 翻转在片段结束时一次性折算到实体朝向（视觉瞬时对齐，未做根骨旋转采样）；② 锁定状态下的「防御中侧移」本阶段仍按站防处理（Strafe 与 Defense 互斥，后续可在防御态内叠加侧移层）；③ P3 扩展动作组由 6 条集成测试（全 115 合成片段表）覆盖，真资产上通过 115 调试浏览与事件/自动巡检验证可播性，未把全部 P3 演示编入 `auto_pilot` 固定帧序列；④ M6 对齐探针已知限制同 §16.2。

### 17.3 验证

- `cargo xtask verify`（2026-12-26）：全部通过——fmt / clippy / tests **3779**（+7：asset +1、script +6）/ 回放金标 `385482eb033d2964` 不变 / lint-size（914 文件、白名单 22 项全部未上涨）/ check-tests 3779=3779 / doc-gate（293 写点已登记；`Fixture::tick` 推帧 +1 已入台账）/ dep-check / gen-capabilities（456 命令 / 106 RPC / 350 脚本独有，唯一命令名 406 不变）/ invariants 三源一致 / scene-verify（7 夹具）。
- 目标测试单独复跑：`cargo test -p r3e-script --test greatsword_controller --test greatsword_controller_p3`（15 + 6 = 21 通过）；`cargo test -p r3e-asset --test air_pack`（4 通过）。

## 18. P4 收口记录（2026-12-26）

- **文档**：本方案 §14–§18 记录 P0–P4 全阶段收口；`docs/ASSETS.md` §28.1.9 已更新 AIR 单位/轴向契约、notify/motions 预留与 P3 motions 离线示例；`docs/已完成/M1_PLAN.md` §5 写点台账同步至 `r3e-script` 161 / 合计 293；`xtask/tests_baseline.json` 同步至 3779（零删减）。
- **场景与脚本一致性**：`scenes/greatsword_controller.r3e.json` / `_auto.r3e.json` 与 `scenes/greatsword_controller.rhai` 一一对应（隐藏节点 `hero_ctrl`/`hero_prev`/`hero_ik`/`hero_state`/`hero_face`/`hero_lock`/`hero_demo`/`hero_cam`/`auto_pilot`；115 规范动作全部绑定或可调试浏览；26 条手写事件用于连招取消/命中窗）；未改 `scenes/greatsword_course.*`、未改 `CharacterSpec`、未增 `size_debt`、未提交 80.9 MB 资产。
- **临时夹具清理**：P2/P3 期间在 `%TEMP%` 产生的探针脚本与日志（`gsc_*` / `p3_*` / `p2_*`）、工作区 `out/gsw_motions_check.json` 已清理；仓库内无新增临时文件。
- **最终验证**：`cargo xtask verify` 全绿——fmt / clippy（`-D warnings`）/ tests **3779** / 回放金标 `385482eb033d2964` / lint-size（914 文件、白名单 22 项未上涨）/ check-tests 3779=3779 / doc-gate 293 写点 / dep-check / gen-capabilities（456 命令 / 106 RPC / 350 脚本独有）/ invariants 三源一致（48=48=48）/ scene-verify（7 夹具）。
- **另立项（本工程范围外，见 §12）**：B2 触屏摇杆并入脚本输入；引擎级 `input.bindings` + `action_*` 命令与重绑定 UI（§6.7 已留方案）；`CharacterSpec` 暴露 `move_speed/jump_speed/gravity` 或由 AIR `motions` 自动派生角色数据（§6.6 扩展位）；G8 武器挂点/显隐；P3 可选 2D 混合空间 / 层遮罩；若要真资产逐条高速演示可在 `auto_pilot` 追加 P3 固定帧序列（本阶段由 6 条集成测试 + 115 调试浏览 + auto/事件实拍覆盖）。

## 19. 启动器“启动引擎失败”修复记录（2026-12-26）

### 19.1 现象与根因

- 命令行以窗口模式直接运行 `r3e.exe scenes/greatsword_controller.r3e.json scenes/greatsword_controller.rhai --window-size 1280x720` 时，首帧渲染崩溃：`wgpu error: Validation Error … In bind group index 0, the buffer bound at binding index 0 is bound with size 368 where the shader expects 384`。
- 根因：`terrain.wgsl::Camera` 末尾有 `frame_time: vec4<f32>`（384 字节），但 `r3e-render/src/terrain.rs` 的 `CAMERA_UNIFORM_BYTES` 仍为 368、`pack_fog_tail` 只打包 64 个 f32 尾部；`terrain_pass` 的 headless 契约测试只校验「打包长度 == 常量」所以全绿，真机窗口首帧才触发 wgpu 绑定尺寸校验。
- 另：`target/debug/r3e-launcher.exe` 构建时间早于 `crates/r3e-launcher/src/jobs.rs` 的伴生脚本透传改动（P2 已改源码未重建），旧启动器只传场景不传 `.rhai`。

### 19.2 修复内容

| 文件 | 改动 |
|---|---|
| `crates/r3e-render/src/terrain.rs` | `CAMERA_UNIFORM_BYTES` 368→384、`CAMERA_UNIFORM_FLOATS` 92→96、`FOG_TAIL_FLOATS` 64→68；注释同步为含 `frame_time(16)` 的 384 字节口径 |
| `crates/r3e-render/src/renderer/terrain_pass.rs` | `pack_fog_tail` 尾部补第 17 个 vec4：`tail[64] = scene.time.max(0.0)`（与 `shader.wgsl::Camera::frame_time` 同源，yzw 保留 0） |
| `crates/r3e-render/tests/terrain_pass.rs` | 常量断言更新为 68 / 384 / 96；新增回归测试 `地形着色器_camera_字段与_cpu_uniform_同源` 解析 `terrain.wgsl::Camera` 字段表并要求与 CPU 384 字节布局逐字段一致（再增字段会红） |
| 构建产物 | 重新构建 `target/debug/r3e.exe` 与 `target/debug/r3e-launcher.exe`（后者含伴生脚本透传） |
| `xtask/tests_baseline.json` | r3e-render 717→718，合计 3779→3780（新增回归测试 1 条，零删减） |

### 19.3 验证

- 直接窗口模式运行（6 s）：进程保持 RUNNING，stderr 无 `Validation Error` / panic，HUD 帧 271 仍为 `clamped 0 / foot error 0 / 超限 0 / 穿透命中 0`。
- **启动器 GUI 实测（computer_use）PASS**：启动 `r3e-launcher.exe` → 场景下拉选 `[手写] greatsword_controller.r3e` → 点「启动引擎」→ 启动器状态显示「成功 — 引擎已启动：E:\re\scenes\greatsword_controller.r3e.json」；`r3e.exe` 窗口持续运行 >10 s，标题栏显示「15/16 物件 / 25972 draw / 16.5 ms / 运行中 / 物理 rapier 5 刚体」。
- `cargo test -p r3e-render --test terrain_pass --test edge_common_contract`：11 + 24 通过。
- `cargo xtask verify` 全绿：fmt / clippy / tests 3780 / 回放金标 `385482eb033d2964` / lint-size 白名单 22 项未上涨 / check-tests 3780=3780 / doc-gate 293 写点 / dep-check / gen-capabilities 456 命令 106 RPC / scene-verify 7 夹具。

> 使用方式：运行 `target\debug\r3e-launcher.exe` → 场景下拉选 `greatsword_controller.r3e` → 点击「启动引擎」；键位见 §4（WASD 移动、J 跳跃、K 闪避、X 方向滑铲、U 攻击、I 防御、F 锁定、O 蓄力、1 旋风、2 SP、3 处决、4 受击、5 倒地、6 死亡、N 旧跳、7 疾跑、Tab 浏览 115 动作、0 复位；Space 保留引擎暂停）。

## 20. 修复：隐藏数据节点被渲染为人物脚部白色立方体（2026-12-26）

- **现象**：窗口实测时角色脚部出现一个约 1 m 的白色立方体，随角色移动。
- **根因**：`r3e` 没有「纯分组/空节点」语义，`ObjectDesc.mesh` 缺省为内置 `cube`（见 `r3e-render/src/renderer/instancing.rs` 注释）。规范场景中 `hero_ctrl` / `hero_prev` / `hero_ik` / `hero_state` / `hero_face` / `hero_cam` / `hero_lock` / `hero_demo` / `auto_pilot` 作为脚本隐藏数据节点只写了 `name` 和 `position`，没有 `"visible": false`，于是以默认白色立方体渲染；其中 `hero_prev` 每帧记录脚底位置、`hero_ctrl` 位于出生点，叠加后呈现为「脚部白色立方体」。
- **修复**：`scenes/greatsword_controller.r3e.json` 与 `scenes/greatsword_controller_auto.r3e.json` 的上述 9 个数据节点统一补 `"visible": false`（共 14 物件：5 个可见地形/桩 + 9 个隐藏节点）；测试夹具 `greatsword_controller_support/mod.rs` 同步补 `visible:false`。脚本读写隐藏节点位置不受影响。
- **验证**：headless auto 1800 帧正常（exit 0、HUD `clamped 0 / foot error 0`）；窗口实拍复查角色脚部白色立方体消失，画面仅剩角色、剑、地形与棕色训练桩；`cargo test`（21 条控制器测试）与 `cargo xtask verify` 全绿。

## 21. IK 独立模块 + 总开关 + 走路完全关 IK（2026-12-26，GSC-IK）

- **需求**：走路姿势被 IK 后处理改得不像原动画 → 完全关闭 IK（走路/跑步等全程播放原动画），补一个运行期 IK 开关，并把 IK 整套系统抽成独立模块。
- **独立模块**：新建叶子 crate `crates/r3e-anim-ik`（只依赖 `glam` / `serde` / `schemars`，零引擎 crate），承载全部 IK 本体：`IkDecl` / `IkChainDecl`（含声明级 `enabled`）、`IkState` / `IkStats` / `IkSkip` / `ChainRest`（运行期状态、计数、总开关、姿态快照）、`solve_two_bone` / `foot_align_rotation` / `foot_flat_local` / `blend_rotation` / `sole_thickness` 等解算、`solve_leg_frame` 一帧一条腿的整段求解、`ground_height` / `ground_normal` / `ground_hit` 地面支撑采样（地形与支撑盒分别经 `HeightField` / `SupportBox` 端口进入）。`r3e-core` 单向依赖它；`r3e-core::anim_ik` 只做兼容再导出 + 给 `TerrainPatch` / `Aabb` 实现两个端口；`r3e-core::scene::anim_ik` 只保留场景适配层（遍历实例、取节点/蒙皮/地形、权重混合写回与快照还原）。`xtask/dep_rules.json` 已登记新 crate 与 `r3e-core → r3e-anim-ik` 唯一放行。
- **开关**：两层叠加决定是否真跑——声明级 `assets[].anim.ik.enabled`（缺省 `true`，只在关闭时落盘）与运行期 `anim_ik_enabled(inst)` / `anim_ik_set_enabled(inst, on)`（新脚本命令，`Domain::Anim`，纯脚本无 RPC；共 458 命令 / 106 RPC）。关闭后不解算、不计数、不写姿态，上一帧写回前的快照还原一次（动画回到原样），计数保留；关闭态下重新声明链不会偷偷打开，需显式 `anim_ik_set_enabled(true)`。
- **规范工程**：`hero_data().ik_enabled = false`（默认完全关 IK）；`hero_ik[2]` 记录开关，`keymap.ik_toggle = ["key:9"]` 运行期切换，HUD / 标题 / 键位提示显示 IK 开/关；`sync_ik` 以 `anim_ik_set_enabled` + 清空/声明双腿链同步。`scenes/greatsword_controller.r3e.json` 与 `_auto` 的 `anim.ik` 声明补 `"enabled": false`（链配置保留供开启时使用）。
- **验证**：新增测试 7 条（r3e-anim-ik 4、core 总开关 1、script 默认关 + 9 键切换 1、`anim_events_api` 开关读写 1），`greatsword_controller.rs` 的 IK 断言改按「默认关」口径；`assets/scene.schema.json` 与 `docs/capabilities.json` 已重生成；`cargo xtask verify` 全绿（tests 3787、doc-gate 294 写点、dep-check 0 违规、场景 schema/回放金标不变）。

## 22. 动作运动模板 P3 迁移：控制器迁 `motion_*`（2026-12-27）

- **依据**：[动作运动模板外部接口契约.md](动作运动模板外部接口契约.md) §12 P3 行 + C2/C3/C4/C5/C6/C7/C8/C11/C13/C18；迁移后控制器不再调用任何 legacy `character_*`。
- **模板**：`assets/motion/greatsword_hero.json` 成为唯一运动数值源——几何（radius/height/45°/0.35/0.30/0.02）、tier（walk 2.18 / run 4.95 / sprint 10.76，cap 10.76）、accel 20 / decel 30、turn_rate 720°/s、jump（height 0.9 / gravity -20 / air_control 0.5 / terminal -60）、knockback、`attributes` 1/1 + `attribute_model.enabled=false`、`rotation.enabled=false`、`base_channels=["default"]`，以及 52 条 `actions` 速度目录（闪避 4、方向滑铲 4、滑铲位移 `slide_move`、连招 `combo_01..13`（`lock_facing`）、侧移 `strafe_walk` + `strafe_run_{f,fr,r,br,b,bl,l,fl}`、`run_sprint`、旋风 5、蓄力 4、SP 3、处决 `exec_01..08`），全部 `velocity{ramp:0}` 无尽驱动 + `cancel_policy=freeze`，由脚本状态机按时间窗取消。
- **脚本**：`scenes/greatsword_controller.rhai` 删 `hero_data` 的几何/solver/speeds/combo_speeds/strafe_run_speed/focus_speeds/exec_speeds 与 `face_move`/`face_toward`/`speed_pair`/`loco_target`/`dodge_speed`/`strafe_speed`/`slide_dir_speed`/`whirl_wish`/`sp_wish`，只留片段名/时长/事件窗/`clip_speed`（Walk/Run Start/Loop/End、Sprint、Slide Start/Loop）/IK/相机；入口改 `motion_create(root, "greatsword_hero")`（`root = asset_prefix()`，绑定视觉根，Host 模式可端到端写回）、`motion_teleport`（出生点复位 / 锁定切换对齐 / Turn 结束 / 处决翻面）、`motion_state`（朝向/落地/脚底/动作/跳跃相位）、`motion_step`、`motion_stats`（HUD）、`motion_push_external`（击退）；`writeback_mode=="script"` 时脚本写视觉根 `set_pos(feet)` + `set_rot(0, facing_deg, 0)`（yaw-only），Host 模式跳过。`on_start` 预热一小步让首帧 `grounded` 可用；`hero_ctrl` 节点退役为遗留隐藏节点（场景 JSON 不改）。
- **C18 差异清单**（相对 P2 控制器，均已写入契约 §12 P3 行）：
  1. 走/跑/冲刺由脚本 wish 幅度改模板 tier + 真实 accel/decel：跑 4.95（旧压 4.5）、冲刺 10.76（旧压 4.5），起步加速 ~0.25–0.54 s、松手按 decel 30 减速（旧瞬停）。
  2. 闪避、方向滑铲、滑铲位移、连招、侧移、Run_Sprint、Focus、Whirlwind、SP、处决改模板动作 velocity 驱动（稳态速度/位移不变；Run_Sprint 8.10、侧移跑档 5.31 等不再被 4.5 上限截断）。
  3. 朝向统一由模板 turn_rate 720°/s 推进（等价旧 12°/帧）；攻击入场 `lock_facing` 立即对齐攻击方向（旧只转 12°）；锁定切换/Turn 结束/处决翻面/复位用 `motion_teleport` 瞬时落位改 yaw。
  4. 跳跃起跳速度由模板 `jump.height=0.9` 推导（6.0，同旧）；Loop 切线改按模板 `jump.phase==apex`（≈0.3 s，同旧）；空中控制=当前 tier×0.5（旧固定 2.25 m/s）。
  5. 动画速率：移动态用 `anim_rate_hint = speed/clip_base_speed` 动态调速（滑铲 4.5/6.44→4.5/7.40 保持；其余稳态 1.0），非移动态保持 1.0。
  6. 受击新增击退：Hit 0.6 m / Large_Hit 1.2 m，经 `motion_push_external` 外力、方向背离来袭（旧受击只有动画无位移）。
  7. 属性 1/1 + `attribute_model.enabled=false`、几何按模板权威（与旧脚本常量取值一致）。
  8. 绑定节点从隐藏代理 `hero_ctrl` 改为 AIR 视觉根（`WeaponMaster_GreatSword`），Script/Host 两模式均可用。
- **测试**：既有 21 条控制器测试按新口径更新（走/跑/冲刺 tier+accel+动态速率、跳跃相位、闪避/滑铲/连招/侧移/Run_Sprint 的模板动作与 `clip_base_speed`、击退位移、复位走 `motion_teleport`、改模板 tier 与 jump.height 驱动行为），`greatsword_controller_p3.rs` 新增 1 条（模板配置/静态不变量/唯一朝向权威+yaw-only 写回/双写回模式），共 23 条；夹具 `greatsword_controller_support/motion.rs` 用真 `MotionHost` + 平地端口 + 观测日志（`r3e-runtime`/`r3e-action-motion` 仅 dev 依赖）。
- **验证**：`cargo test -p r3e-script --test greatsword_controller --test greatsword_controller_p3` 23/23；headless auto 1800 帧（`r3e.exe scenes\greatsword_controller_auto.r3e.json scenes\greatsword_controller.rhai --headless-frames 1800`）exit 0、33 次状态切换 + 6 条手写事件与 P2 一致、动画 HUD `clamped 0 / foot error 峰值 0.0000m / 超限 0`、无 `[motion]` 错误；回放金标 `385482eb033d2964` 未漂（控制器运行态不入场景/StateHash）。
