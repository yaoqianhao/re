//! 脚本层逐实例形状掩码的行为测试（扩展四十）。
//!
//! 场景与渲染两侧的掩码口径已有单测，这里只验「脚本能不能真的把掩码配上去」：
//! ① `morph_mask` 默认全开、`morph_mask_set` 写回生效值，越界位是**错误**不是裁剪；
//! ② `morph_show` 单形状开关与 `morph_visible` 读回一致；
//! ③ 掩码与归一化联动：关掉组里一个形状后，剩下的不再被平分；
//! ④ 非法入参（负下标、未知物件）一律 -1 / false，不污染场景。

use r3e_physics::PhysicsFacade;
use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::{InputState, ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_physics::Physics;
use r3e_script::ScriptHost;

struct Fixture {
    host: ScriptHost,
}

fn fixture() -> Fixture {
    let scene = Rc::new(RefCell::new(Document::new(Scene::new())));
    scene
        .borrow_mut()
        .write(|s| {
            s.spawn(ObjectDesc {
                name: "face".to_string(),
                ..Default::default()
            })
        })
        .expect("spawn 应成功");
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let host = ScriptHost::new(scene, PhysicsFacade::wrap(physics), input);
    Fixture { host }
}

impl Fixture {
    fn eval(&mut self, src: &str) -> rhai::Dynamic {
        self.host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
    }

    fn run(&mut self, src: &str) {
        let _ = self.eval(src);
    }

    fn int(&mut self, src: &str) -> i64 {
        self.eval(src)
            .try_cast::<i64>()
            .unwrap_or_else(|| panic!("表达式应返回整数: {src}"))
    }

    fn truthy(&mut self, src: &str) -> bool {
        self.eval(src)
            .try_cast::<bool>()
            .unwrap_or_else(|| panic!("表达式应返回 bool: {src}"))
    }

    /// 期望脚本执行**失败**，返回错误文本（越界这类「显式拒绝」的判据）。
    fn err(&mut self, src: &str) -> String {
        match self.host.eval(src) {
            Ok(value) => panic!("应当报错，实际返回 {value:?}；源码: {src}"),
            Err(err) => err,
        }
    }

    fn norm(&mut self, index: usize) -> f32 {
        self.eval(&format!("morph_norm(\"face\", {index})"))
            .try_cast::<f64>()
            .expect("morph_norm 应返回浮点") as f32
    }
}

#[test]
fn script_mask_defaults_to_all_shapes() {
    let mut f = fixture();
    f.run("morph_bind(\"face\", 3)");
    assert_eq!(f.int("morph_mask(\"face\")"), 0b111, "默认全启用");
    assert!(f.truthy("morph_visible(\"face\", 0)"));
    assert!(f.truthy("morph_visible(\"face\", 2)"));
    assert!(
        !f.truthy("morph_visible(\"face\", 3)"),
        "越界下标读不到「启用」"
    );
}

#[test]
fn script_mask_write_returns_effective_value() {
    let mut f = fixture();
    f.run("morph_bind(\"face\", 3)");
    // 位图门面按实例形状数收：写全 3 位回来的就是 3 位
    assert_eq!(f.int("morph_mask_set(\"face\", 0b111)"), 0b111);
    assert_eq!(f.int("morph_mask(\"face\")"), 0b111);
    // 只开形状 1
    assert_eq!(f.int("morph_mask_set(\"face\", 0b010)"), 0b010);
    assert!(f.truthy("morph_visible(\"face\", 1)"));
    assert!(!f.truthy("morph_visible(\"face\", 0)"));
}

/// 扩展四十 / B4 修订：越界位**不许静默裁掉**，必须是带原因的脚本错误，且掩码不动。
///
/// 判据分两半：错误信息里要点名越界的位与形状数（「修对了」），掩码读回仍是旧值
/// （「不是先写一半再报错」）。旧实现在这里返回 0 / 0b111 之类看起来成功的值。
#[test]
fn script_mask_write_rejects_out_of_range_bits() {
    let mut f = fixture();
    f.run("morph_bind(\"face\", 2)");
    f.run("morph_mask_set(\"face\", 0b01)");

    let err = f.err("morph_mask_set(\"face\", 4294967296)");
    assert!(
        err.contains("掩码越界") && err.contains("形状数 2"),
        "错误必须说明越界原因，实际：{err}"
    );
    let err = f.err("morph_mask_set(\"face\", 65535)");
    assert!(
        err.contains("0xffff") || err.contains("65535") || err.contains("0xfffc"),
        "错误必须点名越界位，实际：{err}"
    );
    assert_eq!(f.int("morph_mask(\"face\")"), 0b01, "被拒的写不改变掩码");
}

#[test]
fn script_shape_toggle_feeds_normalized_weights() {
    let mut f = fixture();
    // 两个形状同组各 1.0 → 各 0.5；关掉形状 1 后形状 0 独自 1.0
    f.run(
        r#"
        morph_bind("face", 2);
        morph_set("face", 0, 1.0);
        morph_set("face", 1, 1.0);
        morph_exclusive("face", 0, 0);
        morph_exclusive("face", 1, 0);
        "#,
    );
    assert!((f.norm(0) - 0.5).abs() < 1e-6, "实际 {}", f.norm(0));

    assert!(f.truthy("morph_show(\"face\", 1, false)"));
    assert!(!f.truthy("morph_visible(\"face\", 1)"));
    assert!(
        (f.norm(0) - 1.0).abs() < 1e-6,
        "被掩码挡住后形状 0 不再被平分，实际 {}",
        f.norm(0)
    );
    assert!((f.norm(1) - 0.0).abs() < 1e-6, "掩码外的形状权重读到 0");

    assert!(f.truthy("morph_show(\"face\", 1, true)"));
    assert!((f.norm(0) - 0.5).abs() < 1e-6, "实际 {}", f.norm(0));
}

#[test]
fn script_mask_rejects_bad_arguments_without_touching_scene() {
    let mut f = fixture();
    f.run("morph_bind(\"face\", 2)");
    assert!(
        !f.truthy("morph_show(\"face\", -1, false)"),
        "负下标必须拒绝"
    );
    assert!(
        !f.truthy("morph_show(\"face\", 9, false)"),
        "超出形状数必须拒绝"
    );
    assert!(
        !f.truthy("morph_show(\"nobody\", 0, false)"),
        "未知物件必须拒绝"
    );
    assert_eq!(f.int("morph_mask(\"face\")"), 0b11, "被拒的写不改变掩码");

    assert_eq!(
        f.int("morph_mask_set(\"face\", -1)"),
        -1,
        "负数掩码不许按位截断"
    );
    let err = f.err("morph_mask_set(\"face\", 4294967296)");
    assert!(
        err.contains("掩码越界"),
        "B4 起第 32 位是合法位、但对 2 形状网格属于越界，必须报错而不是裁成 0：{err}"
    );
    assert_eq!(f.int("morph_mask(\"face\")"), 0b11, "报错的写不改变掩码");
    assert_eq!(f.int("morph_mask_set(\"nobody\", 1)"), -1);
    assert_eq!(f.int("morph_mask(\"nobody\")"), -1);
}
