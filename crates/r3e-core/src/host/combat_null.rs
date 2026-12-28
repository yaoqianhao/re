//! `CombatHost` 的空实现与闭包适配器（从 `combat.rs` 拆出）。

use std::any::Any;

use super::combat::*;

/// 空实现：一切诉求都回「没有」，不报错、不 panic。
#[derive(Debug, Default, Clone, Copy)]
pub struct NullCombatHost;

impl NullCombatHost {
    /// 构造。
    pub const fn new() -> Self {
        Self
    }
}

impl CombatHost for NullCombatHost {
    fn execute(&self, req: CombatReq<'_>) -> CombatRsp {
        match req {
            CombatReq::Events | CombatReq::ResolveFrame { .. } => CombatRsp::Events(Vec::new()),
            CombatReq::State { .. } | CombatReq::Counters { .. } => CombatRsp::Unit,
            CombatReq::Stats => CombatRsp::Stats(CombatStatsDto::default()),
            CombatReq::DebugBoxes { .. } => CombatRsp::DebugBoxes(Vec::new()),
            CombatReq::Bind { .. }
            | CombatReq::Unbind { .. }
            | CombatReq::SetChannels { .. }
            | CombatReq::SetHurtboxChannels { .. }
            | CombatReq::SetHurtboxEnabled { .. }
            | CombatReq::SetGuard { .. }
            | CombatReq::SetInvulnerable { .. }
            | CombatReq::SetPhase { .. }
            | CombatReq::Activate { .. }
            | CombatReq::Deactivate { .. }
            | CombatReq::ResetHits { .. }
            | CombatReq::ResetCounters { .. }
            | CombatReq::SetResource { .. }
            | CombatReq::AddResource { .. }
            | CombatReq::ResetResource { .. }
            | CombatReq::Clear => CombatRsp::Bool(false),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// 闭包即适配器：`F: Fn(CombatReq) -> CombatRsp` 直接就是一套后端。
impl<F> CombatHost for F
where
    F: for<'a> Fn(CombatReq<'a>) -> CombatRsp + 'static,
{
    fn execute(&self, req: CombatReq<'_>) -> CombatRsp {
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
    fn null_host_returns_empty_and_false() {
        let h = NullCombatHost::new();
        assert!(!h.bind("hero", "greatsword_hero"));
        assert!(!h.unbind("hero"));
        assert!(!h.set_channels("hero", None));
        assert!(!h.set_hurtbox_channels("hero", "body", None));
        assert!(!h.set_hurtbox_enabled("hero", "body", true));
        assert!(!h.set_guard("hero", true));
        assert!(!h.set_invulnerable("hero", true, 1.0));
        assert!(!h.set_phase("hero", Some("p2")));
        assert!(!h.activate("hero", "slash", None));
        assert!(!h.deactivate("hero", "slash"));
        assert!(!h.reset_hits("hero"));
        assert!(!h.reset_counters("hero"));
        assert!(!h.set_resource("hero", "weapon", 10.0));
        assert!(!h.add_resource("hero", "weapon", -1.0));
        assert!(!h.reset_resource("hero", "weapon"));
        assert!(h.resolve_frame(0.016).is_empty());
        assert!(h.events().is_empty());
        assert!(h.state("hero").is_none());
        assert_eq!(h.resource("hero", "weapon"), 0.0);
        assert!(h.counters("hero").is_none());
        assert_eq!(h.stats(), CombatStatsDto::default());
        assert!(h.debug_boxes(None).is_empty());
        assert!(h.debug_boxes(Some("hero")).is_empty());
        assert!(!h.clear());
        h.frame_end(0.016);
        assert!(h.as_any().downcast_ref::<NullCombatHost>().is_some());
    }

    #[test]
    fn closure_is_a_combat_host() {
        let h = |req: CombatReq<'_>| match req {
            CombatReq::Bind { template, .. } => CombatRsp::Bool(template == "basic"),
            CombatReq::SetResource { value, .. } => CombatRsp::Bool(value >= 0.0),
            CombatReq::Stats => CombatRsp::Stats(CombatStatsDto {
                frames: 3,
                hits: 2,
                ..CombatStatsDto::default()
            }),
            CombatReq::State { actor } => CombatRsp::State(Box::new(CombatStateDto {
                actor: actor.to_string(),
                defense: "guarding".to_string(),
                resources: vec![("guard_bar".to_string(), 42.0)],
                ..CombatStateDto::default()
            })),
            _ => CombatRsp::Bool(false),
        };
        assert!(h.bind("hero", "basic"));
        assert!(!h.bind("hero", "missing"));
        assert!(h.set_resource("hero", "weapon", 5.0));
        assert!(!h.set_resource("hero", "weapon", -1.0));
        assert_eq!(h.stats().hits, 2);
        assert_eq!(h.state("hero").unwrap().defense, "guarding");
        assert_eq!(h.resource("hero", "guard_bar"), 42.0);
        assert_eq!(h.resource("hero", "missing"), 0.0);
    }
}
