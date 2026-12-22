#!/usr/bin/env python3
"""生成 morph 自建夹具（`docs/未完成/morph自建夹具清单.md` 的 C 类，P1 批次）。

为什么必须自建：C-3 / C-4 / C-5 验的是「部分 target 缺通道」「primitive 目标数不一致」
「weights 输出长度不符」这三类**结构**，glTF-Sample-Assets 里没有任何一个资产同时满足
（四个官方 morph 样例的 primitive 目标数一律一致、输出长度一律正确）。没有夹具就等于
没有判据，所以按清单自己拼。

用法：
    python scripts/gen_morph_fixtures.py            # 写进 crates/r3e-asset/tests/fixtures/morph/
    python scripts/gen_morph_fixtures.py --check    # 只校验磁盘文件与脚本逐字节一致

约定（改这里之前先读清单 §1）：

* 全部用**内嵌 base64** buffer：单文件、无外部 `.bin`、可 diff、可手工改。
* 基准四边形永远是 POSITION/NORMAL/TANGENT/TEXCOORD_0 + 6 个索引（清单 §1.5）；
  TEXCOORD_0 是必需的 —— `to_mesh_data` 的 `recompute_tangents` 要有 UV 才会给出
  `(1,0,0,1)` 这组切线，缺了它 C-3 的「不借别的 target 的通道」就退化成「本来就没有」。
* `asset.generator` 固定写本脚本名，`--check` 据此认领；缺文件即非 0 退出，不静默跳过。
* 期望值表写成 [`EXPECTED`]（语义数字），Rust 测试里另写一份 —— 两边都从语义出发，
  禁止从实现反推，否则夹具与实现会一起错。

本批 P1 夹具（C-3 / C-3q / C-4 / C-5）之外，P2 追加 C-6 / C-6b
（`KHR_animation_pointer` → weights）与第二批的 G-13 / G-14 / C-7
（`sparse`-only 形变增量 / 逐通道类型 / morph × skin）。C-1 / C-2（cubic / step）仍在
`crates/r3e-asset/tests/gltf_morph_anim_import.rs` 里按 glb 现场拼，不在本目录；
实例化（C-8）与容量（C-10 / C-11）属 P3+，解锁时再往这里加。

**C-6 的 pointer 通道不写 `node`**：`gltf-json` 的 `Target.node` 是必填字段，
带上 `node` 时严格校验报的是 `path: Invalid value`（不在 `gltf_strict_repair`
的可回退白名单里），导入会直接失败；官方 `AnimationPointerUVs` 与扩展规范都不写。
省掉 `node` 才会命中 `missing field 'node'` 的占位修复路径。
"""

from __future__ import annotations

import argparse
import base64
import json
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = ROOT / "crates/r3e-asset/tests/fixtures/morph"

GENERATOR = "r3e scripts/gen_morph_fixtures.py"

# 基准四边形（清单 §1.5）：z=0 平面，逆时针两个三角形。
QUAD = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 1.0, 0.0), (0.0, 1.0, 0.0)]
QUAD_NORMALS = [(0.0, 0.0, 1.0)] * 4
QUAD_TANGENTS = [(1.0, 0.0, 0.0, 1.0)] * 4
QUAD_UVS = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
QUAD_INDICES = [0, 1, 2, 0, 2, 3]


class Buffer:
    """一个内嵌 base64 的 buffer，按 4 字节对齐追加 bufferView。"""

    def __init__(self) -> None:
        self.blob = bytearray()
        self.views: list[dict] = []

    def add(self, data: bytes) -> int:
        while len(self.blob) % 4:  # glTF 要求 bufferView 偏移 4 字节对齐
            self.blob.append(0)
        offset = len(self.blob)
        self.blob.extend(data)
        self.views.append({"buffer": 0, "byteOffset": offset, "byteLength": len(data)})
        return len(self.views) - 1

    def uri(self) -> str:
        return "data:application/octet-stream;base64," + base64.b64encode(self.blob).decode()


class Builder:
    """把「加数据 + 记 accessor」收成一次调用，避免手工维护下标。"""

    def __init__(self) -> None:
        self.buf = Buffer()
        self.accessors: list[dict] = []

    def add(self, component: str, kind: str, values: list, *, normalized=False, minmax=False) -> int:
        """`values` 是逐元素的元组 / 标量列表，按 component + kind 打包。"""
        if component == "f32":
            flat = [c for v in values for c in (v if isinstance(v, (tuple, list)) else (v,))]
            view = self.buf.add(b"".join(struct.pack("<f", c) for c in flat))
            ctype = 5126
        elif component == "u16":
            flat = [c for v in values for c in (v if isinstance(v, (tuple, list)) else (v,))]
            view = self.buf.add(b"".join(struct.pack("<H", int(c)) for c in flat))
            ctype = 5123
        elif component == "s16":
            flat = [c for v in values for c in v]
            view = self.buf.add(b"".join(struct.pack("<h", int(c)) for c in flat))
            ctype = 5122
        else:  # pragma: no cover - 脚本内部只有这三种
            raise ValueError(component)

        acc = {"bufferView": view, "componentType": ctype, "count": len(values), "type": kind}
        if normalized:
            acc["normalized"] = True
        if minmax:
            # 只有 POSITION 与动画 input 必填（glTF 的 MUST，gltf crate 会查）。
            dims = _dims(kind)
            acc["min"] = [min(flat[i::dims]) for i in range(dims)]
            acc["max"] = [max(flat[i::dims]) for i in range(dims)]
        self.accessors.append(acc)
        return len(self.accessors) - 1

    def add_sparse(self, component: str, kind: str, count: int, entries: list, *,
                   normalized=False) -> int:
        """`sparse`-only 的 accessor：**不写 `bufferView`**，基础值全 0。

        `entries` 是 `[(顶点下标, 元组值), ...]`，下标必须严格递增且在 `[0, count)` 内
        （规范要求，`gltf` crate 的严格校验会查）。索引固定写 `UNSIGNED_INT`（5125）。
        """
        iview = self.buf.add(b"".join(struct.pack("<I", int(i)) for i, _ in entries))
        if component == "f32":
            vview = self.buf.add(b"".join(struct.pack("<f", c) for _, v in entries for c in v))
            ctype = 5126
        elif component == "s16":
            vview = self.buf.add(b"".join(struct.pack("<h", int(c)) for _, v in entries for c in v))
            ctype = 5122
        else:  # pragma: no cover - 脚本内部只有这两种
            raise ValueError(component)
        acc = {
            "componentType": ctype,
            "count": count,
            "type": kind,
            "sparse": {
                "count": len(entries),
                "indices": {"bufferView": iview, "byteOffset": 0, "componentType": 5125},
                "values": {"bufferView": vview, "byteOffset": 0},
            },
        }
        if normalized:
            acc["normalized"] = True
        self.accessors.append(acc)
        return len(self.accessors) - 1

    def doc(self, *, nodes: list[dict], meshes: list[dict], **extra) -> dict:
        out = {
            "asset": {"version": "2.0", "generator": GENERATOR},
            "scene": 0,
            "scenes": [{"nodes": list(range(len(nodes)))}],
            "nodes": nodes,
            "meshes": meshes,
            "accessors": self.accessors,
            "bufferViews": self.buf.views,
            "buffers": [{"byteLength": len(self.buf.blob), "uri": self.buf.uri()}],
        }
        out.update(extra)
        return out


def _dims(kind: str) -> int:
    return {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}[kind]


def add_quad_base(b: Builder) -> dict[str, int]:
    """基准四边形：返回各属性的 accessor 下标。"""
    return {
        "POSITION": b.add("f32", "VEC3", QUAD, minmax=True),
        "NORMAL": b.add("f32", "VEC3", QUAD_NORMALS),
        "TANGENT": b.add("f32", "VEC4", QUAD_TANGENTS),
        "TEXCOORD_0": b.add("f32", "VEC2", QUAD_UVS),
        "indices": b.add("u16", "SCALAR", QUAD_INDICES),
    }


def quad_mesh(name: str, attributes: dict[str, int], indices: int, targets: list[dict]) -> dict:
    return {
        "name": name,
        "primitives": [{"attributes": attributes, "indices": indices, "targets": targets}],
    }


# ---------------------------------------------------------------------------
# C-3：部分 target 缺 NORMAL / TANGENT
# ---------------------------------------------------------------------------

def partial_channels_3() -> dict:
    b = Builder()
    base = add_quad_base(b)
    # 三个 target 各只带一种通道；幅度 0.5 / 1.0 / 0.75 互不相同。
    t0 = b.add("f32", "VEC3", [(0.0, 0.5, 0.0)] * 4)   # 仅 NORMAL
    t1 = b.add("f32", "VEC3", [(1.0, 0.0, 0.0)] * 4)   # 仅 POSITION
    t2 = b.add("f32", "VEC3", [(0.0, 0.0, 0.75)] * 4)  # 仅 TANGENT（VEC3，基形是 VEC4）
    attributes = {k: base[k] for k in ("POSITION", "NORMAL", "TANGENT", "TEXCOORD_0")}
    return b.doc(
        nodes=[{"name": "M", "mesh": 0}],
        meshes=[quad_mesh("M", attributes, base["indices"], [{"NORMAL": t0}, {"POSITION": t1}, {"TANGENT": t2}])],
    )


def partial_channels_3_quant() -> dict:
    """C-3q：基形 POSITION 仍是 f32，t1 的 POSITION 换成 SHORT normalized。

    清单 C-3q 的判别力：现状只按基形 POSITION 的类型决定走不走自写量化解码，
    基形是 f32 → 落回 gltf reader → 读到 16384 量级或直接失败。
    """
    b = Builder()
    base = add_quad_base(b)
    t0 = b.add("f32", "VEC3", [(0.0, 0.5, 0.0)] * 4)
    # 原始 SHORT：16384 / -16384 / 16384 / -16384，z=0；normalized 后 ≈ ±0.500015。
    t1 = b.add(
        "s16",
        "VEC3",
        [(16384, 0, 0), (-16384, 0, 0), (16384, 0, 0), (-16384, 0, 0)],
        normalized=True,
    )
    t2 = b.add("f32", "VEC3", [(0.0, 0.0, 0.75)] * 4)
    attributes = {k: base[k] for k in ("POSITION", "NORMAL", "TANGENT", "TEXCOORD_0")}
    return b.doc(
        nodes=[{"name": "M", "mesh": 0}],
        meshes=[quad_mesh("M", attributes, base["indices"], [{"NORMAL": t0}, {"POSITION": t1}, {"TANGENT": t2}])],
        extensionsUsed=["KHR_mesh_quantization"],
        extensionsRequired=["KHR_mesh_quantization"],
    )


# ---------------------------------------------------------------------------
# C-4：同 mesh 各 primitive 目标数不一致（1 / 2）
# ---------------------------------------------------------------------------

def prim_pad_1x2() -> dict:
    b = Builder()
    tri0 = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)]
    tri1 = [(0.0, 0.0, 1.0), (1.0, 0.0, 1.0), (0.0, 1.0, 1.0)]
    p0 = b.add("f32", "VEC3", tri0, minmax=True)
    i0 = b.add("u16", "SCALAR", [0, 1, 2])
    p1 = b.add("f32", "VEC3", tri1, minmax=True)
    i1 = b.add("u16", "SCALAR", [0, 1, 2])
    a0 = b.add("f32", "VEC3", [(0.0, 0.5, 0.0), (0.0, 0.0, 0.0), (0.0, 0.0, 0.0)])
    b0 = b.add("f32", "VEC3", [(0.0, 0.5, 0.0), (0.0, 0.0, 0.0), (0.0, 0.0, 0.0)])
    b1 = b.add("f32", "VEC3", [(0.0, 0.0, 0.25)] * 3)
    mesh = {
        "name": "P",
        "primitives": [
            {"attributes": {"POSITION": p0}, "indices": i0, "targets": [{"POSITION": a0}]},
            {"attributes": {"POSITION": p1}, "indices": i1, "targets": [{"POSITION": b0}, {"POSITION": b1}]},
        ],
    }
    return b.doc(nodes=[{"name": "P", "mesh": 0}], meshes=[mesh])


# ---------------------------------------------------------------------------
# C-5：weights 输出长度不符（node0 写坏，node1 正确）
# ---------------------------------------------------------------------------

def mismatch_len() -> dict:
    b = Builder()
    base = add_quad_base(b)
    t0 = b.add("f32", "VEC3", [(0.0, 0.5, 0.0)] * 4)
    t1 = b.add("f32", "VEC3", [(0.0, 0.0, 0.5)] * 4)
    attributes = {"POSITION": base["POSITION"]}
    mesh_a = quad_mesh("A", attributes, base["indices"], [{"POSITION": t0}, {"POSITION": t1}])
    mesh_b = quad_mesh("B", attributes, base["indices"], [{"POSITION": t0}, {"POSITION": t1}])
    # 时间轴 2 键；ch0（node0）输出 5 个（正确应为 2 键 × 2 目标 = 4），ch1（node1）正确。
    input_acc = b.add("f32", "SCALAR", [0.0, 1.0], minmax=True)
    bad = b.add("f32", "SCALAR", [0.0, 0.1, 0.2, 0.3, 0.4])
    good = b.add("f32", "SCALAR", [0.0, 0.1, 0.2, 0.3])
    return b.doc(
        nodes=[{"name": "A", "mesh": 0}, {"name": "B", "mesh": 1}],
        meshes=[mesh_a, mesh_b],
        animations=[
            {
                "name": "Mix",
                "channels": [
                    {"sampler": 0, "target": {"node": 0, "path": "weights"}},
                    {"sampler": 1, "target": {"node": 1, "path": "weights"}},
                ],
                "samplers": [
                    {"input": input_acc, "output": bad, "interpolation": "LINEAR"},
                    {"input": input_acc, "output": good, "interpolation": "LINEAR"},
                ],
            }
        ],
    )


# ---------------------------------------------------------------------------
# C-6 / C-6b：KHR_animation_pointer → weights
# ---------------------------------------------------------------------------

def _pointer(path: str) -> dict:
    """pointer 通道的 target：**不写 node**（见文件头说明），扩展里放路径。"""
    return {
        "path": "pointer",
        "extensions": {"KHR_animation_pointer": {"pointer": path}},
    }


def pointer_weights(*, dup: bool = False) -> dict:
    """C-6（dup=False）/ C-6b（dup=True）。

    两个节点引用同一个 mesh：`/meshes/0/weights/1` 必须展开成「每个引用节点一条」。
    C-6b 额外加一条 node0 的 `path="weights"` 通道，它与 pointer 指向同一
    (node0,target0/target1) —— 期望 pointer 胜、该通道整条丢弃并计数。
    """
    b = Builder()
    base = add_quad_base(b)
    t0 = b.add("f32", "VEC3", [(0.5, 0.0, 0.0)] * 4)  # target0：+X
    t1 = b.add("f32", "VEC3", [(0.0, 0.5, 0.0)] * 4)  # target1：+Y
    attributes = {k: base[k] for k in ("POSITION", "NORMAL", "TANGENT", "TEXCOORD_0")}
    mesh = quad_mesh("M", attributes, base["indices"], [{"POSITION": t0}, {"POSITION": t1}])
    mesh["weights"] = [0.0, 0.0]

    inp = b.add("f32", "SCALAR", [0.0, 1.0], minmax=True)
    w0 = b.add("f32", "SCALAR", [0.0, 1.0])  # /nodes/0/weights/0
    w1 = b.add("f32", "SCALAR", [1.0, 0.0])  # /meshes/0/weights/1
    pivot = b.add("f32", "VEC3", [(0.0, 0.0, 0.0), (0.0, 1.0, 0.0)])
    channels = [
        {"sampler": 0, "target": _pointer("/nodes/0/weights/0")},
        {"sampler": 1, "target": _pointer("/meshes/0/weights/1")},
        {"sampler": 2, "target": {"node": 2, "path": "translation"}},
    ]
    samplers = [
        {"input": inp, "output": w0, "interpolation": "LINEAR"},
        {"input": inp, "output": w1, "interpolation": "LINEAR"},
        {"input": inp, "output": pivot, "interpolation": "LINEAR"},
    ]
    if dup:
        # 2 键 × 2 目标；全 0，若它胜出则 t=1 时 node0/target0 会是 0 而不是 1。
        w = b.add("f32", "SCALAR", [0.0, 0.0, 0.0, 0.0])
        channels.append({"sampler": 3, "target": {"node": 0, "path": "weights"}})
        samplers.append({"input": inp, "output": w, "interpolation": "LINEAR"})

    return b.doc(
        nodes=[{"name": "N0", "mesh": 0}, {"name": "N1", "mesh": 0}, {"name": "Pivot"}],
        meshes=[mesh],
        animations=[{"name": "Ptr", "channels": channels, "samplers": samplers}],
        extensionsUsed=["KHR_animation_pointer"],
    )


# ---------------------------------------------------------------------------
# G-13 / G-14 判别夹具（P2 第二批；不在 C-1…C-11 编号里，见夹具清单 §4）
# ---------------------------------------------------------------------------

def sparse_quant_1() -> dict:
    """G-13 判别夹具：target 的 POSITION / NORMAL 是 **sparse-only + SHORT normalized**。

    判别力：target POSITION 是 SHORT → 走自写的量化解码（`gltf_quantization`），
    而那条路径以前对「没有 `bufferView` 的 accessor」直接返回空表，形状整片是 0；
    `gltf` crate 的 reader 能展开 sparse，但它在这条路上根本不会被调用。

    覆盖顶点刻意错开：POSITION 覆盖 1 / 3，NORMAL 只覆盖 2 —— 「两个通道各自
    稀疏」也是判据的一部分（不能拿一个通道的下标去覆盖另一个）。
    """
    b = Builder()
    base = add_quad_base(b)
    pos = b.add_sparse(
        "s16", "VEC3", 4,
        [(1, (16384, 0, 0)), (3, (-16384, 0, 0))],
        normalized=True,
    )
    nrm = b.add_sparse("s16", "VEC3", 4, [(2, (0, 16384, 0))], normalized=True)
    attributes = {k: base[k] for k in ("POSITION", "NORMAL", "TANGENT", "TEXCOORD_0")}
    return b.doc(
        nodes=[{"name": "S", "mesh": 0}],
        meshes=[quad_mesh("S", attributes, base["indices"], [{"POSITION": pos, "NORMAL": nrm}])],
        extensionsUsed=["KHR_mesh_quantization"],
        extensionsRequired=["KHR_mesh_quantization"],
    )


def mixed_types_1() -> dict:
    """G-14 判别夹具：**基形 f32**，target 的 NORMAL / TANGENT 是量化类型。

    `read_morph_targets` 以前只看 target 的 POSITION 决定走不走自写解码；这里
    target 的 POSITION 是 f32、NORMAL（target0）/ TANGENT（target1）是 SHORT normalized
    → 落回 `gltf` crate 的 reader → 它对 VEC3 SHORT 按 12 字节元素迭代，直接断言失败。
    """
    b = Builder()
    base = add_quad_base(b)
    t0_pos = b.add("f32", "VEC3", [(0.0, 0.5, 0.0)] * 4)
    t0_nrm = b.add("s16", "VEC3", [(0, 16384, 0)] * 4, normalized=True)
    t1_pos = b.add("f32", "VEC3", [(0.0, 0.0, 0.25)] * 4)
    t1_tan = b.add("s16", "VEC3", [(16384, 0, 0)] * 4, normalized=True)
    attributes = {k: base[k] for k in ("POSITION", "NORMAL", "TANGENT", "TEXCOORD_0")}
    return b.doc(
        nodes=[{"name": "X", "mesh": 0}],
        meshes=[
            quad_mesh(
                "X",
                attributes,
                base["indices"],
                [{"POSITION": t0_pos, "NORMAL": t0_nrm}, {"POSITION": t1_pos, "TANGENT": t1_tan}],
            )
        ],
        extensionsUsed=["KHR_mesh_quantization"],
        extensionsRequired=["KHR_mesh_quantization"],
    )


def skin_morph() -> dict:
    """C-7：1 个四边形 + 2 骨骼 + 1 个形变形状（morph × skin 的导入面）。

    几何刻意取「静止盒 y ∈ [0,1]、target 把顶点 0 沿 +Y 抬 **2.0**（越过另外两个
    y=1 的顶点）、节点默认权重 1.0」，于是形变后的取景盒解析解就是 `(0,0,0)-(1,2,0)`
    （静止盒是 `(0,0,0)-(1,1,0)`）—— 抬 1.0 会让上限仍是 1（其余顶点本来就在 y=1），
    判据就分不清「形变了」与「没形变」。AABB 因此不靠「从实现反推」，而是这个手算值。

    骨骼：Root 在原点、Bone 在 x=1；逆绑定矩阵因此是 `I` 与 `translate(-1,0,0)`。
    顶点权重：v0/v2 跟 Root，v1/v3 跟 Bone（每顶点单骨骼，权重 1，避开 LBS 混权）。
    """
    b = Builder()
    positions = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 1.0, 0.0), (0.0, 1.0, 0.0)]
    normals = [(0.0, 0.0, 1.0)] * 4
    tangents = [(1.0, 0.0, 0.0, 1.0)] * 4
    uvs = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
    pos = b.add("f32", "VEC3", positions, minmax=True)
    nrm = b.add("f32", "VEC3", normals)
    tan = b.add("f32", "VEC4", tangents)
    uv = b.add("f32", "VEC2", uvs)
    idx = b.add("u16", "SCALAR", QUAD_INDICES)
    joints = b.add("u16", "VEC4", [(0, 0, 0, 0), (1, 0, 0, 0), (0, 0, 0, 0), (1, 0, 0, 0)])
    weights = b.add("f32", "VEC4", [(1.0, 0.0, 0.0, 0.0), (1.0, 0.0, 0.0, 0.0),
                                    (1.0, 0.0, 0.0, 0.0), (1.0, 0.0, 0.0, 0.0)])
    # 逆绑定：Root = I；Bone = translate(-1,0,0)（列主序摊平）。
    ibm = b.add("f32", "MAT4", [
        (1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0),
        (1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 1.0),
    ])
    # 形状：顶点 0 沿 +Y 抬 2.0（越过其余 y=1 的顶点，包围盒才真的变大）。
    t_pos = b.add("f32", "VEC3", [(0.0, 2.0, 0.0), (0.0, 0.0, 0.0), (0.0, 0.0, 0.0), (0.0, 0.0, 0.0)])
    mesh = quad_mesh(
        "Skinned",
        {"POSITION": pos, "NORMAL": nrm, "TANGENT": tan, "TEXCOORD_0": uv,
         "JOINTS_0": joints, "WEIGHTS_0": weights},
        idx,
        [{"POSITION": t_pos}],
    )
    return b.doc(
        nodes=[
            # 0 = 挂网格 + 蒙皮的节点（默认权重 1.0，取景盒必须按形变后算）
            {"name": "Skinned", "mesh": 0, "skin": 0, "weights": [1.0]},
            {"name": "Root", "children": [2]},
            {"name": "Bone", "translation": [1.0, 0.0, 0.0]},
        ],
        meshes=[mesh],
        skins=[{"name": "Arm", "joints": [1, 2], "inverseBindMatrices": ibm}],
    )


# ---------------------------------------------------------------------------
# 期望值表（Rust 侧另写一份同样的数字）
# ---------------------------------------------------------------------------

EXPECTED = {
    "partial_channels_3.gltf": {
        "targets": 3,
        "target0": {"normal": [0.0, 0.5, 0.0], "has_positions_zero": True, "has_tangents": False},
        "target1": {"position": [1.0, 0.0, 0.0], "has_normals": False, "has_tangents": False},
        "target2": {"tangent": [0.0, 0.0, 0.75], "has_positions_zero": True, "has_normals": False},
        # 只给 t0 时法线 = base(0,0,1) + (0,0.5,0)，不归一。
        "applied_normal_t0": [0.0, 0.5, 1.0],
        # 只给 t2 时切线 = base xyz(1,0,0) + (0,0,0.75)，手性 w 仍 1。
        "applied_tangent_t2": [1.0, 0.0, 0.75, 1.0],
    },
    "partial_channels_3_quant.gltf": {
        "targets": 3,
        "target1_x": [16384 / 32767.0, -16384 / 32767.0, 16384 / 32767.0, -16384 / 32767.0],
    },
    "prim_pad_1x2.gltf": {
        "targets": 2,
        "vertices": 6,
        "primitives_padded": 1,
        "targets_seen": 2,
        "target1_delta": [0.0, 0.0, 0.25],
    },
    "mismatch_len.gltf": {
        "clip": "Mix",
        "channels_kept": 1,
        "channels_skipped": 1,
        "expected_len": 4,
        "actual_len": 5,
        "kept_values": [[0.0, 0.2], [0.1, 0.3]],
    },
    "pointer_weights.gltf": {
        "clip": "Ptr",
        # /nodes/0/weights/0 + /meshes/0/weights/1 展开到 node0/node1 = 3 条绑定。
        "pointer_bindings": 3,
        # 按节点聚合成 2 条 MorphChannel（node0 两行、node1 两行）。
        "channels": 2,
        "targets": 2,
        # t=0.5 逐节点（node0 两行 / node1 两行；node1 的 target0 保持默认 0）。
        "sample_half": [[0.5, 0.5], [0.0, 0.5]],
        # t=1.0。
        "sample_end": [[1.0, 0.0], [0.0, 0.0]],
    },
    "pointer_weights_dup.gltf": {
        "clip": "Ptr",
        "pointer_bindings": 3,
        "channels": 2,
        # 与 pointer 完全重叠的 path="weights" 通道整条丢弃。
        "channels_skipped": 1,
        # pointer 胜：t=1 时 node0 是 [1,0]，不是 weights 通道的 [0,0]。
        "sample_end_node0": [1.0, 0.0],
    },
    "sparse_quant_1.gltf": {
        "targets": 1,
        "vertices": 4,
        # SHORT normalized：16384 / 32767 ≈ 0.500015。
        "half": 16384 / 32767.0,
        # POSITION 稀疏覆盖 1 / 3，NORMAL 只覆盖 2。
        "pos_x": [0.0, 16384 / 32767.0, 0.0, -16384 / 32767.0],
        "normal_y_at": 2,
    },
    "mixed_types_1.gltf": {
        "targets": 2,
        "half": 16384 / 32767.0,
        # target0：POSITION f32 抬 0.5，NORMAL 量化（+Y）。
        "t0_position_y": 0.5,
        "t0_normal_y": 16384 / 32767.0,
        # target1：POSITION f32，TANGENT 量化（+X）。
        "t1_position_z": 0.25,
        "t1_tangent_x": 16384 / 32767.0,
    },
    "skin_morph.gltf": {
        "targets": 1,
        "vertices": 4,
        "joints": 2,
        # 节点默认权重 1.0：顶点 0 沿 +Y 抬 2.0，取景盒 y 上限因此是 2（静止是 1）。
        "weights": [1.0],
        "static_max": [1.0, 1.0, 0.0],
        "frame_min": [0.0, 0.0, 0.0],
        "frame_max": [1.0, 2.0, 0.0],
    },
}


def fixtures() -> dict[str, dict]:
    return {
        "partial_channels_3.gltf": partial_channels_3(),
        "partial_channels_3_quant.gltf": partial_channels_3_quant(),
        "prim_pad_1x2.gltf": prim_pad_1x2(),
        "mismatch_len.gltf": mismatch_len(),
        "pointer_weights.gltf": pointer_weights(),
        "pointer_weights_dup.gltf": pointer_weights(dup=True),
        # P2 第二批：sparse-only 解码 / 逐通道类型 / morph × skin
        "sparse_quant_1.gltf": sparse_quant_1(),
        "mixed_types_1.gltf": mixed_types_1(),
        "skin_morph.gltf": skin_morph(),
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="只校验，不写文件")
    args = parser.parse_args()

    docs = fixtures()
    # 期望值表必须与产物一一对应：加了夹具忘了写期望数字，判据就没有语义锚点。
    missing = [name for name in docs if name not in EXPECTED]
    if missing:
        print("[gen-morph] 缺 EXPECTED 条目：" + ", ".join(missing), file=sys.stderr)
        return 1

    OUT_DIR.mkdir(parents=True, exist_ok=True)
    dirty: list[str] = []
    for filename, doc in sorted(docs.items()):
        text = json.dumps(doc, indent=1) + "\n"
        target = OUT_DIR / filename
        if args.check:
            if not target.is_file():
                dirty.append(f"{filename}（缺失）")
            elif target.read_text(encoding="utf-8") != text:
                dirty.append(f"{filename}（内容不一致）")
        else:
            target.write_text(text, encoding="utf-8")
            print(f"[gen-morph] {filename}  {target.stat().st_size} 字节")

    if args.check:
        if dirty:
            print("[gen-morph] 与脚本不一致：" + "、".join(dirty), file=sys.stderr)
            return 1
        print(f"[gen-morph] 全部 {len(docs)} 个夹具与脚本一致")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
