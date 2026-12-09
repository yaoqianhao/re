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

## 当前基线（2026-12-09）

3 个模型逐像素一致（bad_ratio=0）：ClearCoatCarPaint / TransmissionTest / Avocado。
负向验证：改场景 scale 后测试准确报红。
