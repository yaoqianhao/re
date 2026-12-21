#!/usr/bin/env python3
"""全量对比联系表：每个模型一行，依次是「参考 / r3e / 差异放大」。

比 `compare.py` 的逐模型 diff 更偏向「一眼看全局」：153 个模型拼成一张图，
行按 `body mean`（只算几何覆盖像素的平均绝对误差，0..255）从差到好排序，
所以最需要修的排在最上面。

列说明（`--cols` 可改）：
  ref         Khronos glTF-Sample-Renderer 的抓图
  r3e         本引擎同一机位抓的图
  diff        |ref - r3e| 的逐通道最大差，按阈值上色（黑=≤2，黄=2..8，橙=>8）
  amp         差异 × `--amp` 的灰度图，便于看清「亮度整体偏移」这类小差异

用法（在仓库根执行）：
  python scripts/parity_contact_sheet.py \
      --ref _ref/parity/ref --r3e _ref/parity/r3e_after \
      --json _ref/parity/compare_after.json \
      --out _ref/parity/contact_sheet.png

  # 只看最差的 30 个 / 指定模型
  python scripts/parity_contact_sheet.py --top 30
  python scripts/parity_contact_sheet.py --models DamagedHelmet,Box

  # 每页最多多少行（默认 0=全部拼一张，过高的 PNG 有些看图软件打不开）
  python scripts/parity_contact_sheet.py --rows 40 --out-prefix /tmp/sheet
"""
from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path

try:
    from PIL import Image, ImageDraw, ImageFont
except ImportError:  # pragma: no cover
    sys.exit("需要 Pillow：pip install pillow")

BG = (24, 26, 30)
FG = (232, 235, 240)
LABEL = (255, 200, 120)
MUTED = (120, 124, 132)
R3E_CAP = (110, 190, 255)

FONT_CANDIDATES = (
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\seguisym.ttf",
    r"C:\Windows\Fonts\segoeui.ttf",
    r"C:\Windows\Fonts\arial.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
)


def load_font(size: int, text: str = ""):
    """按候选链取字体；带非 ASCII 的模型名（`Unicode❤♻Test`）要能覆盖所有字符。"""
    chars = {c for c in text if not c.isspace() and ord(c) > 127}
    for path in FONT_CANDIDATES:
        if not os.path.exists(path):
            continue
        if chars:
            try:
                f = ImageFont.truetype(path, size)
                # 简单覆盖判定：用私用区码位对比字形位图
                def glyph(ch):
                    im = Image.new("L", (32, 32), 0)
                    ImageDraw.Draw(im).text((2, 2), ch, font=f, fill=255)
                    return im.tobytes()
                nd = glyph("\ue000")
                if not all(glyph(c) != nd for c in chars):
                    continue
            except OSError:
                continue
        try:
            return ImageFont.truetype(path, size)
        except OSError:
            continue
    try:
        return ImageFont.load_default(size=size)
    except TypeError:
        return ImageFont.load_default()


def parse_cell(text: str) -> tuple[int, int]:
    try:
        w, h = text.lower().split("x")
        w, h = int(w), int(h)
    except ValueError:
        raise argparse.ArgumentTypeError(f"格子尺寸要写成 320x180，收到 {text!r}")
    if w < 32 or h < 32:
        raise argparse.ArgumentTypeError("格子太小了，至少 32x32")
    return w, h


def fit_contain(img: Image.Image, w: int, h: int) -> Image.Image:
    canvas = Image.new("RGB", (w, h), BG)
    ratio = min(w / img.width, h / img.height)
    size = (max(1, int(img.width * ratio)), max(1, int(img.height * ratio)))
    canvas.paste(img.resize(size, Image.LANCZOS), ((w - size[0]) // 2, (h - size[1]) // 2))
    return canvas


def diff_panel(a: Image.Image, b: Image.Image, w: int, h: int, amp: float) -> tuple[Image.Image, Image.Image]:
    """返回 (阈值上色差异图, 放大的灰度差异图)。两者都缩放到格子大小。"""
    if a.size != b.size:
        a = a.resize((w, h), Image.LANCZOS)
        b = b.resize((w, h), Image.LANCZOS)
    aw, ah = a.size
    pa, pb = a.load(), b.load()
    hot = Image.new("RGB", (aw, ah))
    hot_px = hot.load()
    gray = Image.new("RGB", (aw, ah))
    g_px = gray.load()
    for y in range(ah):
        for x in range(aw):
            r1, g1, b1 = pa[x, y]
            r2, g2, b2 = pb[x, y]
            d = max(abs(r1 - r2), abs(g1 - g2), abs(b1 - b2))
            # 阈值上色：<=2 视为「视觉无差」，黑底不画
            if d > 8:
                hot_px[x, y] = (min(255, d * 3), min(255, d * 3) // 2, 0)
            elif d > 2:
                hot_px[x, y] = (min(255, d * 24), min(255, d * 24), 0)
            else:
                hot_px[x, y] = (0, 0, 0)
            v = min(255, int(d * amp))
            g_px[x, y] = (v, v, v)
    return (
        fit_contain(hot, w, h),
        fit_contain(gray, w, h),
    )


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description="参考 vs r3e 全量对比联系表")
    ap.add_argument("--ref", default="_ref/parity/ref", help="参考图目录")
    ap.add_argument("--r3e", default="_ref/parity/r3e_after", help="r3e 抓图目录")
    ap.add_argument("--json", default="", help="compare.py 产出的 json；缺省则按文件名顺序")
    ap.add_argument("--out", default="_ref/parity/contact_sheet.png", help="输出 PNG")
    ap.add_argument("--out-prefix", default="", help="分页输出前缀（与 --rows 联用）")
    ap.add_argument("--models", default="", help="逗号分隔，只画这些模型")
    ap.add_argument("--top", type=int, default=0, help="只画最差的 N 个（按 body mean）")
    ap.add_argument("--cols", default="ref,r3e,diff", help="列：ref,r3e,diff,amp 的任意子集")
    ap.add_argument("--cell", type=parse_cell, default=(320, 180), help="单元格 宽x高，默认 320x180")
    ap.add_argument("--gap", type=int, default=6)
    ap.add_argument("--rows", type=int, default=0, help="每页最多行数；0=不分页")
    ap.add_argument("--amp", type=float, default=8.0, help="amp 列差异放大倍数")
    args = ap.parse_args(argv)

    cols = [c.strip() for c in args.cols.split(",") if c.strip()]
    for c in cols:
        if c not in ("ref", "r3e", "diff", "amp"):
            sys.exit(f"未知列 {c!r}，可选 ref,r3e,diff,amp")

    stats: dict[str, dict] = {}
    if args.json:
        with open(args.json, encoding="utf-8") as f:
            for row in json.load(f):
                if row.get("status") == "ok":
                    stats[row["model"]] = row

    ref_dir, r3e_dir = Path(args.ref), Path(args.r3e)
    names = sorted(p.stem for p in ref_dir.glob("*.png"))
    if args.models.strip():
        want = {m.strip() for m in args.models.split(",") if m.strip()}
        names = [n for n in names if n in want]
    # 缺 r3e 图的排到最后（标 missing），但仍画出来提醒
    def sort_key(n: str):
        if n in stats:
            return (0, -stats[n]["body"]["mean"], n)
        return (1, 0.0, n)

    names.sort(key=sort_key)
    if args.top > 0:
        names = names[: args.top]

    cw, ch = args.cell
    gap = args.gap
    label_h = max(26, int(cw * 0.085))
    header_h = label_h + gap * 2
    font_ph = load_font(max(11, int(label_h * 0.5)))
    font_head = load_font(max(13, int(label_h * 0.62)))
    row_font = max(13, int(label_h * 0.7))

    width = gap + len(cols) * (cw + gap)
    per_page = args.rows if args.rows > 0 else len(names)
    pages = max(1, (len(names) + per_page - 1) // per_page)
    out_base = Path(args.out)

    for page in range(pages):
        chunk = names[page * per_page : (page + 1) * per_page]
        height = header_h + gap + len(chunk) * (ch + label_h + gap)
        sheet = Image.new("RGB", (width, height), BG)
        draw = ImageDraw.Draw(sheet)
        for i, head in enumerate(cols):
            draw.text((gap + i * (cw + gap) + 4, 4), head, font=font_head, fill=LABEL)

        for row, name in enumerate(chunk):
            y = header_h + gap + row * (ch + label_h + gap)
            st = stats.get(name)
            if st:
                label = f"{name}   body {st['body']['mean']:.2f}  all {st['all']['mean']:.2f}"
            else:
                label = name
            draw.text((gap + 2, y - label_h + 3), label, font=load_font(row_font, name), fill=FG)
            if name in stats and st is not None:
                m = st["body"]["mean"]
                # 一眼判断：差的标红，好的标绿
                color = (230, 80, 80) if m >= 12 else (220, 180, 60) if m >= 5 else (110, 200, 120)
                draw.text(
                    (width - gap - 96, y - label_h + 3),
                    f"{m:.1f}",
                    font=font_head,
                    fill=color,
                )

            ref_p = ref_dir / f"{name}.png"
            r3e_p = r3e_dir / f"{name}.png"
            ref_img = Image.open(ref_p).convert("RGB") if ref_p.is_file() else None
            r3e_img = Image.open(r3e_p).convert("RGB") if r3e_p.is_file() else None

            for col, kind in enumerate(cols):
                x = gap + col * (cw + gap)
                if kind == "ref":
                    cell = fit_contain(ref_img, cw, ch) if ref_img else _placeholder(cw, ch, "缺 ref", font_ph)
                elif kind == "r3e":
                    if r3e_img:
                        cell = fit_contain(r3e_img, cw, ch)
                    else:
                        cell = _placeholder(cw, ch, "缺 r3e", font_ph)
                else:
                    if ref_img and r3e_img:
                        hot, gray = diff_panel(ref_img, r3e_img, cw, ch, args.amp)
                        cell = hot if kind == "diff" else gray
                    else:
                        cell = _placeholder(cw, ch, "无法 diff", font_ph)
                sheet.paste(cell, (x, y))

        if pages == 1:
            out = out_base
        else:
            prefix = args.out_prefix or str(out_base.with_suffix(""))
            out = Path(f"{prefix}_{page + 1:02d}.png")
        out.parent.mkdir(parents=True, exist_ok=True)
        sheet.save(out)
        print(f"页 {page + 1}/{pages}：{len(chunk)} 个模型 × {len(cols)} 列 → {out}（{sheet.width}x{sheet.height}）")

    if stats:
        ok = [stats[n] for n in names if n in stats]
        if ok:
            avg_body = sum(r["body"]["mean"] for r in ok) / len(ok)
            avg_all = sum(r["all"]["mean"] for r in ok) / len(ok)
            print(f"-- {len(ok)} 个有统计的模型：avg body mean={avg_body:.3f}, avg all mean={avg_all:.3f}")
    return 0


def _placeholder(w: int, h: int, text: str, font) -> Image.Image:
    canvas = Image.new("RGB", (w, h), BG)
    ImageDraw.Draw(canvas).text((6, 6), text, font=font, fill=MUTED)
    return canvas


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))