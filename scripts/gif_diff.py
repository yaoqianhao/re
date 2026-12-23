#!/usr/bin/env python3
"""GIF 帧差判据（morph 能力完整化方案 §4.5 / §6.2）。

用一句话说明它解决什么：R1 出的 GIF「看起来在动」不算证据，必须给出
`distinct_frames` 与逐帧差分的数字，否则「12 帧逐帧差 0.00」这种缺陷只能靠肉眼发现。

两种用法：

1. 只看自己的 GIF（形态自检）：
   `python scripts/gif_diff.py --ours _ref/r1_runs/<stamp>/R1/X/X.gif`
2. 与官方 GIF 对拍（相位对齐）：
   `python scripts/gif_diff.py --ours X.gif --official OfficialX.gif --phase-align`

门禁入口是 `cargo xtask gif-diff`（本脚本不直接在 CI 里跑）：它负责 `--ours <目录>`
展开、缺产物 skip（退出 2，**不算通过**）与退出码汇总。`--selftest` 是那条门的反向
自检（合成 GIF，不需要 GPU / 官方资产）：缺文件必须 2、冻住的 GIF 必须 1、正常 GIF
必须 0 —— 证明「怎么跑都能绿」不成立。

判据口径（与 `_ref/parity/compare.py` 同源）：

* **distinct_frames**：相邻两帧里，「任一分量差 > `--pix-delta`」的像素占比超过
  `--distinct-ratio` 就算两帧不同。默认 8 / 0.0005（方案 §4.5）。
* **body mask**：参考帧左上角 4×4 的中位色当背景，`--bg-tol` 内算背景；
  差分只在**参考帧的 body 像素**上取，避免整幅背景把均值稀释掉。
  `--official` 模式对官方帧建掩码；只看自己的 GIF 时对首帧建掩码。
* **mean_diff**：逐帧在 body 像素上的平均绝对差（0–255 量纲，另给百分比）。

退出码：`0` = 跑完且所有给定判据通过；`1` = 判据不通过；`2` = 没跑成（文件缺失 /
GIF 读不出 / 帧数为 0）。**绝不允许「没图」被当成通过** —— 方案 §6.3 的假绿通道
第 2 条就是「样例不在就跳过」。
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageSequence


def load_gif(path: Path) -> list[np.ndarray]:
    """读出 GIF 的全部帧，统一成 RGB 的 float32 数组（0–255）。"""
    frames: list[np.ndarray] = []
    with Image.open(path) as img:
        for frame in ImageSequence.Iterator(img):
            frames.append(np.asarray(frame.convert("RGB"), dtype=np.float32))
    return frames


def body_mask(ref: np.ndarray, bg_tol: float) -> np.ndarray:
    """参考帧的 body 像素掩码：离左上角 4×4 的中位色超过 `bg_tol` 即 body。

    与 `_ref/parity/compare.py` 同口径（背景色取角块中位数、容差默认 6），
    这样 GIF 对拍与静态图对拍算的是同一批像素。
    """
    h, w, _ = ref.shape
    corner = ref[:4, :4, :].reshape(-1, 3)
    bg = np.median(corner, axis=0)
    delta = np.abs(ref - bg).max(axis=2)
    return delta > bg_tol


def adjacent_distinct(frames: list[np.ndarray], pix_delta: float, ratio: float) -> tuple[int, list[float]]:
    """相邻帧「不同」的数量，以及每一对的差异像素占比。"""
    distinct = 0
    ratios: list[float] = []
    for a, b in zip(frames, frames[1:]):
        if a.shape != b.shape:
            # 尺寸不同说明两张图不该被比（GIF 合成口径变了），当成不同处理。
            ratios.append(1.0)
            distinct += 1
            continue
        changed = (np.abs(a - b).max(axis=2) > pix_delta).mean()
        ratios.append(float(changed))
        if changed > ratio:
            distinct += 1
    return distinct, ratios


def phase_pick(n_official: int, n_ours: int) -> list[int]:
    """相位对齐：把官方 `n_official` 帧按比例映射到我们的 `n_ours` 帧。

    `round(i / N × n)` 是方案 §4.5 给的口径。12 帧 vs 66 帧时这是唯一能对齐节奏
    的办法；不映射就只能比「同一时刻」，而两边帧率根本不同。
    """
    if n_ours <= 0:
        return []
    return [min(n_official - 1, int(round(i / n_ours * n_official))) for i in range(n_ours)]


def diff_frames(ours: np.ndarray, official: np.ndarray, bg_tol: float) -> tuple[float, float]:
    """一帧对一帧：在官方帧的 body 上返回 (平均绝对差, body 像素占比)。"""
    if ours.shape != official.shape:
        # 尺寸不同没法逐像素比：先缩放到官方尺寸（最近邻足够，判的是量级）。
        resized = Image.fromarray(ours.astype(np.uint8)).resize(
            (official.shape[1], official.shape[0]), Image.NEAREST
        )
        ours = np.asarray(resized, dtype=np.float32)
    mask = body_mask(official, bg_tol)
    if not mask.any():
        # 官方帧整幅都是背景（极少见）：退回全图，别把 0 像素均值当 0 差异。
        mask = np.ones(official.shape[:2], dtype=bool)
    d = np.abs(ours - official).max(axis=2) * mask
    return float(d.sum() / mask.sum()), float(mask.mean())


def selftest() -> int:
    """反向自检：证明这条门不是「怎么跑都绿」。

    全部用 PIL 现场合成，不需要 GPU、不需要官方资产。四类输入各钉一件事：
    缺产物 → 2（不是 0）；冻住的 GIF → 判据红；只动一帧 → 判据红；正常动 → 绿。
    """
    import contextlib
    import io
    import tempfile

    def frame(x: int, y: int) -> np.ndarray:
        a = np.zeros((24, 24, 3), dtype=np.float32)
        a[y:y + 6, x:x + 6] = 255.0
        return a

    def write_gif(path: Path, frames: list[np.ndarray]) -> None:
        imgs = [Image.fromarray(f.astype(np.uint8)) for f in frames]
        imgs[0].save(path, save_all=True, append_images=imgs[1:], duration=40, loop=0)

    def run_json(argv: list[str]) -> tuple[int, dict]:
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            code = main(argv)
        try:
            return code, json.loads(out.getvalue())
        except json.JSONDecodeError:
            return code, {}

    checks: list[tuple[str, bool, str]] = []
    # `ignore_cleanup_errors`：Windows 上 PIL 刚写完的 GIF 偶尔还被索引/杀软短暂占着，
    # 退出清理会抛 WinError 145 把一条「自检通过」变成 traceback（假红）。临时目录清不掉
    # 不影响判据，这里只忽略清理失败。
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
        tmp = Path(td)
        frozen = tmp / "frozen.gif"
        write_gif(frozen, [frame(4, 4)] * 3)
        barely = tmp / "barely.gif"
        write_gif(barely, [frame(4, 4), frame(10, 10), frame(10, 10)])
        moving = tmp / "moving.gif"
        write_gif(moving, [frame(4, 4), frame(10, 4), frame(16, 4), frame(4, 16)])
        same = tmp / "same.gif"
        write_gif(same, [frame(4, 4), frame(10, 4), frame(16, 4), frame(4, 16)])

        code, _ = run_json(["--ours", str(tmp / "nope.gif"), "--json"])
        checks.append(("缺产物 → 退出 2（不是 0）", code == 2, f"实际 {code}"))

        code, rep = run_json(["--ours", str(frozen), "--json", "--min-distinct", "8"])
        checks.append(
            (
                "冻住的 GIF（3 帧全同）→ distinct_frames=0 且退出 1",
                code == 1 and rep.get("distinct_frames") == 0,
                f"退出 {code} / distinct={rep.get('distinct_frames')}",
            )
        )

        code, rep = run_json(["--ours", str(barely), "--json", "--min-distinct", "8"])
        checks.append(
            (
                "只有一对相邻帧不同 → distinct_frames=1 且退出 1",
                code == 1 and rep.get("distinct_frames") == 1,
                f"退出 {code} / distinct={rep.get('distinct_frames')}",
            )
        )

        code, rep = run_json(["--ours", str(moving), "--json", "--min-distinct", "3"])
        checks.append(
            (
                "正常在动的 GIF → distinct_frames=3 且退出 0",
                code == 0 and rep.get("distinct_frames") == 3,
                f"退出 {code} / distinct={rep.get('distinct_frames')}",
            )
        )

        code, rep = run_json(
            ["--ours", str(moving), "--official", str(same), "--json", "--phase-align"]
        )
        checks.append(
            (
                "两份相同 GIF 对拍 → 平均差 0 且退出 0",
                code == 0 and rep.get("mean_diff_avg") == 0.0,
                f"退出 {code} / 平均差 {rep.get('mean_diff_avg')}",
            )
        )

    ok = all(c[1] for c in checks)
    for name, passed, detail in checks:
        print(f"  {'PASS' if passed else 'FAIL'}  {name}（{detail}）")
    print(f"[gif_diff --selftest] {'PASS' if ok else 'FAIL'}：{len(checks)} 项")
    return 0 if ok else 1


def main(argv: list[str]) -> int:
    if "--selftest" in argv:
        return selftest()
    ap = argparse.ArgumentParser(description="GIF 帧差判据（morph 方案 §4.5）")
    ap.add_argument("--ours", required=True, help="本仓产出的 GIF")
    ap.add_argument("--official", help="官方 GIF（给了才做对拍）")
    ap.add_argument("--pix-delta", type=float, default=8.0, help="单像素差阈值（0–255）")
    ap.add_argument("--distinct-ratio", type=float, default=0.0005, help="判「不同」的差异像素占比")
    ap.add_argument("--bg-tol", type=float, default=6.0, help="背景色容差（与 parity/compare.py 一致）")
    ap.add_argument("--phase-align", action="store_true", help="按 round(i/N×n) 对齐官方帧")
    ap.add_argument("--min-distinct", type=int, default=None, help="distinct_frames 下限（不满足即非 0 退出）")
    ap.add_argument("--max-mean-diff", type=float, default=None, help="与官方逐帧平均绝对差上限（0–255）")
    ap.add_argument("--json", action="store_true", help="输出 JSON（默认输出人读文本）")
    args = ap.parse_args(argv)

    ours_path = Path(args.ours)
    if not ours_path.is_file():
        print(f"[gif_diff] 没有产物：{ours_path}", file=sys.stderr)
        return 2
    ours = load_gif(ours_path)
    if not ours:
        print(f"[gif_diff] GIF 没有帧：{ours_path}", file=sys.stderr)
        return 2

    distinct, ratios = adjacent_distinct(ours, args.pix_delta, args.distinct_ratio)
    report: dict[str, object] = {
        "ours": str(ours_path),
        "frames": len(ours),
        "distinct_frames": distinct,
        "adjacent_change_ratio": [round(r, 6) for r in ratios],
    }

    ok = True
    if args.min_distinct is not None:
        report["min_distinct"] = args.min_distinct
        ok = ok and distinct >= args.min_distinct

    if args.official:
        off_path = Path(args.official)
        if not off_path.is_file():
            print(f"[gif_diff] 没有官方 GIF：{off_path}", file=sys.stderr)
            return 2
        official = load_gif(off_path)
        if not official:
            print(f"[gif_diff] 官方 GIF 没有帧：{off_path}", file=sys.stderr)
            return 2
        picks = (
            phase_pick(len(official), len(ours))
            if args.phase_align
            else [min(len(official) - 1, i) for i in range(len(ours))]
        )
        per_frame: list[float] = []
        worst = (0.0, -1)
        for i, oi in enumerate(picks):
            mean, _cov = diff_frames(ours[i], official[oi], args.bg_tol)
            per_frame.append(round(mean, 3))
            if mean > worst[0]:
                worst = (mean, i)
        official_distinct, _ = adjacent_distinct(official, args.pix_delta, args.distinct_ratio)
        avg = float(np.mean(per_frame)) if per_frame else 0.0
        report.update(
            {
                "official": str(off_path),
                "official_frames": len(official),
                "official_distinct_frames": official_distinct,
                "phase_align": bool(args.phase_align),
                "picked_official_frames": picks,
                "mean_diff_per_frame": per_frame,
                "mean_diff_avg": round(avg, 3),
                "mean_diff_avg_pct": round(avg / 255.0 * 100.0, 3),
                "worst_frame": worst[1],
                "worst_mean_diff": round(worst[0], 3),
            }
        )
        if args.max_mean_diff is not None:
            report["max_mean_diff"] = args.max_mean_diff
            ok = ok and avg <= args.max_mean_diff

    if args.json:
        # `--json` 时 stdout 必须是纯 JSON（便于 `| jq` / `json.load`），
        # 结论走 stderr —— 混一行 PASS 就再也解析不了。
        print(json.dumps(report, ensure_ascii=False, indent=2))
        print("PASS" if ok else "FAIL", file=sys.stderr)
    else:
        print(f"ours           : {report['ours']}")
        print(f"frames         : {report['frames']}")
        print(f"distinct_frames: {report['distinct_frames']}")
        if "official" in report:
            print(f"official       : {report['official']}（{report['official_frames']} 帧，"
                  f"distinct={report['official_distinct_frames']}）")
            print(f"phase_align    : {report['phase_align']}")
            print(f"逐帧平均绝对差 : {report['mean_diff_per_frame']}")
            print(f"平均 / 百分比  : {report['mean_diff_avg']} / {report['mean_diff_avg_pct']}%")
            print(f"最大差帧       : {report['worst_frame']}（{report['worst_mean_diff']}）")
        print("PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
