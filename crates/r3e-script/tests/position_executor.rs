//! 回归：脚本位置写入必须**经执行层结算**，并写回执行层的返回值（§19 F08）。
//!
//! 缺陷形态（改造前）：`set_pos` / `move_by` 直接改 `Transform.position`。脚本把角色
//! 挪进墙里、挪到地下、挪 20 米，节点就真的落在墙里 / 地下 / 20 米外 —— 执行层的
//! 扫掠结论根本没参与，角色对脚本来说等于没有碰撞。
//!
//! 判据用**替身控制器**来表达：替身把收到的 delta 按 `shrink` 缩小后当成结算结果返回。
//! 于是「节点位置 == 缩小后的结果」只有一种可能 —— 写回的是 `nudge` 的返回值；
//! 若仍直写，节点会停在调用方给的原始落点，用例立刻红。
//!
//! 同时钉住两条不变量：
//! * `Absolute` 送进执行层的是**位移**（目标 − 当前），不是绝对坐标；
//! * `dt` 取脚本时钟（`tick` 给的值），执行层不会被喂固定步长。

use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::host::{
    CharReq, CharRsp, CharacterHost, CharacterStateDto, PhysReq, PhysRsp, PhysicsHost,
    SilentAudioHost,
};
use r3e_core::InputState;
use r3e_doc::Document;
use r3e_script::ScriptHost;

/// 单帧步长：故意不用 1/60，好让「dt 到底取谁」可判。
const DT: f64 = 0.02;

/// 替身控制器收到的一次挪动诉求。
#[derive(Debug, Clone, PartialEq)]
struct Call {
    name: String,
    delta: [f64; 3],
    dt: f64,
}

/// 替身控制器：把 delta 按 `shrink` 缩放后累加成「结算结果」。
///
/// `shrink != 1.0` 就是「被墙裁住 / 被地形接住」的抽象 —— 执行层改过的落点，
/// 脚本侧必须照单接收。
struct FakeChar {
    /// 结算缩放系数（1.0 = 不裁剪）。
    shrink: f64,
    /// 在册的角色名；`None` 表示谁都不在册（等同没有控制器）。
    registered: Option<&'static str>,
    /// 结算后的绝对位置（脚底口径）。
    cursor: RefCell<[f64; 3]>,
    /// 收到的全部诉求，供断言检查 delta / dt 口径。
    calls: RefCell<Vec<Call>>,
}

impl FakeChar {
    fn new(registered: Option<&'static str>, shrink: f64) -> Rc<Self> {
        Rc::new(Self {
            shrink,
            registered,
            cursor: RefCell::new([0.0; 3]),
            calls: RefCell::new(Vec::new()),
        })
    }
}

impl CharacterHost for FakeChar {
    fn execute(&self, req: CharReq<'_>) -> CharRsp {
        match req {
            CharReq::Nudge { name, delta, dt } => {
                if self.registered != Some(name) {
                    // 与 `NullCharacterHost` 同形：不在册 → 没有结论。
                    return CharRsp::State(None);
                }
                self.calls.borrow_mut().push(Call {
                    name: name.to_string(),
                    delta,
                    dt,
                });
                let mut cursor = self.cursor.borrow_mut();
                for (i, d) in delta.iter().enumerate() {
                    cursor[i] += d * self.shrink;
                }
                CharRsp::State(Some(CharacterStateDto {
                    position: *cursor,
                    ..Default::default()
                }))
            }
            CharReq::Backend => CharRsp::Text("fake".to_string()),
            _ => CharRsp::State(None),
        }
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// 物理能力面：本用例不碰物理，一律回「没有这项能力」。
fn no_physics() -> Rc<dyn PhysicsHost> {
    Rc::new(|req: PhysReq<'_>| match req {
        _ => PhysRsp::Unit,
    })
}

/// 装配宿主：`hero` 在原点，加载给定脚本（`on_start` 立即可跑）。
fn spawn(script: &str, character: Rc<dyn CharacterHost>) -> (ScriptHost, Rc<RefCell<Document>>) {
    let scene_src = r#"{"name":"executor","objects":[{"name":"hero","position":[0,0,0]}]}"#;
    let doc = Rc::new(RefCell::new(
        Document::from_json_str(scene_src).expect("最小场景应当解析成功"),
    ));
    let input = Rc::new(RefCell::new(InputState::default()));
    let audio = Rc::new(SilentAudioHost::new("位置执行层用例不接声卡"));
    let mut host = ScriptHost::new_with_capabilities(
        doc.clone(),
        no_physics(),
        input,
        audio,
        character,
    );
    host.load_str(script, "executor.rhai")
        .expect("脚本应当编译通过并跑完 on_start");
    (host, doc)
}

/// 读 `hero` 当前 `Transform.position`。
fn pos(doc: &Rc<RefCell<Document>>) -> [f32; 3] {
    let d = doc.borrow();
    let n = d.find("hero").expect("场景里应当有 hero");
    [
        n.transform.position.x,
        n.transform.position.y,
        n.transform.position.z,
    ]
}

#[test]
fn set_pos_在册角色写回的是执行层结算值而非调用方落点() {
    // 脚本想把角色挪到 x=10，物理侧只放行 10% —— 节点必须停在 1.0。
    let script = r#"
        fn on_update(dt) {
            set_pos("hero", 10.0, 0.0, 0.0);
        }
    "#;
    let fake = FakeChar::new(Some("hero"), 0.1);
    let (mut host, doc) = spawn(script, fake.clone());

    host.tick(DT, DT, 1, 50.0);
    host.tick(DT, DT * 2.0, 2, 50.0);

    let p = pos(&doc);
    // 首帧结算 10×0.1 = 1.0；次帧再想走 9.0，结算 0.9 → 1.9。
    // 直写的话第一帧就停在 10.0，第二帧仍是 10.0。
    assert!(
        (p[0] - 1.9).abs() < 1e-5,
        "两帧后应写回执行层结算值 x=1.9（直写会停在 10.0），实际 {}",
        p[0]
    );
    assert!(host.last_error.is_none(), "脚本报错: {:?}", host.last_error);

    // 送进执行层的是**位移**：初值 0 → 目标 10，delta 必须是 +10。第二帧时节点
    // 已在 1.0，delta 应是 9.0 —— 若这里出现 10.0 之外的第一个值恒定不变，
    // 说明把绝对坐标当位移喂了。
    let calls = fake.calls.borrow();
    assert_eq!(calls.len(), 2, "每帧各一次");
    assert_eq!(calls[0].delta, [10.0, 0.0, 0.0], "首帧位移 = 目标 − 当前");
    assert!(
        (calls[1].delta[0] - 9.0).abs() < 1e-4,
        "次帧位移应基于新的当前位置（=9.0），实际 {}",
        calls[1].delta[0]
    );
    assert_eq!(calls[0].dt, DT, "dt 应取脚本时钟（tick 给的值）");
    assert_eq!(calls[0].name, "hero");
}

#[test]
fn move_by_在册角色累加执行层结算值() {
    // 每帧想走 +1 米，执行层只放 50%（0.5 m/帧），两帧应到 1.0。
    let script = r#"
        fn on_update(dt) {
            move_by("hero", 1.0, 0.0, 0.0);
        }
    "#;
    let fake = FakeChar::new(Some("hero"), 0.5);
    let (mut host, doc) = spawn(script, fake.clone());

    host.tick(DT, DT, 1, 50.0);
    host.tick(DT, DT * 2.0, 2, 50.0);

    let p = pos(&doc);
    assert!(
        (p[0] - 1.0).abs() < 1e-5,
        "两帧各结算 0.5 m，应停在 1.0，实际 {}",
        p[0]
    );
    let calls = fake.calls.borrow();
    for c in calls.iter() {
        assert_eq!(c.delta, [1.0, 0.0, 0.0], "相对语义应原样送 delta");
    }
}

#[test]
fn 不在册节点保留直写语义() {
    // 同类脚本、同类宿主，但控制器不认识这个节点：位置写入必须逐字节保持 M2 行为，
    // 不然「脚本挪道具」会被地形 / 扫掠莫名其妙地挡住。
    let script = r#"
        fn on_update(dt) {
            set_pos("hero", 10.0, 2.0, -3.0);
            move_by("hero", 1.0, 0.0, 0.0);
        }
    "#;
    let fake = FakeChar::new(None, 1.0);
    let (mut host, doc) = spawn(script, fake.clone());

    host.tick(DT, DT, 1, 50.0);

    let p = pos(&doc);
    assert!((p[0] - 11.0).abs() < 1e-5, "绝对写入后叠加相对写入，实际 {}", p[0]);
    assert!((p[1] - 2.0).abs() < 1e-5, "y 直写，实际 {}", p[1]);
    assert!((p[2] + 3.0).abs() < 1e-5, "z 直写，实际 {}", p[2]);
    assert!(
        fake.calls.borrow().is_empty(),
        "不在册的节点不该被送进执行层"
    );
}

#[test]
fn 不存在的节点返回失败且不动场景() {
    let script = r#"
        fn on_update(dt) {
            set_pos("nobody", 10.0, 0.0, 0.0);
        }
    "#;
    let fake = FakeChar::new(Some("hero"), 1.0);
    let (mut host, doc) = spawn(script, fake.clone());

    host.tick(DT, DT, 1, 50.0);

    let p = pos(&doc);
    assert_eq!(p, [0.0, 0.0, 0.0], "hero 不该被写");
    assert!(fake.calls.borrow().is_empty(), "查不到节点就不该问执行层");
}
