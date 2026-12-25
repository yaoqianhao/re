//! 触屏手势路由：把 winit 的 `Touch` 事件翻译成与鼠标同语义的相机/移动动作。
//!
//! 设计原则：**不引入第二套输入系统**。触屏只产生 [`TouchAction`]，由 `EngineApp`
//! 转成既有的 `apply_look` / `apply_pan` / `apply_zoom`；摇杆轴则直接存在本模块，
//! 由 `apply_camera_input` 与手柄左摇杆同点位叠加——`r3e-core` 的 `InputState`
//! 一个字段都不用加，脚本、RPC、回放都感知不到「触摸」的存在。
//!
//! 坐标口径：调用方必须先把物理像素除以 `scale_factor` 再传进来（逻辑像素），
//! 与 `UiInteraction` / `screen_size()` 同单位。不在这里做换算，是为了让本模块
//! 可以脱离窗口单独单测。
//!
//! 手指归属：每根手指按下时绑定一个角色（摇杆 / 视角 / 按钮），之后只跟随这个角色，
//! 中途另一根手指落到别处不会抢走控制权——双指捏合时一根手指滑到按钮上，
//! 也不会把视角突然带走。

use r3e_core::ui::{Anchor, UiElement, UiKind, UiValue};
use winit::event::TouchPhase;

use super::*;

/// 摇杆半径占短边的比例（虚拟摇杆的可推范围）。
const STICK_RADIUS_RATIO: f32 = 0.11;
/// 摇杆死区：推杆幅度小于该值时归零，避免手指抖动让角色缓慢漂移。
const STICK_DEADZONE: f32 = 0.12;
/// 轻点判定的最大位移（逻辑像素）：超过就算拖动，不再补发点击。
const TAP_SLOP: f32 = 12.0;
/// 捏合缩放灵敏度：间距变化多少像素对应一次「滚轮 1 格」。
const PINCH_ZOOM_SCALE: f32 = 0.02;
/// 左半屏中划分给摇杆的横向比例。
const STICK_ZONE_X: f32 = 0.45;

/// 触屏产生的动作（主循环逐条消费）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TouchAction {
    /// 视角环绕（等价鼠标左键拖）。
    Look { dx: f32, dy: f32 },
    /// 相机平移（等价鼠标右键拖）。
    Pan { dx: f32, dy: f32 },
    /// 相机推拉（等价滚轮；正值拉近）。
    Zoom { delta: f32 },
    /// 虚拟摇杆（等价手柄左摇杆 / WASD）。
    Move { x: f32, y: f32 },
    /// 轻点（等价鼠标左键单击，用于拾取）。
    Tap { x: f32, y: f32 },
    /// 屏幕按钮边沿。id：0 = 跳跃，1 = 暂停。
    Button { id: u8, down: bool },
}

/// 一根手指的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Stick,
    Look,
    Button(u8),
}

#[derive(Debug, Clone, Copy)]
struct Finger {
    role: Role,
    last: (f32, f32),
    start: (f32, f32),
    /// 是否产生过位移（决定松开时算不算轻点）。
    moved: bool,
}

/// 双指状态：两个手指 id + 上一帧的中心与间距。
#[derive(Debug, Clone, Copy)]
struct Pinch {
    ids: [u64; 2],
    center: (f32, f32),
    distance: f32,
}

/// 手势路由器。只持有几何与归属状态，不碰场景与渲染。
#[derive(Debug)]
pub struct TouchRouter {
    screen: (f32, f32),
    fingers: Vec<(u64, Finger)>,
    /// 是否收到过触摸：决定要不要画虚拟控件（桌面纯鼠标时一个像素都不多画）。
    ever_touched: bool,
    stick_origin: (f32, f32),
    stick_knob: (f32, f32),
    pinch: Option<Pinch>,
    /// 当前摇杆轴（x=右，y=前，各 ∈ [-1,1]）。松手即归零；`apply_camera_input` 每帧读。
    move_axis: (f32, f32),
}

impl Default for TouchRouter {
    fn default() -> Self {
        Self {
            screen: (1280.0, 720.0),
            fingers: Vec::new(),
            ever_touched: false,
            stick_origin: (0.0, 0.0),
            stick_knob: (0.0, 0.0),
            pinch: None,
            move_axis: (0.0, 0.0),
        }
    }
}

impl TouchRouter {
    /// 每帧同步逻辑屏幕尺寸（旋转 / 分屏会改）。
    pub fn set_screen(&mut self, width: f32, height: f32) {
        if width > 0.0 && height > 0.0 {
            self.screen = (width, height);
        }
    }

    /// 虚拟摇杆轴（与手柄左摇杆同语义，松手归零）。
    pub fn move_axis(&self) -> (f32, f32) {
        self.move_axis
    }

    /// 失焦 / 系统取消时清空所有触点与摇杆。
    ///
    /// 与 `InputState::reset_held` 同一条「不粘键」约定：按住摇杆切后台，若系统没补发
    /// `Cancelled`，角色会一直走下去——所以失焦必须主动清。
    pub fn reset(&mut self) {
        self.fingers.clear();
        self.pinch = None;
        self.move_axis = (0.0, 0.0);
    }

    /// 按钮布局：跳跃在右下、暂停在右上，半径随短边缩放。
    fn button_layout(&self) -> [(u8, (f32, f32), f32); 2] {
        let (w, h) = self.screen;
        let r = w.min(h) * 0.07;
        [
            (0, (w - r * 1.6, h - r * 1.6), r),
            (1, (w - r * 1.6, r * 1.6), r * 0.8),
        ]
    }

    /// 摇杆中心：左下象限，半径随短边缩放。
    fn stick_center(&self) -> (f32, f32) {
        let (w, h) = self.screen;
        let r = w.min(h) * STICK_RADIUS_RATIO;
        (r * 1.6, h - r * 1.6)
    }

    fn stick_radius(&self) -> f32 {
        self.screen.0.min(self.screen.1) * STICK_RADIUS_RATIO
    }

    fn finger(&self, id: u64) -> Option<&Finger> {
        self.fingers
            .iter()
            .find(|(fid, _)| *fid == id)
            .map(|(_, f)| f)
    }

    fn hit_button(&self, x: f32, y: f32) -> Option<u8> {
        for (id, (cx, cy), r) in self.button_layout() {
            let dx = x - cx;
            let dy = y - cy;
            if dx * dx + dy * dy <= r * r {
                return Some(id);
            }
        }
        None
    }

    /// 处理一条触摸事件，返回本帧要执行的动作（双指时可能同时有平移与缩放）。
    pub fn on_touch(&mut self, id: u64, phase: TouchPhase, x: f32, y: f32) -> Vec<TouchAction> {
        let mut out = Vec::new();
        match phase {
            TouchPhase::Started => {
                self.ever_touched = true;
                let role = if let Some(btn) = self.hit_button(x, y) {
                    out.push(TouchAction::Button {
                        id: btn,
                        down: true,
                    });
                    Role::Button(btn)
                } else if x < self.screen.0 * STICK_ZONE_X
                    && !self.fingers.iter().any(|(_, f)| f.role == Role::Stick)
                {
                    self.stick_origin = (x, y);
                    self.stick_knob = (x, y);
                    Role::Stick
                } else {
                    Role::Look
                };
                self.fingers.push((
                    id,
                    Finger {
                        role,
                        last: (x, y),
                        start: (x, y),
                        moved: false,
                    },
                ));
                self.refresh_pinch();
            }
            TouchPhase::Moved => {
                let Some((_, finger)) = self.fingers.iter_mut().find(|(fid, _)| *fid == id) else {
                    return out;
                };
                let dx = x - finger.last.0;
                let dy = y - finger.last.1;
                finger.last = (x, y);
                if (x - finger.start.0).abs() > TAP_SLOP || (y - finger.start.1).abs() > TAP_SLOP {
                    finger.moved = true;
                }
                match finger.role {
                    Role::Stick => {
                        let r = self.stick_radius().max(1.0);
                        let mut ax = (x - self.stick_origin.0) / r;
                        let mut ay = (y - self.stick_origin.1) / r;
                        // 死区 + 夹取：推杆超出半径时保持满幅，不继续加速。
                        let len = (ax * ax + ay * ay).sqrt();
                        if len < STICK_DEADZONE {
                            ax = 0.0;
                            ay = 0.0;
                        } else if len > 1.0 {
                            ax /= len;
                            ay /= len;
                        }
                        self.stick_knob =
                            (self.stick_origin.0 + ax * r, self.stick_origin.1 + ay * r);
                        // 屏幕坐标 y 向下，移动轴 y 向前为正 → 取反。
                        self.move_axis = (ax, -ay);
                        out.push(TouchAction::Move { x: ax, y: -ay });
                    }
                    Role::Look => {
                        if let Some(pinch) = self.pinch {
                            out.extend(self.update_pinch(pinch));
                        } else if dx != 0.0 || dy != 0.0 {
                            out.push(TouchAction::Look { dx, dy });
                        }
                    }
                    Role::Button(_) => {}
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if let Some(finger) = self.finger(id).copied() {
                    match finger.role {
                        Role::Button(btn) => {
                            out.push(TouchAction::Button {
                                id: btn,
                                down: false,
                            });
                        }
                        Role::Stick => {
                            self.stick_knob = self.stick_origin;
                            self.move_axis = (0.0, 0.0);
                            out.push(TouchAction::Move { x: 0.0, y: 0.0 });
                        }
                        Role::Look => {
                            // 抬起位置就是事件坐标（不一定有 Moved 先行）；位移也算进
                            // 轻点判定，避免「直接落在远处抬起」被当成一次点击。
                            let moved = finger.moved
                                || (x - finger.start.0).abs() > TAP_SLOP
                                || (y - finger.start.1).abs() > TAP_SLOP;
                            if !moved && phase == TouchPhase::Ended {
                                out.push(TouchAction::Tap { x, y });
                            }
                        }
                    }
                }
                self.fingers.retain(|(fid, _)| *fid != id);
                self.refresh_pinch();
            }
        }
        out
    }

    /// 双指成立/解体时重建 pinch 状态（只跟踪「视角」角色的手指，摇杆不参与）。
    fn refresh_pinch(&mut self) {
        let looks: Vec<u64> = self
            .fingers
            .iter()
            .filter(|(_, f)| f.role == Role::Look)
            .map(|(id, _)| *id)
            .collect();
        if looks.len() >= 2 {
            let a = self.finger(looks[0]).map(|f| f.last).unwrap_or((0.0, 0.0));
            let b = self.finger(looks[1]).map(|f| f.last).unwrap_or((0.0, 0.0));
            self.pinch = Some(Pinch {
                ids: [looks[0], looks[1]],
                center: ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5),
                distance: ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt().max(1.0),
            });
        } else {
            self.pinch = None;
        }
    }

    /// 双指移动：中心位移 → 平移，间距变化 → 缩放。
    fn update_pinch(&mut self, previous: Pinch) -> Vec<TouchAction> {
        let mut out = Vec::new();
        let (Some(a), Some(b)) = (
            self.finger(previous.ids[0]).map(|f| f.last),
            self.finger(previous.ids[1]).map(|f| f.last),
        ) else {
            return out;
        };
        let center = ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
        let distance = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt().max(1.0);
        let dx = center.0 - previous.center.0;
        let dy = center.1 - previous.center.1;
        if dx != 0.0 || dy != 0.0 {
            out.push(TouchAction::Pan { dx, dy });
        }
        let delta = (distance - previous.distance) * PINCH_ZOOM_SCALE;
        if delta != 0.0 {
            out.push(TouchAction::Zoom { delta });
        }
        self.pinch = Some(Pinch {
            ids: previous.ids,
            center,
            distance,
        });
        out
    }

    /// 生成虚拟控件的 UI 节点（key 统一 `touch.` 前缀，主循环按前缀整体替换）。
    ///
    /// 没用圆形贴图，先画边框 + 实心摇杆头：P1 要的是「看得见、点得中」，
    /// 美术资源后续替换 `UiKind::Image` 即可，命中逻辑不变。
    pub fn overlay(&self) -> Vec<UiElement> {
        if !self.ever_touched {
            return Vec::new();
        }
        let mut out = Vec::new();
        let (cx, cy) = self.stick_center();
        let r = self.stick_radius();
        out.push(touch_rect(
            "touch.stick.base",
            cx - r,
            cy - r,
            r * 2.0,
            [1.0, 1.0, 1.0, 0.25],
            UiKind::Border,
        ));
        let knob_r = r * 0.45;
        let (kx, ky) = if self.fingers.iter().any(|(_, f)| f.role == Role::Stick) {
            self.stick_knob
        } else {
            (cx, cy)
        };
        out.push(touch_rect(
            "touch.stick.knob",
            kx - knob_r,
            ky - knob_r,
            knob_r * 2.0,
            [1.0, 1.0, 1.0, 0.55],
            UiKind::Rect,
        ));
        for (id, (bx, by), br) in self.button_layout() {
            let key = if id == 0 {
                "touch.btn.jump"
            } else {
                "touch.btn.pause"
            };
            out.push(touch_rect(
                key,
                bx - br,
                by - br,
                br * 2.0,
                [0.4, 0.8, 1.0, 0.45],
                UiKind::Border,
            ));
        }
        out
    }
}

fn touch_rect(key: &str, x: f32, y: f32, size: f32, color: [f32; 4], kind: UiKind) -> UiElement {
    let mut el = UiElement::new(key, kind, Anchor::TopLeft);
    el.offset = [UiValue::px(x), UiValue::px(y)];
    el.size = [UiValue::px(size), UiValue::px(size)];
    el.color = color;
    // 边框粗细默认 0（`<= 0` 不画），不显式给值的话 Border 元素等于透明。
    el.border_width = if kind == UiKind::Border {
        (size * 0.06).max(2.0)
    } else {
        0.0
    };
    el.layer = 900;
    el
}

impl EngineApp {
    /// 触屏事件入口：与鼠标、`UiInteraction`、`screen_size()` 统一用**物理像素**。
    ///
    /// 早先这里把 `Touch::location` 除以了 `scale_factor`，而 `screen_size()` 与鼠标
    /// 坐标都是物理像素——坐标系一混，虚拟摇杆就被画到屏幕外，按钮也点不中。
    /// winit 的 `Touch::location` 本身就是物理像素，直接透传即可。
    pub(crate) fn handle_touch(&mut self, touch: winit::event::Touch) {
        let x = touch.location.x as f32;
        let y = touch.location.y as f32;
        let (w, h) = self.screen_size();
        self.touch.set_screen(w, h);

        let actions = self.touch.on_touch(touch.id, touch.phase, x, y);

        for action in actions {
            match action {
                TouchAction::Look { dx, dy } => self.apply_look(dx, dy),
                TouchAction::Pan { dx, dy } => self.apply_pan(dx, dy),
                TouchAction::Zoom { delta } => self.apply_zoom(delta),
                // 摇杆轴已由 TouchRouter 自己存好（apply_camera_input 每帧读），
                // 这里不再回写 InputState：触屏状态不进 core 的输入快照。
                TouchAction::Move { .. } => {}
                TouchAction::Tap { x, y } => self.handle_touch_tap(x, y),
                TouchAction::Button { id, down } => self.handle_touch_button(id, down),
            }
        }
        self.sync_touch_overlay();
    }

    /// 轻点 = 一次「按下即抬起」的左键：UI 命中与场景拾取都复用既有鼠标路径。
    fn handle_touch_tap(&mut self, x: f32, y: f32) {
        {
            let mut input = self.input.borrow_mut();
            input.mouse_x = x;
            input.mouse_y = y;
        }
        self.cursor_valid = true;
        self.input.borrow_mut().set_mouse_button(MOUSE_LEFT, true);
        self.input.borrow_mut().set_mouse_button(MOUSE_LEFT, false);
    }

    /// 屏幕按钮：0 = 跳跃（注入 Space 的持续按下，脚本 `key_down` 直接可用），1 = 暂停。
    fn handle_touch_button(&mut self, id: u8, down: bool) {
        match id {
            0 => self.input.borrow_mut().keyboard.set(KeyCode::Space, down),
            1 if down => {
                self.paused = !self.paused;
                log::info!(
                    "{}（触屏暂停键）",
                    if self.paused {
                        "已暂停"
                    } else {
                        "继续运行"
                    }
                );
            }
            _ => {}
        }
    }

    /// 把虚拟控件同步进 `scene.ui`（按 `touch.` 前缀整体替换）。
    ///
    /// 带缓存比较：控件没变时不写场景，避免每帧都触发 UI 数据重传。
    pub(crate) fn sync_touch_overlay(&mut self) {
        let elements = self.touch.overlay();
        if elements == self.touch_overlay_cache {
            return;
        }
        self.touch_overlay_cache = elements.clone();
        self.scene.borrow_mut().write(|scene| {
            scene.ui.retain(|el| !el.key.starts_with("touch."));
            scene.ui.extend(elements);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn router() -> TouchRouter {
        let mut r = TouchRouter::default();
        r.set_screen(1000.0, 600.0);
        r
    }

    #[test]
    fn single_finger_on_right_side_looks() {
        let mut r = router();
        assert!(r.on_touch(1, TouchPhase::Started, 800.0, 300.0).is_empty());
        let acts = r.on_touch(1, TouchPhase::Moved, 830.0, 310.0);
        assert_eq!(acts, vec![TouchAction::Look { dx: 30.0, dy: 10.0 }]);
        // 松开前已拖动 → 不补发轻点。
        assert!(r.on_touch(1, TouchPhase::Ended, 830.0, 310.0).is_empty());
    }

    #[test]
    fn stick_moves_and_resets() {
        let mut r = router();
        let (cx, cy) = r.stick_center();
        r.on_touch(1, TouchPhase::Started, cx, cy);
        let acts = r.on_touch(1, TouchPhase::Moved, cx + 40.0, cy);
        match acts.as_slice() {
            [TouchAction::Move { x, y }] => {
                assert!(*x > 0.5, "向右推应产生正 x，收到 {x}");
                assert_eq!(*y, 0.0);
            }
            other => panic!("应为 Move，收到 {other:?}"),
        }
        let acts = r.on_touch(1, TouchPhase::Ended, cx + 40.0, cy);
        assert_eq!(acts, vec![TouchAction::Move { x: 0.0, y: 0.0 }]);
    }

    #[test]
    fn stick_output_is_clamped() {
        let mut r = router();
        let (cx, cy) = r.stick_center();
        r.on_touch(1, TouchPhase::Started, cx, cy);
        let acts = r.on_touch(1, TouchPhase::Moved, cx + 10000.0, cy);
        match acts.as_slice() {
            [TouchAction::Move { x, y }] => {
                assert!((*x - 1.0).abs() < 1e-5, "超出半径应夹到满幅，收到 {x}");
                assert!(y.abs() < 1e-5);
            }
            other => panic!("应为 Move，收到 {other:?}"),
        }
    }

    #[test]
    fn two_fingers_pinch_zooms() {
        let mut r = router();
        r.on_touch(1, TouchPhase::Started, 700.0, 300.0);
        r.on_touch(2, TouchPhase::Started, 800.0, 300.0);
        // 第二根手指张开 → 间距变大 → 拉近。
        let acts = r.on_touch(2, TouchPhase::Moved, 900.0, 300.0);
        assert!(
            acts.iter()
                .any(|a| matches!(a, TouchAction::Zoom { delta } if *delta > 0.0)),
            "捏合应产生 Zoom，收到 {acts:?}"
        );
    }

    #[test]
    fn two_fingers_translate_pans() {
        let mut r = router();
        r.on_touch(1, TouchPhase::Started, 700.0, 300.0);
        r.on_touch(2, TouchPhase::Started, 800.0, 300.0);
        // 两指同向平移：间距不变，只应有 Pan。
        r.on_touch(2, TouchPhase::Moved, 800.0, 300.0); // 先让 pinch 基线稳定
        let acts = r.on_touch(1, TouchPhase::Moved, 740.0, 300.0);
        assert!(
            acts.iter()
                .any(|a| matches!(a, TouchAction::Pan { dx, .. } if *dx > 0.0)),
            "双指同向移动应产生 Pan，收到 {acts:?}"
        );
    }

    #[test]
    fn button_press_and_release() {
        let mut r = router();
        let (_, (bx, by), _) = r.button_layout()[0];
        let acts = r.on_touch(1, TouchPhase::Started, bx, by);
        assert_eq!(acts, vec![TouchAction::Button { id: 0, down: true }]);
        let acts = r.on_touch(1, TouchPhase::Ended, bx, by);
        assert_eq!(acts, vec![TouchAction::Button { id: 0, down: false }]);
    }

    #[test]
    fn tap_without_move_emits_tap() {
        let mut r = router();
        r.on_touch(1, TouchPhase::Started, 800.0, 300.0);
        let acts = r.on_touch(1, TouchPhase::Ended, 801.0, 301.0);
        assert_eq!(acts, vec![TouchAction::Tap { x: 801.0, y: 301.0 }]);
    }

    #[test]
    fn button_finger_does_not_steal_look() {
        let mut r = router();
        r.on_touch(1, TouchPhase::Started, 800.0, 300.0);
        let (_, (bx, by), _) = r.button_layout()[0];
        r.on_touch(2, TouchPhase::Started, bx, by);
        // 按钮手指移动不应产生任何相机动作。
        assert!(r.on_touch(2, TouchPhase::Moved, bx + 5.0, by).is_empty());
        // 视角手指仍然正常转视角：按钮没有抢走控制权，也没有误触发双指捏合。
        let acts = r.on_touch(1, TouchPhase::Moved, 820.0, 300.0);
        assert!(
            acts.iter().any(|a| matches!(a, TouchAction::Look { .. })),
            "按钮手指在场时视角手指仍应能转视角，收到 {acts:?}"
        );
    }

    #[test]
    fn overlay_hidden_until_first_touch() {
        let mut r = router();
        assert!(r.overlay().is_empty(), "纯鼠标时不应画出任何触屏控件");
        r.on_touch(1, TouchPhase::Started, 800.0, 300.0);
        assert!(r.overlay().len() >= 4, "出现后应有摇杆底座/摇杆头/两个按钮");
    }
}
