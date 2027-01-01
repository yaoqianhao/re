//! 粒子实例控制（阶段 3 T2b）。
//!
//! 全部走 [`SceneCommand`] 命令槽：脚本在 `on_update` 里"申请"，宿主帧首统一
//! 执行——与场景切换同一套「意图信封」模式，脚本永远不在仿真中途直接改世界。
//!
//! 序号口径：粒子实例按创建顺序 0 基编号。CLI `--particle-effect` 启动注入的
//! 实例占 0..n，脚本 spawn 的新实例排在其后。跨场景重建后序号由宿主重排。

use super::*;

/// 注册「粒子实例控制」域的脚本函数。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // spawn：effect 路径按进程工作目录解析（与 CLI --particle-effect 同口径，
    // 效果资产可以从自己的目录引用同目录贴图）。node 绑定场景节点名；
    // backend 空串 = 引擎缺省。返回 true 表示命令已登记（执行结果看宿主日志）。
    let c = ctx.clone();
    engine.register_fn(
        "spawn_particle_effect",
        move |effect: &str, node: &str, backend: &str| -> bool {
            match non_empty_path(effect) {
                Some(effect) => queue_scene_cmd(
                    &c,
                    SceneCommand::particle_spawn(
                        effect,
                        non_empty_path(node),
                        non_empty_path(backend),
                    ),
                ),
                None => false,
            }
        },
    );

    // 简化重载：不绑节点、用引擎缺省 backend。
    let c = ctx.clone();
    engine.register_fn("spawn_particle_effect", move |effect: &str| -> bool {
        match non_empty_path(effect) {
            Some(effect) => queue_scene_cmd(&c, SceneCommand::particle_spawn(effect, None, None)),
            None => false,
        }
    });

    let c = ctx.clone();
    engine.register_fn("stop_particle", move |index: i64| -> bool {
        if index < 0 {
            return false;
        }
        queue_scene_cmd(&c, SceneCommand::particle_stop(index as u32))
    });

    let c = ctx.clone();
    engine.register_fn("destroy_particle", move |index: i64| -> bool {
        if index < 0 {
            return false;
        }
        queue_scene_cmd(&c, SceneCommand::particle_destroy(index as u32))
    });

    // SYS-09 外部参数：整体强度实时改写（FX-21 蓄力进度的驱动手段）。
    let c = ctx.clone();
    engine.register_fn(
        "set_particle_intensity",
        move |index: i64, value: f64| -> bool {
            if index < 0 || !value.is_finite() || value < 0.0 {
                return false;
            }
            queue_scene_cmd(
                &c,
                SceneCommand::particle_set_intensity(index as u32, value as f32),
            )
        },
    );

    // FX-21B runtime 通道：溶解阈值实时改写（"雾被驱散"演出）。
    // 两参数版保留 RON 里的 dissolve_edge；三参数版连过渡带一起改。
    let c = ctx.clone();
    engine.register_fn(
        "set_particle_dissolve",
        move |index: i64, amount: f64| -> bool {
            if index < 0 || !amount.is_finite() || !(0.0..=1.0).contains(&amount) {
                return false;
            }
            queue_scene_cmd(
                &c,
                SceneCommand::particle_set_dissolve(index as u32, amount as f32, None),
            )
        },
    );
    let c = ctx.clone();
    engine.register_fn(
        "set_particle_dissolve_with_edge",
        move |index: i64, amount: f64, edge: f64| -> bool {
            if index < 0
                || !amount.is_finite()
                || !(0.0..=1.0).contains(&amount)
                || !edge.is_finite()
                || edge < 0.0
            {
                return false;
            }
            queue_scene_cmd(
                &c,
                SceneCommand::particle_set_dissolve(index as u32, amount as f32, Some(edge as f32)),
            )
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "set_particle_paused",
        move |index: i64, paused: bool| -> bool {
            if index < 0 {
                return false;
            }
            queue_scene_cmd(&c, SceneCommand::particle_set_paused(index as u32, paused))
        },
    );

    // 逐帧观察：暂停/恢复全局仿真，之后每调一次 `step_frame` 推进一帧。
    let c = ctx.clone();
    engine.register_fn("pause_simulation", move || -> bool {
        queue_scene_cmd(&c, SceneCommand::simulation_set_paused(true))
    });
    let c = ctx.clone();
    engine.register_fn("resume_simulation", move || -> bool {
        queue_scene_cmd(&c, SceneCommand::simulation_set_paused(false))
    });
    let c = ctx.clone();
    engine.register_fn("step_frame", move || -> bool {
        queue_scene_cmd(&c, SceneCommand::StepFrame)
    });

    // 暂停菜单：冻结场景世界（物理 / 动画 / 行为图 / 相机输入 / 粒子），脚本仍继续逐帧运行。
    let c = ctx.clone();
    engine.register_fn("set_world_paused", move |paused: bool| -> bool {
        queue_scene_cmd(&c, SceneCommand::world_set_paused(paused))
    });
}
