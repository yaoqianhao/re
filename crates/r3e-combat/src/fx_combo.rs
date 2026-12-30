//! Hit / Hurt 双方元素属性组合特效规划（纯数据，不依赖 runtime/render）。
//!
//! 规则分两层：
//! 1. [`CombatSpec::element_fx`]：每种元素的基础表现档（`hit_profile` 攻击方侧、`hurt_profile` 受击方侧）；
//! 2. [`CombatSpec::fx_reactions`]：`(hit_element, hurt_element, trigger)` 组合规则，可分别覆盖两侧表现档、
//!    乘算 `hit_scale` / `hurt_scale`（`0` = 抵消该侧不产 cue），并追加独立 `reaction_profile` 反应特效。
//!
//! 约定：元素字段省略 / `null` / `"none"` 表示无属性；`"*"` 表示任意（含无属性）。
//! 无属性对无属性且无匹配规则时返回空计划（无特效）；任一有属性时由对应基础档或规则覆盖档出特效。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::schema::{CombatSpec, HitboxDef, HurtboxDef};

fn default_reaction_trigger() -> String {
    "hit".to_string()
}

fn default_one() -> f32 {
    1.0
}

/// 元素基础特效：同一元素在攻击方（hit）与受击方（hurt）各自的表现档。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementFxDef {
    /// 攻击方该元素命中时的默认表现档 id（`fx_profiles` 引用）。
    #[serde(default)]
    pub hit_profile: Option<String>,
    /// 受击方该元素被命中时的默认表现档 id（`fx_profiles` 引用）。
    #[serde(default)]
    pub hurt_profile: Option<String>,
}

/// Hit / Hurt 元素组合反应规则。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FxReactionDef {
    /// 规则名（可选，仅诊断/统计用）。
    #[serde(default)]
    pub id: String,
    /// 命中方元素；省略 / `null` / `"none"` = 无属性；`"*"` = 任意元素。
    #[serde(default)]
    pub hit_element: Option<String>,
    /// 受击方元素；省略 / `null` / `"none"` = 无属性；`"*"` = 任意元素。
    #[serde(default)]
    pub hurt_element: Option<String>,
    /// 触发口径：`hit`（命中与暴击）或 `crit`（仅暴击）；默认 `hit`。
    #[serde(default = "default_reaction_trigger")]
    pub trigger: String,
    /// 反应语义标签（`overcome` / `generate` / `cancel` / ...），原样透传到 cue 供展示/统计。
    #[serde(default)]
    pub relation: String,
    /// 覆盖命中方表现档；省略则回落 `element_fx[hit_element].hit_profile`。
    #[serde(default)]
    pub hit_profile: Option<String>,
    /// 覆盖受击方表现档；省略则回落 `element_fx[hurt_element].hurt_profile`。
    #[serde(default)]
    pub hurt_profile: Option<String>,
    /// 命中方特效缩放倍率；`Some(0.0)` = 抵消该侧基础/覆盖特效；省略 = 1.0。
    #[serde(default)]
    pub hit_scale: Option<f32>,
    /// 受击方特效缩放倍率；`Some(0.0)` = 抵消该侧基础/覆盖特效；省略 = 1.0。
    #[serde(default)]
    pub hurt_scale: Option<f32>,
    /// 追加反应特效表现档（独立 side = `reaction`）。
    #[serde(default)]
    pub reaction_profile: Option<String>,
    /// 反应特效缩放倍率；默认 1.0；`<= 0` 表示不产出反应 cue（抵消）。
    #[serde(default = "default_one")]
    pub reaction_scale: f32,
    /// 匹配优先级：数值大者优先；同优先级按声明顺序先者优先（同触发精确度优先）。
    #[serde(default)]
    pub priority: i32,
}

/// 组合特效所属侧。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FxSide {
    /// 攻击方 / hitbox 侧。
    #[default]
    Hit,
    /// 受击方 / hurtbox 侧。
    Hurt,
    /// 双方组合触发的独立反应特效。
    Reaction,
}

impl FxSide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hit => "hit",
            Self::Hurt => "hurt",
            Self::Reaction => "reaction",
        }
    }
}

/// 单条组合特效规划结果（runtime 据此编译并缩放 `FxProfileDto`，输出独立 cue）。
#[derive(Debug, Clone, PartialEq)]
pub struct ComboFxCue {
    pub side: FxSide,
    pub profile_id: String,
    pub scale: f32,
    pub relation: String,
}

impl CombatSpec {
    /// 模板是否启用元素组合特效管线（配置了任意 `element_fx` 或 `fx_reactions`）。
    pub fn has_combo_fx(&self) -> bool {
        !self.element_fx.is_empty() || !self.fx_reactions.is_empty()
    }

    /// 按 hitbox / hurtbox 与触发口径（`"hit"` / `"crit"`）生成组合特效计划。
    pub fn resolve_combo_fx(
        &self,
        hitbox: &HitboxDef,
        hurtbox: &HurtboxDef,
        trigger: &str,
    ) -> Vec<ComboFxCue> {
        self.resolve_combo_fx_for(hitbox, hurtbox.element.as_deref(), trigger)
    }

    /// 同 [`Self::resolve_combo_fx`]，受击方元素由调用方直接提供（目标模板可能独立于攻击方模板）。
    pub fn resolve_combo_fx_for(
        &self,
        hitbox: &HitboxDef,
        hurt_element: Option<&str>,
        trigger: &str,
    ) -> Vec<ComboFxCue> {
        if !self.has_combo_fx() {
            return Vec::new();
        }
        let hit_el = normalize_element(hitbox.element.as_deref());
        let hurt_el = normalize_element(hurt_element);
        let reaction = self.match_reaction(hit_el, hurt_el, trigger);
        let relation = reaction.map(|r| r.relation.clone()).unwrap_or_default();
        let hit_scale = reaction.and_then(|r| r.hit_scale).unwrap_or(1.0);
        let hurt_scale = reaction.and_then(|r| r.hurt_scale).unwrap_or(1.0);

        let mut cues = Vec::new();
        let hit_profile = reaction.and_then(|r| r.hit_profile.as_deref()).or_else(|| {
            hit_el
                .and_then(|el| self.element_fx.get(el))
                .and_then(|fx| fx.hit_profile.as_deref())
        });
        if let Some(profile_id) = hit_profile {
            if hit_scale > 0.0 {
                cues.push(ComboFxCue {
                    side: FxSide::Hit,
                    profile_id: profile_id.to_string(),
                    scale: hit_scale,
                    relation: relation.clone(),
                });
            }
        }
        let hurt_profile = reaction
            .and_then(|r| r.hurt_profile.as_deref())
            .or_else(|| {
                hurt_el
                    .and_then(|el| self.element_fx.get(el))
                    .and_then(|fx| fx.hurt_profile.as_deref())
            });
        if let Some(profile_id) = hurt_profile {
            if hurt_scale > 0.0 {
                cues.push(ComboFxCue {
                    side: FxSide::Hurt,
                    profile_id: profile_id.to_string(),
                    scale: hurt_scale,
                    relation: relation.clone(),
                });
            }
        }
        if let Some(rule) = reaction {
            if let Some(profile_id) = rule.reaction_profile.as_deref() {
                if rule.reaction_scale > 0.0 {
                    cues.push(ComboFxCue {
                        side: FxSide::Reaction,
                        profile_id: profile_id.to_string(),
                        scale: rule.reaction_scale,
                        relation,
                    });
                }
            }
        }
        cues
    }

    fn match_reaction(
        &self,
        hit_el: Option<&str>,
        hurt_el: Option<&str>,
        trigger: &str,
    ) -> Option<&FxReactionDef> {
        let mut best: Option<&FxReactionDef> = None;
        for rule in &self.fx_reactions {
            if !trigger_matches(&rule.trigger, trigger) {
                continue;
            }
            if !element_matches(rule.hit_element.as_deref(), hit_el) {
                continue;
            }
            if !element_matches(rule.hurt_element.as_deref(), hurt_el) {
                continue;
            }
            let better = match best {
                None => true,
                Some(b) => {
                    (rule.priority, rule.trigger == trigger) > (b.priority, b.trigger == trigger)
                }
            };
            if better {
                best = Some(rule);
            }
        }
        best
    }
}

fn normalize_element(value: Option<&str>) -> Option<&str> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case("none"))
}

fn element_matches(pattern: Option<&str>, actual: Option<&str>) -> bool {
    match pattern.map(str::trim).filter(|text| !text.is_empty()) {
        None => actual.is_none(),
        Some("*") => true,
        Some(p) if p.eq_ignore_ascii_case("none") => actual.is_none(),
        Some(p) => actual.is_some_and(|a| a.eq_ignore_ascii_case(p)),
    }
}

fn trigger_matches(rule_trigger: &str, actual: &str) -> bool {
    match rule_trigger {
        "hit" => actual == "hit" || actual == "crit",
        "crit" => actual == "crit",
        _ => false,
    }
}

/// 空 `element_fx` / `fx_reactions` 的可序列化占位（供 `CombatSpec` 默认值语义参考）。
pub type ElementFxTable = BTreeMap<String, ElementFxDef>;
