use super::*;
use r3e_core::{Scene, StackEntry};

fn host() -> ScriptHost {
    let doc = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    ScriptHost::new(doc, PhysicsFacade::wrap(physics), input)
}

fn eval_bool(host: &mut ScriptHost, src: &str) -> bool {
    host.eval(src)
        .unwrap_or_else(|e| panic!("脚本 `{src}` 执行失败: {e}"))
        .as_bool()
        .unwrap_or_else(|_| panic!("脚本 `{src}` 应返回 bool"))
}

fn stack_with_two(host: &ScriptHost) {
    let handle = host.scene_stack_handle();
    let mut stack = handle.borrow_mut();
    stack.push(StackEntry::capture("menu", "menu.json", &Scene::new()));
    stack.push(StackEntry::capture("lv1", "lv1.json", &Scene::new()));
}

#[test]
fn script_queues_switch_command() {
    let mut h = host();
    assert!(eval_bool(&mut h, r#"scene_switch("levels/lv2.json")"#));
    assert!(h.scene_command_pending());
    match h.take_scene_command() {
        Some(SceneCommand::Switch { path }) => assert_eq!(path, "levels/lv2.json"),
        other => panic!("应排入 Switch 命令，实际: {other:?}"),
    }
    assert!(!h.scene_command_pending(), "取走后槽必须清空");
    assert!(h.take_scene_command().is_none(), "命令是一次性意图");
}

#[test]
fn path_is_trimmed_and_blank_rejected() {
    let mut h = host();
    assert!(eval_bool(
        &mut h,
        r#"scene_load_archive("  slots/a.json  ")"#
    ));
    match h.take_scene_command() {
        Some(SceneCommand::LoadArchive { path }) => assert_eq!(path, "slots/a.json"),
        other => panic!("应排入 LoadArchive 命令，实际: {other:?}"),
    }
    // 空路径在脚本边界上就说不，不留给宿主去猜
    assert!(!eval_bool(&mut h, r#"scene_switch("   ")"#));
    assert!(!eval_bool(&mut h, r#"scene_load_archive("")"#));
    assert!(!h.scene_command_pending(), "被拒绝的调用不该占槽");
}

// ---------------- 粒子命令槽（阶段 3 T2b） ----------------

#[test]
fn particle_commands_queue_cleanly() {
    let mut h = host();
    assert!(eval_bool(
        &mut h,
        r#"spawn_particle_effect("fx/charge.ron", "energy_anchor", "wgpu")"#
    ));
    match h.take_scene_command() {
        Some(SceneCommand::ParticleSpawn {
            effect,
            node,
            backend,
        }) => {
            assert_eq!(effect, "fx/charge.ron");
            assert_eq!(node.as_deref(), Some("energy_anchor"));
            assert_eq!(backend.as_deref(), Some("wgpu"));
        }
        other => panic!("应排入 ParticleSpawn，实际: {other:?}"),
    }

    // 简化重载：不绑节点、缺省 backend。
    assert!(eval_bool(&mut h, r#"spawn_particle_effect("fx/loop.ron")"#));
    match h.take_scene_command() {
        Some(SceneCommand::ParticleSpawn {
            effect,
            node,
            backend,
        }) => {
            assert_eq!(effect, "fx/loop.ron");
            assert!(node.is_none());
            assert!(backend.is_none());
        }
        other => panic!("重载应生成缺省 ParticleSpawn，实际: {other:?}"),
    }

    assert!(eval_bool(&mut h, "stop_particle(0)"));
    assert!(matches!(
        h.take_scene_command(),
        Some(SceneCommand::ParticleStop { index: 0 })
    ));
    assert!(eval_bool(&mut h, "destroy_particle(1)"));
    assert!(matches!(
        h.take_scene_command(),
        Some(SceneCommand::ParticleDestroy { index: 1 })
    ));
}

#[test]
fn particle_intensity_and_pause_queue_cleanly() {
    let mut h = host();
    assert!(eval_bool(&mut h, "set_particle_intensity(0, 1.5)"));
    match h.take_scene_command() {
        Some(SceneCommand::ParticleSetIntensity { index, value }) => {
            assert_eq!(index, 0);
            assert!((value - 1.5).abs() < 1e-6);
        }
        other => panic!("应排入 ParticleSetIntensity，实际: {other:?}"),
    }
    // 非法值在脚本边界就说不：负值、非有限数都不占槽。
    assert!(!eval_bool(&mut h, "set_particle_intensity(0, -0.5)"));
    assert!(!eval_bool(&mut h, "set_particle_intensity(-1, 1.0)"));
    assert!(!h.scene_command_pending());

    assert!(eval_bool(&mut h, "set_particle_paused(2, true)"));
    assert!(matches!(
        h.take_scene_command(),
        Some(SceneCommand::ParticleSetPaused {
            index: 2,
            paused: true
        })
    ));
}

#[test]
fn particle_dissolve_queue_cleanly() {
    let mut h = host();
    assert!(eval_bool(&mut h, "set_particle_dissolve(1, 0.4)"));
    match h.take_scene_command() {
        Some(SceneCommand::ParticleSetDissolve {
            index,
            amount,
            edge,
        }) => {
            assert_eq!(index, 1);
            assert!((amount - 0.4).abs() < 1e-6);
            assert!(edge.is_none());
        }
        other => panic!("应排入 ParticleSetDissolve，实际: {other:?}"),
    }

    assert!(eval_bool(
        &mut h,
        "set_particle_dissolve_with_edge(2, 0.7, 0.05)"
    ));
    match h.take_scene_command() {
        Some(SceneCommand::ParticleSetDissolve {
            index,
            amount,
            edge: Some(edge),
        }) => {
            assert_eq!(index, 2);
            assert!((amount - 0.7).abs() < 1e-6);
            assert!((edge - 0.05).abs() < 1e-6);
        }
        other => panic!("应排入带 edge 的 ParticleSetDissolve，实际: {other:?}"),
    }

    // 非法值在脚本边界拒绝、不占命令槽。
    for expr in [
        "set_particle_dissolve(-1, 0.5)",
        "set_particle_dissolve(0, 1.2)",
        "set_particle_dissolve_with_edge(0, 0.5, -0.1)",
    ] {
        assert!(!eval_bool(&mut h, expr), "{expr} 应失败");
        assert!(!h.scene_command_pending());
    }
}

#[test]
fn mdex_material_channel_queue_cleanly() {
    let mut h = host();
    // 全参数版：一次排入四维度。
    assert!(eval_bool(
        &mut h,
        "set_material_channel(\"glow\", 0, 0.5, 2.0, 1, 0.25)"
    ));
    match h.take_scene_command() {
        Some(SceneCommand::MaterialSetChannel {
            material,
            slot,
            amp,
            speed,
            wave,
            phase,
            trigger_now,
        }) => {
            assert_eq!(material, "glow");
            assert_eq!(slot, 0);
            assert!((amp.unwrap() - 0.5).abs() < 1e-6);
            assert!((speed.unwrap() - 2.0).abs() < 1e-6);
            assert_eq!(wave, Some(1));
            assert!((phase.unwrap() - 0.25).abs() < 1e-6);
            assert!(!trigger_now, "常规 set 不该重置触发时刻");
        }
        other => panic!("应排入 MaterialSetChannel，实际: {other:?}"),
    }

    // envelope 触发：波形固定 5、相位 0。
    assert!(eval_bool(&mut h, "pulse_material(\"glow\", 0, 2.0, 4.0)"));
    match h.take_scene_command() {
        Some(SceneCommand::MaterialSetChannel {
            wave,
            phase,
            amp,
            trigger_now,
            ..
        }) => {
            assert_eq!(wave, Some(5));
            assert_eq!(phase, Some(0.0));
            assert_eq!(amp, Some(2.0));
            assert!(trigger_now, "pulse_material 必须打触发标志");
        }
        other => panic!("应排入 envelope MaterialSetChannel，实际: {other:?}"),
    }

    // 重置命令。
    assert!(eval_bool(&mut h, "reset_material_channels(\"glow\")"));
    assert!(matches!(
        h.take_scene_command(),
        Some(SceneCommand::MaterialResetChannels { .. })
    ));

    // 非法值在脚本边界拒绝、不占命令槽。
    for expr in [
        "set_material_channel(\"\", 0, 0.5, 2.0, 1, 0.0)",
        "set_material_channel(\"glow\", 12, 0.5, 2.0, 1, 0.0)",
        "set_material_channel(\"glow\", 0, 0.5, 2.0, 6, 0.0)",
        "pulse_material(\"glow\", 0, 2.0, -1.0)",
    ] {
        assert!(!eval_bool(&mut h, expr), "{expr} 应失败");
        assert!(!h.scene_command_pending());
    }
}

#[test]
fn simulation_pause_and_step_frame_queue_cleanly() {
    let mut h = host();
    // 循环播放与逐帧观察的脚本侧组合：
    //   pause_simulation -> step_frame × n -> resume_simulation
    assert!(eval_bool(&mut h, "pause_simulation()"));
    assert!(matches!(
        h.take_scene_command(),
        Some(SceneCommand::SimulationSetPaused { paused: true })
    ));
    assert!(eval_bool(&mut h, "step_frame()"));
    assert!(matches!(
        h.take_scene_command(),
        Some(SceneCommand::StepFrame)
    ));
    assert!(eval_bool(&mut h, "step_frame()"));
    assert!(matches!(
        h.take_scene_command(),
        Some(SceneCommand::StepFrame)
    ));
    assert!(eval_bool(&mut h, "resume_simulation()"));
    assert!(matches!(
        h.take_scene_command(),
        Some(SceneCommand::SimulationSetPaused { paused: false })
    ));
    assert!(!h.scene_command_pending(), "槽必须清空");
}

#[test]
fn single_slot_rejects_second_command_without_overwrite() {
    let mut h = host();
    assert!(eval_bool(&mut h, "scene_back()"));
    assert!(
        !eval_bool(&mut h, r#"scene_switch("lv2.json")"#),
        "槽已满时应拒绝，而不是覆盖上一条"
    );
    assert_eq!(h.take_scene_command(), Some(SceneCommand::Back));
}

#[test]
fn save_archive_blank_path_means_host_default() {
    let mut h = host();
    assert!(eval_bool(&mut h, r#"scene_save_archive("")"#));
    assert_eq!(
        h.take_scene_command(),
        Some(SceneCommand::SaveArchive { path: None })
    );
    assert!(eval_bool(
        &mut h,
        r#"scene_save_archive("  slots/1.json ")"#
    ));
    assert_eq!(
        h.take_scene_command(),
        Some(SceneCommand::SaveArchive {
            path: Some("slots/1.json".to_string())
        })
    );
}

#[test]
fn stack_readers_follow_shared_handle() {
    let mut h = host();
    assert_eq!(h.eval("scene_stack_depth()").unwrap().as_int(), Ok(0));
    assert_eq!(h.eval("scene_stack_index()").unwrap().as_int(), Ok(-1));
    assert_eq!(
        h.eval("scene_stack_current()")
            .unwrap()
            .into_string()
            .unwrap(),
        ""
    );

    stack_with_two(&h);
    assert_eq!(h.eval("scene_stack_depth()").unwrap().as_int(), Ok(2));
    assert_eq!(h.eval("scene_stack_index()").unwrap().as_int(), Ok(1));
    assert_eq!(
        h.eval("scene_stack_current()")
            .unwrap()
            .into_string()
            .unwrap(),
        "lv1"
    );
    let names = h.eval("scene_stack_names()").unwrap();
    let arr = names.into_array().expect("应返回数组");
    let names: Vec<String> = arr
        .into_iter()
        .map(|d| d.into_string().expect("层名应为字符串"))
        .collect();
    assert_eq!(names, vec!["menu".to_string(), "lv1".to_string()]);
}

#[test]
fn queued_command_survives_scene_rebuild() {
    let mut h = host();
    assert!(eval_bool(&mut h, r#"scene_switch("lv2.json")"#));
    let json = h
        .doc_handle()
        .borrow()
        .to_json_pretty()
        .expect("场景应可序列化");
    h.rebuild_scene(&json).expect("空场景重建应成功");
    // 重建会清脚本作用域，但命令槽在 Rc 里，属于宿主状态，不能被脚本重放抹掉
    assert!(
        matches!(h.take_scene_command(), Some(SceneCommand::Switch { .. })),
        "重建不应吞掉已排队的命令"
    );
}

#[test]
fn host_request_uses_the_same_slot() {
    let h = host();
    assert!(h.request_scene_command(SceneCommand::back()));
    assert!(
        !h.request_scene_command(SceneCommand::back()),
        "满槽时拒绝覆盖"
    );
    assert_eq!(h.take_scene_command(), Some(SceneCommand::Back));
}
