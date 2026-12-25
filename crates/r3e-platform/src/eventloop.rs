//! 事件循环构建：引擎主循环的前置条件，也是平台差异最大的一处。
//!
//! 桌面三平台都是 `EventLoop::new()`；Android 必须把 `android_main` 收到的
//! `AndroidApp` 句柄交给 `EventLoop::builder().with_android_app(app)`，否则 winit
//! 直接 abort。把这条分叉收在这里，`r3e_runtime::run` 就只剩一行：
//!
//! ```ignore
//! let event_loop = r3e_platform::eventloop::create()?;
//! ```
//!
//! 注意本函数在 Android 上是**一次性**的：它会取走入口交接的句柄，第二次调用必然失败
//! （引擎只建一个事件循环，这个约束正好把「误建第二个」挡在启动期）。

use winit::event_loop::EventLoop;

/// 按当前平台建事件循环；失败返回可直接展示的中文原因。
pub fn create() -> Result<EventLoop<()>, String> {
    crate::os::create_event_loop()
}
