#!/usr/bin/env bash
# test_particle_ron.sh —— 在游戏引擎里加载并截图验证一个粒子特效 RON
#
# 用法（在 E:\re 仓库根执行）：
#   bash scripts/test_particle_ron.sh <ron路径> [选项]
#
# 选项：
#   -o PATH    截图输出路径（默认 target/<ron文件名>_test.png）
#   -n N       截帧帧号（默认 420；解析/加载问题用 2 即可）
#   -s PATH    场景 JSON（默认 FX-21 无遮挡基线场景）
#   -c PATH    相机脚本（默认固定视角——避免 orbit 相机墙钟抖动穿模）
#   -b         同时拍无特效基线并输出像素统计 diff（特效净贡献）
#   -t X       时间缩放（默认 0.45，墙钟 ~27fps 时补偿到 60Hz 仿真节奏）
#   -p MODE    粒子后端: cpu（默认）| wgpu | mixed（CPU 丝 + GPU 雾共存）
#   -r         仅加载验证（--run-seconds 2），不截图
#   -h         帮助
#
# 关键约定（本脚本避开的三个历史坑）：
#   1. 不用默认 assets/scene.json——它有近处方块遮挡特效中心；
#      用 fx21_baseline_scene.json（无遮挡黑底场景）。
#   2. 不用 orbit 相机脚本——墙钟 dt 抖动使第 N 帧相机相位随机、可能穿进方块；
#      用 fx21a_filaments_camera_fixed.rhai（固定视角，截图可复现）。
#   3. 统计用 diff 口径——场景背景本身有暖色像素，必须减掉基线才是特效净贡献。
#
# 示例：
#   bash scripts/test_particle_ron.sh assets/quality/stage3/fx21a_energy_filaments.ron -b
#   bash scripts/test_particle_ron.sh E:/Particle/assets/effects/filament.ron -n 300 -o target/filament_check.png
#   bash scripts/test_particle_ron.sh assets/quality/stage3/fx21a_energy_filaments.ron -r

set -euo pipefail

# 定位仓库根（脚本所在目录的上一级），允许从任意 cwd 调用
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BIN="target/x86_64-pc-windows-gnu/release/r3e.exe"
SCENE="assets/quality/stage3/fx21_baseline_scene.json"
CAMERA="assets/quality/stage3/fx21a_filaments_camera_fixed.rhai"
FRAMES=420
OUT=""
TIMESCALE="0.45"
BACKEND="cpu"
WITH_BASELINE=0
RUN_ONLY=0

usage() { sed -n '2,24p' "${BASH_SOURCE[0]}"; }

# 手工解析：选项可出现在 RON 路径之前或之后（getopts 遇首个位置参数即停止）
RON=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o) OUT="$2"; shift 2 ;;
        -n) FRAMES="$2"; shift 2 ;;
        -s) SCENE="$2"; shift 2 ;;
        -c) CAMERA="$2"; shift 2 ;;
        -t) TIMESCALE="$2"; shift 2 ;;
        -p) BACKEND="$2"; shift 2 ;;
        -b) WITH_BASELINE=1; shift ;;
        -r) RUN_ONLY=1; shift ;;
        -h) usage; exit 0 ;;
        -*) echo "未知选项: $1" >&2; usage; exit 2 ;;
        *)  if [ -n "$RON" ]; then echo "错误：多个 RON 路径: $RON / $1" >&2; exit 2; fi
            RON="$1"; shift ;;
    esac
done

if [ -z "$RON" ]; then
    echo "错误：缺少 RON 路径" >&2
    usage
    exit 2
fi

[ -f "$BIN" ] || { echo "错误：引擎二进制不存在: $BIN（先 cargo build --release --target x86_64-pc-windows-gnu --bin r3e）" >&2; exit 1; }
[ -f "$RON" ] || { echo "错误：RON 文件不存在: $RON" >&2; exit 1; }
[ -f "$SCENE" ] || { echo "错误：场景文件不存在: $SCENE" >&2; exit 1; }
[ -f "$CAMERA" ] || { echo "错误：相机脚本不存在: $CAMERA" >&2; exit 1; }

if [ "$RUN_ONLY" -eq 1 ]; then
    echo "== 仅加载验证: $RON =="
    "$BIN" "$SCENE" "$CAMERA" --particle-effect "$RON" --particle-backend "$BACKEND" --run-seconds 2
    echo "== 加载验证完成（2 秒无崩溃）=="
    exit 0
fi

if [ -z "$OUT" ]; then
    STEM="$(basename "$RON" .ron)"
    OUT="target/${STEM}_test.png"
fi
mkdir -p "$(dirname "$OUT")"

echo "== 拍基线（无特效）=="
BASE="target/$(basename "$RON" .ron)_baseline.png"
"$BIN" "$SCENE" "$CAMERA" \
    --capture-frame "$BASE" --capture-after "$FRAMES" --time-scale "$TIMESCALE" 2>&1 | grep -E 'capture|error|Error' || true

echo "== 拍特效: $RON =="
"$BIN" "$SCENE" "$CAMERA" --particle-effect "$RON" --particle-backend "$BACKEND" \
    --capture-frame "$OUT" --capture-after "$FRAMES" --time-scale "$TIMESCALE" 2>&1 | grep -E 'capture|error|Error' || true

[ -f "$OUT" ] || { echo "错误：截图未生成: $OUT" >&2; exit 1; }
echo "截图完成: $OUT ($(wc -c < "$OUT") bytes)"

if [ "$WITH_BASELINE" -eq 1 ]; then
    echo "== 像素统计（特效净贡献 diff）=="
    python scripts/analyze_fx.py --diff "$OUT" "$BASE"
else
    echo "提示：加 -b 可输出特效净贡献的像素统计（白热占比/平均亮度/丝宽）。"
fi
