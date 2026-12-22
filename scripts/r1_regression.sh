#!/usr/bin/env bash
# r1_regression.sh —— R1 全资产 × 全格式变体回归（**多视图**截图 + 动画 GIF + 基线比对）
#
# 用法（在 E:\re 仓库根执行）：
#   bash scripts/r1_regression.sh                 # 全量：抓图 → 与 snapshot 比对（~17 分钟）
#   bash scripts/r1_regression.sh -m RiggedFigure  # 单模型：只跑该模型的所有格式变体
#   bash scripts/r1_regression.sh -p 5             # 试点：按模型名排序取前 5 个
#   bash scripts/r1_regression.sh --views front,iso # 只拍部分视图（缺省全 5 个）
#   bash scripts/r1_regression.sh --no-compare     # 只抓图，不比对
#   bash scripts/r1_regression.sh --freeze-baseline# 抓完把本次结果冻结为新基线（谨慎）
#   bash scripts/r1_regression.sh 20261211-200721  # 指定时间戳（复跑同一批）
#   bash scripts/r1_regression.sh -h               # 帮助
#
# 取景口径（2026-12-13 改动）：**不再按形状挑角度、也不再调 margin**。
# 每个样本都拍同一组固定视图，方向写死在 r1_modules/geom.rs 的 VIEWS：
#   front (+Z 正视) / iso (等轴 3/4) / top (高位斜俯 60°) / side (+X 侧视) / back (-Z 背面)
# 距离由「AABB 八角全部落进画幅」反解（camera_for_view），FOV 固定 45°。
# 官方 screenshot 是逐模型摆拍的 hero 图（Box 等轴、PotOfCoals 高位俯视、手表侧 3/4），
# 单一角度对不齐，所以一个样本出多张，让人能就近比。
#
# 产物（全部在 glTF-Sample-Assets/screenshot/runs/<ts>/ 下，每次运行互不覆盖）：
#   R1/<模型>/<模型>_<格式>__<视图>.png   本次抓图（视图 = front/iso/top/side/back）
#   R1/<模型>/<模型>_<格式>.gif           含 animations 的模型（--gif-all），取 iso 视角
#   R1/_manifest.json                    每条记录的 status / note / aabb / camera / views
#   diff/report.json                     机器可读的逐项比对结果（逐视图一行）
#   diff/report.md                       人读摘要（按坏点比例降序）
#   diff/*.diff.png / *.diff.txt         未通过项的差异图（坏点品红）与明细
#   RUN.json / RUN.md                    本次运行的时间戳、commit、统计、容差
#   _generated_files.txt                 本次生成文件绝对路径清单
#
# 基线 glTF-Sample-Assets/screenshot/snapshot/ 是冻结的，脚本绝不写入它。
#
# 关键约定（脚本替你处理的历史坑）：
#   1. r1_capture 硬编码调用 target/debug/r3e.exe —— 故先 build，否则跑出空结果
#   2. 每模型目录下平铺所有格式变体（glTF / glTF-Binary / glTF-Draco / glTF-Embedded ...）
#   3. 某视图失败不拖累整条记录：只要有一个视图出图就记 success，
#      manifest 的 views 列出成功的视图，脚本逐视图核对文件
#   4. 比对口径与 L1 像素回归一致：单像素最大通道差 ≤ 2，坏点比例 ≤ 0.1%
#   5. 基线里 28 个动画模型的静态图是旧工具按墙钟随机相位抓的，差异不代表回归
#      —— 由 animated_models.txt 标记成 baseline-unstable 单列，不混进 fail
#
# 环境：Windows Git Bash；需 cargo + rust 工具链 + python；仓库根执行。

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

SHOT="glTF-Sample-Assets/screenshot"
ARGS=()
MODE="全量"
STAMP=""
DO_COMPARE=1
FREEZE=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        -m|--model)
            [[ $# -ge 2 ]] || { echo "错误：$1 需要一个模型名" >&2; exit 2; }
            ARGS+=(--model "$2"); MODE="单模型 $2"; shift 2 ;;
        -p|--pilot)
            [[ $# -ge 2 ]] || { echo "错误：$1 需要一个数字" >&2; exit 2; }
            ARGS+=(--pilot "$2"); MODE="试点前 $2 个模型"; shift 2 ;;
        --views)
            [[ $# -ge 2 ]] || { echo "错误：--views 需要一个逗号分隔的视图列表" >&2; exit 2; }
            ARGS+=(--views "$2"); shift 2 ;;
        --no-compare)      DO_COMPARE=0; shift ;;
        --freeze-baseline) FREEZE=1; shift ;;
        -h|--help)
            sed -n '2,34p' "${BASH_SOURCE[0]}"; exit 0 ;;
        --*) echo "未知参数：$1（用 -h 看帮助）" >&2; exit 2 ;;
        *)   STAMP="$1"; shift ;;   # 位置参数 = 时间戳
    esac
done

# 输出根目录：默认落 `_ref/r1_runs/`（可写）。不能放 glTF-Sample-Assets/screenshot/runs：
# 本机沙箱对 rust 进程在该路径下建目录/写文件一律 PermissionDenied(5)，
# 之前 r1_capture 会在「创建 R1 目录失败」处 panic，脚本直接失败。
# 可用环境变量 R1_OUT_ROOT 覆盖（例如指回 glTF-Sample-Assets/screenshot/runs）。
OUT_ROOT="${R1_OUT_ROOT:-$ROOT/_ref/r1_runs}"
[[ -n "$STAMP" ]] || STAMP="$(date +%Y%m%d-%H%M%S)"
RUN="$OUT_ROOT/$STAMP"
mkdir -p "$RUN"
COMMIT="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"

echo "=== R1 逐格式变体回归（$MODE）==="
echo "仓库根: $ROOT"
echo "时间戳: $STAMP（提交 $COMMIT）"
echo "产物目录: $RUN"

# r1_capture 内部 spawn target/debug/r3e.exe，必须先构建该二进制
echo "[1/4] 构建 r3e 二进制与抓图/比对示例..."
cargo build -q -p r3e-app --bin r3e
cargo build -q -p r3e-asset --example r1_capture --example r1_compare

echo "[2/4] 抓取（日志重定向到文件，避免 Windows pipe 死锁）..."
# --gif-all：凡含 animations 的模型都出 GIF（缺省只在官方样例本身给了 GIF 时才出）。
# 注意：不要用 `| grep ... || true` 吞掉退出码——抓取失败必须显式报错，
# 否则会在旧 manifest 上报假成功、产物目录空空如也却返回 0。
set +e
cargo run -q -p r3e-asset --example r1_capture -- \
    "${ARGS[@]}" --out "$RUN" --gif-all > /tmp/r1_regression.log 2>&1
CAP_RC=$?
set -e
grep -E "^\[|总计|产物目录" /tmp/r1_regression.log || true
if [[ $CAP_RC -ne 0 ]]; then
    echo "错误：抓取失败（退出码 $CAP_RC），完整日志：/tmp/r1_regression.log" >&2
    tail -30 /tmp/r1_regression.log >&2
    exit "$CAP_RC"
fi

echo "[3/4] 产物统计与落盘校验..."
python - "$RUN" <<'PY'
import json, sys
from pathlib import Path

run = Path(sys.argv[1])
r1 = run / "R1"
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
    # 成功记录 = manifest 里 views 列出的那些视图文件（+ 可选 GIF）。
    wanted = [r1 / model / f"{label}__{v}.png" for v in (r.get("views") or [])]
    # GIF 按 manifest 记录的**实际文件名**核对：morph 多片段资产产出的是
    # `{label}__morph_{片段}.gif`，机械拼 `{label}.gif` 会让单跑 MorphStressTest
    # 在收尾校验里误报「文件缺失」（文件其实都在）。
    # 没有实名记录（旧格式 manifest）时回退旧规则。
    gif_name = r.get("gif")
    if isinstance(gif_name, str) and gif_name:
        wanted.append(r1 / model / gif_name)
    elif gif_name:
        wanted.append(r1 / model / f"{label}.gif")
    for f in wanted:
        if not f.is_file() or f.stat().st_size < 5000:
            missing.append(str(f))
        else:
            generated.append(f.resolve())
if missing:
    print("错误：以下成功记录的文件缺失或过小：")
    for m in missing[:20]:
        print("  ", m)
    raise SystemExit(1)

# 清单落在运行目录根，不放进 R1 —— 比对会遍历树内文件，多出来的会误判成 new。
listing = run / "_generated_files.txt"
listing.write_text("\n".join(str(p) for p in generated) + "\n", encoding="utf-8")
print(f"生成文件 {len(generated)} 个，清单已写入 {listing.resolve()}")
PY

# 清理中间产物：_frames 是逐帧 PNG（GIF 已合成）、场景 JSON 只在抓图时有意义。
# 留在树里会让比对把它们当成新增项。顺序必须「先删文件、再删目录」：
# _frames 里此时还留着 _scene*.json，先 rmdir 会失败，在 set -e 下把脚本直接截停
# （历史现象：脚本在 [3/4] 之后静默退出、没有 diff 报告）。rmdir 仍留空兜底并忽略失败。
if [[ -d "$RUN/R1/_frames" ]]; then
    find "$RUN/R1/_frames" -maxdepth 1 -name '_scene*.json' -delete 2>/dev/null || true
    rmdir "$RUN/R1/_frames" 2>/dev/null || true
fi
find "$RUN/R1" -maxdepth 1 -name '_scene*.json' -delete 2>/dev/null || true

if [[ "$FREEZE" -eq 1 ]]; then
    echo "=== 冻结为新基线 → $SHOT/snapshot ==="
    # 不用 rm -rf 覆盖：①部分环境把批量删除拦成「待确认」，脚本会中途停住；
    # ②上一版基线本身值得留一版——多视图换成另一种口径时，能拿它对照「到底改了哪些图」。
    # 所以旧基线改名成 snapshot.prev-<stamp>，只留一代，更早的由人工确认后清理。
    if [[ -d "$SHOT/snapshot" ]]; then
        PREV="$SHOT/snapshot.prev-$STAMP"
        [[ -e "$PREV" ]] && PREV="$PREV.$(date +%s)"
        mv "$SHOT/snapshot" "$PREV"
        echo "旧基线保留为：$PREV（确认无误后可手动删除）"
    fi
    mkdir -p "$SHOT/snapshot"
    cp -r "$RUN/R1/." "$SHOT/snapshot/"
    rm -f "$SHOT/snapshot/_manifest.json"
    echo "基线已更新：$(find "$SHOT/snapshot" -type f | wc -l) 个文件（$(du -sh "$SHOT/snapshot" | cut -f1)）"
fi

if [[ "$DO_COMPARE" -eq 1 && ! -d "$SHOT/snapshot" ]]; then
    echo "缺少基线 $SHOT/snapshot，跳过比对（先用 --freeze-baseline 建一份）"
    DO_COMPARE=0
fi

if [[ "$DO_COMPARE" -eq 1 ]]; then
    echo "[4/4] 比对 snapshot ↔ R1 → $RUN/diff ..."
    cargo run -q -p r3e-asset --example r1_compare -- \
        --base "$SHOT/snapshot" \
        --actual "$RUN/R1" \
        --out "$RUN/diff" \
        --stamp "$STAMP" \
        --unstable-list "$SHOT/animated_models.txt"
else
    echo "[4/4] 跳过比对"
fi

echo "[摘要] 写 RUN.json / RUN.md ..."
export STAMP RUN COMMIT DO_COMPARE SHOT
python - <<'PY'
import datetime, json, os
from pathlib import Path

stamp = os.environ["STAMP"]
run = Path(os.environ["RUN"])
shot = Path(os.environ["SHOT"])

png = len(list((run / "R1").rglob("*.png")))
gif = len(list((run / "R1").rglob("*.gif")))
rec = {
    "stamp": stamp,
    "commit": os.environ["COMMIT"],
    "finished": datetime.datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
    "png": png,
    "gif": gif,
    "baseline": str(shot / "snapshot"),
}

summary = None
rp = run / "diff" / "report.json"
if rp.exists():
    r = json.loads(rp.read_text(encoding="utf-8"))
    keys = ("total", "identical", "passed", "failed", "new", "missing",
            "errors", "baseline_unstable")
    summary = {k: (r.get(k) or 0) for k in keys}
    rec["tolerance"] = {"channel_delta": r.get("channel_delta"),
                        "bad_pixel_ratio": r.get("bad_pixel_ratio")}
    rec["result"] = summary
(run / "RUN.json").write_text(json.dumps(rec, ensure_ascii=False, indent=2) + "\n",
                              encoding="utf-8")

md = [f"# R1 回归 {stamp}", "",
      f"- 提交：`{rec['commit']}`",
      f"- 完成：{rec['finished']}",
      f"- 抓图：{png} PNG / {gif} GIF",
      f"- 基线：`{rec['baseline']}`", ""]
if summary:
    md += ["| 总计 | 逐字节一致 | 容差内 | 超差 | 新增 | 缺失 | 错误 | 基线不可复现 |",
           "|---|---|---|---|---|---|---|---|",
           "| {total} | {identical} | {passed} | {failed} | {new} | {missing} | {errors} | {baseline_unstable} |"
           .format(**summary), ""]
    t = rec["tolerance"]
    md += [f"容差：单像素最大通道差 ≤ {t['channel_delta']}，坏点比例 ≤ {t['bad_pixel_ratio']}",
           "", "明细见 `diff/report.md`，差异图见 `diff/*.diff.png`。"]
else:
    md += ["本次未比对（`--no-compare` 或基线缺失）。"]
(run / "RUN.md").write_text("\n".join(md) + "\n", encoding="utf-8")
print(f"RUN.json / RUN.md 已写入 {run}")
PY

echo
echo "=== 完成：$RUN ==="
echo "本次产物：$(find "$RUN" -type f | wc -l) 个文件"
[[ "$DO_COMPARE" -eq 1 ]] && echo "报告：$RUN/diff/report.md"
exit 0
