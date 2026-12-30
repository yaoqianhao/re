//! 换装系统：槽位 + 覆盖区域 + 挂点 + 材质参数。
//!
//! 与 UE 的对应关系：`GarmentDef` ≈ 一件 `USkeletalMesh` 服装资产 +
//! `DataAsset` 里的配置；`BodyRegion` 隐藏 ≈ `Master Pose Component` +
//! 按区域隐藏 body section（比整体替换 body 更省内存，也支持"半开外套"）。

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum GarmentSlot {
    #[serde(alias = "hair")]
    Hair,
    #[serde(alias = "head")]
    Head,
    #[default]
    #[serde(alias = "torso")]
    Torso,
    #[serde(alias = "outerwear")]
    Outerwear,
    #[serde(alias = "hands")]
    Hands,
    #[serde(alias = "legs")]
    Legs,
    #[serde(alias = "feet")]
    Feet,
    #[serde(alias = "back")]
    Back,
    #[serde(alias = "accessory")]
    Accessory,
}

impl GarmentSlot {
    /// 数字越大越靠外层，用于确定「哪层遮住哪层」。
    pub fn layer(self) -> u8 {
        match self {
            GarmentSlot::Hair => 10,
            GarmentSlot::Head => 10,
            GarmentSlot::Torso => 20,
            GarmentSlot::Outerwear => 30,
            GarmentSlot::Hands => 25,
            GarmentSlot::Legs => 20,
            GarmentSlot::Feet => 20,
            GarmentSlot::Back => 30,
            GarmentSlot::Accessory => 40,
        }
    }

    /// 契约里的稳定键名（不随 `Debug`/序列化格式漂移）。
    pub fn key(self) -> &'static str {
        match self {
            GarmentSlot::Hair => "hair",
            GarmentSlot::Head => "head",
            GarmentSlot::Torso => "torso",
            GarmentSlot::Outerwear => "outerwear",
            GarmentSlot::Hands => "hands",
            GarmentSlot::Legs => "legs",
            GarmentSlot::Feet => "feet",
            GarmentSlot::Back => "back",
            GarmentSlot::Accessory => "accessory",
        }
    }

    pub fn all() -> [GarmentSlot; 9] {
        [
            GarmentSlot::Hair,
            GarmentSlot::Head,
            GarmentSlot::Torso,
            GarmentSlot::Outerwear,
            GarmentSlot::Hands,
            GarmentSlot::Legs,
            GarmentSlot::Feet,
            GarmentSlot::Back,
            GarmentSlot::Accessory,
        ]
    }
}

/// 身体网格分区。用于「穿长袖上衣遮住躯干 + 上臂」这类局部隐藏。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BodyRegion {
    #[serde(alias = "head")]
    Head,
    #[serde(alias = "face")]
    Face,
    #[serde(alias = "torso")]
    Torso,
    #[serde(alias = "upper_arms", alias = "upperarms")]
    UpperArms,
    #[serde(alias = "lower_arms", alias = "lowerarms")]
    LowerArms,
    #[serde(alias = "hands")]
    Hands,
    #[serde(alias = "pelvis")]
    Pelvis,
    #[serde(alias = "thighs")]
    Thighs,
    #[serde(alias = "calves")]
    Calves,
    #[serde(alias = "feet")]
    Feet,
}

impl BodyRegion {
    pub fn all() -> [BodyRegion; 10] {
        [
            BodyRegion::Head,
            BodyRegion::Face,
            BodyRegion::Torso,
            BodyRegion::UpperArms,
            BodyRegion::LowerArms,
            BodyRegion::Hands,
            BodyRegion::Pelvis,
            BodyRegion::Thighs,
            BodyRegion::Calves,
            BodyRegion::Feet,
        ]
    }
}

/// 与序列化友好的变换表示（避免给 nh-core::Transform 强塞 serde）。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct BoneOffset {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl Default for BoneOffset {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }
    }
}

impl BoneOffset {
    pub fn to_transform(self) -> nh_core::Transform {
        nh_core::Transform {
            translation: glam::Vec3::from_array(self.translation),
            rotation: glam::Quat::from_array(self.rotation).normalize(),
            scale: glam::Vec3::from_array(self.scale),
        }
    }
}

/// 挂在 socket 上的附加网格（武器、背包、饰品）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SocketAttachment {
    pub socket: String,
    pub mesh: String,
    #[serde(default)]
    pub offset: BoneOffset,
}

/// 一件服装/装备定义。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GarmentDef {
    pub id: String,
    pub name: String,
    pub slot: GarmentSlot,
    /// 网格资源键（glTF / UE 资产路径）。
    pub mesh: String,
    /// 覆盖的身体区域 → 这些区域内的 body section 会被隐藏。
    #[serde(default)]
    pub covered_regions: Vec<BodyRegion>,
    /// 挂点附件（武器等）。
    #[serde(default)]
    pub attachments: Vec<SocketAttachment>,
    /// 服装网格自身需要被驱动的 morph（跟随体型/表情，例如衣物随乳量/腹肌变化）。
    #[serde(default)]
    pub morph_follow: Vec<String>,
    #[serde(default)]
    pub material_params: BTreeMap<String, f32>,
    #[serde(default)]
    pub priority: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WardrobeError {
    UnknownGarment(String),
    SlotTaken { slot: GarmentSlot, by: String },
    EmptyId,
}

impl std::fmt::Display for WardrobeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WardrobeError::UnknownGarment(id) => write!(f, "unknown garment: {id}"),
            WardrobeError::SlotTaken { slot, by } => {
                write!(f, "slot {slot:?} already occupied by {by}")
            }
            WardrobeError::EmptyId => write!(f, "garment id must not be empty"),
        }
    }
}

impl std::error::Error for WardrobeError {}

/// 一次换装的结果，交给渲染层/序列化层执行。
#[derive(Clone, Debug, Default)]
pub struct EquipPlan {
    pub slot: GarmentSlot,
    pub equipped: String,
    pub replaced: Option<String>,
    /// 需要隐藏的身体区域（合并后的最终集合）。
    pub hidden_regions: Vec<BodyRegion>,
    pub attachments: Vec<SocketAttachment>,
    /// 需要跟随驱动的 morph 名。
    pub morph_follow: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Wardrobe {
    garments: Vec<GarmentDef>,
    equipped: BTreeMap<GarmentSlot, String>,
}

impl Wardrobe {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, def: GarmentDef) -> Result<(), WardrobeError> {
        if def.id.trim().is_empty() {
            return Err(WardrobeError::EmptyId);
        }
        if let Some(existing) = self.garments.iter_mut().find(|g| g.id == def.id) {
            *existing = def;
        } else {
            self.garments.push(def);
        }
        Ok(())
    }

    pub fn garments(&self) -> &[GarmentDef] {
        &self.garments
    }

    pub fn get(&self, id: &str) -> Option<&GarmentDef> {
        self.garments.iter().find(|g| g.id == id)
    }

    pub fn equipped_ids(&self) -> Vec<&str> {
        self.equipped.values().map(|s| s.as_str()).collect()
    }

    pub fn equipped_in(&self, slot: GarmentSlot) -> Option<&GarmentDef> {
        self.equipped
            .get(&slot)
            .and_then(|id| self.garments.iter().find(|g| &g.id == id))
    }

    /// 换装：同槽位自动替换，返回最终生效的隐藏区域等计划。
    pub fn equip(&mut self, id: &str) -> Result<EquipPlan, WardrobeError> {
        let def = self
            .get(id)
            .cloned()
            .ok_or_else(|| WardrobeError::UnknownGarment(id.to_string()))?;
        let replaced = self.equipped.insert(def.slot, def.id.clone());
        let plan = EquipPlan {
            slot: def.slot,
            equipped: def.id.clone(),
            replaced,
            hidden_regions: self.hidden_regions().into_iter().collect(),
            attachments: self.resolve_attachments(),
            morph_follow: self.morph_follow(),
        };
        Ok(plan)
    }

    pub fn unequip(&mut self, slot: GarmentSlot) -> Option<String> {
        self.equipped.remove(&slot)
    }

    pub fn clear(&mut self) {
        self.equipped.clear();
    }

    /// 当前所有被覆盖的身体区域。
    pub fn hidden_regions(&self) -> BTreeSet<BodyRegion> {
        let mut set = BTreeSet::new();
        for id in self.equipped.values() {
            if let Some(g) = self.garments.iter().find(|g| &g.id == id) {
                set.extend(g.covered_regions.iter().copied());
            }
        }
        set
    }

    /// 判断某身体区域是否应隐藏（渲染时按 section 的 region 查一次即可）。
    pub fn is_region_hidden(&self, region: BodyRegion) -> bool {
        self.hidden_regions().contains(&region)
    }

    /// 汇总当前所有挂点附件。
    ///
    /// 排序必须是**全序**，否则同一配方在 HashMap 迭代顺序不同的平台上会产出不同的
    /// 附件序列，逐字节一致就没了。这里的三级键：
    /// `slot.layer()` 降序（外层先画、后覆内层）→ 装扮 id 升序 → 挂点名升序
    /// → 网格键升序。任一键都无法区分时两者本就在语义上可交换，顺序稳定。
    pub fn resolve_attachments(&self) -> Vec<SocketAttachment> {
        let mut out: Vec<(u8, &str, &SocketAttachment)> = Vec::new();
        for (slot, id) in &self.equipped {
            if let Some(g) = self.garments.iter().find(|g| &g.id == id) {
                for a in &g.attachments {
                    out.push((slot.layer(), g.id.as_str(), a));
                }
            }
        }
        out.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.cmp(b.1))
                .then_with(|| a.2.socket.cmp(&b.2.socket))
                .then_with(|| a.2.mesh.cmp(&b.2.mesh))
        });
        out.into_iter().map(|(_, _, a)| a.clone()).collect()
    }

    /// 需要跟随驱动的 morph 名（衣服跟着体型变形）。
    pub fn morph_follow(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for id in self.equipped.values() {
            if let Some(g) = self.garments.iter().find(|g| &g.id == id) {
                set.extend(g.morph_follow.iter().cloned());
            }
        }
        set.into_iter().collect()
    }

    /// 序列化为完整换装记录（契约 / 参数快照共用）。
    ///
    /// 旧实现只输出 `{槽位: id}` 的扁平表，把覆盖区域、挂点、morph 跟随、材质参数
    /// 全部丢掉了——下游拿这份 JSON 既复核不了隐藏区，也还原不出挂点附件，
    /// 这正是扩展方案记录的第 3 号缺陷。现在输出全字段，且所有集合按稳定键排序：
    ///
    /// ```json
    /// { "slots": {...}, "equipped": [...], "hidden_regions": [...],
    ///   "attachments": [...], "morph_follow": [...], "garment_count": N }
    /// ```
    pub fn to_json(&self) -> String {
        let mut equipped: Vec<serde_json::Value> = Vec::new();
        let mut slots = serde_json::Map::new();
        for (slot, id) in &self.equipped {
            slots.insert(
                format!("{slot:?}").to_ascii_lowercase(),
                serde_json::Value::String(id.clone()),
            );
            if let Some(g) = self.garments.iter().find(|g| &g.id == id) {
                equipped.push(serde_json::json!({
                    "slot": format!("{slot:?}").to_ascii_lowercase(),
                    "id": g.id,
                    "name": g.name,
                    "layer": slot.layer(),
                    "priority": g.priority,
                    "mesh": g.mesh,
                    "covered_regions": g
                        .covered_regions
                        .iter()
                        .map(|r| format!("{r:?}").to_ascii_lowercase())
                        .collect::<Vec<_>>(),
                    "attachments": g
                        .attachments
                        .iter()
                        .map(|a| serde_json::json!({
                            "socket": a.socket,
                            "mesh": a.mesh,
                            "offset": {
                                "translation": a.offset.translation,
                                "rotation": a.offset.rotation,
                                "scale": a.offset.scale,
                            },
                        }))
                        .collect::<Vec<_>>(),
                    "morph_follow": g.morph_follow,
                    "material_params": g.material_params,
                }));
            }
        }

        let attachments: Vec<serde_json::Value> = self
            .resolve_attachments()
            .into_iter()
            .map(|a| {
                serde_json::json!({
                    "socket": a.socket,
                    "mesh": a.mesh,
                    "offset": {
                        "translation": a.offset.translation,
                        "rotation": a.offset.rotation,
                        "scale": a.offset.scale,
                    },
                })
            })
            .collect();

        let doc = serde_json::json!({
            "garment_count": equipped.len(),
            "slots": slots,
            "equipped": equipped,
            "hidden_regions": self
                .hidden_regions()
                .iter()
                .map(|r| format!("{r:?}").to_ascii_lowercase())
                .collect::<Vec<_>>(),
            "attachments": attachments,
            "morph_follow": self.morph_follow(),
        });
        serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shirt() -> GarmentDef {
        GarmentDef {
            id: "shirt_01".into(),
            name: "衬衫".into(),
            slot: GarmentSlot::Torso,
            mesh: "SM_Shirt01".into(),
            covered_regions: vec![BodyRegion::Torso, BodyRegion::UpperArms],
            ..Default::default()
        }
    }

    fn jacket() -> GarmentDef {
        GarmentDef {
            id: "jacket_01".into(),
            name: "外套".into(),
            slot: GarmentSlot::Outerwear,
            mesh: "SM_Jacket01".into(),
            covered_regions: vec![
                BodyRegion::Torso,
                BodyRegion::UpperArms,
                BodyRegion::LowerArms,
            ],
            attachments: vec![SocketAttachment {
                socket: "backpack".into(),
                mesh: "SM_Bag".into(),
                offset: BoneOffset::default(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn equipping_same_slot_replaces() {
        let mut w = Wardrobe::new();
        w.register(shirt()).unwrap();
        let mut other = shirt();
        other.id = "shirt_02".into();
        w.register(other).unwrap();
        w.equip("shirt_01").unwrap();
        let plan = w.equip("shirt_02").unwrap();
        assert_eq!(plan.replaced.as_deref(), Some("shirt_01"));
        assert_eq!(w.equipped_ids().len(), 1);
    }

    #[test]
    fn regions_merge_across_slots() {
        let mut w = Wardrobe::new();
        w.register(shirt()).unwrap();
        w.register(jacket()).unwrap();
        w.equip("shirt_01").unwrap();
        let plan = w.equip("jacket_01").unwrap();
        assert!(plan.hidden_regions.contains(&BodyRegion::LowerArms));
        assert_eq!(plan.attachments.len(), 1);
    }

    #[test]
    fn unknown_garment_errors() {
        let mut w = Wardrobe::new();
        assert!(matches!(
            w.equip("nope"),
            Err(WardrobeError::UnknownGarment(_))
        ));
    }

    /// 缺陷 2 回归：附件顺序必须是「层降序 + id 升序」的全序，与注册/装备顺序无关。
    #[test]
    fn attachments_order_is_total_and_layer_descending() {
        let mut w = Wardrobe::new();
        // 故意逆序注册 + 逆序装备，验证结果不随插入顺序变化
        w.register(jacket()).unwrap();
        let mut inner = shirt();
        inner.id = "inner_tee".into();
        inner.slot = GarmentSlot::Torso;
        inner.attachments = vec![SocketAttachment {
            socket: "holster".into(),
            mesh: "SM_Holster".into(),
            offset: BoneOffset::default(),
        }];
        w.register(inner).unwrap();
        w.equip("jacket_01").unwrap();
        w.equip("inner_tee").unwrap();
        let a = w.resolve_attachments();

        let mut w2 = Wardrobe::new();
        let mut inner2 = shirt();
        inner2.id = "inner_tee".into();
        inner2.attachments = vec![SocketAttachment {
            socket: "holster".into(),
            mesh: "SM_Holster".into(),
            offset: BoneOffset::default(),
        }];
        w2.register(inner2).unwrap();
        w2.register(jacket()).unwrap();
        w2.equip("inner_tee").unwrap();
        w2.equip("jacket_01").unwrap();
        let b = w2.resolve_attachments();
        assert_eq!(a.len(), 2);
        assert_eq!(
            a.iter().map(|x| x.mesh.clone()).collect::<Vec<_>>(),
            b.iter().map(|x| x.mesh.clone()).collect::<Vec<_>>()
        );
        // outerwear(layer 30) 的背包排在 torso(layer 20) 的枪套之前
        assert_eq!(a[0].mesh, "SM_Bag");
        assert_eq!(a[1].mesh, "SM_Holster");
    }

    /// 缺陷 3 回归：to_json 必须带全字段，不能只剩「槽位 → id」。
    #[test]
    fn to_json_keeps_all_garment_fields() {
        let mut w = Wardrobe::new();
        let mut shirt = shirt();
        shirt.priority = 7;
        shirt.morph_follow = vec!["bust_size".into(), "waist_width".into()];
        shirt.material_params.insert("roughness".into(), 0.35);
        w.register(shirt).unwrap();
        w.register(jacket()).unwrap();
        w.equip("shirt_01").unwrap();
        w.equip("jacket_01").unwrap();

        let v: serde_json::Value = serde_json::from_str(&w.to_json()).unwrap();
        assert_eq!(v["garment_count"], 2);
        assert_eq!(v["slots"]["torso"], "shirt_01");
        assert_eq!(v["slots"]["outerwear"], "jacket_01");
        let torso = v["equipped"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["slot"] == "torso")
            .unwrap();
        assert_eq!(torso["priority"], 7);
        assert_eq!(torso["covered_regions"][0], "torso");
        assert_eq!(torso["morph_follow"][0], "bust_size");
        let rough = torso["material_params"]["roughness"]
            .as_f64()
            .expect("roughness 应为数值");
        assert!((rough - 0.35).abs() < 1e-6, "roughness={rough}");
        // 挂点与隐藏区也必须在
        assert_eq!(v["attachments"].as_array().unwrap().len(), 1);
        assert_eq!(v["attachments"][0]["socket"], "backpack");
        let hidden: Vec<&str> = v["hidden_regions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        assert!(hidden.contains(&"lowerarms"));
        // 同一状态两次序列化逐字节一致
        assert_eq!(w.to_json(), w.to_json());
    }
}
