"""FX-21A 截图像素统计（纯标准库）：参考帧 vs 当前帧对比。

指标（只统计暖金色调像素——特效本体，排除场景背景）：
  warm_frac   : 暖色像素占全图比例（亮雾量）
  bright_frac : 暖色中 R>200 的白热核比例（节点亮芯）
  mean_lum    : 暖色像素平均亮度
  run_len     : 暖色像素沿行的连续段中位长度（丝粗细代理，近水平丝近似）
  col_run     : 沿列的连续段中位长度（近垂直丝近似）
用法: python analyze_fx.py a.png b.png ...
"""
import struct, sys, zlib


def decode_png(path):
    with open(path, "rb") as f:
        data = f.read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a png"
    pos = 8
    width = height = bit_depth = color_type = None
    idat = b""
    palette = None
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos:pos + 4])
        ctype = data[pos + 4:pos + 8]
        chunk = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type = struct.unpack(">IIBB", chunk[:10])
        elif ctype == b"IDAT":
            idat += chunk
        elif ctype == b"PLTE":
            palette = [tuple(chunk[i:i + 3]) for i in range(0, len(chunk), 3)]
        elif ctype == b"IEND":
            break
    assert bit_depth == 8, f"bit depth {bit_depth} unsupported"
    channels = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[color_type]
    raw = zlib.decompress(idat)
    stride = width * channels
    out = []
    prev = bytearray(stride)
    ptr = 0
    for y in range(height):
        line = bytearray(raw[ptr:ptr + stride + 1])
        ptr += stride + 1
        ftype = line[0]
        line = line[1:]
        if ftype == 1:  # Sub
            for i in range(channels, stride):
                line[i] = (line[i] + line[i - channels]) & 0xFF
        elif ftype == 2:  # Up
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 0xFF
        elif ftype == 3:  # Average
            for i in range(stride):
                left = line[i - channels] if i >= channels else 0
                line[i] = (line[i] + (left + prev[i]) // 2) & 0xFF
        elif ftype == 4:  # Paeth
            for i in range(stride):
                a = line[i - channels] if i >= channels else 0
                b = prev[i]
                c = prev[i - channels] if i >= channels else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pred = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                line[i] = (line[i] + pred) & 0xFF
        out.append(bytes(line))
        prev = line
    return width, height, channels, palette, out


def pixels(path):
    """yield (r, g, b) per pixel row-wise."""
    w, h, ch, pal, rows = decode_png(path)
    for row in rows:
        if ch == 3:
            for i in range(0, len(row), 3):
                yield row[i], row[i + 1], row[i + 2]
        elif ch == 4:
            for i in range(0, len(row), 4):
                yield row[i], row[i + 1], row[i + 2]
        elif ch == 1 and pal:
            for b in row:
                yield pal[b]
        else:
            for b in row:
                yield b, b, b


def analyze(path):
    w, h, ch, pal, rows = decode_png(path)
    total = w * h
    warm = 0
    bright = 0
    lum_sum = 0
    row_runs = []  # horizontal run lengths of warm pixels
    col_warm = [[] for _ in range(w)]  # bitmask per column later; use lists of run counts
    # 先做行扫描 + 记录 warm 列掩码
    warm_rows = []
    for y, row in enumerate(rows):
        if ch == 3 or ch == 4 or (ch == 1 and pal):
            step = 3 if ch == 3 else (4 if ch == 4 else 1)
            if ch == 1:
                triplets = [(pal[b] if pal else (b, b, b)) for b in row]
            else:
                triplets = [tuple(row[i:i + 3]) for i in range(0, len(row), step)]
            mask = []
            run = 0
            for (r, g, b) in triplets:
                is_warm = r > 70 and r > g > b and (r - b) > 25
                mask.append(is_warm)
                if is_warm:
                    warm += 1
                    lum_sum += (r * 299 + g * 587 + b * 114) // 1000
                    if r > 200:
                        bright += 1
                    run += 1
                else:
                    if run:
                        row_runs.append(run)
                        run = 0
            if run:
                row_runs.append(run)
            warm_rows.append(mask)
        else:
            warm_rows.append([False] * w)
    # 列扫描 run（垂直丝粗细）
    col_runs = []
    for x in range(w):
        run = 0
        for y in range(h):
            if warm_rows[y][x]:
                run += 1
            else:
                if run:
                    col_runs.append(run)
                    run = 0
        if run:
            col_runs.append(run)

    def med(v):
        if not v:
            return 0.0
        v = sorted(v)
        return v[len(v) // 2]

    row_runs = [r for r in row_runs if r >= 2]
    col_runs = [r for r in col_runs if r >= 2]
    return {
        "size": f"{w}x{h}",
        "warm_frac": warm / total,
        "warm_count": warm,
        "bright_frac_of_warm": bright / warm if warm else 0,
        "mean_lum": lum_sum / warm if warm else 0,
        "row_run_med": med(row_runs),
        "row_run_p90": (lambda v: v[int(len(v) * 0.9)] if v else 0)(sorted(row_runs)),
        "col_run_med": med(col_runs),
        "col_run_p90": (lambda v: v[int(len(v) * 0.9)] if v else 0)(sorted(col_runs)),
    }


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--diff":
        # diff 模式：effect 帧减 baseline 帧的逐像素差（additive 只增不减）
        _, _, fx_path, base_path = sys.argv
        w, h, ch, pal, fx_rows = decode_png(fx_path)
        w2, h2, ch2, pal2, base_rows = decode_png(base_path)
        assert (w, h) == (w2, h2)
        total = w * h
        fx_warm = 0
        fx_bright = 0
        lum_sum = 0
        row_runs = []
        warm_rows = []
        for y in range(h):
            step = 3 if ch == 3 else (4 if ch == 4 else 1)
            if ch == 1:
                fx_t = [(pal[b] if pal else (b, b, b)) for b in fx_rows[y]]
                b_t = [(pal2[b] if pal2 else (b, b, b)) for b in base_rows[y]]
            else:
                fx_t = [tuple(fx_rows[y][i:i + 3]) for i in range(0, len(fx_rows[y]), step)]
                b_t = [tuple(base_rows[y][i:i + 3]) for i in range(0, len(base_rows[y]), step)]
            mask = []
            run = 0
            for (fr, fg, fb), (br, bg, bb) in zip(fx_t, b_t):
                # 特效净贡献：diff 显著（delta R > 25）且方向暖
                dr, dg, db = fr - br, fg - bg, fb - bb
                is_fx = dr > 25 and dr > dg > db and (dr - db) > 10
                mask.append(is_fx)
                if is_fx:
                    fx_warm += 1
                    lum_sum += (fr * 299 + fg * 587 + fb * 114) // 1000
                    if fr > 200:
                        fx_bright += 1
                    run += 1
                else:
                    if run:
                        row_runs.append(run)
                        run = 0
            if run:
                row_runs.append(run)
            warm_rows.append(mask)
        col_runs = []
        for x in range(w):
            run = 0
            for y in range(h):
                if warm_rows[y][x]:
                    run += 1
                else:
                    if run:
                        col_runs.append(run)
                        run = 0
            if run:
                col_runs.append(run)

        def med(v):
            return v[len(v) // 2] if v else 0

        row_runs = [r for r in row_runs if r >= 2]
        col_runs = [r for r in col_runs if r >= 2]
        print(f"FX diff: {fx_path} vs {base_path}")
        print(f"  {'fx_warm_frac':>18}: {round(fx_warm / total, 5)}")
        print(f"  {'fx_warm_count':>18}: {fx_warm}")
        print(f"  {'fx_bright_frac':>18}: {round(fx_bright / fx_warm if fx_warm else 0, 5)}")
        print(f"  {'fx_bright_count':>18}: {fx_bright}")
        print(f"  {'fx_mean_lum':>18}: {round(lum_sum / fx_warm if fx_warm else 0, 3)}")
        print(f"  {'row_run_med':>18}: {med(sorted(row_runs))}")
        print(f"  {'row_run_p90':>18}: {(lambda v: v[int(len(v)*0.9)] if v else 0)(sorted(row_runs))}")
        print(f"  {'col_run_med':>18}: {med(sorted(col_runs))}")
        print(f"  {'col_run_p90':>18}: {(lambda v: v[int(len(v)*0.9)] if v else 0)(sorted(col_runs))}")
    else:
        for p in sys.argv[1:]:
            r = analyze(p)
            print(p)
            for k, v in r.items():
                print(f"  {k:>18}: {v if isinstance(v, str) else round(v, 5)}")
            print()
