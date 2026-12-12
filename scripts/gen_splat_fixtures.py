#!/usr/bin/env python3
"""生成 `KHR_gaussian_splatting` 的自建测试夹具（B8-a）。

为什么必须自建：仓库里 153 个模型 `grep gaussian` / `grep splat` **0 命中**，官方
Sample-Assets 目录也没有任何 splat 资产。R1 像素回归在这件事上完全不可用，判据只能
落在「夹具 + 数值契约」上（与 §A-4 那五个样本外扩展同一套思路）。

用法：
    python scripts/gen_splat_fixtures.py            # 写进 tests/fixtures/splat/
    python scripts/gen_splat_fixtures.py --check    # 只校验已存在的夹具与脚本一致

约定（改这里之前先读 `docs/未完成/B8_gaussian_splatting_PLAN.md`）：

* 属性 `POSITION` 是**标准语义**（不带前缀）—— 规范原文如此，只有 ROTATION / SCALE /
  OPACITY / SH_* 带 `KHR_gaussian_splatting:` 前缀。正因为 POSITION 是标准语义，
  不支持本扩展的实现会自然把它当点云画出来（规范要求的回退形态），我们 B8-a 的
  「回退渲染」就是白拿的。
* 所有夹具用**内嵌 base64** buffer，单文件、无外部依赖。
* POSITION accessor **必须**写 `min` / `max`（glTF 规范的 MUST，gltf crate 校验会查）。
* 每个 accessor 单独一个 bufferView，按 4 字节对齐紧密排列。
* 期望值表写在本文件里，测试侧按同一张表比对 —— 夹具与实现不能一起错：
  期望值是从**语义**（多少米、四元数多少）写死的，不是从实现反推的。
"""

from __future__ import annotations

import argparse
import base64
import json
import math
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = ROOT / "crates/r3e-asset/tests/fixtures/splat"

EXT = "KHR_gaussian_splatting"

# 四元数：绕 z 轴 45°，xyzw 顺序（glTF 用 xyzw）
Q_Z45 = (0.0, 0.0, math.sin(math.radians(22.5)), math.cos(math.radians(22.5)))
Q_IDENTITY = (0.0, 0.0, 0.0, 1.0)


# ---------------------------------------------------------------------------
# buffer / accessor 组装
# ---------------------------------------------------------------------------

class Buffer:
    """一个内嵌 base64 的 buffer，按 4 字节对齐追加数据。"""

    def __init__(self) -> None:
        self.blob = bytearray()
        self.views: list[dict] = []

    def add(self, data: bytes, target: int | None = None) -> int:
        while len(self.blob) % 4:  # glTF 要求 bufferView 偏移 4 字节对齐
            self.blob.append(0)
        offset = len(self.blob)
        self.blob.extend(data)
        view = {"buffer": 0, "byteOffset": offset, "byteLength": len(data)}
        if target is not None:
            view["target"] = target
        self.views.append(view)
        return len(self.views) - 1

    def uri(self) -> str:
        return "data:application/octet-stream;base64," + base64.b64encode(self.blob).decode()


def pack_f32(values: list[float]) -> bytes:
    return b"".join(struct.pack("<f", v) for v in values)


def pack_snorm16(values: list[float]) -> bytes:
    """[-1,1] → int16，按 32767 缩放并四舍五入（与 glTF snorm 的定义一致）。"""
    out = bytearray()
    for v in values:
        q = max(-32767, min(32767, round(v * 32767.0)))
        out += struct.pack("<h", q)
    return bytes(out)


def pack_unorm8(values: list[float]) -> bytes:
    """[0,1] → uint8，按 255 缩放并四舍五入。"""
    return bytes(max(0, min(255, round(v * 255.0))) for v in values)


def acc_f32(offset_view: int, count: int, kind: str, lo, hi) -> dict:
    return {
        "bufferView": offset_view,
        "componentType": 5126,  # FLOAT
        "count": count,
        "type": kind,
        "min": list(lo),
        "max": list(hi),
    }


def acc_snorm16(view: int, count: int, kind: str) -> dict:
    # 量化属性**不加** min/max：glTF 只要求 POSITION 有，而量化属性上的 min/max
    # 是「原始整数值」还是「反量化后的值」在规范里容易读错，干脆不写。
    return {"bufferView": view, "componentType": 5122, "count": count, "type": kind, "normalized": True}


def acc_unorm8(view: int, count: int, kind: str) -> dict:
    return {"bufferView": view, "componentType": 5121, "count": count, "type": kind, "normalized": True}


SH_COEFS = {0: 1, 1: 3, 2: 5, 3: 7}
SH_CUM = {0: 1, 1: 4, 2: 9, 3: 16}


def bounds(flat: list[float], dims: int) -> tuple[list[float], list[float]]:
    """按分量算 min/max（glTF 要求 accessor 的 min/max 是逐分量的真实极值）。"""
    lo = [min(flat[i::dims]) for i in range(dims)]
    hi = [max(flat[i::dims]) for i in range(dims)]
    return lo, hi


def build(
    name: str,
    splats: list[dict],
    *,
    sh_degree: int = 0,
    color_space: str = "srgb_rec709_display",
    ext_extra: dict | None = None,
    mode: int = 0,
    required: bool = False,
    rotation_encoding: str = "f32",
    scale_encoding: str = "f32",
    opacity_encoding: str = "f32",
    drop_sh_degree: int | None = None,
) -> dict:
    """按一组 splat 组装 glTF。`splats` 每项：pos / quat / scale / opacity / sh。"""
    buf = Buffer()
    n = len(splats)

    pos_flat: list[float] = []
    for s in splats:
        pos_flat.extend(s["pos"])
    view = buf.add(pack_f32(pos_flat))
    positions = [s["pos"] for s in splats]
    lo = [min(p[i] for p in positions) for i in range(3)]
    hi = [max(p[i] for p in positions) for i in range(3)]
    accessors = [acc_f32(view, n, "VEC3", lo, hi)]

    quat_flat: list[float] = []
    for s in splats:
        quat_flat.extend(s["quat"])
    if rotation_encoding == "snorm16":
        accessors.append(acc_snorm16(buf.add(pack_snorm16(quat_flat)), n, "VEC4"))
    else:
        accessors.append(acc_f32(buf.add(pack_f32(quat_flat)), n, "VEC4", *bounds(quat_flat, 4)))
    rotation_index = 1

    scale_flat: list[float] = []
    for s in splats:
        scale_flat.extend(s["scale"])
    if scale_encoding == "unorm8":
        accessors.append(acc_unorm8(buf.add(pack_unorm8(scale_flat)), n, "VEC3"))
    else:
        accessors.append(acc_f32(buf.add(pack_f32(scale_flat)), n, "VEC3", *bounds(scale_flat, 3)))
    scale_index = len(accessors) - 1

    opacity_flat = [s["opacity"] for s in splats]
    if opacity_encoding == "unorm8":
        accessors.append(acc_unorm8(buf.add(pack_unorm8(opacity_flat)), n, "SCALAR"))
    else:
        accessors.append(acc_f32(buf.add(pack_f32(opacity_flat)), n, "SCALAR", *bounds(opacity_flat, 1)))
    opacity_index = len(accessors) - 1

    attributes = {
        "POSITION": 0,
        f"{EXT}:ROTATION": rotation_index,
        f"{EXT}:SCALE": scale_index,
        f"{EXT}:OPACITY": opacity_index,
    }

    # SH：按 0 → n 阶顺序写。`drop_sh_degree` 用来造「阶数部分定义」的坏夹具 ——
    # 只跳过某一阶、其余照写，这样违反的是「MUST NOT be partially defined」。
    for degree in range(0, sh_degree + 1):
        if degree == drop_sh_degree:
            continue
        for coef in range(SH_COEFS[degree]):
            flat: list[float] = []
            for s in splats:
                flat.extend(s["sh"][degree][coef])
            attributes[f"{EXT}:SH_DEGREE_{degree}_COEF_{coef}"] = len(accessors)
            accessors.append(acc_f32(buf.add(pack_f32(flat)), n, "VEC3", *bounds(flat, 3)))

    extension = {"kernel": "ellipse", "colorSpace": color_space}
    if ext_extra:
        extension.update(ext_extra)

    doc = {
        "asset": {"version": "2.0", "generator": "r3e scripts/gen_splat_fixtures.py"},
        "extensionsUsed": [EXT],
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0, "name": name}],
        "meshes": [
            {
                "name": name,
                "primitives": [
                    {
                        "attributes": attributes,
                        "mode": mode,
                        "extensions": {EXT: extension},
                    }
                ],
            }
        ],
        "accessors": accessors,
        "bufferViews": buf.views,
        "buffers": [{"byteLength": len(buf.blob), "uri": buf.uri()}],
    }
    if required:
        doc["extensionsRequired"] = [EXT]
    return doc


def splat(pos, quat=Q_IDENTITY, scale=(0.1, 0.1, 0.1), opacity=1.0, sh0=(1.0, 0.0, 0.0), higher=None):
    sh = {0: [tuple(sh0)]}
    for degree, coefs in (higher or {}).items():
        sh[degree] = [tuple(c) for c in coefs]
    return {"pos": tuple(pos), "quat": tuple(quat), "scale": tuple(scale), "opacity": opacity, "sh": sh}


# ---------------------------------------------------------------------------
# SH 到 3 阶：系数在每一阶都留非零项，期望颜色由**本文件独立实现**的求值给出
# ---------------------------------------------------------------------------

# 0 阶 1 + 1 阶 3 + 2 阶 5 + 3 阶 7 = 16 个系数，每个 RGB 三通道。
# 槽序与规范一致：0 阶 m=0；1 阶 m=-1,0,1；2 阶 m=-2..2；3 阶 m=-3..3。
SH3_COEFFS: list[tuple[float, float, float]] = [
    (1.0, 0.3, -0.2),
    (0.6, 0.0, 0.0),
    (-0.5, 0.3, 0.0),
    (0.0, -0.4, 0.2),
    (0.4, 0.0, 0.0),
    (0.0, 0.2, 0.0),
    (0.0, 0.5, 0.1),
    (0.1, 0.0, 0.3),
    (0.0, 0.2, 0.4),
    (0.3, 0.0, 0.0),
    (0.2, 0.1, 0.0),
    (0.0, 0.2, 0.0),
    (0.1, 0.3, 0.2),
    (0.0, 0.1, 0.2),
    (0.2, 0.0, 0.3),
    (0.1, 0.2, 0.0),
]

# 求值用的方向（**glTF 轴**：+x 右、+y 上、+z 朝观察者）。Rust 侧的引擎坐标是
# Z 镜像的，所以测试会把 z 取反再传进去。
SH3_DIRECTIONS: list[tuple[float, float, float]] = [
    (0.0, 0.0, -1.0),
    (0.0, 1.0, 0.0),
    (0.6, 0.8, 0.0),
    (-0.4, 0.5, -0.8),
    (0.0, 0.0, 1.0),
]


def sh_color(degree: int, coeffs: list[tuple[float, float, float]], direction):
    """按规范附录 A 的基函数独立求一遍方向性颜色（含 +0.5 偏置与钳制）。

    故意不复用任何球谐库、也不复用 Rust 实现：这条判据的意义就在于
    「夹具与实现不能一起错」—— 两边各写一遍，错法才会不一样。
    """
    x, y, z = direction
    r = math.sqrt(x * x + y * y + z * z)
    x, y, z = x / r, y / r, z / r

    c0 = 0.2820947917738781
    c1 = 0.4886025119029199
    c2xy = 1.092548430592079
    c2z2 = 0.3153915652525200
    c2x2y2 = 0.5462742152960395
    c3a = -0.5900435899266435
    c3xyz = 2.890611442640554
    c3b = -0.4570457994644657
    c3z3 = 0.3731763325901154
    c3z2 = 1.445305721320277

    basis = [c0]
    if degree >= 1:
        basis += [-c1 * y, c1 * z, -c1 * x]
    if degree >= 2:
        basis += [
            c2xy * x * y,
            -c2xy * y * z,
            c2z2 * (2 * z * z - x * x - y * y),
            -c2xy * x * z,
            c2x2y2 * (x * x - y * y),
        ]
    if degree >= 3:
        basis += [
            c3a * y * (3 * x * x - y * y),
            c3xyz * x * y * z,
            c3b * y * (4 * z * z - x * x - y * y),
            c3z3 * z * (2 * z * z - 3 * x * x - 3 * y * y),
            c3b * x * (4 * z * z - x * x - y * y),
            c3z2 * z * (x * x - y * y),
            c3a * x * (x * x - 3 * y * y),
        ]
    rgb = [0.5, 0.5, 0.5]
    for slot, weight in enumerate(basis):
        for channel in range(3):
            rgb[channel] += weight * coeffs[slot][channel]
    return [min(1.0, max(0.0, value)) for value in rgb]


# ---------------------------------------------------------------------------
# 五档夹具（一一对应方案 §2 的表）
# ---------------------------------------------------------------------------

def fixtures() -> dict[str, dict]:
    out: dict[str, dict] = {}

    # 1) 单个各向同性 splat：钉投影中心、σ→像素半径、3σ 截断边界。
    #    带 `extensionsRequired`：本仓确实支持，走的必须是「严格校验失败 → 回退解析」
    #    那条路（与 KHR_mesh_quantization 同一条），这同时钉住方案风险 R2。
    out["splat_single.gltf"] = build(
        "splat_single",
        [splat((0.0, 0.0, 0.0), scale=(0.1, 0.1, 0.1), opacity=1.0, sh0=(1.0, 0.0, 0.0))],
        required=True,
    )

    # 2) 一近一远、屏幕重叠：钉排序（近的必须叠在上面）+ 前向合成。
    #    两个都半透明，否则「谁在上」在像素上看不出来（不透明的直接覆盖）。
    out["splat_pair.gltf"] = build(
        "splat_pair",
        [
            splat((0.0, 0.0, 0.5), scale=(0.2, 0.2, 0.2), opacity=0.5, sh0=(1.0, 0.0, 0.0)),
            splat((0.0, 0.0, -0.5), scale=(0.2, 0.2, 0.2), opacity=0.5, sh0=(0.0, 1.0, 0.0)),
        ],
    )

    # 3) 各向异性 + 绕 z 45°：钉椭圆长短轴**方向**（只查位置尺寸抓不到这个）。
    out["splat_aniso.gltf"] = build(
        "splat_aniso",
        [splat((0.0, 0.0, 0.0), quat=Q_Z45, scale=(0.2, 0.05, 0.05), sh0=(1.0, 0.0, 0.0))],
    )

    # 4) 同 aniso 但走量化：ROTATION snorm16 / SCALE unorm8 / OPACITY unorm8。
    #    反量化口径错一档就是整体变形，容差内比对看不出来 —— 期望值必须逐一相等。
    out["splat_quantized.gltf"] = build(
        "splat_quantized",
        [splat((0.0, 0.0, 0.0), quat=Q_Z45, scale=(0.2, 0.05, 0.05), opacity=0.6, sh0=(1.0, 0.0, 0.0))],
        rotation_encoding="snorm16",
        scale_encoding="unorm8",
        opacity_encoding="unorm8",
    )

    # 5) SH 到 2 阶：钉方向性（换视角颜色要变，且亮度差方向与 1 阶符号一致）。
    out["splat_sh.gltf"] = build(
        "splat_sh",
        [
            splat(
                (0.0, 0.0, 0.0),
                scale=(0.1, 0.1, 0.1),
                sh0=(1.0, 1.0, 1.0),
                higher={
                    1: [(0.8, 0.0, 0.0), (0.0, 0.0, 0.0), (0.0, 0.0, 0.0)],
                    2: [(0.0, 0.0, 0.0)] * 5,
                },
            )
        ],
        sh_degree=2,
    )

    # 6) 两种 colorSpace 各一张：字段被忽略时两张图会完全一样。
    out["splat_lin.gltf"] = build(
        "splat_lin",
        [splat((0.0, 0.0, 0.0), scale=(0.1, 0.1, 0.1), sh0=(1.0, 0.5, 0.0))],
        color_space="lin_rec709_display",
    )

    # 7) SH 到 3 阶：这一档问的不是「能不能读」，而是「方向性求值对不对」。
    #    期望颜色由本文件里的 `sh_color` 独立算出（见 `EXPECTED`），
    #    Rust 侧按同一张表比对 —— 两边不共享实现。
    out["splat_sh3.gltf"] = build(
        "splat_sh3",
        [
            splat(
                (0.0, 0.0, 0.0),
                scale=(0.1, 0.1, 0.1),
                sh0=SH3_COEFFS[0],
                higher={
                    1: SH3_COEFFS[1:4],
                    2: SH3_COEFFS[4:9],
                    3: SH3_COEFFS[9:16],
                },
            )
        ],
        sh_degree=3,
    )

    return out


# ---------------------------------------------------------------------------
# 8 个拒绝夹具：每个只违反一条 MUST / 范围约束
# ---------------------------------------------------------------------------

def reject_fixtures() -> dict[str, dict]:
    one = [splat((0.0, 0.0, 0.0), scale=(0.1, 0.1, 0.1))]
    out: dict[str, dict] = {}

    out["reject_kernel.gltf"] = build("reject_kernel", one, ext_extra={"kernel": "gaussian"})
    out["reject_projection.gltf"] = build(
        "reject_projection", one, ext_extra={"projection": "orthographic"}
    )
    out["reject_sorting.gltf"] = build(
        "reject_sorting", one, ext_extra={"sortingMethod": "depthBuffer"}
    )
    # 有 2 阶无 1 阶：违反 "Spherical harmonic degrees MUST NOT be partially defined"
    out["reject_sh_partial.gltf"] = build(
        "reject_sh_partial",
        [
            splat(
                (0.0, 0.0, 0.0),
                higher={1: [(0.1, 0.0, 0.0)] * 3, 2: [(0.0, 0.0, 0.0)] * 5},
            )
        ],
        sh_degree=2,
        drop_sh_degree=1,
    )
    # mode 不是 POINTS：规范 "The `mode` property of the mesh primitive MUST be POINTS (0)"
    out["reject_mode.gltf"] = build("reject_mode", one, mode=4)
    # 负缩放
    out["reject_negative_scale.gltf"] = build(
        "reject_negative_scale", [splat((0.0, 0.0, 0.0), scale=(0.1, -0.1, 0.1))]
    )
    # opacity 越界
    out["reject_opacity_range.gltf"] = build(
        "reject_opacity_range", [splat((0.0, 0.0, 0.0), opacity=1.5)]
    )
    # 旋转明显不是单位四元数（模长 0.5）
    out["reject_rotation_non_unit.gltf"] = build(
        "reject_rotation_non_unit", [splat((0.0, 0.0, 0.0), quat=(0.0, 0.0, 0.0, 0.5))]
    )
    return out


# ---------------------------------------------------------------------------
# 期望值表（测试侧按同一张表比对；改夹具必须同时改这里）
# ---------------------------------------------------------------------------

EXPECTED = {
    "splat_single.gltf": {
        "count": 1,
        "sh_degree": 0,
        "color_space": "srgb_rec709_display",
        "positions": [[0.0, 0.0, 0.0]],
        "scales": [[0.1, 0.1, 0.1]],
        "opacities": [1.0],
    },
    "splat_pair.gltf": {
        "count": 2,
        "sh_degree": 0,
        "color_space": "srgb_rec709_display",
        "positions": [[0.0, 0.0, 0.5], [0.0, 0.0, -0.5]],
        "opacities": [0.5, 0.5],
    },
    "splat_aniso.gltf": {
        "count": 1,
        "sh_degree": 0,
        "color_space": "srgb_rec709_display",
        "scales": [[0.2, 0.05, 0.05]],
        # 绕 z 45°：z 分量 sin(22.5°) ≈ 0.38268、w 分量 cos(22.5°) ≈ 0.92388
        "rotation_z": math.sin(math.radians(22.5)),
        "rotation_w": math.cos(math.radians(22.5)),
    },
    "splat_quantized.gltf": {
        "count": 1,
        "sh_degree": 0,
        # unorm8 只能表达到 1/255：0.2 → 51/255 = 0.2 恰好，0.05 → 13/255 ≈ 0.050980
        "scales": [[51 / 255, 13 / 255, 13 / 255]],
        "opacities": [153 / 255],
        "rotation_z": round(math.sin(math.radians(22.5)) * 32767.0) / 32767.0,
        "rotation_w": round(math.cos(math.radians(22.5)) * 32767.0) / 32767.0,
    },
    "splat_sh.gltf": {"count": 1, "sh_degree": 2, "color_space": "srgb_rec709_display"},
    "splat_lin.gltf": {"count": 1, "sh_degree": 0, "color_space": "lin_rec709_display"},
    # 3 阶 SH 的期望颜色：`rgb` 由本文件的 `sh_color`（独立实现）算出，
    # `gltf_dir` 是 glTF 轴上的求值方向 —— 引擎坐标是 Z 镜像的，
    # 所以 Rust 侧传进去的是 `(x, y, -z)`。
    "splat_sh3.gltf": {
        "count": 1,
        "sh_degree": 3,
        "color_space": "srgb_rec709_display",
        "sh_colors": [
            {"gltf_dir": list(direction), "rgb": sh_color(3, SH3_COEFFS, direction)}
            for direction in SH3_DIRECTIONS
        ],
    },
}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="只校验，不写文件")
    args = parser.parse_args()

    OUT_DIR.mkdir(parents=True, exist_ok=True)
    docs = fixtures()
    docs.update(reject_fixtures())

    dirty: list[str] = []
    for filename, doc in sorted(docs.items()):
        text = json.dumps(doc, indent=1, sort_keys=False) + "\n"
        target = OUT_DIR / filename
        if args.check:
            if not target.is_file() or target.read_text(encoding="utf-8") != text:
                dirty.append(filename)
        else:
            target.write_text(text, encoding="utf-8")
            print(f"[gen-splat] {filename}  {target.stat().st_size} 字节")

    if args.check:
        if dirty:
            print("[gen-splat] 与脚本不一致：" + ", ".join(dirty), file=sys.stderr)
            return 1
        print(f"[gen-splat] 全部 {len(docs)} 个夹具与脚本一致")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
