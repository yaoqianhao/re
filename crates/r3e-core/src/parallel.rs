//! 极小的分片并行工具（不引第三方依赖）。
//!
//! 只解决一个场景：**纯 CPU、逐像素独立、量级在数百毫秒以上**的离线计算
//! （IBL 预滤波、BRDF LUT 积分）。这类计算在抓图/单测里每个进程都要重算一遍，
//! 串行时会把「153 张图 × 2s」放大成「153 张图 × 68s」。
//!
//! 刻意**不**做成通用线程池：没有任务队列、没有 work-stealing、没有全局状态。
//! 调用方给一个输出切片，本模块把它切成几段，开 `min(段数, 核数)` 个线程各写一段就退出。
//! 线程只在函数存活期内存在，不进任何热帧路径 —— 热帧根本不该调到这里。
//!
//! ## 确定性
//! 分段之间**没有**共享累加器：每段只能拿到 `&mut` 自己那段切片，
//! 借用检查器保证段不重叠。所以无论开几个线程、怎么切，结果逐位相同 ——
//! 这是像素比对脚本的前提（GPU 浮点可复现性已被此前的回归依赖）。

/// 默认并行度上限。
///
/// 取 `available_parallelism()` 而不是写死：CI 机器可能只有 2 核，
/// 开 28 个线程反而更慢。上限 32 是防「几百核的机器」把线程创建开销放大。
fn max_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 32)
}

/// 把 `data` 切成若干段并行执行 `f(段首下标, &mut 段)`。
///
/// - 空切片直接返回，不开线程。
/// - `min_chunk` 是切分粒度下限：调用方用它保证「一段之内不会切在逻辑边界中间」
///   （例如 BRDF LUT 必须按整行切，IBL 必须按整面切）。
/// - 段首下标让调用方在段内推导逻辑单元编号（`面 = 下标 / 面像素数`），
///   不必让本函数知道任何业务布局。
/// - 段数不超过 `ceil(len / min_chunk)`，也不超过核数；最后一段可能短一些。
///
/// 任一线程 panic 都会在 `scope` 结束时向上传播 —— 不吞异常，
/// 让测试里「尺寸算错」这类 bug 直接暴露，而不是静默漏掉半张图。
pub(crate) fn parallel_slices<T, F>(data: &mut [T], min_chunk: usize, f: F)
where
    T: Send,
    F: Fn(usize, &mut [T]) + Sync,
{
    if data.is_empty() {
        return;
    }
    let total = data.len();
    let min_chunk = min_chunk.max(1);
    let min_chunks = total.div_ceil(min_chunk);
    let threads = max_threads().min(min_chunks).max(1);
    if threads == 1 {
        f(0, data);
        return;
    }
    // 每段长度向上取到 min_chunk 的整数倍，保证不会切在逻辑单元中间。
    let chunk = total.div_ceil(threads).div_ceil(min_chunk) * min_chunk;
    let mut offset = 0usize;
    let mut parts: Vec<(usize, &mut [T])> = Vec::new();
    for part in data.chunks_mut(chunk) {
        let len = part.len();
        parts.push((offset, part));
        offset += len;
    }
    let f = &f;
    std::thread::scope(|scope| {
        for (start, part) in parts {
            scope.spawn(move || f(start, part));
        }
    });
}

#[test]
fn runs_every_element_exactly_once() {
    for total in [0usize, 1, 2, 7, 64, 1000, 4096] {
        for min_chunk in [1usize, 3, 64] {
            let mut hits = vec![0u32; total];
            parallel_slices(&mut hits, min_chunk, |_, part| {
                for v in part.iter_mut() {
                    *v += 1;
                }
            });
            assert!(
                hits.iter().all(|v| *v == 1),
                "每个元素必须且只能被写一次（total={total} min_chunk={min_chunk}）"
            );
        }
    }
}

#[test]
fn writes_are_disjoint_across_threads() {
    // 每段只写自己的切片，结果与串行逐位相同 —— 比对脚本依赖这条。
    let total = 500usize;
    let mut out: Vec<usize> = (0..total).collect();
    parallel_slices(&mut out, 7, |_, part| {
        for v in part.iter_mut() {
            *v = *v * 3 + 1;
        }
    });
    for (i, v) in out.iter().enumerate() {
        assert_eq!(*v, i * 3 + 1, "下标 {i} 被写坏");
    }
}

#[test]
fn start_index_matches_the_slice() {
    // 段首下标必须与该段实际覆盖的区间一致，否则「面 = 下标 / 面像素数」会错位。
    let mut out = vec![usize::MAX; 300];
    parallel_slices(&mut out, 10, |start, part| {
        for (k, v) in part.iter_mut().enumerate() {
            *v = start + k;
        }
    });
    for (i, v) in out.iter().enumerate() {
        assert_eq!(*v, i, "下标 {i} 收到错误的段首");
    }
}

#[test]
fn empty_input_is_a_no_op() {
    let mut data: [u8; 0] = [];
    let called = std::sync::atomic::AtomicBool::new(false);
    parallel_slices(&mut data, 1, |_, _| {
        called.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    assert!(
        !called.load(std::sync::atomic::Ordering::Relaxed),
        "空切片不该触发回调"
    );
}
