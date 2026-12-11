# L1 引擎自回归基准

Khronos 样例模型的像素级基线回归，比的是「引擎当前 vs 引擎自己此前的基线」。
与官方 Renderer 的 `assets.lock.json` + baseline/compare 思路一致，但渲染端换成 r3e 引擎。

## 资产锁

`assets.lock.json` 钉住 `glTF-Sample-Assets` 的 commit 与模型清单。
素材库在本地 `glTF-Sample-Assets/`（不入版本库）；换 commit 后必须重新建档。

## 建档 / 更新基线

```bash
cargo build -p r3e-app
R3E_VISUAL_REGRESSION=1 R3E_UPDATE_BASELINE=1 \
  cargo test -p r3e-app --test l1_khronos_regression -- --nocapture
```

## 日常回归

```bash
R3E_VISUAL_REGRESSION=1 cargo test -p r3e-app --test l1_khronos_regression -- --nocapture
```

- 无 GPU 的机器：进程退出码 2 → 按跳过处理，测试不会假红；
- 纯 CPU 体检 `l1_baselines_present_with_capture_size` 任何 runner 都跑，
  保证基准图存在、可解码、尺寸 640×360；
- 失败时在 `crates/r3e-app/target/l1-regression/` 落盘差异图与文本报告。

## 当前基线（2026-12-11）

3 个模型逐像素一致（bad_ratio=0）：ClearCoatCarPaint / TransmissionTest / Avocado。
负向验证：改场景 scale 后测试准确报红。

本次重建（`P1-B 扩展材质贴图独立槽位`）的起因与结论，留档备查：

| 模型 | 变化量 | 归因 |
| --- | --- | --- |
| ClearCoatCarPaint | 4017 / 230400 = 1.7435%，最大差 229 | `KHR_texture_transform`（`45700a4`） |
| TransmissionTest | 1504 / 230400 = 0.6528%，最大差 228 | 早于 `1edbace` 的传输修复 |
| Avocado | 0 | — |

两条旧基线都建在 `a732b26`（2026-12-09），此后 `1edbace`（DiffuseTransmission 修复）、
`45700a4`（逐贴图槽 UV 变换）先后改变了画面，但期间未重跑 L1，基线就陈旧了。

**归因验证方式（不是靠肉眼）**：

- ClearCoatCarPaint：该模型唯一材质的 `normalTexture` 带
  `KHR_texture_transform.scale = [3,3]`。把这一处扩展从 glb 里摘掉后重渲，
  与旧基线比对为 `bad=0 / max=0`（逐像素完全相同）；而摘掉前与旧基线差 4017 个像素，
  差异框 x 272..=367 / y 149..=243 正是球面。即差异**唯一**来自 3× 平铺。
  官方 `screenshot/screenshot.jpg` 与 `normal_bump_enlarged.jpg` 都是细密橘皮纹，
  旧基线那种十来个粗斑才是「法线只铺一遍」的错误样子，故按新渲染重建。
- TransmissionTest：材质里既无 `KHR_texture_transform` 也无扩展贴图
  （只有 `transmissionTexture`，该槽位在 `1edbace` 前就存在），
  说明漂移不来自 P1-A/P1-B，而是更早的传输修复。

**P1-B 零迁移的反证**：把 P1-B 未提交改动 `git stash` 掉、在 HEAD(`a83a0bd`) 上重编重渲，
三个模型对新基线全部 `bad_ratio=0`。即 P1-B 对 L1 三个场景像素完全中性。
