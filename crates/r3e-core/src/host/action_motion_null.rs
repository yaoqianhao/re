//! `ActionMotionHost` 的空实现与闭包适配器（从 `action_motion.rs` 拆出）。

use std::any::Any;

use super::action_motion::*;

/// 空实现：一切诉求都回「没有」，不报错、不 panic（契约 §2.6 / §10）。
#[derive(Debug, Default, Clone, Copy)]
pub struct NullActionMotionHost;

impl NullActionMotionHost {
    /// 构造。
    pub const fn new() -> Self {
        Self
    }
}

impl ActionMotionHost for NullActionMotionHost {
    fn execute(&self, req: ActionMotionReq<'_>) -> ActionMotionRsp {
        match req {
            ActionMotionReq::Step { .. } => ActionMotionRsp::Output(Box::default()),
            ActionMotionReq::State { .. } => ActionMotionRsp::Unit,
            ActionMotionReq::Stats => ActionMotionRsp::Stats(MotionStatsDto::default()),
            ActionMotionReq::WritebackMode => {
                ActionMotionRsp::WritebackMode(WritebackModeDto::default())
            }
            ActionMotionReq::Bind { .. }
            | ActionMotionReq::Unbind { .. }
            | ActionMotionReq::Teleport { .. }
            | ActionMotionReq::RequestAction { .. }
            | ActionMotionReq::CancelAction { .. }
            | ActionMotionReq::PushExternal { .. }
            | ActionMotionReq::SetAttributes { .. }
            | ActionMotionReq::SetRuleOverride { .. }
            | ActionMotionReq::SetChannels { .. }
            | ActionMotionReq::SetViewChannels { .. }
            | ActionMotionReq::Clear => ActionMotionRsp::Bool(false),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// 闭包即适配器：`F: Fn(ActionMotionReq) -> ActionMotionRsp` 直接就是一套后端。
impl<F> ActionMotionHost for F
where
    F: for<'a> Fn(ActionMotionReq<'a>) -> ActionMotionRsp + 'static,
{
    fn execute(&self, req: ActionMotionReq<'_>) -> ActionMotionRsp {
        self(req)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_host_rejects_writes_and_returns_zero_output() {
        let h = NullActionMotionHost::new();
        assert!(!h.bind("hero", "basic"));
        assert!(!h.unbind("hero"));
        assert!(!h.teleport("hero", [1.0, 2.0, 3.0], 45.0));
        let out = h.step("hero", &MotionCommandDto::default());
        assert!(!out.ok);
        assert_eq!(out.feet, [0.0; 3]);
        assert_eq!(out.writeback_mode, WritebackModeDto::Script);
        assert!(h.state("hero").is_none());
        assert!(!h.request_action("hero", "dodge", [1.0, 0.0], 1.0));
        assert!(!h.cancel_action("hero"));
        assert!(!h.push_external("hero", [1.0, 0.0, 0.0]));
        assert!(!h.set_attributes("hero", &CharacterAttributesDto::default()));
        assert!(!h.set_rule_override("hero", None));
        assert!(!h.set_channels("hero", &["default".to_string()]));
        assert!(!h.set_view_channels("hero", None));
        assert_eq!(h.stats(), MotionStatsDto::default());
        assert_eq!(h.writeback_mode(), WritebackModeDto::Script);
        assert!(h.primary_view_channels().is_none());
    }

    #[test]
    fn closure_is_an_action_motion_host() {
        let h = |req: ActionMotionReq<'_>| match req {
            ActionMotionReq::Bind { template, .. } => ActionMotionRsp::Bool(template == "basic"),
            ActionMotionReq::Step { cmd, .. } => {
                let mut out = MotionOutputDto {
                    ok: true,
                    ..MotionOutputDto::default()
                };
                out.feet[1] = cmd.dt;
                ActionMotionRsp::Output(Box::new(out))
            }
            ActionMotionReq::WritebackMode => {
                ActionMotionRsp::WritebackMode(WritebackModeDto::Host)
            }
            _ => ActionMotionRsp::Bool(false),
        };
        assert!(h.bind("hero", "basic"));
        assert!(!h.bind("hero", "missing"));
        let cmd = MotionCommandDto {
            dt: 0.5,
            ..MotionCommandDto::default()
        };
        let out = h.step("hero", &cmd);
        assert!(out.ok);
        assert_eq!(out.feet[1], 0.5);
        assert_eq!(h.writeback_mode(), WritebackModeDto::Host);
    }
}
