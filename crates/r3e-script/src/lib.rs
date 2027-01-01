//! r3e-script —— 用 Rhai 脚本实时操控场景。
//!
//! 设计要点：
//! * 场景是唯一真源，脚本每次修改都直接写进 `Scene`，渲染下一帧即可见。
//! * 脚本支持热重载：文件 mtime 变化即重新载入并重放基础场景。
//! * 物理 / 音频走能力面 trait（`PhysicsHost` / `AudioHost`），实现由装配层注入（M2-A03b）。

pub mod api;
mod host_wiring;
mod prefab_boot;
mod util;

/// 能力面契约（M2-A03b）：从 `r3e-core` 再导出，`r3e_script::host::PhysicsHost` 老路径照旧可用。
pub use r3e_core::host;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use r3e_core::{
    InputState, MeshAabbCache, PhysicsSceneDesc, Scene, SceneCommand, SceneStack, UiInteraction,
};
use r3e_doc::Document;
use rhai::module_resolvers::FileModuleResolver;
use rhai::{Dynamic, Engine, Scope, AST};

pub use api::Clock;
use r3e_core::host::{
    ActionMotionHost, AudioHost, CharacterHost, CombatFxHost, CombatHost, PhysicsHost,
};
pub use util::array_to_strings;
use util::has_fn;

/// 仅测试构建：单测要真物理 / 真混音器才能断言行为，故用 `PhysicsFacade` /
/// `AudioFacade` 把真门面包成能力面。生产构建里 script **不认识**这两个 crate
/// （A03b 的核心约束：能力面注入，不直连实现）。
#[cfg(test)]
use r3e_physics::{Physics, PhysicsFacade};

/// 脚本宿主：持有 Rhai 引擎、编译后的 AST 与持久作用域。
/// 场景重建后的补挂回调（P3）：宿主用它把资产节点与动画实例重新 spawn 回场景。
type RebuildHook = Box<dyn FnMut(&mut Scene)>;

pub struct ScriptHost {
    engine: Engine,
    clock: Rc<RefCell<Clock>>,
    /// 场景唯一真值（M0-S3）：宿主与脚本共用同一份 Document，写一律走 `write`。
    doc: Rc<RefCell<Document>>,
    /// 物理能力面（M2-A03b）：script 只认识 trait，真实门面由装配层包成 host 注入。
    physics: Rc<dyn PhysicsHost>,
    /// 动作运动模板能力面（P2）：runtime 注入真实实现，`app` 用它同步视野频道。
    action_motion: Rc<dyn ActionMotionHost>,
    /// 攻击受击判定能力面（H2）：runtime 注入真实实现，`app` 帧末驱动自动结算。
    combat: Rc<dyn CombatHost>,
    /// 命中特效能力面（H4）：runtime 注入真实实现，`app` 每帧驱动表现执行。
    combat_fx: Rc<dyn CombatFxHost>,
    input: Rc<RefCell<InputState>>,
    /// UI 指针交互状态。`app` 每帧 `update`，脚本只读——同一个 `Rc`，不存在两份真源。
    ui_interaction: Rc<RefCell<UiInteraction>>,
    /// 场景栈（扩展十八 B）。与 `app` 共用同一份：脚本只读，宿主负责压栈。
    scene_stack: Rc<RefCell<SceneStack>>,
    /// 场景命令槽（扩展十八 B）：脚本申请，宿主每帧取走执行。
    scene_cmd: Rc<RefCell<Option<SceneCommand>>>,
    /// 网格包围盒表（扩展三十四）：`app` 每帧填充、脚本 `pick_at` 只读。
    ///
    /// 与 `ui_interaction` 同一模式——两边共用同一个 `Rc`，宿主不需要「通知」脚本，
    /// 因为根本没有副本可以不同步。
    pick_bounds: Rc<RefCell<MeshAabbCache>>,
    /// 网格水体求解场快照（Phase 3）：`app` 每帧物理推进后填充、脚本只读。
    fluid_fields: Rc<RefCell<Vec<r3e_core::FluidField>>>,
    /// 流体粒子 ↔ 烟雾耦合场统计（Phase 5）：`app` 每帧构建耦合场后填充、脚本只读。
    fluid_coupling: Rc<RefCell<r3e_core::FluidCouplingStats>>,
    /// 窗口尺寸请求槽（`window_set_size`）：宿主每帧取走执行。
    window_req: Rc<RefCell<Option<(u32, u32)>>>,
    /// Esc 是否仍由引擎直接退出（脚本 `set_escape_exit(false)` 可接管 Esc）。
    escape_exit: Rc<std::cell::Cell<bool>>,
    ast: Option<AST>,
    scope: Scope<'static>,
    script_path: Option<PathBuf>,
    script_mtime: Option<SystemTime>,
    base_scene_json: Option<String>,
    /// 场景重建后的补挂回调（P3）：宿主用它把资产节点与动画实例重新 spawn 回场景。
    rebuild_hook: Option<RebuildHook>,
    /// 脚本运行期错误，供 HUD / 控制台观察。
    pub last_error: Option<String>,
}

impl ScriptHost {
    /// 注册场景重建回调：每次场景被重放（热重载 / F5）都会在重跑脚本前调用，
    /// 宿主借此把资产节点与动画实例补挂回去，避免热重载后资产凭空消失。
    pub fn set_rebuild_hook(&mut self, hook: impl FnMut(&mut Scene) + 'static) {
        self.rebuild_hook = Some(Box::new(hook));
    }

    /// 跑一遍重建回调并刷新世界变换；无回调时只刷新变换。
    fn run_rebuild_hook(&mut self) {
        // 场景重载 / 热重载：运动模板与战斗判定的运行态都归内存，不掉进场景，直接丢弃。
        self.action_motion.clear();
        self.combat.clear();
        self.combat_fx.clear();
        let hook = self.rebuild_hook.as_mut();
        self.doc.borrow_mut().write(|scene| {
            if let Some(hook) = hook {
                hook(scene);
            }
            scene.update_world_transforms();
        });
    }

    /// 输入状态句柄，供 app 层每帧填充后脚本读取。
    pub fn input_handle(&self) -> Rc<RefCell<InputState>> {
        self.input.clone()
    }

    /// 动作运动能力面句柄（P2）：runtime 用它读取主视角 actor 的视野频道。
    pub fn action_motion_handle(&self) -> Rc<dyn ActionMotionHost> {
        self.action_motion.clone()
    }

    /// 战斗判定能力面句柄（H2）：runtime 用它做帧末自动结算。
    pub fn combat_handle(&self) -> Rc<dyn CombatHost> {
        self.combat.clone()
    }

    /// 命中特效能力面句柄（H4）：runtime 用它驱动表现执行。
    pub fn combat_fx_handle(&self) -> Rc<dyn CombatFxHost> {
        self.combat_fx.clone()
    }

    /// 某个 actor 是否已由 `motion_*` 绑定（legacy `character_*` 冲突检查用）。
    pub fn motion_actor_bound(&self, name: &str) -> bool {
        self.action_motion.has_actor(name)
    }

    /// 文档句柄：app / editor 与脚本共用同一份 [`Document`]（唯一真值）。
    pub fn doc_handle(&self) -> Rc<RefCell<Document>> {
        self.doc.clone()
    }

    /// 记录基础场景 JSON，供热重载时重放。
    pub fn set_base_scene(&mut self, json: impl Into<String>) {
        self.base_scene_json = Some(json.into());
    }

    /// 编译并执行一段脚本源码。
    pub fn load_str(&mut self, src: &str, name: &str) -> Result<(), String> {
        // Windows 编辑器常给 UTF-8 加 BOM，Rhai 会把它当成非法首字符（Unexpected '\u{feff}'），
        // 这里统一剥掉，避免用户复制粘贴脚本后莫名其妙编译失败。
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        let ast = self
            .engine
            .compile(src)
            .map_err(|e| format!("脚本 `{name}` 编译失败: {e}"))?;

        self.scope.clear();
        // 新脚本默认恢复「Esc 退出」快捷键，脚本可在 on_start 里调用 `set_escape_exit(false)` 接管。
        self.escape_exit.set(true);
        self.engine
            .run_ast_with_scope(&mut self.scope, &ast)
            .map_err(|e| format!("脚本 `{name}` 执行失败: {e}"))?;

        // 约定：逻辑一律写在 on_start / on_update 里。
        // Rhai 的 call_fn 会连同顶层语句一起执行，顶层语句因此会随每次 on_update 重复运行。
        self.ast = Some(ast.clone());
        if has_fn(&ast, "on_start", 0) {
            if let Err(e) = self
                .engine
                .call_fn::<Dynamic>(&mut self.scope, &ast, "on_start", ())
            {
                // 与 on_update 一致：首次出错就打到控制台。on_start 原先只记不打印，
                // 脚本里写错参数个数会表现成「开场什么都没发生」，排查极其难受。
                let msg = format!("on_start 出错: {e}");
                if self.last_error.as_deref() != Some(msg.as_str()) {
                    println!("[script] {msg}");
                }
                self.last_error = Some(msg);
            }
        }
        self.finish_script_run()
    }

    /// 载入脚本文件并记录 mtime。
    pub fn load_file(&mut self, path: &Path) -> Result<(), String> {
        let src = std::fs::read_to_string(path)
            .map_err(|e| format!("读取脚本 {} 失败: {e}", path.display()))?;
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "script".to_string());
        self.script_mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        self.script_path = Some(path.to_path_buf());
        // 文件脚本支持相对同目录的 `import "模块" as alias;`（场景脚本复用共享控制器）。
        let base = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        self.engine
            .set_module_resolver(FileModuleResolver::new_with_path(base));
        println!("[script] 载入 {name}（{} 字节）", src.len());
        self.load_str(&src, &name)
    }

    pub fn script_path(&self) -> Option<&Path> {
        self.script_path.as_deref()
    }

    /// UI 指针交互状态的共享句柄。
    ///
    /// `app` 拿到它每帧推进（送光标位置与左键边沿），脚本侧的 `ui_events` /
    /// `ui_hover` / `ui_active` / `ui_hit` 读的就是同一份状态。
    pub fn ui_interaction(&self) -> Rc<RefCell<UiInteraction>> {
        self.ui_interaction.clone()
    }

    /// 场景栈句柄（扩展十八 B）。宿主拿它压栈 / 回退，脚本侧只读同一个栈。
    pub fn scene_stack_handle(&self) -> Rc<RefCell<SceneStack>> {
        self.scene_stack.clone()
    }

    /// 网格包围盒表的共享句柄（扩展三十四）。
    ///
    /// `app` 每帧把「场景里引用到的网格 → 局部盒」登记进来，脚本的 `pick_at` /
    /// `pick_under_mouse` / `pick_all_at` 读的就是这张表。宿主只需要在网格第一次
    /// 出现时登记一次（渲染层的盒子本身有缓存），不是每帧全量重算。
    pub fn pick_bounds_handle(&self) -> Rc<RefCell<MeshAabbCache>> {
        self.pick_bounds.clone()
    }

    /// 网格水体求解场快照的共享句柄（Phase 3）：`app` 每帧物理推进后写入，
    /// 脚本 `fluid_sample_velocity` / `fluid_sim_info` 读同一份。
    pub fn fluid_fields_handle(&self) -> Rc<RefCell<Vec<r3e_core::FluidField>>> {
        self.fluid_fields.clone()
    }

    /// 耦合场统计共享句柄（Phase 5）：app 每帧写入，脚本 `fluid_smoke_info` 只读。
    pub fn fluid_coupling_handle(&self) -> Rc<RefCell<r3e_core::FluidCouplingStats>> {
        self.fluid_coupling.clone()
    }

    /// 取走脚本申请的场景命令（每帧一次；没有则返回 `None`）。
    ///
    /// "取走"而不是"读取"是刻意的：命令是一次性意图，留在槽里会被下一帧重复执行。
    pub fn take_scene_command(&self) -> Option<SceneCommand> {
        self.scene_cmd.borrow_mut().take()
    }

    /// 脚本侧是否还压着一条没被执行的场景命令。
    pub fn scene_command_pending(&self) -> bool {
        self.scene_cmd.borrow().is_some()
    }

    /// Esc 是否仍由引擎快捷键直接退出；脚本调用 `set_escape_exit(false)` 后返回 `false`。
    pub fn escape_exit_enabled(&self) -> bool {
        self.escape_exit.get()
    }

    /// 取走脚本申请的窗口尺寸（每帧一次；没有则返回 `None`）。
    pub fn take_window_size_request(&self) -> Option<(u32, u32)> {
        self.window_req.borrow_mut().take()
    }

    /// 由宿主（而非脚本）登记一条场景命令；槽已满时返回 `false` 且不覆盖。
    ///
    /// 与 `take_scene_command` 共用一个槽：无论命令来自脚本还是宿主别的入口，
    /// 都走同一条"帧首执行"的路径，不会出现两套切换逻辑。
    pub fn request_scene_command(&self, cmd: SceneCommand) -> bool {
        let mut slot = self.scene_cmd.borrow_mut();
        if slot.is_some() {
            return false;
        }
        *slot = Some(cmd);
        true
    }

    /// 每帧调用脚本的 `on_update(dt)`。
    pub fn tick(&mut self, dt: f64, time: f64, frame: u64, fps: f64) {
        {
            let mut c = self.clock.borrow_mut();
            c.dt = dt;
            c.time = time;
            c.frame = frame;
            c.fps = fps;
        }

        let Some(ast) = self.ast.clone() else { return };
        if !has_fn(&ast, "on_update", 1) {
            return;
        }
        if let Err(e) = self
            .engine
            .call_fn::<Dynamic>(&mut self.scope, &ast, "on_update", (dt,))
        {
            let msg = format!("on_update 出错: {e}");
            if self.last_error.as_deref() != Some(msg.as_str()) {
                println!("[script] {msg}");
            }
            self.last_error = Some(msg);
        }
    }

    /// 触发一次立即执行的脚本片段（控制台 / 调试用）。
    pub fn eval(&mut self, src: &str) -> Result<Dynamic, String> {
        self.engine
            .eval_with_scope::<Dynamic>(&mut self.scope, src)
            .map_err(|e| e.to_string())
    }

    /// 用新的场景 JSON 重建世界，并重跑当前脚本（IDE 里改 scene.json 也会生效）。
    pub fn rebuild_scene(&mut self, json: &str) -> Result<(), String> {
        let new_scene = r3e_doc::parse_scene(json).map_err(|e| format!("场景解析失败: {e}"))?;
        let phys_desc = new_scene.physics.clone();
        self.doc.borrow_mut().replace_scene(new_scene);
        // 清空刚体 + 应用场景文件声明的物理配置：一次能力面调用换两次门面操作
        if let Some(e) = self.physics.reset_scene(&phys_desc) {
            println!("[script] 物理配置应用失败: {e}");
        }
        self.base_scene_json = Some(json.to_string());
        self.run_rebuild_hook();

        if let Some(ast) = self.ast.clone() {
            self.scope.clear();
            self.escape_exit.set(true);
            self.engine
                .run_ast_with_scope(&mut self.scope, &ast)
                .map_err(|e| format!("脚本重放失败: {e}"))?;
            if has_fn(&ast, "on_start", 0) {
                if let Err(e) =
                    self.engine
                        .call_fn::<Dynamic>(&mut self.scope, &ast, "on_start", ())
                {
                    let msg = format!("on_start 出错: {e}");
                    if self.last_error.as_deref() != Some(msg.as_str()) {
                        println!("[script] {msg}");
                    }
                    self.last_error = Some(msg);
                }
            }
        }
        self.finish_rebuild()
    }

    /// 检查脚本文件是否变化；返回 true 表示已重载（场景已被重放）。
    pub fn reload_if_changed(&mut self) -> bool {
        let Some(path) = self.script_path.clone() else {
            return false;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        if Some(mtime) == self.script_mtime {
            return false;
        }

        // 重放基础场景，保证脚本重新执行时状态干净
        let mut phys_desc: Option<PhysicsSceneDesc> = None;
        if let Some(json) = &self.base_scene_json {
            match r3e_doc::parse_scene(json) {
                Ok(new_scene) => {
                    phys_desc = Some(new_scene.physics.clone());
                    self.doc.borrow_mut().replace_scene(new_scene);
                }
                Err(e) => println!("[script] 基础场景重放失败: {e}"),
            }
        } else {
            self.doc.borrow_mut().write(|s| s.clear_nodes());
        }
        // 回到场景文件声明的物理配置（脚本里的运行时改动随之重置）；
        // 没有基础场景时只清刚体，物理配置保持现状——与旧行为逐条对齐。
        match phys_desc {
            Some(desc) => {
                if let Some(e) = self.physics.reset_scene(&desc) {
                    println!("[script] 物理配置应用失败: {e}");
                }
            }
            None => self.physics.clear_bodies(),
        }

        // 资产节点/动画实例必须重新挂回重放后的场景，且要在脚本 on_start 之前
        // （否则热重载后模型消失、on_start 里 anims() 为空）
        self.run_rebuild_hook();

        if let Err(e) = self.load_file(&path) {
            println!("[script] 热重载失败: {e}");
            return false;
        }
        println!("[script] 热重载完成");
        true
    }
}

#[cfg(test)]
#[path = "save_script_tests.rs"]
mod save_script_tests;

#[cfg(test)]
#[path = "key_script_tests.rs"]
mod key_script_tests;

#[cfg(test)]
#[path = "text_script_tests.rs"]
mod text_script_tests;

#[cfg(test)]
#[path = "audio_script_tests.rs"]
mod audio_script_tests;

/// 后处理脚本 API（扩展十三）：`set_postfx` 一族写到 `Scene::postfx`，
/// 并且一律过 `PostFxSettings::sanitized`——脚本里算出来的 NaN / 超界值
/// 不能一路灌进 uniform。
#[cfg(test)]
#[path = "postfx_script_tests.rs"]
mod postfx_script_tests;

#[cfg(test)]
#[path = "ui_interaction_script_tests.rs"]
mod ui_interaction_script_tests;

#[cfg(test)]
#[path = "local_light_script_tests.rs"]
mod local_light_script_tests;

#[cfg(test)]
#[path = "scene_binding_tests.rs"]
mod scene_binding_tests;

/// 材质变体的脚本入口（`KHR_materials_variants`）：按资产路径列出 / 选择 / 清除。
#[cfg(test)]
#[path = "variants_script_tests.rs"]
mod variants_script_tests;
