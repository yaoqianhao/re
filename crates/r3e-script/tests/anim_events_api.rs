//! 动画事件队列与脚部 IK 的脚本面行为测试（M2-F05 判据⑤⑥）。
//!
//! `cmd_spec` 只能证明「命令登记了」，`cmd_spec_contract` 只能证明「源码里有
//! `register_fn`」；这里用 `ScriptHost::eval` 真跑 Rhai，覆盖两件事：
//!
//! ① 事件队列：`update_animations` 推一帧后，脚本读到的快照字段对、单实例过滤对、
//!    未知实例给空数组而不是报错、`payload` 缺省给空串、并且**读不消费**（连读两次
//!    条数不变）、`anim_event_overflow` 在没溢出时是 0。
//! ② 脚部 IK：`anim_ik_set_chain` 写入后可读回（含数值字段）、重复声明同一腿是原位
//!    替换而不是追加、`anim_ik_stats` 十个字段齐全、未知实例写返回 `false`、
//!    `anim_ik_clear` 清空后链为空。
//!
//! 两条都锚在「逐帧求值产物」这个性质上：事件队列与 IK 计数都不进落盘、不进
//! `state_hash`（由 `r3e-doc/tests/anim_event_hash.rs` 从哈希侧兜住）。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use r3e_core::anim::AnimInstance;
use r3e_core::anim_event::AnimEventDecl;
use r3e_core::{AnimClip, InputState, ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_script::ScriptHost;
use rhai::Dynamic;

const INST: &str = "demo/walk";

struct Fixture {
    scene: Rc<RefCell<Document>>,
    host: ScriptHost,
}

/// 一个 2 秒片段 + 一条第 6 帧（0.2 s）的 `sfx.step` 事件，实例名 `demo/walk`。
fn fixture() -> Fixture {
    let mut scene = Scene::new();
    for name in ["hip", "knee", "foot"] {
        scene
            .spawn(ObjectDesc {
                name: name.to_string(),
                ..Default::default()
            })
            .unwrap();
    }

    let walk = AnimClip {
        name: "walk".to_string(),
        duration: 2.0,
        tracks: Vec::new(),
    };
    let mut inst = AnimInstance::new(INST, Arc::new(walk));
    inst.events = vec![AnimEventDecl {
        clip: None,
        frame: 6,
        name: "sfx.step".to_string(),
        payload: None,
        mode: None,
    }];
    scene.add_anim_instance(inst);

    let scene = Rc::new(RefCell::new(Document::new(scene)));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let host = ScriptHost::new(scene.clone(), PhysicsFacade::wrap(physics), input);
    Fixture { scene, host }
}

impl Fixture {
    /// 推进一帧动画：与宿主逐帧调用的入口同一个（事件在这里入队）。
    fn step(&mut self, dt: f32) {
        self.scene
            .borrow_mut()
            .write(|scene| scene.update_animations(dt));
    }

    fn eval(&mut self, src: &str) -> Dynamic {
        self.host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
    }

    fn int_of(&mut self, src: &str) -> i64 {
        self.eval(src)
            .as_int()
            .unwrap_or_else(|_| panic!("`{src}` 应返回整数"))
    }

    fn float_of(&mut self, src: &str) -> f64 {
        self.eval(src)
            .as_float()
            .unwrap_or_else(|_| panic!("`{src}` 应返回浮点数"))
    }

    fn string_of(&mut self, src: &str) -> String {
        self.eval(src)
            .into_string()
            .unwrap_or_else(|_| panic!("`{src}` 应返回字符串"))
    }

    fn bool_of(&mut self, src: &str) -> bool {
        self.eval(src)
            .as_bool()
            .unwrap_or_else(|_| panic!("`{src}` 应返回 bool"))
    }
}

/// 判据⑤：脚本读事件快照与溢出计数（读不消费、未知实例不报错）。
#[test]
fn script_reads_event_snapshot_and_overflow() {
    let mut fx = fixture();
    assert_eq!(fx.int_of("anim_events().len()"), 0, "还没跑帧时队列应为空");

    fx.step(0.25); // 0 → 0.25 s 跨过第 6 帧窗口起点 0.2 s

    assert_eq!(fx.int_of("anim_events().len()"), 1, "第 6 帧事件应入队");
    assert_eq!(fx.int_of("anim_events()[0].frame"), 6, "帧号应原样回给脚本");
    assert_eq!(
        fx.string_of("anim_events()[0].name"),
        "sfx.step",
        "事件名应按声明回给脚本"
    );
    assert_eq!(
        fx.string_of("anim_events()[0].instance"),
        INST,
        "事件应带上所属实例名，供脚本按实体派发"
    );
    assert_eq!(
        fx.string_of("anim_events()[0].payload"),
        "",
        "`payload` 缺省应给空串，脚本判空即可"
    );

    // 单实例过滤：命中给一条，未知实例给空数组（不是报错）。
    assert_eq!(
        fx.int_of(&format!(r#"anim_events("{INST}").len()"#)),
        1,
        "按实例过滤应命中本实例的事件"
    );
    assert_eq!(
        fx.int_of(r#"anim_events("ghost/run").len()"#),
        0,
        "未知实例应给空数组"
    );

    // 读不消费：再读一次仍是同一条，队列清空只由下一帧 `update_animations` 负责。
    assert_eq!(
        fx.int_of("anim_events().len()"),
        1,
        "脚本读事件是只读快照，不应消费队列"
    );
    assert_eq!(
        fx.int_of("anim_event_overflow()"),
        0,
        "一条事件远没超过帧容量，溢出计数应为 0"
    );

    // 下一帧不重复触发同一条事件（时间窗只跨过一次）。
    fx.step(0.25);
    assert_eq!(
        fx.int_of("anim_events().len()"),
        0,
        "同一条事件在一次连续推进里最多触发一次"
    );
}

/// 判据⑥：脚本设/清 IK 链并读回（写只改声明，未知实例给 `false`）。
#[test]
fn script_sets_and_clears_ik_chain() {
    let mut fx = fixture();
    assert_eq!(
        fx.int_of(&format!(r#"anim_ik_chains("{INST}").len()"#)),
        0,
        "未声明时链为空，但实例存在"
    );

    assert!(
        fx.bool_of(&format!(
            r#"anim_ik_set_chain("{INST}", "root/hip", "root/knee", "root/foot", 0.05, 0.8)"#
        )),
        "实例存在时写声明应返回 true"
    );
    assert_eq!(
        fx.int_of(&format!(r#"anim_ik_chains("{INST}").len()"#)),
        1,
        "应读回一条链"
    );
    assert_eq!(
        fx.string_of(&format!(r#"anim_ik_chains("{INST}")[0].foot"#)),
        "root/foot",
        "链的关节路径应原样回读"
    );
    let weight = fx.float_of(&format!(r#"anim_ik_chains("{INST}")[0].weight"#));
    assert!((weight - 0.8).abs() < 1e-6, "权重应原样回读，实得 {weight}");
    let offset = fx.float_of(&format!(r#"anim_ik_chains("{INST}")[0].ground_offset"#));
    assert!(
        (offset - 0.05).abs() < 1e-6,
        "地面偏移应原样回读，实得 {offset}"
    );

    // 同一条腿重复声明是原位替换，不追加。
    assert!(
        fx.bool_of(&format!(
            r#"anim_ik_set_chain("{INST}", "root/hip", "root/knee", "root/foot", 0.1, 0.6)"#
        )),
        "重复声明应成功"
    );
    assert_eq!(
        fx.int_of(&format!(r#"anim_ik_chains("{INST}").len()"#)),
        1,
        "髋 / 膝 / 脚三路径相同的链应原位替换，而不是越堆越多"
    );
    let weight = fx.float_of(&format!(r#"anim_ik_chains("{INST}")[0].weight"#));
    assert!((weight - 0.6).abs() < 1e-6, "原位替换应生效，实得 {weight}");

    // 计数十个字段齐全（没跑过解算，全是 0 / 零值）。
    assert_eq!(
        fx.int_of(&format!(r#"anim_ik_stats("{INST}").frames"#)),
        0,
        "没跑过 `apply_foot_ik` 时应为 0"
    );
    for field in [
        "solved",
        "clamped",
        "skipped_no_terrain",
        "skipped_nonuniform_scale",
        "skipped_missing_node",
        "skipped_degenerate",
        "rejected_nonfinite",
    ] {
        assert_eq!(
            fx.int_of(&format!(r#"anim_ik_stats("{INST}").{field}"#)),
            0,
            "`{field}` 应为 0"
        );
    }
    assert_eq!(
        fx.float_of(&format!(r#"anim_ik_stats("{INST}").last_reach"#)),
        0.0,
        "`last_reach` 应为 0"
    );

    // 未知实例：写返回 false，读给空数组。
    assert!(
        !fx.bool_of(r#"anim_ik_set_chain("ghost/run", "a", "b", "c", 0.0, 1.0)"#),
        "实例不存在时写声明应返回 false，脚本据此先建实例"
    );
    assert_eq!(
        fx.int_of(r#"anim_ik_chains("ghost/run").len()"#),
        0,
        "未知实例读链应给空数组"
    );

    // 清空：声明回到「未声明」，计数保留（清空前后都能读）。
    assert!(
        fx.bool_of(&format!(r#"anim_ik_clear("{INST}")"#)),
        "清空应返回 true"
    );
    assert_eq!(
        fx.int_of(&format!(r#"anim_ik_chains("{INST}").len()"#)),
        0,
        "清空后链应为空"
    );
    assert!(
        !fx.bool_of(r#"anim_ik_clear("ghost/run")"#),
        "未知实例清空应返回 false"
    );
}

/// IK 总开关：默认开；可写关 / 开并读回；关闭期间重新声明链不偷偷打开；未知实例读 false / 写 false。
#[test]
fn script_toggles_ik_switch_and_reads_back() {
    let mut fx = fixture();
    assert!(
        fx.bool_of(&format!(r#"anim_ik_enabled("{INST}")"#)),
        "未关闭前默认开启（开关缺省 true）"
    );
    assert!(
        fx.bool_of(&format!(r#"anim_ik_set_enabled("{INST}", false)"#)),
        "写开关应返回 true"
    );
    assert!(
        !fx.bool_of(&format!(r#"anim_ik_enabled("{INST}")"#)),
        "关掉后读回应为 false"
    );
    // 关闭期间重新声明腿链：声明可写入，开关仍保持关闭（需显式打开）
    assert!(fx.bool_of(&format!(
        r#"anim_ik_set_chain("{INST}", "root/hip", "root/knee", "root/foot", 0.0, 1.0)"#
    )));
    assert!(
        !fx.bool_of(&format!(r#"anim_ik_enabled("{INST}")"#)),
        "关闭态下声明链不应偷偷打开开关"
    );
    assert!(
        fx.int_of(&format!(r#"anim_ik_chains("{INST}").len()"#)) == 1,
        "链声明本身应写入成功"
    );
    assert!(fx.bool_of(&format!(r#"anim_ik_set_enabled("{INST}", true)"#)));
    assert!(
        fx.bool_of(&format!(r#"anim_ik_enabled("{INST}")"#)),
        "重新打开后读回 true"
    );
    assert!(
        !fx.bool_of(r#"anim_ik_enabled("ghost/run")"#),
        "未知实例读开关给 false"
    );
    assert!(
        !fx.bool_of(r#"anim_ik_set_enabled("ghost/run", true)"#),
        "未知实例写开关给 false"
    );
}
