# L3 特性覆盖 A/B 场景

每个扩展用**单独放大的球体**，与 `base.json` 对比，验证扩展开启后画面有可见差异。

## 产图（在仓库根目录执行）

```bash
cargo build -p r3e-app
for n in base clearcoat anisotropy transmission sheen; do
  target/debug/r3e.exe assets/regression/l3/$n.json \
    assets/quality/stage3/pbr_noop.rhai \
    --window-size 800x450 --capture-frame assets/regression/l3/$n.png --capture-after 12
done
```

## 验证

```bash
R3E_VISUAL_REGRESSION=1 cargo test -p r3e-app --test l3_extension_ab -- --nocapture
```

## 当前实测（2026-12-09）

| 扩展 | bad_ratio | max_delta | 判定 |
|---|---|---|---|
| clearcoat | 0.003386 | **1** | 生效但极弱（当前光源下高光几乎不可见） |
| anisotropy | 0.135264 | 27 | 明显生效 |
| transmission | 0.050625 | 29 | 明显生效 |
| sheen | 0.000183 | 11 | 生效（仅掠射角区域） |

截图 PNG 不入库（assets/regression 在 .gitignore 中？若未忽略需确认）。
