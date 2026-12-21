#!/usr/bin/env bash
# preview_model.sh —— 单个模型预览（R1 同一套取景口径：screenshot + 5 固定视图）
#
# 用法（在 E:\re 仓库根执行，任意 cwd 也行，脚本自己定位仓库根）：
#   bash scripts/preview_model.sh Scaffold                 # 默认变体（glTF-Binary 优先）
#   bash scripts/preview_model.sh Box glTF                 # 指定变体（glTF / glTF-Binary / glTF-Draco ...）
#   bash scripts/preview_model.sh ScatterAnemone glTF --views front,iso
#   bash scripts/preview_model.sh Fox --no-gif             # 含动画时默认也会出 GIF；加此开关只留静态图
#   bash scripts/preview_model.sh Fox --out _ref/preview   # 指定输出根（默认 _ref/preview）
#
# 产物：<out>/<时间戳>/R1/<模型>/<模型>_<变体>__{front,iso,top,side,back}.png
#       + <模型>_<变体>.gif（含动画且未加 --no-gif 时）
#       + manifest.json / 一行汇总
# 结束后打印产物目录与逐张 PNG 路径。不会改动 glTF-Sample-Assets/screenshot 基线。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

usage() { sed -n '2,15p' "${BASH_SOURCE[0]}"; }

MODEL=""
VARIANT=""
VIEWS=""
NO_GIF=0
OUT_ROOT="$ROOT/_ref/preview"
EXTRA=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        -h|--help) usage; exit 0 ;;
        --views) [[ $# -ge 2 ]] || { echo "错误：--views 需要一个逗号分隔的列表" >&2; exit 2; }
                 VIEWS="$2"; shift 2 ;;
        --no-gif) NO_GIF=1; shift ;;
        --out) [[ $# -ge 2 ]] || { echo "错误：--out 需要一个目录" >&2; exit 2; }
               OUT_ROOT="$2"; shift 2 ;;
        --*) echo "未知参数：$1（用 -h 看帮助）" >&2; exit 2 ;;
        *)
            if [[ -z "$MODEL" ]]; then
                MODEL="$1"; shift
            elif [[ -z "$VARIANT" ]]; then
                VARIANT="$1"; shift
            else
                echo "多余参数：$1（用 -h 看帮助）" >&2; exit 2
            fi ;;
    esac
done

[[ -n "$MODEL" ]] || { usage; exit 2; }

MODEL_DIR="$ROOT/glTF-Sample-Assets/Models/$MODEL"
if [[ ! -d "$MODEL_DIR" ]]; then
    echo "错误：模型不存在 glTF-Sample-Assets/Models/$MODEL" >&2
    echo "提示：可查看可用模型：ls glTF-Sample-Assets/Models | head" >&2
    exit 2
fi

# 变体校验：目录里必须有对应的 glb/gltf
if [[ -n "$VARIANT" ]]; then
    VDIR="$MODEL_DIR/$VARIANT"
    shopt -s nullglob
    cand=("$VDIR"/*.glb "$VDIR"/*.gltf)
    shopt -u nullglob
    if [[ ! -d "$VDIR" || ${#cand[@]} -eq 0 ]]; then
        echo "错误：$MODEL 没有可用变体 '$VARIANT'（目录内 glb/gltf）" >&2
        echo "可用变体：" >&2
        for d in "$MODEL_DIR"/glTF*/; do [[ -d "$d" ]] && echo "  $(basename "$d")" >&2; done
        exit 2
    fi
fi

STAMP="$(date +%Y%m%d-%H%M%S)"
RUN="$OUT_ROOT/$STAMP"
mkdir -p "$RUN"

# 与 r1_regression.sh 一致：r1_capture 内部直接 spawn target/debug/r3e.exe
echo "[1/3] 构建 r3e 与 r1_capture..."
cargo build -q -p r3e-app --bin r3e
cargo build -q -p r3e-asset --example r1_capture

ARGS=(--model "$MODEL" --out "$RUN")
[[ -n "$VARIANT" ]] && ARGS+=(--variant "$VARIANT")
[[ -n "$VIEWS" ]] && ARGS+=(--views "$VIEWS")
[[ "$NO_GIF" == "1" ]] && ARGS+=(--no-gif)
ARGS+=("${EXTRA[@]}")

echo "[2/3] 抓图：$MODEL${VARIANT:+ / $VARIANT}${VIEWS:+（视图 $VIEWS）}..."
cargo run -q -p r3e-asset --example r1_capture -- "${ARGS[@]}"

echo "[3/3] 产物："
R1DIR="$RUN/R1/$MODEL"
if [[ ! -d "$R1DIR" ]]; then
    echo "错误：未生成 $R1DIR" >&2
    exit 1
fi
find "$R1DIR" -maxdepth 1 -type f \( -name '*.png' -o -name '*.gif' \) | sort | while read -r f; do
    echo "  $f"
done
echo "产物目录: $R1DIR"
