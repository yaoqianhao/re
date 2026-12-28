#![allow(dead_code)]

use glam::Vec3;
use r3e_combat::*;

pub fn spec(json: &str) -> CombatSpec {
    CombatSpec::from_json(json).unwrap_or_else(|e| panic!("spec should be valid: {e}\n{json}"))
}

pub fn parse(json: &str) -> Result<CombatSpec, CombatError> {
    CombatSpec::from_json(json)
}

/// 攻击者位于原点朝 +Z（0°），命中点在 z=1.0、y=1.0。
pub fn hero(x: f32, z: f32, facing: f32) -> ActorSnapshot {
    ActorSnapshot::new("hero", Vec3::new(x, 0.0, z), facing)
}

/// 目标默认位于 z=1.0，朝 -Z（180°）。
pub fn dummy(z: f32) -> ActorSnapshot {
    ActorSnapshot::new("dummy", Vec3::new(0.0, 0.0, z), 180.0)
}

pub fn hero_and_dummy(hero_x: f32, hero_z: f32, dummy_z: f32) -> Vec<ActorSnapshot> {
    vec![hero(hero_x, hero_z, 0.0), dummy(dummy_z)]
}

pub fn hits(events: &[CombatEvent]) -> Vec<&HitEvent> {
    events
        .iter()
        .filter_map(|e| match e {
            CombatEvent::Hit(h) => Some(h),
            _ => None,
        })
        .collect()
}

pub fn blocks(events: &[CombatEvent]) -> Vec<&BlockEvent> {
    events
        .iter()
        .filter_map(|e| match e {
            CombatEvent::Block(b) => Some(b),
            _ => None,
        })
        .collect()
}

pub fn resources(events: &[CombatEvent]) -> Vec<&ResourceEvent> {
    events
        .iter()
        .filter_map(|e| match e {
            CombatEvent::Resource(r) => Some(r),
            _ => None,
        })
        .collect()
}

pub fn notices(events: &[CombatEvent]) -> Vec<&CombatNotice> {
    events
        .iter()
        .filter_map(|e| match e {
            CombatEvent::Notice(n) => Some(n),
            _ => None,
        })
        .collect()
}

/// 基础攻击模板：球体积命中前方 1m；目标默认 body 球在原点（被命中中心 1m 高）。
pub const ATTACK_JSON: &str = r#"{
  "schema_version": 1,
  "id": "attacker",
  "response": { "hitstun": 0.3, "hitstop": 0.05, "knockback_speed": 2.0 },
  "hitboxes": [
    {
      "id": "atk",
      "shape": { "kind": "sphere", "radius": 0.5 },
      "offset": [0.0, 1.0, 0.8],
      "base_damage": 10.0,
      "damage_type": "slash",
      "tags": ["blade"]
    }
  ],
  "hurtboxes": []
}"#;

pub const TARGET_JSON: &str = r#"{
  "schema_version": 1,
  "id": "target",
  "response": { "hitstun": 0.3, "blockstun": 0.2, "hitstop": 0.05, "block_hitstop": 0.04, "chip_ratio": 0.1 },
  "hurtboxes": [
    {
      "id": "body",
      "shape": { "kind": "sphere", "radius": 0.5 },
      "offset": [0.0, 1.0, 0.0],
      "hitzones": { "slash": 1.0 },
      "tags": ["body"]
    }
  ]
}"#;

pub fn bind_two(world: &mut CombatWorld, attacker_json: &str, target_json: &str) {
    world
        .bind_spec("hero", spec(attacker_json))
        .expect("bind hero");
    world
        .bind_spec("dummy", spec(target_json))
        .expect("bind dummy");
}
