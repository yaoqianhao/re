use super::*;

/// 空场景宿主 + 场景句柄（文本要直接查 `Scene::texts` 验证）。
fn host() -> (ScriptHost, Rc<RefCell<Document>>) {
    let doc = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    (
        ScriptHost::new(doc.clone(), PhysicsFacade::wrap(physics), input),
        doc,
    )
}

fn eval_bool(host: &mut ScriptHost, src: &str) -> bool {
    host.eval(src)
        .unwrap_or_else(|e| panic!("`{src}` 执行失败: {e}"))
        .as_bool()
        .unwrap_or_else(|_| panic!("`{src}` 应返回 bool"))
}

/// 每帧提交的语义：同一 key 反复 `text_add` 只覆盖，节点数恒为 1（不跨帧累积）。
#[test]
fn per_frame_text_add_does_not_accumulate() {
    let (mut host, scene) = host();
    for frame in 0..10 {
        let src = format!(r#"text_add("hud", "帧 {frame}", 24.0, 20.0, 16.0, 1.0, 1.0, 1.0)"#);
        let created = eval_bool(&mut host, &src);
        assert_eq!(created, frame == 0, "只有首帧是新建，之后都是覆盖");
        assert_eq!(
            scene.borrow().texts.len(),
            1,
            "第 {frame} 帧后节点数应仍为 1"
        );
    }
    assert_eq!(scene.borrow().texts[0].content, "帧 9", "内容应是最新一帧");
}

/// `text_set*` 对不存在的 key 返回 false，脚本据此决定要不要补 `text_add`。
#[test]
fn text_set_on_missing_key_reports_false() {
    let (mut host, scene) = host();
    assert!(!eval_bool(&mut host, r#"text_set("nope", "x")"#));
    assert!(!eval_bool(&mut host, r#"text_set_align("nope", "center")"#));
    assert!(
        !eval_bool(&mut host, r#"text_set_align("nope", "middle")"#),
        "未知对齐值也应返回 false"
    );
    assert!(scene.borrow().texts.is_empty(), "失败的写入不应造出节点");
}

/// `text_clear` 清空全部；通道开关只翻 `text_enabled`，两者互不干扰。
#[test]
fn text_clear_and_channel_switch() {
    let (mut host, scene) = host();
    assert!(eval_bool(
        &mut host,
        r#"text_add("a", "甲", 0.0, 0.0, 16.0, 1.0, 1.0, 1.0)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"text_add("b", "乙", 0.0, 20.0, 16.0, 1.0, 1.0, 1.0)"#
    ));
    assert_eq!(scene.borrow().texts.len(), 2);

    let _ = host
        .eval("set_text_enabled(false)")
        .expect("set_text_enabled 应可调用");
    assert!(!scene.borrow().text_enabled, "开关应已关闭");
    assert_eq!(scene.borrow().texts.len(), 2, "关通道不清数据");

    let _ = host.eval("text_clear()").expect("text_clear 应可调用");
    assert!(scene.borrow().texts.is_empty(), "清空后应为 0 条");
    assert!(!scene.borrow().text_enabled, "清空不应顺带打开通道开关");
}

// ---------------- M1 最小 UI 脚本绑定 ----------------

/// 每帧重复提交同一 key：节点数恒为 1，且尺寸单位按最新一次解析。
#[test]
fn per_frame_ui_rect_does_not_accumulate() {
    let (mut host, scene) = host();
    for frame in 0..10 {
        let src = format!(
            r#"ui_rect("hp", "topleft", "24px", "{}w", "50%", "12px", 0.2, 0.6, 0.2, 0.9)"#,
            0
        );
        let created = eval_bool(&mut host, &src);
        assert_eq!(created, frame == 0, "只有首帧是新建，之后都是覆盖");
        assert_eq!(scene.borrow().ui.len(), 1, "第 {frame} 帧后节点数应仍为 1");
    }
    let el = scene.borrow().ui[0].clone();
    assert_eq!(el.kind, r3e_core::ui::UiKind::Rect);
    assert_eq!(el.anchor, r3e_core::ui::Anchor::TopLeft);
    assert_eq!(el.size[0], r3e_core::ui::UiValue::pct(50.0));
    assert_eq!(el.size[1], r3e_core::ui::UiValue::px(12.0));
    assert_eq!(el.color, [0.2, 0.6, 0.2, 0.9]);
}

/// 三类元素 + 关键字型 setter 都能改到场景数据。
#[test]
fn ui_border_and_image_and_setters() {
    let (mut host, scene) = host();
    assert!(eval_bool(
        &mut host,
        r#"ui_border("frame", "bottomcenter", "0px", "-32px", "70%", "140px", 2.0, 1.0, 1.0, 1.0, 0.8)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"ui_image("icon", "topright", "-24px", "24px", "48px", "48px", "assets/ui/icon.png", 1.0, 1.0, 1.0, 1.0)"#
    ));
    {
        let scene = scene.borrow();
        assert_eq!(scene.ui.len(), 2);
        assert_eq!(scene.ui[0].border_width, 2.0);
        assert_eq!(scene.ui[1].image, "assets/ui/icon.png");
        assert_eq!(scene.ui[1].offset[0], r3e_core::ui::UiValue::px(-24.0));
    }

    // 覆盖式重提不会丢掉 layer / visible（样式保留、位置尺寸刷新）
    assert!(eval_bool(&mut host, r#"ui_set_layer("icon", 5)"#));
    assert!(!eval_bool(
        &mut host,
        r#"ui_rect("icon", "bottomright", "0px", "0px", "8px", "8px", 1.0, 0.0, 0.0, 1.0)"#
    ));
    {
        let scene = scene.borrow();
        let icon = scene.ui.iter().find(|e| e.key == "icon").unwrap();
        assert_eq!(icon.layer, 5, "层级属于样式，重提后应保留");
        assert_eq!(icon.anchor, r3e_core::ui::Anchor::BottomRight);
        assert_eq!(icon.kind, r3e_core::ui::UiKind::Rect);
    }

    assert!(eval_bool(&mut host, r#"ui_set_alpha("icon", 0.25)"#));
    assert_eq!(scene.borrow().ui[1].color[3], 0.25);
    assert!(eval_bool(&mut host, r#"ui_set_visible("icon", false)"#));
    assert!(!scene.borrow().ui[1].visible);
    assert!(eval_bool(
        &mut host,
        r#"ui_set_uv("icon", 0.0, 0.0, 0.5, 1.0)"#
    ));
    assert_eq!(scene.borrow().ui[1].uv, [0.0, 0.0, 0.5, 1.0]);
    assert_eq!(host.eval("ui_count()").unwrap().as_int().unwrap(), 2);
}

/// 九宫格边距：像素 / 百分比都收，无参调用等于关闭（清零）。
#[test]
fn ui_set_slice_sets_and_clears_margins() {
    use r3e_core::ui::{UiRect, UiValue};
    let (mut host, scene) = host();
    assert!(eval_bool(
        &mut host,
        r#"ui_image("panel", "center", "0px", "0px", "200px", "100px", "assets/ui/icon.png", 1.0, 1.0, 1.0, 1.0)"#
    ));
    // 默认关闭
    assert_eq!(
        scene.borrow().ui[0].slice_margin,
        [
            UiValue::px(0.0),
            UiValue::px(0.0),
            UiValue::px(0.0),
            UiValue::px(0.0)
        ]
    );

    // 像素：左 / 上 / 右 / 下
    assert!(eval_bool(
        &mut host,
        r#"ui_set_slice("panel", "16px", "8px", "16px", "8px")"#
    ));
    assert_eq!(
        scene.borrow().ui[0].slice_margin,
        [
            UiValue::px(16.0),
            UiValue::px(8.0),
            UiValue::px(16.0),
            UiValue::px(8.0)
        ]
    );

    // 百分比（按元素自身宽 / 高换算）
    assert!(eval_bool(
        &mut host,
        r#"ui_set_slice("panel", "10%", "20%", "10%", "20%")"#
    ));
    let el = scene.borrow().ui[0].clone();
    assert_eq!(el.slice_margin[0], UiValue::pct(10.0));
    assert_eq!(
        el.slice_margins_px(&UiRect {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 100.0
        }),
        [20.0, 20.0, 20.0, 20.0]
    );

    // 无参 = 关闭
    assert!(eval_bool(&mut host, r#"ui_set_slice("panel")"#));
    assert_eq!(
        scene.borrow().ui[0].slice_margin,
        [UiValue::px(0.0); 4],
        "无参调用应清零"
    );

    // 不存在的 key 返回 false
    assert!(!eval_bool(
        &mut host,
        r#"ui_set_slice("nope", "4px", "4px", "4px", "4px")"#
    ));
    assert_eq!(scene.borrow().ui.len(), 1, "失败的写入不应造出元素");
}

/// 九宫格边距是样式字段：每帧重发几何不会把它冲掉。
#[test]
fn ui_slice_margin_survives_per_frame_geometry_resubmit() {
    use r3e_core::ui::UiValue;
    let (mut host, scene) = host();
    assert!(eval_bool(
        &mut host,
        r#"ui_image("panel", "center", "0px", "0px", "200px", "100px", "assets/ui/icon.png", 1.0, 1.0, 1.0, 1.0)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"ui_set_slice("panel", "12px", "12px", "12px", "12px")"#
    ));
    // 下一帧只重发几何（脚本常规写法）
    assert!(!eval_bool(
        &mut host,
        r#"ui_image("panel", "center", "10px", "0px", "300px", "150px", "assets/ui/icon.png", 1.0, 1.0, 1.0, 1.0)"#
    ));
    let el = scene.borrow().ui[0].clone();
    assert_eq!(el.size[0], UiValue::px(300.0), "几何应更新");
    assert_eq!(
        el.slice_margin,
        [UiValue::px(12.0); 4],
        "九宫格边距应沿用旧值"
    );
}

/// 不存在的 key 一律返回 false，且不会凭空造出元素。
#[test]
fn ui_set_on_missing_key_reports_false() {
    let (mut host, scene) = host();
    assert!(!eval_bool(&mut host, r#"ui_set_pos("nope", "1px", "2px")"#));
    assert!(!eval_bool(
        &mut host,
        r#"ui_set_size("nope", "1px", "2px")"#
    ));
    assert!(!eval_bool(&mut host, r#"ui_set_anchor("nope", "center")"#));
    assert!(!eval_bool(&mut host, r#"ui_set_anchor("nope", "middle")"#));
    assert!(!eval_bool(&mut host, r#"ui_set_layer("nope", 1)"#));
    assert!(!eval_bool(&mut host, r#"ui_remove("nope")"#));
    assert!(scene.borrow().ui.is_empty(), "失败的写入不应造出元素");
}

/// 清空与通道开关 / 层次开关互不干扰。
#[test]
fn ui_clear_and_channel_switches() {
    let (mut host, scene) = host();
    assert!(eval_bool(
        &mut host,
        r#"ui_rect("a", "center", "0px", "0px", "10px", "10px", 1.0, 1.0, 1.0, 1.0)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"ui_rect("b", "center", "0px", "0px", "10px", "10px", 1.0, 1.0, 1.0, 1.0)"#
    ));
    assert_eq!(scene.borrow().ui.len(), 2);

    let _ = host.eval("set_ui_enabled(false)").unwrap();
    assert!(!scene.borrow().ui_enabled);
    assert_eq!(scene.borrow().ui.len(), 2, "关通道不清数据");
    assert!(!scene.borrow().ui_above_text, "默认文本在上");

    let _ = host.eval("set_ui_above_text(true)").unwrap();
    assert!(eval_bool(&mut host, "ui_above_text()"));
    assert!(!eval_bool(&mut host, "ui_enabled()"));

    let _ = host.eval("ui_clear()").unwrap();
    assert!(scene.borrow().ui.is_empty());
    assert!(!scene.borrow().ui_enabled, "清空不应顺带打开通道开关");
}

/// 容量上限对脚本路径生效：满载后新建被拒、返回 false、计数不增长，上限值可读。
#[test]
fn ui_capacity_is_enforced_on_script_path() {
    let (mut host, scene) = host();
    assert_eq!(
        host.eval("ui_capacity()").unwrap().as_int().unwrap(),
        r3e_core::ui::MAX_UI_ELEMENTS as i64,
        "脚本可读到 core 定的上限"
    );

    // 用 core 直接铺满，验证的是「脚本这一侧是否还会绕过上限」。
    scene.borrow_mut().write(|s| {
        for i in 0..r3e_core::ui::MAX_UI_ELEMENTS {
            let mut el = r3e_core::ui::UiElement::new(
                format!("fill{i}"),
                r3e_core::ui::UiKind::Rect,
                r3e_core::ui::Anchor::TopLeft,
            );
            el.size = [
                r3e_core::ui::UiValue::px(1.0),
                r3e_core::ui::UiValue::px(1.0),
            ];
            s.ui.push(el);
        }
    });
    assert_eq!(
        host.eval("ui_count()").unwrap().as_int().unwrap(),
        r3e_core::ui::MAX_UI_ELEMENTS as i64
    );

    let before = eval_bool(
        &mut host,
        r#"ui_rect("overflow", "center", "0px", "0px", "8px", "8px", 1.0, 1.0, 1.0, 1.0)"#,
    );
    assert!(!before, "超限必须返回 false，不得静默成功");
    assert_eq!(
        scene.borrow().ui.len(),
        r3e_core::ui::MAX_UI_ELEMENTS,
        "被拒的元素不得写进场景"
    );
    assert!(
        !scene.borrow().ui.iter().any(|e| e.key == "overflow"),
        "被拒的 key 不应存在"
    );
    assert_eq!(
        host.eval("ui_error_count()").unwrap().as_int().unwrap(),
        1,
        "被拒一次应记账一次"
    );
    let msg = host.eval("ui_last_error()").unwrap().into_string().unwrap();
    assert!(msg.contains("上限"), "错误信息应说明是容量上限: {msg}");
    assert!(msg.contains("overflow"), "错误信息应带上被拒的 key: {msg}");

    // 边框 / 图片入口同样受上限约束（三条入口共用唯一写点）。
    for src in [
        r#"ui_border("ob", "center", "0px", "0px", "8px", "8px", 2.0, 1.0, 1.0, 1.0, 1.0)"#,
        r#"ui_image("oi", "center", "0px", "0px", "8px", "8px", "a.png", 1.0, 1.0, 1.0, 1.0)"#,
    ] {
        assert!(
            !eval_bool(&mut host, src),
            "超限入口应一律返回 false: {src}"
        );
    }
    assert_eq!(scene.borrow().ui.len(), r3e_core::ui::MAX_UI_ELEMENTS);
    assert_eq!(
        host.eval("ui_error_count()").unwrap().as_int().unwrap(),
        3,
        "三种入口的被拒都应记账"
    );
}

/// 满载时覆盖已有 key 仍然成功：上限只拦新增，不拦更新。
#[test]
fn ui_capacity_still_allows_update_when_full() {
    let (mut host, scene) = host();
    scene.borrow_mut().write(|s| {
        for i in 0..r3e_core::ui::MAX_UI_ELEMENTS {
            let mut el = r3e_core::ui::UiElement::new(
                format!("fill{i}"),
                r3e_core::ui::UiKind::Rect,
                r3e_core::ui::Anchor::TopLeft,
            );
            el.size = [
                r3e_core::ui::UiValue::px(1.0),
                r3e_core::ui::UiValue::px(1.0),
            ];
            s.ui.push(el);
        }
    });
    assert!(!eval_bool(
        &mut host,
        r#"ui_rect("fill0", "center", "0px", "0px", "9px", "9px", 1.0, 1.0, 1.0, 1.0)"#
    ));
    assert_eq!(
        scene.borrow().ui.len(),
        r3e_core::ui::MAX_UI_ELEMENTS,
        "覆盖不增长"
    );
    assert_eq!(
        scene.borrow().ui[0].size[0],
        r3e_core::ui::UiValue::px(9.0),
        "满载时覆盖仍要改到数据"
    );
    assert_eq!(
        host.eval("ui_error_count()").unwrap().as_int().unwrap(),
        0,
        "覆盖不算错误"
    );
}

/// 空 key 一律拒绝并记账，不得造出无 key 元素。
#[test]
fn ui_empty_key_is_rejected() {
    let (mut host, scene) = host();
    assert!(!eval_bool(
        &mut host,
        r#"ui_rect("", "center", "0px", "0px", "8px", "8px", 1.0, 1.0, 1.0, 1.0)"#
    ));
    assert!(!eval_bool(
        &mut host,
        r#"ui_rect("   ", "center", "0px", "0px", "8px", "8px", 1.0, 1.0, 1.0, 1.0)"#
    ));
    assert!(scene.borrow().ui.is_empty(), "空 key 不应写入");
    assert_eq!(host.eval("ui_error_count()").unwrap().as_int().unwrap(), 2);
    let msg = host.eval("ui_last_error()").unwrap().into_string().unwrap();
    assert!(msg.contains("key"), "错误信息应指明 key 问题: {msg}");
}

/// 同 key 跨类型重设：类型 / 几何走新值，样式（layer / visible / uv）沿用旧值。
#[test]
fn ui_same_key_across_kinds_keeps_style() {
    let (mut host, scene) = host();
    assert!(eval_bool(
        &mut host,
        r#"ui_border("frame", "topleft", "0px", "0px", "10px", "10px", 3.0, 1.0, 1.0, 1.0, 1.0)"#
    ));
    assert!(eval_bool(&mut host, r#"ui_set_layer("frame", 4)"#));
    assert!(eval_bool(&mut host, r#"ui_set_visible("frame", false)"#));
    assert!(eval_bool(
        &mut host,
        r#"ui_set_uv("frame", 0.0, 0.0, 0.25, 0.5)"#
    ));

    // 换成图片元素：不该新增，样式仍在
    assert!(!eval_bool(
        &mut host,
        r#"ui_image("frame", "bottomright", "1px", "2px", "20px", "30px", "b.png", 0.5, 0.5, 0.5, 1.0)"#
    ));
    {
        let s = scene.borrow();
        assert_eq!(s.ui.len(), 1, "同 key 不增长");
        let el = &s.ui[0];
        assert_eq!(el.kind, r3e_core::ui::UiKind::Image);
        assert_eq!(el.image, "b.png");
        assert_eq!(el.anchor, r3e_core::ui::Anchor::BottomRight);
        assert_eq!(el.layer, 4, "层级沿用");
        assert!(!el.visible, "可见性沿用");
        assert_eq!(el.uv, [0.0, 0.0, 0.25, 0.5], "uv 沿用");
        assert_eq!(el.border_width, 0.0, "换成非边框后线宽归零");
    }

    // 换回边框：线宽走新值
    assert!(!eval_bool(
        &mut host,
        r#"ui_border("frame", "center", "0px", "0px", "5px", "5px", 6.0, 1.0, 1.0, 1.0, 1.0)"#
    ));
    {
        let s = scene.borrow();
        assert_eq!(s.ui.len(), 1);
        assert_eq!(s.ui[0].kind, r3e_core::ui::UiKind::Border);
        assert_eq!(s.ui[0].border_width, 6.0, "显式线宽应覆盖");
        assert_eq!(s.ui[0].layer, 4, "样式仍沿用");
    }
    assert_eq!(
        host.eval("ui_error_count()").unwrap().as_int().unwrap(),
        0,
        "覆盖不算错误"
    );
}

/// 非法参数不 panic：坏锚点回退左上并记账，颜色越界由 core 收敛。
#[test]
fn ui_invalid_params_are_sanitized() {
    let (mut host, scene) = host();
    assert!(eval_bool(
        &mut host,
        r#"ui_rect("bad", "nowhere", "0px", "0px", "8px", "8px", 5.0, -2.0, 0.5, 1.0)"#
    ));
    {
        let s = scene.borrow();
        assert_eq!(s.ui.len(), 1, "坏锚点不应阻断写入");
        assert_eq!(s.ui[0].anchor, r3e_core::ui::Anchor::TopLeft, "回退左上");
        assert_eq!(s.ui[0].color, [1.0, 0.0, 0.5, 1.0], "颜色由 core 收敛");
    }
    assert_eq!(
        host.eval("ui_error_count()").unwrap().as_int().unwrap(),
        1,
        "坏锚点应记账"
    );
    let msg = host.eval("ui_last_error()").unwrap().into_string().unwrap();
    assert!(msg.contains("锚点"), "错误信息应指明锚点: {msg}");
}
