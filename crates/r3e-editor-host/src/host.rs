//! `RpcServer` → [`EditorService`] 的适配器。
//!
//! 方向只有一个：主循环每帧调用 [`EditorService::poll_one`]，我们把当帧的
//! 可变状态打包成 `EngineAccess`，再交给协议层排队好的 `Job`。协议层拿不到
//! 也不持有场景引用，所以不会出现「编辑器攥着 `&mut` 导致主循环借不到」的僵局。

use std::cell::RefCell;
use std::rc::Rc;

use r3e_character::CharacterRuntime;
use r3e_core::host::CharacterHost;
use r3e_editor::RpcServer;
use r3e_nav::Nav;
use r3e_runtime::{EditorService, EngineAccess};

use crate::api::LocalEngineApi;

/// 把 JSON-RPC 服务端包装成主循环可用的编辑器挂件。
pub struct RpcHost {
    server: RpcServer,
    /// 导航网格槽位（M1-S4-D）：`nav.bake` 写入、`nav.path` / `nav.reachability` 读取。
    ///
    /// 由宿主持有、进程内借用，**不进 `Document`**：导航是烘焙产物而非场景数据，
    /// 混进场景会让烘焙污染 `state_hash` 与撤销栈。
    nav: RefCell<Option<Nav>>,
    /// 角色控制器能力面（M2-B01）：**惰性**建，第一次收到 `character.*` 才装配。
    ///
    /// 为什么不在 `bind` 里建：`bind` 发生在主循环起步之前，那时还没有 `Physics`
    /// 句柄；为什么不在 `poll_one` 里每次都建：控制器表与统计要跨帧累计，重建等于
    /// 每帧把角色全部丢失。
    ///
    /// 与 `nav` 槽位同理，它**不进 `Document`**——运行态不入场景，回放金标才不漂。
    character: RefCell<Option<Rc<dyn CharacterHost>>>,
    /// A 轨（动画通知帧切模式）已经报过「找不到控制器」的实例名。
    ///
    /// 通知帧每帧都会重新触发一次，没有去重的话同一个拼错的实例名会以每秒
    /// 六十条的频率把日志刷满，真正想看的那一条反而被冲掉。
    mode_notify_warned: RefCell<std::collections::BTreeSet<String>>,
}

impl RpcHost {
    /// 绑定监听端口（`0` = 由系统分配，实际端口用 [`Self::local_addr`] 查）。
    pub fn bind(port: u16, token: Option<String>) -> std::io::Result<Self> {
        let server = RpcServer::bind(port, token)?;
        log::info!("编辑器桥已就绪: {}", server.local_addr());
        Ok(Self {
            server,
            nav: RefCell::new(None),
            character: RefCell::new(None),
            mode_notify_warned: RefCell::new(std::collections::BTreeSet::new()),
        })
    }

    /// A 轨落地：把当帧动画通知帧里的 `mode` 应用到角色控制器。
    ///
    /// 为什么挂在 `poll_one` 开头、而不是某条 RPC 里：通知帧是「动画推进的副产物」，
    /// 一帧一条地躺在事件队列里，没有一个调用方对它们负责——放在这里等于
    /// 「编辑器桥在跑，A 轨就在跑」，与 `character.*` 有没有被调用无关。
    ///
    /// 命名约定：**动画实例名 == 角色控制器名**。不同名不猜：猜错是把别人的模式改掉，
    /// 而这种错只在多角色场景里才显形，最难追。找不到就记一条去重日志，让配错的名字自己暴露。
    ///
    /// 重复无害：同一批事件在一帧内被多次 `poll_one` 看到时，`set_mode` 只是重复写同一个
    /// 枚举值（不动过渡包络），不会把正在进行的起降包络重置回起点。
    fn apply_event_modes(&self, access: &EngineAccess<'_>) {
        let slot = self.character.borrow();
        let Some(character) = slot.as_ref() else {
            return;
        };
        let doc = access.scene.borrow();
        let scene = doc.as_scene();
        for event in scene.anim_events() {
            let mode = match event.mode.as_deref() {
                Some(mode) if !mode.trim().is_empty() => mode,
                // 空串 / 缺省 = 这条事件只是音效或特效通知，不参与模式切换。
                _ => continue,
            };
            if character.set_mode(&event.instance, mode) {
                continue;
            }
            let mut warned = self.mode_notify_warned.borrow_mut();
            if warned.insert(format!("{}|{mode}", event.instance)) {
                log::warn!(
                    "动画通知帧的模式没有落地：实例 `{}` 上找不到同名角色控制器（mode = `{mode}`，词表见 `character.mode`）",
                    event.instance
                );
            }
        }
    }

    /// 底层服务端（测试与诊断要查连接数 / 令牌）。
    pub fn server(&self) -> &RpcServer {
        &self.server
    }
}

impl EditorService for RpcHost {
    fn poll_one(&mut self, access: EngineAccess<'_>) -> bool {
        // A 轨先落地：动画通知帧切模式不需要任何请求触发，与队列空不空无关。
        // 放在 `try_recv` 之前——放后面就等于「没请求时 A 轨停摆」，而这正是常态。
        self.apply_event_modes(&access);
        // 一帧一条：队列里剩下的留到下一帧，主循环才是节奏的掌控者。
        let Some(job) = self.server.try_recv() else {
            return false;
        };
        // 惰性装配角色系统：物理句柄就在手边，建出来共享同一个 `Physics`，
        // 控制器做的查询与 `physics.*` 看到的是同一个世界。
        let character = {
            let mut slot = self.character.borrow_mut();
            slot.get_or_insert_with(|| CharacterRuntime::wrap(access.physics.clone()))
                .clone()
        };
        let mut api = LocalEngineApi {
            scene: access.scene,
            physics: access.physics,
            audio: access.audio,
            // 槽位生命周期与 `RpcHost` 同步：同一进程里反复烘焙复用同一格，
            // 「上一次烘的网格」在没人要求时不会被悄悄丢弃。
            nav: Some(&self.nav),
            character: Some(&character),
            scripts: access.scripts,
            // 网格来源由运行时按「资产优先、图元兜底」包装好递进来（M1-S4-G）：
            // 宿主不自己造 provider，否则影子装配与主循环装配迟早看两个不同的网格。
            meshes: access.meshes,
            // 资产库槽位：`asset.import` 换库用，与主循环下一帧取到的网格来源是同一个槽位。
            assets: access.assets,
            renderer: access.renderer,
            // 粒子表与主循环共用同一份：编辑器 spawn 的实例下一帧就在画面里。
            particles: access.particles,
            frame_ms: access.frame_ms,
            capture_dir: access.capture_dir,
            scene_label: access.scene_label,
            script_label: access.script_label,
            frames: access.frames,
            fps: access.fps,
            uptime_ms: access.uptime_ms,
            paused: access.paused,
        };
        // 响应由协议层自己回写（它拿着连接）；这里只负责在正确的线程、
        // 正确的帧上把请求执行掉。
        job.run(&mut api);
        true
    }

    fn local_addr(&self) -> Option<String> {
        Some(self.server.local_addr().to_string())
    }
}
