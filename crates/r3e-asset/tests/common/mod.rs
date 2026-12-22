//! 测试侧共享设施：线程本地的日志捕获。
//!
//! 为什么要自己写：全仓没有 `log::set_boxed_logger` 的调用点（运行时故意不装全局
//! logger，免得嵌入方被抢占），于是「告警恰好一条、字段齐全」这类判据在集成测试里
//! 根本读不到。这里装一个**只写线程本地缓冲**的 logger：并行跑测试时各线程互不干扰，
//! 也不会把日志打到 stderr 污染其他用例的输出。
//!
//! 用法：测试开头 `common::start_capture()`，之后 `common::warnings()` 取本次捕获。

#![allow(dead_code)]

use std::cell::RefCell;
use std::sync::Once;

thread_local! {
    /// 当前线程从 `start_capture()` 起收到的日志行（`级别 正文`）。
    static RECORDS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

static INSTALL: Once = Once::new();

struct Collector;

impl log::Log for Collector {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        RECORDS.with(|records| {
            let mut records = records.borrow_mut();
            // 上限只是防止某个用例把整个导入期的 debug 日志攒爆内存。
            if records.len() < 4096 {
                records.push(format!("{} {}", record.level(), record.args()));
            }
        });
    }

    fn flush(&self) {}
}

/// 安装 logger（进程内只装一次）并清空**当前线程**的缓冲。
///
/// 必须每个用例各调一次：并行执行时同一线程可能先后跑多个用例，不清空会串味。
pub fn start_capture() {
    INSTALL.call_once(|| {
        let _ = log::set_logger(&Collector);
        log::set_max_level(log::LevelFilter::Trace);
    });
    RECORDS.with(|records| records.borrow_mut().clear());
}

/// 当前线程从 `start_capture()` 起收到的 WARN / ERROR 行。
pub fn warnings() -> Vec<String> {
    RECORDS.with(|records| {
        records
            .borrow()
            .iter()
            .filter(|line| line.starts_with("WARN") || line.starts_with("ERROR"))
            .cloned()
            .collect()
    })
}

/// 当前线程从 `start_capture()` 起收到的 INFO 行。
///
/// 用于「严格修复器保留了几个 pointer 通道」这类**非告警**读数：修复器本身
/// 打的是 info，若只取 `warnings()` 就断言不到（C-6 的判据 6 需要它）。
pub fn infos() -> Vec<String> {
    RECORDS.with(|records| {
        records
            .borrow()
            .iter()
            .filter(|line| line.starts_with("INFO"))
            .cloned()
            .collect()
    })
}
