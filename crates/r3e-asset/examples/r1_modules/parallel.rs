//! R1 回归的并行抓帧调度（从 r1_capture.rs 拆出，控制文件行数）。
//!
//! CPU 侧资产导入/纹理解码是主要开销，多核并行可显著重叠；GPU 渲染会
//! 串行化，并发度取 min(可用核数, 4) 是实测稳健值。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 按工作队列并行处理 `(model, variant)` 任务，结果按 key 收集到有序表。
pub(crate) fn run_parallel<F>(
    jobs: Vec<(String, String)>,
    parallel: usize,
    capture: F,
) -> BTreeMap<String, super::ModelRecord>
where
    F: Fn(&str, &str, (usize, usize)) -> super::ModelRecord + Sync,
{
    let total = jobs.len();
    let next = AtomicUsize::new(0);
    let mut records = BTreeMap::new();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..parallel)
            .map(|_| {
                scope.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let idx = next.fetch_add(1, Ordering::Relaxed);
                        if idx >= total {
                            break;
                        }
                        let (model, variant) = &jobs[idx];
                        let rec = capture(model, variant, (idx + 1, total));
                        out.push((format!("{model}::{variant}"), rec));
                    }
                    out
                })
            })
            .collect();
        for h in handles {
            for (key, rec) in h.join().unwrap_or_default() {
                records.insert(key, rec);
            }
        }
    });
    records
}
