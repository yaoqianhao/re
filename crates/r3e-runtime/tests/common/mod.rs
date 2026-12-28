//! 集成测试共用夹具：给测试 hero 挂一根 `ik_hand_r` 骨骼，让 `greatsword_hero`
//! 模板里的刀刃盒（attach bone）落在 +Z 前方 z∈[0.15, 2.05]、y≈1.1，正好与 1m 处的木桩 hurtbox 重叠。

use r3e_core::{ObjectDesc, Scene};

pub trait AttachTestBlade {
    fn attach_test_blade(&mut self, hero: &str);
}

impl AttachTestBlade for Scene {
    fn attach_test_blade(&mut self, hero: &str) {
        self.spawn(ObjectDesc {
            name: format!("{hero}/root/ik_hand_r"),
            parent: Some(hero.to_string()),
            position: Some([0.0, 1.1, 0.0]),
            rotation: Some([0.0, -90.0, 0.0]),
            ..ObjectDesc::default()
        })
        .expect("spawn blade bone");
    }
}
