//! GPU 顶点布局与实例布局。
//!
//! `Vertex` / `MeshData` 的类型定义在 `r3e-core::mesh`，内置图元的程序化生成在
//! `r3e-core::procedural`（S1 起从本 crate 迁出）。渲染层只剩「wgpu 布局」这一件事，
//! 不再持有任何几何生成逻辑，因此也不存在按来源分支的第二条数据通道。

use r3e_core::mesh::Vertex;
pub use r3e_core::{MORPH_SLOT_CAPACITY, MORPH_WEIGHT_GROUPS};

pub use r3e_core::mesh::{MeshData as CoreMeshData, Vertex as CoreVertex};

/// 历史遗留：形变权重曾经走实例缓冲，它的字节偏移是 `model(64) + color(16) + 元数据(16)`。
///
/// B4 起权重与槽序号都搬进 `morph_weights` / `morph_slots` storage，实例表不再自带
/// 权重；这个常量只保留给仍按旧布局算偏移的调用方（`InstanceRaw` 仍是 96 B）。
pub const MORPH_WEIGHT_OFFSET: u32 = 96;

/// 槽序号在 storage 里每实例占的 `u32` 字数：每字装 4 个 `u8` 序号（槽容量按 4 向上取整）。
///
/// 用 `u8` 而不是 `u32` 存单个序号是这次改造的核心 —— 形状总数因此**与 32 位宽脱钩**
/// （位图方案里「第 32 个形状」根本无处安放），加槽只是多一个字，不换表示。
// 用移位而不是 `(n + 3) / 4`：`div_ceil` 还不是 const fn，`/ 4` 又会被 clippy 判成
// 「手写 div_ceil」。槽容量恒为 4 的倍数时两者等价。
pub const MORPH_SLOT_WORDS: usize = (MORPH_SLOT_CAPACITY + 3) >> 2;
/// 每实例序号字在 **storage** 里的步长（B4：从「顶点属性占位」改成纯 storage 后
/// 与 [`MORPH_SLOT_WORDS`] 相等，不再是「按 `vec4` 向上取整」）。
pub const MORPH_SLOT_ATTR_WORDS: usize = MORPH_SLOT_WORDS;

/// morph 实例表容量（每实例 [`MORPH_SLOT_CAPACITY`] 个 f32 权重 + [`MORPH_SLOT_ATTR_WORDS`] 个序号字）。
pub const MAX_MORPH_INSTANCES: usize = 4096;

/// 顶点属性：0 = position(f32x3)、1 = normal(f32x3)、2 = uv(f32x2)、
/// 3 = joints(u16x4)、4 = weights(f32x4)（P4 蒙皮）、11 = tangent(f32x4)（扩展二十一）、
/// 12 = color(f32x4)、13 = uv1(f32x2)（B3）。
///
/// 切线占用 location 11 而不是 5：5..=10 已被 `InstanceRaw` 的实例属性占用，
/// 顶点与实例共用同一套 shader location 命名空间，重号会直接让管线校验失败。
///
/// **12..=15 是历史遗留的空位**：扩展三十六 / 三十九 / 四十一曾经把形变权重按
/// `vec4` 分组走实例属性（第 `g` 组 = `12 + g`）、形状序号走 15；后来权重整体
/// 搬进 `morph_weights` storage（按实例槽位索引），`InstanceRaw::ATTRIBUTES` 只剩
/// 5..=10，这四格就空下来了。B3 正好用 12 / 13，**不越 `max_vertex_attributes`
/// 的 16 格上限**（实测 `location 16 must be less than limit 16` 会当场崩管线）。
///
/// **这两项永远在布局里，但主着色器不声明它们** —— wgpu 允许布局里存在管线
/// 用不到的属性，naga 也只会把未声明的输入丢掉。于是「不含 COLOR_0 / TEXCOORD_1
/// 的资产」拿到的顶点着色器与本改动前逐字节相同（零迁移由构造成立），
/// 只有 `VERTEX_COLOR_FS` / `TEXCOORD_1_FS` 变体才会把它们读进来。
pub const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
    0 => Float32x3,
    1 => Float32x3,
    2 => Float32x2,
    3 => Uint16x4,
    4 => Float32x4,
    11 => Float32x4,
    12 => Float32x4,
    13 => Float32x2
];

/// 顶点缓冲布局（stride = 96 字节：pos12 + normal12 + uv8 + joints8 + weights16
/// + tangent16 + color16 + uv1 8）。
pub fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRIBUTES,
    }
}

/// 扩展四十二：把形状序号列表打成 `u32` 字（每字 4 个 `u8`，小端：第 `i` 字节 = 槽 `g*4+i`）。
///
/// 未用到的槽填 0；`morph_count` 之外的字节着色器不会读，所以「0」不会被误解成
/// 「形状 0 启用」—— 循环上界是 `morph_count`，不是字数。
/// 把「扁平槽权重」切成按组排布的 vec4（保留给测试/离线工具；GPU 走 storage 表）。
pub fn group_morph_weights(flat: &[f32; MORPH_SLOT_CAPACITY]) -> [[f32; 4]; MORPH_WEIGHT_GROUPS] {
    let mut grouped = [[0.0f32; 4]; MORPH_WEIGHT_GROUPS];
    for (group, chunk) in flat.chunks_exact(4).enumerate().take(MORPH_WEIGHT_GROUPS) {
        grouped[group].copy_from_slice(chunk);
    }
    grouped
}

pub fn pack_morph_slots(shapes: &[u8]) -> [u32; MORPH_SLOT_ATTR_WORDS] {
    let mut words = [0u32; MORPH_SLOT_ATTR_WORDS];
    for (slot, &shape) in shapes.iter().enumerate().take(MORPH_SLOT_CAPACITY) {
        words[slot / 4] |= (shape as u32) << ((slot % 4) * 8);
    }
    words
}

/// 单个实例的模型矩阵、颜色、蒙皮槽位与形变入口参数。作为第二个顶点缓冲
/// （step_mode = Instance）上传。
///
/// 总长 = 64（`model`）+ 16（`color`）+ 16（`meta_x` / `morph_base` / `morph_stride` /
/// `morph_count` 四个 `u32`）= **96 B**。B4 起形变权重与形状序号全走
/// `morph_weights` / `morph_slots` 两块 storage（按实例槽位索引），**不再进实例属性**
/// —— 所以槽数 32 → 64 → 128 时这条记录一个字节都没变。历史值 112 / 128 / 132 / 148 / 160
/// 都是「权重还在顶点属性里」时的旧口径，不要再按它们推算。
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct InstanceRaw {
    pub model: [[f32; 4]; 4],
    pub color: [f32; 4],
    /// `joint_base`（低 16 位）+ morph 实例槽位（高 16 位），见 `shader.wgsl`。
    pub meta_x: u32,
    /// 扩展三十六：本实例的形变数据在全局 morph table 中的起始下标（**浮点数**，不是顶点）。
    pub morph_base: u32,
    /// 每个形状占多少个浮点（= 顶点数 × 9：位置 / 法线 / 切线三组增量）。
    pub morph_stride: u32,
    /// 可用形状数，夹到 [`r3e_core::MAX_MORPH_TARGETS`]；0 表示不做形变。
    pub morph_count: u32,
}

impl InstanceRaw {
    /// 属性槽位：5..=8 = model 四行、9 = color、10 = 元数据（四个 `u32`）。
    ///
    /// 12..=15 是形变权重 / 序号还在顶点属性里时的历史占位，B4 之后不再声明；
    /// 槽位总数与 `MORPH_WEIGHT_GROUPS` / `MORPH_SLOT_CAPACITY` 无关。
    /// `instance_layout_adds_joint_base` 把「6 条属性 + 96 B 步长 + location 10」钉住。
    pub const ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
        5 => Float32x4,
        6 => Float32x4,
        7 => Float32x4,
        8 => Float32x4,
        9 => Float32x4,
        10 => Uint32x4
    ];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBUTES,
        }
    }

    /// 没有形变的实例（绝大多数）。
    pub fn plain(model: [[f32; 4]; 4], color: [f32; 4], joint_base: u32) -> Self {
        Self {
            model,
            color,
            meta_x: joint_base,
            morph_base: 0,
            morph_stride: 0,
            morph_count: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_core::BuiltinMesh;

    /// P4：蒙皮属性必须落在顶点布局里，且 stride 与 `Vertex` 实际大小一致。
    #[test]
    fn vertex_layout_carries_skinning() {
        let layout = vertex_layout();
        assert_eq!(layout.array_stride as usize, std::mem::size_of::<Vertex>());
        assert_eq!(
            layout.array_stride, 96,
            "pos12+normal12+uv8+joints8+weights16+tangent16+color16+uv1 8"
        );

        let locs: Vec<u32> = layout
            .attributes
            .iter()
            .map(|a| a.shader_location)
            .collect();
        assert_eq!(
            locs,
            vec![0, 1, 2, 3, 4, 11, 12, 13],
            "顶点属性位置不得与实例属性（5..=10）冲突，也不得越过 16 格上限"
        );

        assert_eq!(layout.attributes[3].format, wgpu::VertexFormat::Uint16x4);
        assert_eq!(layout.attributes[4].format, wgpu::VertexFormat::Float32x4);
        assert_eq!(layout.attributes[3].offset, 32);
        assert_eq!(layout.attributes[4].offset, 40);
    }

    /// 扩展二十一：切线在顶点布局（offset 56），供法线贴图构造 TBN。
    #[test]
    fn vertex_layout_carries_tangent() {
        let layout = vertex_layout();
        let tangent = layout
            .attributes
            .iter()
            .find(|a| a.shader_location == 11)
            .expect("切线属性缺失");
        assert_eq!(tangent.format, wgpu::VertexFormat::Float32x4);
        assert_eq!(tangent.offset, 56, "切线紧跟 weights（40 + 16）之后");
    }

    /// B3：顶点色与第二套 UV 接在末尾，且**不得与实例属性重号**。
    #[test]
    fn vertex_layout_carries_color_and_uv1() {
        let layout = vertex_layout();
        let at = |loc: u32| {
            layout
                .attributes
                .iter()
                .find(|a| a.shader_location == loc)
                .unwrap_or_else(|| panic!("location {loc} 缺失"))
        };
        let color = at(12);
        assert_eq!(color.format, wgpu::VertexFormat::Float32x4);
        assert_eq!(color.offset, 72, "紧跟切线（56 + 16）");
        let uv1 = at(13);
        assert_eq!(uv1.format, wgpu::VertexFormat::Float32x2);
        assert_eq!(uv1.offset, 88);
        assert_eq!(uv1.offset + 8, layout.array_stride, "uv1 填满 stride 末尾");

        // 实例属性的占用区间是 5..=10；12..=15 是形变权重搬去 storage 后空出来的。
        for a in layout.attributes {
            assert!(
                !(5..=10).contains(&a.shader_location),
                "location {} 与实例属性重号",
                a.shader_location
            );
            // 设备上限 `max_vertex_attributes = 16`（location 0..15）：
            // 越界会在 create_render_pipeline 当场报 Validation Error。
            assert!(a.shader_location < 16, "location 越界");
        }
    }

    /// 实例布局新增 `joint_base`（关节槽位起点），位置不能与顶点属性重号。
    #[test]
    fn instance_layout_adds_joint_base() {
        let layout = InstanceRaw::layout();
        assert_eq!(
            layout.array_stride as usize,
            std::mem::size_of::<InstanceRaw>()
        );
        assert_eq!(
            layout.array_stride, 96,
            "model64 + color16 + meta16；权重与序号在 storage，不占实例属性"
        );
        assert_eq!(layout.array_stride, 96, "model64 + color16 + meta16");
        assert_eq!(layout.attributes.len(), 6);
        assert_eq!(layout.attributes[5].shader_location, 10);
        assert_eq!(layout.attributes[5].format, wgpu::VertexFormat::Uint32x4);
        assert_eq!(layout.attributes[5].offset, 80);
    }

    /// `plain` 构造出的是「无蒙皮偏移 + 无形状」的中性实例，字段逐位可断言。
    #[test]
    fn plain_instance_has_no_morph() {
        let raw = InstanceRaw::plain([[0.0; 4]; 4], [1.0; 4], 7);
        assert_eq!(raw.meta_x, 7);
        assert_eq!(
            (raw.morph_base, raw.morph_stride, raw.morph_count),
            (0, 0, 0)
        );
    }

    /// 扩展三十九：扁平权重按序切成组 —— 形状 `g*4+i` 必须落在第 `g` 组第 `i` 分量，
    /// 一旦切错组，GPU 侧「哪个分量配哪个形状」的映射就整体位移。
    #[test]
    fn group_morph_weights_slices_in_order() {
        let mut flat = [0.0f32; MORPH_SLOT_CAPACITY];
        for (i, w) in flat.iter_mut().enumerate() {
            *w = i as f32 + 1.0;
        }
        let grouped = group_morph_weights(&flat);
        for (group, lanes) in grouped.iter().enumerate() {
            for (lane, got) in lanes.iter().enumerate() {
                assert_eq!(
                    *got,
                    (group * 4 + lane) as f32 + 1.0,
                    "第 {group} 组第 {lane} 分量"
                );
            }
        }
        // 全 0 输入必须原样全 0：没有形状的实例不该因为转换产生非零权重
        assert_eq!(
            group_morph_weights(&[0.0; MORPH_SLOT_CAPACITY]),
            [[0.0; 4]; MORPH_WEIGHT_GROUPS]
        );
    }

    /// 扩展四十二：序号按 `u8` 小端打包，第 `g` 字第 `i` 字节 = 槽 `g*4+i`。
    ///
    /// 着色器侧用 `(word >> (lane * 8u)) & 0xFFu` 取，位序写反就是「形状错位一格」，
    /// 屏幕上是模型整体形变张冠李戴 —— 所以这里逐个字节钉住。
    #[test]
    fn pack_morph_slots_is_little_endian_bytes() {
        // 非连续、乱序的真实场景：槽 0/1/2 分别是形状 2 / 5 / 11
        let shapes = [2u8, 5, 11];
        let words = pack_morph_slots(&shapes);
        assert_eq!(
            words[0],
            2 | (5 << 8) | (11 << 16),
            "第 0 字：字节 0/1/2 = 槽 0/1/2"
        );
        assert_eq!(
            &words[1..],
            &[0u32; MORPH_SLOT_ATTR_WORDS - 1],
            "槽 3..128 没用，必须留 0（每实例 MORPH_SLOT_ATTR_WORDS 字）"
        );

        // 单字四槽逐字节校验（含上界 255，形状序号不会到这么大但字节序必须对）
        let full: Vec<u8> = (0..MORPH_SLOT_CAPACITY as u8).collect();
        let words = pack_morph_slots(&full);
        assert_eq!(words.len(), MORPH_SLOT_ATTR_WORDS);
        for slot in 0..MORPH_SLOT_CAPACITY {
            let word = words[slot / 4];
            let byte = (word >> ((slot % 4) * 8)) & 0xFF;
            assert_eq!(byte, slot as u32, "槽 {slot} 取回的值必须是它自己");
        }

        // 短切片：剩余槽必须留 0，不能拿脏数据
        let mut short = [0u32; MORPH_SLOT_ATTR_WORDS];
        short[0] = 7;
        assert_eq!(pack_morph_slots(&[7]), short);
        assert_eq!(pack_morph_slots(&[]), [0; MORPH_SLOT_ATTR_WORDS]);
    }

    /// 内置网格已迁到 core，但「不蒙皮」这一约定仍要在此守住：
    /// 权重全 0 时着色器才会跳过 storage 读取。
    #[test]
    fn builtin_mesh_is_not_skinned() {
        for kind in BuiltinMesh::ALL {
            let mesh = r3e_core::procedural::builtin_mesh(kind);
            assert!(mesh.vertices.iter().all(|v| !v.is_skinned()), "{kind:?}");
        }
    }
}
