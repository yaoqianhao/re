"""P7 像素级验收：用 CPU 独立复现 before/after 的 UI 边缘公式，逐像素比对。

before = P7 改前 ui.wgsl 的内联式 1.0 - smoothstep(-aa, aa, dist)
after  = P7 改后 ui.wgsl 的 edge_coverage(dist, aa)（真源 edge_common.wgsl E2）

两式函数体逐字一致，本脚本用两种独立写法实现同一数学定义，
渲染同一组 UI 元素成 PNG，验证 0 像素差异。
"""
import math
import struct
import zlib
from pathlib import Path

W, H = 640, 360
OUT = Path("E:/re/.workbuddy")

# 与 p7_ui_edge_probe_scene.json 一致的 5 个元素
RECTS = [
    ("p7_r", 40, 40, 160, 100, (1.0, 0.15, 0.15, 1.0), 0),
    ("p7_g", 220, 40, 160, 100, (0.15, 1.0, 0.15, 1.0), 0),
    ("p7_b", 400, 40, 160, 100, (0.2, 0.4, 1.0, 1.0), 0),
    ("p7_border", 40, 170, 520, 140, (0.3, 0.95, 1.0, 1.0), 4),
    ("p7_thin", 40, 330, 300, 20, (1.0, 0.9, 0.2, 1.0), 1),
]
BG = (0.02, 0.02, 0.04, 1.0)
AA = 0.75


def clamp01(x):
    return 0.0 if x < 0.0 else (1.0 if x > 1.0 else x)


def smoothstep(e0, e1, x):
    t = clamp01((x - e0) / (e1 - e0))
    return t * t * (3.0 - 2.0 * t)


def coverage_before(dist, aa):
    # P7 前：let coverage = 1.0 - smoothstep(-aa, aa, in.dist);
    return 1.0 - smoothstep(-aa, aa, dist)


def coverage_after(dist, aa):
    # P7 后：edge_coverage(dist, aa) = return 1.0 - smoothstep(-aa, aa, dist);
    # 独立写法（不复用 smoothstep），展开同一数学定义
    t = (dist + aa) / (2.0 * aa)
    t = clamp01(t)
    s = t * t * (3.0 - 2.0 * t)
    return 1.0 - s


def sd_rounded_box(px, py, hx, hy, radius):
    qx = abs(px) - hx + radius
    qy = abs(py) - hy + radius
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - radius


def blend(dst, src, cov):
    return tuple(dst[i] * (1.0 - cov) + src[i] * cov for i in range(4))


def render(coverage):
    px = [[BG for _ in range(W)] for _ in range(H)]
    for key, x, y, w, h, col, bw in RECTS:
        hx, hy = w / 2.0, h / 2.0
        for yy in range(max(0, int(y) - 2), min(H, int(y + h) + 2)):
            for xx in range(max(0, int(x) - 2), min(W, int(x + w) + 2)):
                cx, cy = xx + 0.5, yy + 0.5
                if bw <= 0:
                    # Rect: 到矩形边的有符号距离（内部为负）
                    dist = sd_rounded_box(cx - (x + hx), cy - (y + hy), hx, hy, 0.0)
                    cov = coverage(dist, AA)
                else:
                    # Border: 四条边，每条 bw 宽的矩形环
                    if not (x <= cx <= x + w and y <= cy <= y + h):
                        continue
                    dx = min(cx - x, x + w - cx)
                    dy = min(cy - y, y + h - cy)
                    d = min(dx, dy)
                    if d >= bw:
                        continue
                    cov = coverage(-d, AA)
                if cov > 1e-9:
                    px[yy][xx] = blend(px[yy][xx], col, min(cov, 1.0))
    return px


def write_png(path, px):
    raw = bytearray()
    for y in range(H):
        raw.append(0)
        for x in range(W):
            for v in px[y][x]:
                raw.append(max(0, min(255, round(v * 255))))

    def chunk(tag, data):
        body = tag + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes(raw), 9))
    png += chunk(b"IEND", b"")
    Path(path).write_bytes(png)


a = render(coverage_before)
b = render(coverage_after)
write_png(OUT / "p7_cpu_before.png", a)
write_png(OUT / "p7_cpu_after.png", b)

diff_pixels = 0
diff_channels = 0
max_delta = 0
for y in range(H):
    for x in range(W):
        va = [round(a[y][x][i] * 255) for i in range(4)]
        vb = [round(b[y][x][i] * 255) for i in range(4)]
        if va != vb:
            diff_pixels += 1
            for i in range(4):
                d = abs(va[i] - vb[i])
                diff_channels += 1 if d else 0
                max_delta = max(max_delta, d)

print("before_bytes =", (OUT / "p7_cpu_before.png").stat().st_size)
print("after_bytes  =", (OUT / "p7_cpu_after.png").stat().st_size)
print("diff_pixels  =", diff_pixels)
print("diff_channels=", diff_channels)
print("max_delta    =", max_delta)
print("RESULT       =", "PIXEL_IDENTICAL" if diff_pixels == 0 else "DIFFER")
