#!/usr/bin/env bash
# r1_regression.sh —— R1 全资产 × 全格式变体回归（截图 + 动画 GIF）
#
# 用法（在 E:\re 仓库根执行）：
#   bash scripts/r1_regression.sh              # 全量：153 模型 / 345 变体（~17 分钟）
#   bash scripts/r1_regression.sh -m RiggedFigure   # 单模型：只跑该模型的所有格式变体
#   bash scripts/r1_regression.sh -p 5         # 试点：按模型名排序取前 5 个
#   bash scripts/r1_regression.sh -h           # 帮助
#
# 产物（不入库）：
#   glTF-Sample-Assets/screenshot/R1/<模型>/<模型>_<格式>.png
#   glTF-Sample-Assets/screenshot/R1/<模型>/<模型>_<格式>.gif   （仅官方标为 GIF 的资产）
#   glTF-Sample-Assets/screenshot/R1/_manifest.json              （每条记录的 status/note/aabb/camera）
#   glTF-Sample-Assets/screenshot/R1/_generated_files.txt        （本次生成文件绝对路径清单）
#
# 执行结束会在终端逐行打印所有生成文件的绝对路径（全量约 345 行），
# 同时写入 _generated_files.txt 便于查阅/复制。
#
# 关键约定（脚本替你处理的历史坑）：
#   1. r1_capture 硬编码调用 target/debug/r3e.exe —— 故先 build，否则跑出空结果
#   2. 每模型目录下平铺所有格式变体（glTF / glTF-Binary / glTF-Draco / glTF-Embedded ...）
#   3. 失败变体不生成截图/GIF，只在 manifest 里记 status=failed + 可读 note
#   4. 当前基线：345 变体 / 313 成功 / 32 失败 / 32 GIF / 成功率 90.7%
#      剩余失败均为阶段 D3/D4 未实施压缩扩展（Draco 17 + KTX/Quantized/Meshopt 15）
#
# 环境：Windows Git Bash；需 cargo + rust 工具链；仓库根执行。

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

ARGS=()
MODE="全量"
while [[ $# -gt 0 ]]; do
    case "$1" in
        -m|--model)
            [[ $# -ge 2 ]] || { echo "错误：$1 需要一个模型名" >&2; exit 2; }
            ARGS+=(--model "$2"); MODE="单模型 $2"; shift 2 ;;
        -p|--pilot)
            [[ $# -ge 2 ]] || { echo "错误：$1 需要一个数字" >&2; exit 2; }
            ARGS+=(--pilot "$2"); MODE="试点前 $2 个模型"; shift 2 ;;
        -h|--help)
            sed -n '2,20p' "${BASH_SOURCE[0]}"; exit 0 ;;
        *)
            echo "未知参数：$1（用 -h 看帮助）" >&2; exit 2 ;;
    esac
done

echo "=== R1 逐格式变体回归（$MODE）==="
echo "仓库根: $ROOT"

# r1_capture 内部 spawn target/debug/r3e.exe，必须先构建该二进制
echo "[1/3] 构建 r3e 二进制..."
cargo build -q -p r3e-app --bin r3e

echo "[2/3] 抓取（日志重定向到文件，避免 Windows pipe 死锁）..."
# 注意：不要用 `| grep ... || true` 吞掉退出码——抓取失败必须显式报错，
# 否则会在旧 manifest 上报假成功、产物目录空空如也却返回 0。
set +e
cargo run -q -p r3e-asset --example r1_capture -- "${ARGS[@]}" > /tmp/r1_regression.log 2>&1
CAP_RC=$?
set -e
grep -E "^\[|总计|产物目录" /tmp/r1_regression.log || true
if [[ $CAP_RC -ne 0 ]]; then
    echo "错误：抓取失败（退出码 $CAP_RC），完整日志：/tmp/r1_regression.log" >&2
    tail -30 /tmp/r1_regression.log >&2
    exit "$CAP_RC"
fi

echo "[3/3] 产物统计（校验文件真实落盘）..."
python - <<'PY'
import json
from pathlib import Path
r1 = Path("glTF-Sample-Assets/screenshot/R1")
manifest = r1 / "_manifest.json"
if not manifest.exists():
    print("错误：无 manifest，抓取未产出结果")
    raise SystemExit(1)
recs = json.loads(manifest.read_text(encoding="utf-8"))
if not recs:
    print("错误：manifest 为空——指定的模型名可能不存在，或无可用资产")
    raise SystemExit(1)
ok = sum(r["status"] == "success" for r in recs)
bad = sum(r["status"].startswith("failed") for r in recs)
gifs = sum(r.get("gif") is not None for r in recs)
print(f"变体总数 {len(recs)} | 成功 {ok} | GIF {gifs} | 失败 {bad} | 成功率 {100*ok/len(recs):.1f}%")

# 逐条核对成功记录的文件确实存在——manifest 写成功但文件没落盘要抓出来，
# 同时收集真实生成的文件绝对路径，执行结束时逐行打印。
missing = []
generated = []
for r in recs:
    if r["status"] != "success":
        continue
    model, variant = r["model"], r.get("variant")
    label = f"{model}_{variant}"
    for ext in ("png", "gif"):
        f = r1 / model / f"{label}.{ext}"
        # record 无 gif 字段时该变体不产 GIF，跳过
        if ext == "gif" and r.get("gif") is None:
            continue
        if not f.is_file() or f.stat().st_size < 5000:
            missing.append(str(f))
        else:
            generated.append(f.resolve())
if missing:
    print("错误：以下成功记录的文件缺失或过小：")
    for m in missing[:20]:
        print("  ", m)
    raise SystemExit(1)

print("产物目录:", r1.resolve())
models = sorted({r["model"] for r in recs})
print(f"含 {len(models)} 个模型目录：{', '.join(models[:5])}" + (" ..." if len(models) > 5 else ""))

# 生成文件清单落盘，便于全量模式下查阅（命令行逐行打印见下）
listing = r1 / "_generated_files.txt"
listing.write_text("\n".join(str(p) for p in generated) + "\n", encoding="utf-8")
print(f"\n=== 生成文件（{len(generated)} 个，绝对路径）===")
for p in generated:
    print(p)
print(f"\n清单已写入: {listing.resolve()}")
PY
