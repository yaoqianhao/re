use std::sync::Arc;

use r3e_core::mesh::MeshData;

use crate::mesh::{self};

use super::*;

#[cfg(test)]
mod morph_table_tests {
    use super::*;
    use r3e_core::morph::{MorphSet, MorphTarget, MORPH_VERTEX_FLOATS};

    fn w32(vals: [f32; 12]) -> [f32; r3e_core::MAX_MORPH_TARGETS] {
        let mut out = [0.0f32; r3e_core::MAX_MORPH_TARGETS];
        out[..12].copy_from_slice(&vals);
        out
    }

    /// 造一个 `vertices` 个顶点的网格数据，挂 `targets` 个形状（形状增量全为 +1）。
    pub(crate) fn mesh_with(vertices: usize, targets: usize) -> MeshData {
        let verts = vec![r3e_core::Vertex::default(); vertices];
        let indices: Vec<u32> = (0..vertices as u32).collect();
        let shapes: Vec<MorphTarget> = (0..targets)
            .map(|t| MorphTarget::new(format!("shape{t}"), vec![[1.0, 0.0, 0.0]; vertices]))
            .collect();
        MeshData::new(verts, indices).with_morph(MorphSet::new(shapes))
    }

    /// 两个网格顺排：`base` 指向各自第一段，`stride` = 顶点数 × 每顶点浮点数。
    #[test]
    pub(crate) fn bases_are_laid_out_back_to_back() {
        let per_vertex = MORPH_VERTEX_FLOATS as u32;
        let mut cache = MeshCache::new();
        let a = cache
            .register_morph(&mesh_with(4, 1))
            .expect("四边形应可登记");
        assert_eq!(
            (a.base, a.stride, a.count),
            (0, 4 * per_vertex, 1),
            "4 顶点 × {per_vertex} 分量"
        );

        let stride_b = 3 * per_vertex;
        let b = cache
            .register_morph(&mesh_with(3, 2))
            .expect("三顶点应可登记");
        assert_eq!(
            (b.base, b.stride, b.count),
            (4 * per_vertex, stride_b, 2),
            "接在 A 之后"
        );
        assert_eq!(
            cache.morph_table().len() as u32,
            4 * per_vertex + 2 * stride_b,
            "两个形状各占 3 顶点 × {per_vertex} 个 float"
        );
        assert_eq!(
            cache.morph_table()[b.base as usize],
            1.0,
            "B 的第一段是 B 第一个形状"
        );
        assert_eq!(cache.morph_version(), 2, "每次登记都让版本前进");
    }

    /// 增量长度与顶点数对不上时按无形变处理，表与版本都不许变。
    #[test]
    pub(crate) fn mismatched_length_is_rejected_without_touching_table() {
        let mut cache = MeshCache::new();
        let ok = mesh_with(4, 1);
        cache.register_morph(&ok);

        let mut bad = mesh_with(4, 1);
        bad.morph = MorphSet::new(vec![MorphTarget::new("bad", vec![[1.0, 0.0, 0.0]; 3])]);
        assert!(
            cache.register_morph(&bad).is_none(),
            "长度不等必须被拒，否则 GPU 上会越界读"
        );
        assert_eq!(
            cache.morph_table().len(),
            4 * MORPH_VERTEX_FLOATS,
            "被拒的网格不进表"
        );
        assert_eq!(cache.morph_version(), 1, "被拒的网格不动版本号");
    }

    /// 形状数超上限只取前 `MAX_MORPH_TARGETS` 个：每实例最多 32 组 vec4 = 128 个形状槽。
    #[test]
    pub(crate) fn target_count_is_capped_at_max() {
        let mut cache = MeshCache::new();
        let morph = cache
            .register_morph(&mesh_with(2, r3e_core::MAX_MORPH_TARGETS + 3))
            .expect("超量形状应被截断而不是整份拒绝");
        assert_eq!(morph.count as usize, r3e_core::MAX_MORPH_TARGETS);
        assert_eq!(
            cache.morph_table().len(),
            2 * MORPH_VERTEX_FLOATS * r3e_core::MAX_MORPH_TARGETS
        );
    }

    /// B3-1：表容量不足时**按形状部分登记**，不再整网格丢。
    ///
    /// 判据走参数化入口（真实资产要 7000+ 形状才触发表满），数字全部由算术推出：
    /// 容量 100 floats、stride = 4 顶点 × 9 = 36、请求 3 形状 → 只装 2 个（72 floats），
    /// `count` 必须是 **2**（写成 3 会让着色器 `head + stride * shape` 越界读）。
    #[test]
    pub(crate) fn table_capacity_registers_as_many_shapes_as_fit() {
        let mut cache = MeshCache::new();
        let morph = cache
            .register_morph_with(&mesh_with(4, 3), 100)
            .expect("装得下 2 个形状，应当部分登记而不是整份拒绝");
        let stride = 4 * MORPH_VERTEX_FLOATS;
        assert_eq!(morph.count, 2, "count 必须是**实际装入数**");
        assert_eq!(morph.stride as usize, stride);
        assert_eq!(
            cache.morph_table().len(),
            2 * stride,
            "表里只有装进去的 2 段"
        );
        assert_eq!(cache.morph_table_dropped(), 1, "被丢弃的形状数必须可数");
        // 自洽性：count × stride 不越过表长，且每个 slot < count 的读偏移都在表内
        let end = morph.base as usize + morph.count as usize * stride;
        assert!(end <= cache.morph_table().len(), "读偏移越界");
        assert_eq!(
            morph.max_displacements[2], 0.0,
            "没装进表的形状不算剔除余量"
        );
    }

    /// B3-1：一个形状都装不下时仍按「无形变」处理，但丢弃数照记、表不动。
    #[test]
    pub(crate) fn table_without_room_for_one_shape_drops_the_whole_mesh() {
        let mut cache = MeshCache::new();
        let before = cache.morph_version();
        assert!(cache.register_morph_with(&mesh_with(4, 2), 72).is_some());
        // 只剩 35 floats：第二份 36 连一个形状都放不下
        assert!(
            cache.register_morph_with(&mesh_with(4, 2), 107).is_none(),
            "装不下任何完整形状 → 无形变"
        );
        assert_eq!(cache.morph_table().len(), 72, "表不许扩容");
        assert_eq!(cache.morph_version(), before + 1, "被拒的网格不动版本号");
        assert_eq!(cache.morph_table_dropped(), 2, "两个形状都丢了，也要可数");
    }

    /// B3-1：部分登记不影响已经进表的网格；丢弃计数按次累加。
    #[test]
    pub(crate) fn partial_registration_keeps_earlier_meshes_intact() {
        let mut cache = MeshCache::new();
        let first = cache.register_morph(&mesh_with(2, 1)).expect("首个网格");
        assert_eq!(first.count, 1);
        // 容量只够再装 1 段（18 floats）：3 个形状只装下 1 个
        let second = cache
            .register_morph_with(&mesh_with(2, 3), 4 * MORPH_VERTEX_FLOATS)
            .expect("装得下 1 个形状");
        assert_eq!(second.count, 1);
        assert_eq!(
            second.base as usize, first.stride as usize,
            "接在首个网格之后"
        );
        assert_eq!(
            cache.morph_table()[first.base as usize],
            1.0,
            "首段的增量没被覆盖"
        );
        assert_eq!(
            cache.morph_table_dropped(),
            2,
            "3 个请求 - 1 个装入 = 丢弃 2"
        );
        assert_eq!(
            cache.morph_table().len(),
            4 * MORPH_VERTEX_FLOATS,
            "首个网格 2 段 + 部分登记的 1 段（每段 2 顶点 × 9）"
        );
    }

    /// 换资产库时整表作废：旧 `base` 指向的增量属于已丢弃的资产。
    #[test]
    pub(crate) fn swapping_library_clears_table_and_bumps_version() {
        let mut cache = MeshCache::new();
        cache.register_morph(&mesh_with(4, 1));
        let before = cache.morph_version();

        cache.set_library(Arc::new(r3e_core::ProceduralProvider::new()));
        assert!(cache.morph_table().is_empty(), "旧增量必须清空");
        assert_ne!(cache.morph_version(), before, "版本要变，让渲染层重传");
    }

    /// 剔除余量取「位置增量里最长的那个」，法线增量不参与 —— 它不影响几何边界。
    #[test]
    pub(crate) fn max_displacement_is_the_longest_position_delta() {
        let mut cache = MeshCache::new();
        let verts = vec![r3e_core::Vertex::default(); 3];
        let mut shape = MorphTarget::new(
            "jaw",
            vec![[3.0, 4.0, 0.0], [0.5, 0.0, 0.0], [0.0, 0.0, 0.0]],
        );
        // 法线增量故意写得比位置长：若被算进去，余量会虚高到 10
        shape = shape.with_normals(vec![[0.0, 0.0, 10.0]; 3]);
        let data = MeshData::new(verts, vec![0, 1, 2]).with_morph(MorphSet::new(vec![shape]));

        let morph = cache.register_morph(&data).expect("合法形状应登记");
        assert!(
            (morph.max_displacement - 5.0).abs() < 1e-5,
            "应为 (3,4,0) 的模长 5，实际 {}",
            morph.max_displacement
        );
    }

    /// 余量随权重峰值与缩放线性放大，权重 0 时严格为 0（不播放表情就不吃额外代价）。
    #[test]
    pub(crate) fn cull_inflate_follows_weight_peak_and_scale() {
        let morph = MeshMorph {
            base: 0,
            stride: 18,
            count: 1,
            max_displacement: 2.0,
            max_displacements: w32([2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        };
        assert_eq!(morph.cull_inflate(0.0, 1.0), 0.0, "权重 0 不外扩");
        assert_eq!(morph.cull_inflate(1.0, 1.0), 2.0);
        // 权重不做 clamp：夸张表情写 2.0、反向表情写负值都要按绝对值算
        assert_eq!(morph.cull_inflate(2.0, 1.0), 4.0);
        assert_eq!(morph.cull_inflate(-2.0, 1.0), 4.0);
        assert_eq!(
            morph.cull_inflate(1.0, 3.0),
            6.0,
            "实例放大 3 倍，位移也放大"
        );
        assert_eq!(morph.cull_inflate(1.0, 0.0), 0.0, "零缩放实例不外扩");
    }

    /// 扩展三十八：登记期要同时算出**逐形状**峰值位移，网格级粗界取其最大。
    #[test]
    pub(crate) fn register_morph_keeps_per_target_displacements() {
        let mut cache = MeshCache::new();
        let verts = vec![r3e_core::Vertex::default(); 3];
        // 形状 0 是「眨眼」：位移 0.02；形状 1 是「张嘴」：位移 0.15
        let blink = MorphTarget::new("blink", vec![[0.02, 0.0, 0.0]; 3]);
        let jaw = MorphTarget::new("jaw", vec![[0.0, 0.15, 0.0]; 3]);
        let data = MeshData::new(verts, vec![0, 1, 2]).with_morph(MorphSet::new(vec![blink, jaw]));

        let morph = cache.register_morph(&data).expect("合法形状应登记");
        assert_eq!(morph.count, 2);
        assert!((morph.max_displacements[0] - 0.02).abs() < 1e-6);
        assert!((morph.max_displacements[1] - 0.15).abs() < 1e-6);
        assert_eq!(morph.max_displacements[2], 0.0, "未用槽位必须是 0");
        assert!(
            (morph.max_displacement - 0.15).abs() < 1e-6,
            "粗界 = 逐形状表最大值"
        );
    }

    /// 扩展三十八：逐形状余量只算「真的在动的形状」。
    ///
    /// 只眨眼时余量必须等于眨眼那么点，而不是被张嘴的 0.15 连坐 —— 这正是
    /// 扩展三十六「最长位移 × 峰值权重」的粗界浪费掉的那部分包围盒。
    #[test]
    pub(crate) fn cull_inflate_weights_only_counts_active_targets() {
        let morph = MeshMorph {
            base: 0,
            stride: 36,
            count: 2,
            max_displacement: 0.15,
            max_displacements: w32([0.02, 0.15, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        };
        // 只眨眼：余量 0.02，粗界口径会算成 0.15（大 7.5 倍）
        let only_blink = morph.cull_inflate_weights(
            &w32([1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            1.0,
        );
        assert!((only_blink - 0.02).abs() < 1e-6, "实际 {only_blink}");
        assert!(
            (morph.cull_inflate(1.0, 1.0) - 0.15).abs() < 1e-6,
            "粗界仍是 0.15"
        );
        // 两个一起动 = 各自贡献之和（互斥归一化后通常落在 1.0 预算内）
        let both = morph.cull_inflate_weights(
            &w32([0.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            1.0,
        );
        assert!((both - 0.085).abs() < 1e-6, "实际 {both}");
        // 负权重按绝对值计：反向形变同样把顶点推出静止盒
        let negative = morph.cull_inflate_weights(
            &w32([-1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            1.0,
        );
        assert!((negative - 0.02).abs() < 1e-6);
        // 缩放线性放大、零权重严格为 0
        assert!(
            (morph.cull_inflate_weights(
                &w32([1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
                3.0
            ) - 0.06)
                .abs()
                < 1e-6
        );
        assert_eq!(
            morph.cull_inflate_weights(&[0.0; r3e_core::MAX_MORPH_TARGETS], 1.0),
            0.0
        );
        assert_eq!(
            morph.cull_inflate_weights(
                &w32([1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
                0.0
            ),
            0.0
        );
        // NaN 权重 / NaN 缩放按 0 处理，绝不让 NaN 泄进包围盒
        assert_eq!(
            morph.cull_inflate_weights(
                &w32([
                    f32::NAN,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0
                ]),
                1.0
            ),
            0.0
        );
        assert_eq!(
            morph.cull_inflate_weights(
                &w32([1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
                f32::NAN
            ),
            0.0
        );
        // 溢出时 fail-open 到无穷：宁可多画，不能把本该可见的实例剔除掉
        assert_eq!(
            morph.cull_inflate_weights(
                &w32([
                    f32::MAX,
                    f32::MAX,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0
                ]),
                f32::MAX
            ),
            f32::MAX
        );
    }

    /// 扩展三十八：`count` 之外的槽位即使写了权重也不参与余量计算。
    #[test]
    pub(crate) fn cull_inflate_weights_ignores_slots_beyond_count() {
        let morph = MeshMorph {
            base: 0,
            stride: 18,
            count: 1,
            max_displacement: 0.5,
            max_displacements: w32([0.5, 9.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        };
        let inflate = morph.cull_inflate_weights(
            &w32([0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            1.0,
        );
        assert_eq!(inflate, 0.0, "第二个槽位不在 count 内，不该产生余量");
    }

    /// 扩展三十九：剔除余量必须跟着「第 2 组」的形状走 —— 形状 4..8 只靠
    /// `max_displacements[4..]` 与权重后 4 位说话；这一条断了，播第 5 个表情
    /// 的实例会在屏幕上「笑着消失」（盒没撑大，被视锥当盒子外的物件剪掉）。
    #[test]
    pub(crate) fn cull_inflate_covers_second_weight_group() {
        let morph = MeshMorph {
            base: 0,
            stride: 18,
            count: 8,
            max_displacement: 0.4,
            max_displacements: w32([0.0, 0.0, 0.0, 0.0, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        };
        // 只有形状 4（第 2 组第 1 分量）有位移，其余全 0
        let inflate = morph.cull_inflate_weights(
            &w32([0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            2.0,
        );
        assert!(
            (inflate - 0.8).abs() < 1e-6,
            "形状 4 全权重 × 缩放 2 应得 0.8，实际 {inflate}"
        );
        // 第 1 组全 0 时余量必须恰好为 0：扩组不能让「没播放的实例」白撑盒子
        assert_eq!(
            morph.cull_inflate_weights(&[0.0; r3e_core::MAX_MORPH_TARGETS], 2.0),
            0.0
        );
        // 最后一个形状（下标 7）同理，防「循环少跑一格」
        let last = morph.cull_inflate_weights(
            &w32([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]),
            1.0,
        );
        assert_eq!(last, 0.0, "形状 7 没有登记位移，余量为 0");
    }
}

/// 扩展四十二（形状槽列表）的渲染侧合约：不开窗口、不建 GPU，只验上传口径。
#[cfg(test)]
mod morph_upload_tests {
    use super::*;

    /// 契约一：槽数 = 真用到的形状数，权重与序号按同一个槽下标对齐。
    ///
    /// 位图方案里 `morph_count` 是「网格共有几个形状」，着色器只好按形状总数静态
    /// 展开、逐个比较位。现在 `morph_count` 是**槽数**：用不到的形状不占槽、不占
    /// 带宽、不进循环。这条测试钉的就是这个换底 —— 一旦 `count` 又被写成网格形状数，
    /// 着色器就会按槽数去读超出列表的序号，形变表偏移直接越界。
    #[test]
    pub(crate) fn slot_list_carries_only_the_shapes_in_use() {
        let mut instance = r3e_core::MorphInstance::new(0, 4);
        instance.set_weight(1, 0.5);
        instance.set_weight(3, 0.25);
        instance.set_shape_mask(0b1010).expect("4 个形状内");

        let upload = morph_upload(&instance, 4);
        assert_eq!(upload.count, 2, "网格 4 个形状、实例只用 2 个 → 槽数 2");
        assert_eq!(&upload.weights[..2], &[0.5, 0.25], "槽 0/1 配形状 1/3");
        assert_eq!(upload.slots[0], 1 | (3 << 8), "序号按字节小端打包");
        assert_eq!(
            &upload.slots[1..],
            &[0u32; mesh::MORPH_SLOT_ATTR_WORDS - 1],
            "未用槽必须留 0"
        );
        assert_eq!(upload.weights[2], 0.0, "未用槽的权重不得残留");
    }

    /// 契约二：网格没有的形状序号必须丢掉并**左移压缩**。
    ///
    /// 实例的 `target_count` 可以比网格形状数大（`morph_bind(name, 8)` 绑到只有 3 个
    /// 形状的网格上）。这些槽在着色器里算出的表偏移会落到形变表之外，而且会让后面的
    /// 槽位跟着错位 —— 表现是「形变张冠李戴」，不是越界报错。掩码门面只保证「写进来的
    /// 位都在实例形状数之内」，网格侧的支持范围要由上传这一步收。
    #[test]
    pub(crate) fn slots_beyond_mesh_shape_count_are_dropped_and_compacted() {
        let mut instance = r3e_core::MorphInstance::new(0, 8);
        instance.set_weight(1, 0.5);
        instance.set_weight(5, 0.75);
        // 只启用形状 1 / 5：掩码全开时形状 0..3 都会进槽，测不出「压缩」这件事
        instance.set_shape_mask(0b100010).expect("8 个形状内");

        // 网格只有 3 个形状 → 形状 5 没有表可读，只留形状 1
        let upload = morph_upload(&instance, 3);
        assert_eq!(upload.count, 1);
        assert_eq!(upload.weights[0], 0.5, "留下的槽不能被前面丢掉的槽顶掉");
        assert_eq!(upload.slots[0], 1, "序号 1 压缩到槽 0");

        // 网格一个形状都没有 → 一个槽都不留（着色器整段短路）
        assert_eq!(morph_upload(&instance, 0).count, 0);
    }

    /// 契约三：实例启用的形状全在网格之外时，槽数归 0 而不是留下脏槽。
    ///
    /// 这条路径就是第一遍里 `morph_masked` 的判据来源 —— 槽数 0 才能把
    /// `morph_count` 写成 0，让着色器在 `imeta.w == 0` 处提前返回。
    #[test]
    pub(crate) fn empty_slot_list_drops_the_morph_path() {
        let mut instance = r3e_core::MorphInstance::new(0, 8);
        instance.set_weight(6, 1.0);
        // 只启用形状 6 —— 网格只有 2 个形状，这个槽一个都留不下
        instance.set_shape_mask(1 << 6).expect("8 个形状内");
        let upload = morph_upload(&instance, 2);
        assert_eq!(upload.count, 0, "形状 6 超出网格 2 个形状的范围");
        assert_eq!(upload.slots, [0; mesh::MORPH_SLOT_ATTR_WORDS]);
        assert!(upload.weights.iter().all(|w| *w == 0.0));

        // 掩码全关（位图 0）也归 0，且与「形状在网格外」走同一出口
        instance.set_shape_mask(0).expect("0 永远在范围内");
        assert_eq!(morph_upload(&instance, 8).count, 0);
    }

    /// 契约四：实例 `target_count` 的截断在上传侧同样生效。
    ///
    /// `target_count` 是公开字段，脚本能改小；改小之后槽里可能残留更大的序号，
    /// 打包时必须按 `active_shapes()` 走，不能让旧槽漏进上传数据。
    #[test]
    pub(crate) fn upload_follows_instance_target_count() {
        let mut instance = r3e_core::MorphInstance::new(0, r3e_core::MAX_MORPH_TARGETS);
        instance.set_weight(1, 0.5);
        instance.set_weight(9, 0.25);
        let upload = morph_upload(&instance, r3e_core::MAX_MORPH_TARGETS);
        assert_eq!(upload.count, r3e_core::MAX_MORPH_TARGETS as u32);

        instance.target_count = 2;
        let upload = morph_upload(&instance, r3e_core::MAX_MORPH_TARGETS);
        assert_eq!(upload.count, 2, "只剩形状 0 / 1");
        assert_eq!(upload.weights[1], 0.5);

        // 互斥归一化后的值才是上传值：槽里 0.5 + 0.75 超预算 → 等比压回 1.0
        let mut normalized = r3e_core::MorphInstance::new(0, 4);
        normalized.set_weight(0, 0.5);
        normalized.set_weight(1, 0.75);
        assert!(normalized.set_exclusive_group(0, Some(1)));
        assert!(normalized.set_exclusive_group(1, Some(1)));
        let upload = morph_upload(&normalized, 4);
        assert!((upload.weights[0] - 0.5 / 1.25).abs() < 1e-6, "{upload:?}");
        assert!((upload.weights[1] - 0.75 / 1.25).abs() < 1e-6, "{upload:?}");
        assert_eq!(normalized.weight_of(0), Some(0.5), "场景原值不动");
    }
}

/// 真窗口回归：一个批次里有多少实例，`draw_indexed` 就必须画多少个。
///
/// 这条不变量曾被打成恒 `0..1`：统计口径（`RenderStats` 的实例数按区间长度累加）
/// 完全看不出问题，但 GPU 每批只画批首一个实例 —— 运行时 `scene.spawn` 的新节点
/// 永远排在批尾，于是「新加的物件不显示、角色可视体看不见」，而既有节点改变换
/// 仍然生效（它是批首），很容易被误判成物理或场景装配问题。
#[cfg(test)]
mod draw_instance_count_tests {
    use super::*;

    /// 批内 8 个实例、从第 3 个开始（半透明段常见）：长度仍是 5。
    #[test]
    pub(crate) fn whole_batch_is_drawn() {
        assert_eq!(instance_count(&(3..8)), 5, "3..8 是 5 个实例");
    }

    /// 单实例批次仍是 1（被误写成 0 会整体不画）。
    #[test]
    pub(crate) fn single_instance_batch_is_one() {
        assert_eq!(instance_count(&(7..8)), 1);
    }

    /// 空批次（被剔除干净的桶）画 0 个，不 panic。
    #[test]
    pub(crate) fn empty_batch_draws_nothing() {
        assert_eq!(instance_count(&(5..5)), 0);
    }

    /// 反向区间按 0 处理：`0..0` 是合法空绘制，比在 `slice()` 处 panic 更好定位。
    ///
    /// 区间用变量拼：`reversed_empty_ranges` 对字面量 `8..3` 直接 deny，而这里
    /// 要验的恰恰是「上游一旦算出反区间，绘制侧不许 panic」的防御分支。
    #[test]
    pub(crate) fn reversed_range_is_clamped_to_zero() {
        let start = 8u32;
        let end = 3u32;
        assert_eq!(instance_count(&(start..end)), 0);
    }

    /// 批首偏移与批长解耦：批次从第 100 个实例起、长度 7 时，`draw_indexed`
    /// 拿到的仍是 `0..7`（实例缓冲已按区间切片，绘制下标从 0 起）。
    #[test]
    pub(crate) fn batch_offset_does_not_leak_into_draw_range() {
        let count = instance_count(&(100..107));
        assert_eq!(count, 7);
        assert_eq!(0..count, 0..7, "绘制范围的起点恒为 0");
    }
}

/// B-4：未声明采样器的扩展贴图按规范缺省 `REPEAT` 采样的判据（7 条）。
///
/// 判定本体是 `material_wrap::resolve`（纯函数，不碰 GPU）；这批测试放这里
/// 是因为 `material_wrap.rs` 贴着 800 行门禁。像素级结论由 R1 承担
/// （`B4_PLAN.md` §4：只有 5 个 `Compare*` 模型的 16 个扩展槽迁移）。
#[cfg(test)]
mod b4_spec_default_wrap {
    use super::material::material_wrap::{
        resolve, EXT_UV_SLOTS, LEGACY_EXT_SAMPLER, LEGACY_WRAP_BASE, LEGACY_WRAP_EXT,
    };
    use r3e_core::mesh::MaterialData;
    use r3e_core::texture_wrap::{wrap_id, wrap_split, WrapAxis, WRAP_UNDECLARED};
    use r3e_core::{
        UV_SLOT_BASE_COLOR, UV_SLOT_CLEARCOAT, UV_SLOT_EMISSIVE, UV_SLOT_METALLIC_ROUGHNESS,
        UV_SLOT_NORMAL, UV_SLOT_OCCLUSION, UV_SLOT_THICKNESS, UV_SLOT_TRANSMISSION,
    };

    fn data() -> MaterialData {
        MaterialData::default()
    }

    /// 只有 transmission 挂了图的扩展标志表（`EXT_UV_SLOTS[0]` = transmission）。
    fn ext_tx(v: f32) -> [f32; 17] {
        let mut flags = [0.0; 17];
        flags[0] = v;
        flags
    }

    /// 判据 1：未声明扩展槽 id=1（Repeat）且 needs=True（变体接管）。
    #[test]
    fn undeclared_ext_slots_default_to_spec_repeat() {
        let (ids, needs) = resolve(&data(), [false; 5], ext_tx(1.0));
        assert_eq!(ids[UV_SLOT_TRANSMISSION], LEGACY_WRAP_EXT);
        assert_eq!(
            wrap_split(ids[UV_SLOT_TRANSMISSION]),
            Some((WrapAxis::Repeat, WrapAxis::Repeat)),
            "未声明扩展槽的 fallback 必须是规范缺省 REPEAT"
        );
        assert!(needs, "未声明扩展槽必须进变体，否则主路径按 Clamp 采样");
    }

    /// 判据 2：未声明基础槽 id=1 且 needs=False（主路径本来就是 Repeat）。
    #[test]
    fn undeclared_base_slots_stay_on_the_legacy_path() {
        let (ids, needs) = resolve(&data(), [true; 5], [0.0; 17]);
        assert_eq!(ids[UV_SLOT_BASE_COLOR], LEGACY_WRAP_BASE);
        assert!(!needs, "基础槽 fallback = 主路径采样器，不该触发变体");
    }

    /// 判据 3：显式 Clamp 扩展槽 needs=False —— 主路径采样器（binding 2，
    /// ClampToEdge）恰好就是声明，不进变体也逐字节正确。
    #[test]
    fn explicit_clamp_ext_stays_on_the_legacy_sampler() {
        let mut d = data();
        d.wrap_modes[UV_SLOT_TRANSMISSION] = LEGACY_EXT_SAMPLER;
        let (ids, needs) = resolve(&d, [false; 5], ext_tx(1.0));
        assert!(!needs, "显式 Clamp = 主路径采样器，不该触发变体");
        assert_eq!(ids[UV_SLOT_TRANSMISSION], LEGACY_EXT_SAMPLER);
    }

    /// 判据 4：混合材质（A 显式 Clamp + B 未声明）needs=True，A 走 5、B 走 1。
    #[test]
    fn mixed_clamp_and_default_ext_slots_go_per_slot() {
        let mut d = data();
        d.wrap_modes[UV_SLOT_TRANSMISSION] = LEGACY_EXT_SAMPLER;
        d.wrap_modes[UV_SLOT_THICKNESS] = WRAP_UNDECLARED;
        let mut flags = [0.0; 17];
        flags[0] = 1.0; // transmission
        flags[1] = 1.0; // thickness
        let (ids, needs) = resolve(&d, [false; 5], flags);
        assert!(needs, "只要有一个已挂图槽位偏离主路径采样器，就要变体");
        assert_eq!(ids[UV_SLOT_TRANSMISSION], LEGACY_EXT_SAMPLER);
        assert_eq!(ids[UV_SLOT_THICKNESS], LEGACY_WRAP_EXT);
        assert_ne!(
            LEGACY_EXT_SAMPLER, LEGACY_WRAP_EXT,
            "两个常量必须不同，否则这条判据测不出逐槽分流"
        );
    }

    /// 判据 5：显式 Repeat 扩展槽 needs=True（声明生效，与 B-5 行为一致）。
    #[test]
    fn explicit_repeat_ext_still_goes_through_the_variant() {
        let mut d = data();
        d.wrap_modes[UV_SLOT_TRANSMISSION] = LEGACY_WRAP_EXT;
        let (ids, needs) = resolve(&d, [false; 5], ext_tx(1.0));
        assert!(needs, "显式 Repeat ≠ 主路径采样器（Clamp），必须进变体");
        assert_eq!(ids[UV_SLOT_TRANSMISSION], LEGACY_WRAP_EXT);
    }

    /// 判据 6：needs=False ⇒ 主路径语义等价 —— needs 的输出必须恰好是
    /// 「生效模式 != 主路径采样器模式」（基础槽 Repeat、扩展槽 Clamp），
    /// 逐槽 × 逐声明值枚举对账。
    #[test]
    fn no_variant_means_every_bound_slot_matches_the_main_sampler() {
        let slots = [
            UV_SLOT_BASE_COLOR,
            UV_SLOT_NORMAL,
            UV_SLOT_METALLIC_ROUGHNESS,
            UV_SLOT_OCCLUSION,
            UV_SLOT_EMISSIVE,
            UV_SLOT_TRANSMISSION,
            UV_SLOT_THICKNESS,
            UV_SLOT_CLEARCOAT,
        ];
        for slot in slots {
            for id in 1..=9u8 {
                let mut d = data();
                d.wrap_modes[slot] = id;
                let mut base = [false; 5];
                let mut flags = [0.0; 17];
                let is_base = slot < UV_SLOT_TRANSMISSION;
                if is_base {
                    base[slot] = true;
                } else {
                    let i = EXT_UV_SLOTS
                        .iter()
                        .position(|&s| s == slot)
                        .expect("扩展槽必须在 EXT_UV_SLOTS 里");
                    flags[i] = 1.0;
                }
                let (_, needs) = resolve(&d, base, flags);
                let main = if is_base {
                    LEGACY_WRAP_BASE
                } else {
                    LEGACY_EXT_SAMPLER
                };
                assert_eq!(
                    needs,
                    id != main,
                    "槽 {slot} 声明 {id}（主路径 {main}）：needs 判定与主路径语义不一致"
                );
            }
        }
        // 正例：全部挂图槽位都取主路径模式 → 不触发。
        let mut d = data();
        for &slot in EXT_UV_SLOTS.iter() {
            d.wrap_modes[slot] = LEGACY_EXT_SAMPLER;
        }
        let (_, needs) = resolve(&d, [true; 5], [1.0; 17]);
        assert!(!needs);
    }

    /// 判据 7：常量对账 —— fallback 与主路径常量必须等于各自 `wrap_id`。
    #[test]
    fn fallback_constants_match_their_wrap_ids() {
        assert_eq!(
            LEGACY_WRAP_BASE,
            wrap_id(WrapAxis::Repeat, WrapAxis::Repeat),
            "基础五图 fallback/历史 = Repeat/Repeat（规范缺省）"
        );
        assert_eq!(
            LEGACY_WRAP_EXT,
            wrap_id(WrapAxis::Repeat, WrapAxis::Repeat),
            "扩展图 fallback = 规范缺省 REPEAT（B-4）"
        );
        assert_eq!(
            LEGACY_EXT_SAMPLER,
            wrap_id(WrapAxis::ClampToEdge, WrapAxis::ClampToEdge),
            "扩展图主路径采样器 = ClampToEdge（binding 2）"
        );
    }
}
