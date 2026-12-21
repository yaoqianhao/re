#!/usr/bin/env python3
"""R1 联系表：第一列放官方 screenshot，后面按顺序放各个固定视图。

每行一个模型，列顺序默认 ``screenshot / front / iso / top / side / back``，
和 R1 基线目录里的产物一一对应（``{model}_{variant}__{view}.png``）。

用法（在仓库根执行，任意 cwd 也可，脚本自己定位仓库根）：

    # 全部模型（153 个），写到 <run>/contact_sheet.png
    python scripts/r1_contact_sheet.py

    # 指定模型，方便肉眼看几个重点
    python scripts/r1_contact_sheet.py --models Box,DamagedHelmet,PotOfCoals

    # 换一套产物（默认读冻结基线 snapshot/）
    python scripts/r1_contact_sheet.py --run glTF-Sample-Assets/screenshot/runs/<ts>/R1 \
        --out /tmp/sheet.png

    # 只看两个视图、把格子放大
    python scripts/r1_contact_sheet.py --models Fox --views front,iso --cell 512x288

    # 列出可用模型（不画图）
    python scripts/r1_contact_sheet.py --list

约定：
  * 官方图按 ``Models/<模型>/screenshot/screenshot.{jpg,jpeg,png}`` → 再退到
    ``Models/<模型>/screenshot.{jpg,jpeg,png}`` 查找；都找不到就画一个占位格，
    不会让整张表失败。
  * 单元格按 ``contain`` 居中留黑边，保持长宽比；官方图和 1280×720 的抓图混排
    也不会被拉变形。
  * 字体优先用系统里的微软雅黑 / Segoe UI（模型名里可能有 ``Unicode❤♻Test``
    这类字符，位图默认字体会画成方框）。
"""

from __future__ import annotations

import argparse
import os
import re
import sys
from pathlib import Path

try:
    from PIL import Image, ImageDraw, ImageFont
except ImportError:  # pragma: no cover - 环境缺依赖时的明确提示
    sys.exit("需要 Pillow：pip install pillow")

DEFAULT_VIEWS = ["front", "iso", "top", "side", "back"]
SHOT_EXTS = ("jpg", "jpeg", "png")

BG = (24, 26, 30)
FG = (232, 235, 240)
LABEL = (255, 200, 120)
MUTED = (120, 124, 132)

FONT_CANDIDATES = (
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\seguisym.ttf",
    r"C:\Windows\Fonts\segoeui.ttf",
    r"C:\Windows\Fonts\arial.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
)

# 缺字判定用私用区码位（正常字体不会映射它），渲染出来就是 .notdef 方块。
_NOTDEF = "\ue000"
_COVER_CACHE: dict[tuple[str, str], bool] = {}


def repo_root() -> Path:
    """脚本位于 <repo>/scripts/ 下，仓库根就是它的上两级。"""
    return Path(__file__).resolve().parent.parent


def _render_glyph(path: str, ch: str) -> bytes:
    """把单个字符渲染成小位图，用于判断字体里到底有没有这个字形。"""
    img = Image.new("L", (48, 48), 0)
    ImageDraw.Draw(img).text((4, 4), ch, font=ImageFont.truetype(path, 32), fill=255)
    return img.tobytes()


def _covers(path: str, ch: str) -> bool:
    key = (path, ch)
    if key in _COVER_CACHE:
        return _COVER_CACHE[key]
    try:
        ok = _render_glyph(path, ch) != _render_glyph(path, _NOTDEF)
    except OSError:
        ok = False
    _COVER_CACHE[key] = ok
    return ok


def load_font(size: int, text: str = ""):
    """取第一个能完整渲染 `text` 的字体。

    Pillow 不做字形回退，字体里没有的码位会直接画成方块——`Unicode❤♻Test`
    这种模型名在微软雅黑下就是「Unicode□□Test」。所以按候选链逐个验字形。
    """
    chars = {c for c in text if not c.isspace()}
    for path in FONT_CANDIDATES:
        if not os.path.exists(path):
            continue
        if chars and not all(_covers(path, c) for c in chars):
            continue
        try:
            return ImageFont.truetype(path, size)
        except OSError:
            continue
    try:  # Pillow >= 9.2 的默认字体可以指定字号
        return ImageFont.load_default(size=size)
    except TypeError:
        return ImageFont.load_default()


def parse_cell(text: str) -> tuple[int, int]:
    m = re.fullmatch(r"(\d+)[xX*](\d+)", text.strip())
    if not m:
        raise argparse.ArgumentTypeError(f"格子尺寸要写成 280x158，收到 {text!r}")
    w, h = int(m.group(1)), int(m.group(2))
    if w < 32 or h < 32:
        raise argparse.ArgumentTypeError("格子太小了，至少 32x32")
    return w, h


def split_list(text: str) -> list[str]:
    return [p.strip() for p in re.split(r"[,\s]+", text) if p.strip()]


def parse_models(text: str, known) -> list[str]:
    """解析 --models。

    模型名里可能有空格（`Box With Spaces`），所以不能无脑按空白切：
    先按逗号分段，每段整体命中就直接用；整体不命中、但空白切开的每一段都是
    已知模型时（`Box DamagedHelmet`），才按空白展开。
    """
    out: list[str] = []
    for chunk in (c.strip() for c in text.split(",")):
        if not chunk:
            continue
        if chunk in known:
            out.append(chunk)
            continue
        tokens = chunk.split()
        if len(tokens) > 1 and all(t in known for t in tokens):
            out.extend(tokens)
        else:
            out.append(chunk)  # 未知模型，交给调用方报警告
    return out


def index_run(run: Path) -> dict[str, dict[str, str]]:
    """扫 run 目录，返回 {模型: {视图: png 路径}}；同一模型多变体时取字典序第一个。"""
    found: dict[str, dict[str, dict[str, str]]] = {}
    for path in sorted(run.glob("*/*__*.png")):
        model_dir = path.parent.name
        stem = path.stem
        if "__" not in stem:
            continue
        label, view = stem.rsplit("__", 1)
        # label 形如 `{model}_{variant}`；变体名里也带下划线（glTF-Binary 等），
        # 但模型名是目录名，直接按目录名剥前缀最稳。
        prefix = f"{model_dir}_"
        variant = label[len(prefix) :] if label.startswith(prefix) else label
        found.setdefault(model_dir, {}).setdefault(variant, {})[view] = str(path)
    out: dict[str, dict[str, str]] = {}
    for model, variants in found.items():
        variant = "glTF" if "glTF" in variants else sorted(variants)[0]
        out[model] = variants[variant]
    return out


def official_shot(assets: Path, model: str) -> Path | None:
    base = assets / "Models" / model
    for ext in SHOT_EXTS:
        for cand in (base / "screenshot" / f"screenshot.{ext}", base / f"screenshot.{ext}"):
            if cand.is_file():
                return cand
    return None


# 官方 screenshot 只有动图（gif / webp）时的候选：优先高清版，其次普通版。
# 这些模型的 screenshot 目录里没有静态 png/jpg，旧逻辑会画「无官方 screenshot」
# 占位格（整格深色）—— 联系表要求第一列必须是来源准确的官方图，不能是黑的，
# 所以这里退到动图的首帧（官方图源本身，不是 r3e 渲染结果）。
ANIM_SHOT_NAMES = (
    "screenshot-large.gif",
    "screenshot.gif",
    "screenshot_animated.webp",
    "screenshot.webp",
    "screenshot.png",
)


def official_shot_any(assets: Path, model: str):
    """返回 (图像对象, 来源文件名) 或 None。

    先找静态 screenshot.{jpg,jpeg,png}；没有就退到官方动图（gif/webp）的首帧，
    用 Pillow 解码（GIF 首帧 / 动图封面帧），保证第一列永远有真实来源的图。
    """
    shot = official_shot(assets, model)
    if shot is not None:
        try:
            return Image.open(shot).convert("RGB"), shot.name
        except Exception:
            pass
    base = assets / "Models" / model / "screenshot"
    for name in ANIM_SHOT_NAMES:
        cand = base / name
        if not cand.is_file():
            continue
        try:
            im = Image.open(cand)
            try:
                im.seek(0)
            except Exception:
                pass
            return im.convert("RGB"), name
        except Exception:
            continue
    return None


def fit_contain(img: Image.Image, w: int, h: int) -> Image.Image:
    canvas = Image.new("RGB", (w, h), BG)
    ratio = min(w / img.width, h / img.height)
    size = (max(1, int(img.width * ratio)), max(1, int(img.height * ratio)))
    canvas.paste(img.resize(size, Image.LANCZOS), ((w - size[0]) // 2, (h - size[1]) // 2))
    return canvas


def placeholder(w: int, h: int, text: str, font) -> Image.Image:
    canvas = Image.new("RGB", (w, h), BG)
    ImageDraw.Draw(canvas).text((6, 6), text, font=font, fill=MUTED)
    return canvas


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(
        description="生成 R1 联系表：官方 screenshot + 各固定视图",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    ap.add_argument("--root", type=Path, default=repo_root(), help="仓库根（默认脚本所在仓库）")
    ap.add_argument("--assets", type=Path, default=None, help="glTF-Sample-Assets 目录")
    ap.add_argument("--run", type=Path, default=None, help="抓图产物目录（默认冻结基线 snapshot/）")
    ap.add_argument("--out", type=Path, default=None, help="输出 PNG（默认 <run>/contact_sheet.png）")
    ap.add_argument("--models", default="", help="逗号/空格分隔的模型名；缺省=全部")
    ap.add_argument("--views", default=",".join(DEFAULT_VIEWS), help="视图列，默认 front,iso,top,side,back")
    ap.add_argument("--cell", type=parse_cell, default=(280, 158), help="单元格 宽x高，默认 280x158")
    ap.add_argument("--gap", type=int, default=6, help="格子间距，默认 6")
    ap.add_argument("--list", action="store_true", help="只列出可用模型，不画图")
    args = ap.parse_args(argv)

    assets = args.assets or (args.root / "glTF-Sample-Assets")
    run = args.run or (assets / "screenshot" / "snapshot")
    if not run.is_dir():
        sys.exit(f"找不到抓图目录：{run}")

    index = index_run(run)
    if not index:
        sys.exit(f"{run} 里没有 `*__<view>.png` 产物——先跑 scripts/r1_regression.sh")

    if args.models.strip():
        models = parse_models(args.models, index)
        unknown = [m for m in models if m not in index]
        if unknown:
            print(f"[warn] 这些模型在 {run} 里没有产物，已跳过：{', '.join(unknown)}", file=sys.stderr)
        models = [m for m in models if m in index]
    else:
        models = sorted(index)
    if not models:
        sys.exit("没有可画的模型")

    if args.list:
        print("\n".join(models))
        return 0

    views = [v for v in split_list(args.views)]
    if not views:
        sys.exit("--views 不能为空")

    cw, ch = args.cell
    gap = args.gap
    label_h = max(24, int(cw * 0.075))
    # 表头单独占一条带：空一行，避免和第一行的模型名叠在一起。
    header_h = label_h + gap * 2
    font_ph = load_font(max(11, int(label_h * 0.5)))
    font_head = load_font(max(13, int(label_h * 0.66)))
    row_font_size = max(13, int(label_h * 0.72))

    headers = ["screenshot"] + views
    width = gap + len(headers) * (cw + gap)
    height = header_h + gap + len(models) * (ch + label_h + gap)
    sheet = Image.new("RGB", (width, height), BG)
    draw = ImageDraw.Draw(sheet)

    for i, head in enumerate(headers):
        draw.text((gap + i * (cw + gap) + 4, 4), head, font=font_head, fill=LABEL)

    missing_shot: list[str] = []
    missing_view: list[str] = []
    for row, model in enumerate(models):
        y = header_h + gap + row * (ch + label_h + gap)
        draw.text((gap + 2, y - label_h + 3), model, font=load_font(row_font_size, model), fill=FG)

        shot = official_shot_any(assets, model)
        if shot is None:
            missing_shot.append(model)
            cell = placeholder(cw, ch, "(无官方 screenshot)", font_ph)
        else:
            shot_img, shot_src = shot
            cell = fit_contain(shot_img, cw, ch)
            if shot_src.lower().endswith((".gif", ".webp")):
                # 动图首帧：在格子角上标出来源，不改变图片内容
                ImageDraw.Draw(cell).text((5, 4), f"{shot_src} (frame 0)", font=font_ph, fill=(255, 220, 130))
        sheet.paste(cell, (gap, y))

        for col, view in enumerate(views, start=1):
            path = index[model].get(view)
            if path is None or not os.path.isfile(path):
                missing_view.append(f"{model}/{view}")
                cell = placeholder(cw, ch, f"(缺 {view})", font_ph)
            else:
                cell = fit_contain(Image.open(path).convert("RGB"), cw, ch)
            sheet.paste(cell, (gap + col * (cw + gap), y))

    out = args.out or (run / "contact_sheet.png")
    out.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(out)

    print(f"模型 {len(models)} 个 × 列 {len(headers)}（{', '.join(headers)}）→ {out}")
    print(f"尺寸 {sheet.width}x{sheet.height}")
    if missing_shot:
        print(f"[info] 无官方 screenshot（画占位格）：{len(missing_shot)} 个 —— {', '.join(missing_shot[:8])}"
              + (" ..." if len(missing_shot) > 8 else ""))
    if missing_view:
        print(f"[info] 缺视图（画占位格）：{len(missing_view)} 处 —— {', '.join(missing_view[:8])}"
              + (" ..." if len(missing_view) > 8 else ""))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
