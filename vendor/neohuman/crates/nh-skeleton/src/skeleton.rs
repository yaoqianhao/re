use crate::bone::Bone;
use crate::profile::{detect_profile, SkeletonProfile};
use crate::socket::{Socket, VirtualBone};
use glam::Mat4;
use nh_core::{BoneIndex, Result, Transform};
use std::collections::HashMap;

/// UE `FReferenceSkeleton` 等价物。
#[derive(Clone, Debug)]
pub struct Skeleton {
    name: String,
    bones: Vec<Bone>,
    lookup: HashMap<String, BoneIndex>,
    rest_global: Vec<Transform>,
    inv_bind: Vec<Mat4>,
    sockets: Vec<Socket>,
    virtual_bones: Vec<VirtualBone>,
}

impl Skeleton {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            bones: Vec::new(),
            lookup: HashMap::new(),
            rest_global: Vec::new(),
            inv_bind: Vec::new(),
            sockets: Vec::new(),
            virtual_bones: Vec::new(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn len(&self) -> usize {
        self.bones.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    pub fn bones(&self) -> &[Bone] {
        &self.bones
    }

    pub fn bone(&self, index: BoneIndex) -> &Bone {
        &self.bones[index as usize]
    }

    pub fn bone_by_name(&self, name: &str) -> Option<&Bone> {
        self.find(name).map(|i| self.bone(i))
    }

    /// 大小写不敏感查找，容忍 UE / glTF 导出的命名差异。
    pub fn find(&self, name: &str) -> Option<BoneIndex> {
        if let Some(i) = self.lookup.get(name) {
            return Some(*i);
        }
        let lower = name.to_ascii_lowercase();
        self.lookup.get(&lower).copied()
    }

    pub fn root_bones(&self) -> Vec<BoneIndex> {
        self.bones
            .iter()
            .enumerate()
            .filter(|(_, b)| b.parent.is_none())
            .map(|(i, _)| i as BoneIndex)
            .collect()
    }

    /// 追加一根骨骼。父骨骼必须已存在（保证「父先子后」索引顺序）。
    pub fn add_bone(
        &mut self,
        name: impl Into<String>,
        parent: Option<BoneIndex>,
        rest_local: Transform,
    ) -> Result<BoneIndex> {
        let name = name.into();
        if self.lookup.contains_key(&name) || self.lookup.contains_key(&name.to_ascii_lowercase()) {
            return Err(nh_core::Error::Skeleton(format!(
                "duplicate bone name: {name}"
            )));
        }
        if let Some(p) = parent {
            if p as usize >= self.bones.len() {
                return Err(nh_core::Error::Skeleton(format!(
                    "bone {name}: parent index {p} out of range (parents must precede children)"
                )));
            }
        }
        let index = self.bones.len() as BoneIndex;
        let bone = Bone::new(name.clone(), parent, rest_local);
        self.bones.push(bone);
        self.lookup.insert(name.clone(), index);
        self.lookup.insert(name.to_ascii_lowercase(), index);

        let global = match parent {
            Some(p) => self.rest_global[p as usize].composed(&rest_local),
            None => rest_local,
        };
        self.rest_global.push(global);
        self.inv_bind.push(global.inverse().to_mat4());
        Ok(index)
    }

    /// 批量移除骨骼，返回「旧索引 → 新索引」映射（被移除的位置为 `None`）。
    ///
    /// 只在**确定这些骨在本资产上没有对应几何**时调用（`nh-face` 的零覆盖面骨剪除）。
    /// 两条硬约束：
    /// ① 目标骨的任何子孙必须同时在移除集合里，否则删掉父骨会留下一棵挂空的子树 —— 直接报错，
    ///    不静默重挂到祖父（重挂会悄悄改变子骨的静止世界姿态）；
    /// ② 挂在被删骨上的 socket 一并丢弃，引用被删骨的 virtual bone 一并丢弃。
    ///
    /// 删完重算 rest_global / inv_bind / 查找表，父先子后顺序由过滤天然保持。
    pub fn remove_bones(&mut self, targets: &[BoneIndex]) -> Result<Vec<Option<BoneIndex>>> {
        let len = self.bones.len();
        if targets.is_empty() {
            return Ok((0..len as BoneIndex).map(Some).collect());
        }
        let mut drop = vec![false; len];
        for &t in targets {
            if t as usize >= len {
                return Err(nh_core::Error::Skeleton(format!(
                    "remove_bones: 骨骼索引 {t} 越界（共 {len} 根）"
                )));
            }
            drop[t as usize] = true;
        }
        for (i, b) in self.bones.iter().enumerate() {
            if drop[i] {
                continue;
            }
            let mut p = b.parent;
            while let Some(pi) = p {
                if drop[pi as usize] {
                    return Err(nh_core::Error::Skeleton(format!(
                        "remove_bones: 骨 `{}` 的祖先被移除但它自己不在移除集合内",
                        b.name
                    )));
                }
                p = self.bones[pi as usize].parent;
            }
        }

        let mut map: Vec<Option<BoneIndex>> = vec![None; len];
        let mut next = 0u16;
        for (i, slot) in map.iter_mut().enumerate() {
            if !drop[i] {
                *slot = Some(next);
                next += 1;
            }
        }

        let old = std::mem::take(&mut self.bones);
        self.bones = old
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !drop[*i])
            .map(|(_, mut b)| {
                b.parent = b.parent.and_then(|p| map[p as usize]);
                b
            })
            .collect();

        self.sockets
            .retain_mut(|s| match map.get(s.bone as usize).copied().flatten() {
                Some(n) => {
                    s.bone = n;
                    true
                }
                None => false,
            });
        self.virtual_bones.retain_mut(|v| {
            match (
                map.get(v.source as usize).copied().flatten(),
                map.get(v.target as usize).copied().flatten(),
            ) {
                (Some(s), Some(t)) => {
                    v.source = s;
                    v.target = t;
                    true
                }
                _ => false,
            }
        });
        self.rebuild()?;
        Ok(map)
    }

    /// 全量重建缓存（rest_global / inv_bind / 查找表）。
    /// 批量注入骨骼后调用；也用于外部修改 `rest_local` 后刷新。
    pub fn rebuild(&mut self) -> Result<()> {
        self.lookup.clear();
        self.rest_global.clear();
        self.inv_bind.clear();
        for i in 0..self.bones.len() {
            let (parent, rest_local, name) = {
                let b = &self.bones[i];
                (b.parent, b.rest_local, b.name.clone())
            };
            let global = match parent {
                Some(p) if (p as usize) < i => self.rest_global[p as usize].composed(&rest_local),
                Some(p) => {
                    return Err(nh_core::Error::Skeleton(format!(
                        "bone {} ({i}) has parent {p} listed after it; UE requires parent-before-child order",
                        name
                    )))
                }
                None => rest_local,
            };
            self.rest_global.push(global);
            self.inv_bind.push(global.inverse().to_mat4());
            self.lookup.insert(name.clone(), i as BoneIndex);
            self.lookup
                .insert(name.to_ascii_lowercase(), i as BoneIndex);
        }
        Ok(())
    }

    /// 批量替换静止局部姿态并刷新 `rest_global` / `inv_bind` / 查找表缓存。
    ///
    /// A 方案 rest 重建（[`crate::rest_rebuild`]）专用：骨名、父子关系、顺序、数量一概不动，
    /// 只换数值。长度不符或顺序非法时报错，不做静默截断。
    pub fn replace_rest_locals(&mut self, locals: &[Transform]) -> Result<()> {
        if locals.len() != self.bones.len() {
            return Err(nh_core::Error::Skeleton(format!(
                "replace_rest_locals: 数量不一致 ({} vs {})",
                locals.len(),
                self.bones.len()
            )));
        }
        for (b, t) in self.bones.iter_mut().zip(locals.iter()) {
            b.rest_local = *t;
        }
        self.rebuild()
    }

    pub fn rest_global(&self) -> &[Transform] {
        &self.rest_global
    }

    pub fn rest_global_of(&self, index: BoneIndex) -> Transform {
        self.rest_global[index as usize]
    }

    /// 参考姿态下的逆绑定矩阵（UE `RefBasesInvMatrix`）。
    pub fn inverse_bind(&self) -> &[Mat4] {
        &self.inv_bind
    }

    /// 由局部姿态求组件空间（全局）姿态，按索引顺序单趟求解。
    pub fn compute_globals(&self, locals: &[Transform]) -> Vec<Transform> {
        let mut out: Vec<Transform> = Vec::with_capacity(self.bones.len());
        for (i, b) in self.bones.iter().enumerate() {
            let local = locals.get(i).copied().unwrap_or(b.rest_local);
            let g = match b.parent {
                Some(p) => out[p as usize].composed(&local),
                None => local,
            };
            out.push(g);
        }
        out
    }

    /// 由组件空间姿态反求局部姿态（UE `FillLocalSpaceTransforms`）。
    pub fn compute_locals(&self, globals: &[Transform]) -> Vec<Transform> {
        let mut out = Vec::with_capacity(self.bones.len());
        for (i, b) in self.bones.iter().enumerate() {
            let local = match b.parent {
                Some(p) => globals[p as usize].inverse_composed(&globals[i]),
                None => globals[i],
            };
            out.push(local);
        }
        out
    }

    pub fn children_of(&self, index: BoneIndex) -> Vec<BoneIndex> {
        self.bones
            .iter()
            .enumerate()
            .filter(|(_, b)| b.parent == Some(index))
            .map(|(i, _)| i as BoneIndex)
            .collect()
    }

    /// 含自身的子树（深度优先）。
    pub fn subtree(&self, index: BoneIndex) -> Vec<BoneIndex> {
        let mut out = Vec::new();
        let mut stack = vec![index];
        while let Some(i) = stack.pop() {
            out.push(i);
            stack.extend(self.children_of(i));
        }
        out.sort_unstable();
        out
    }

    /// 根 → 该骨骼的链路。
    pub fn chain(&self, index: BoneIndex) -> Vec<BoneIndex> {
        let mut out = vec![index];
        let mut cur = index;
        while let Some(p) = self.bone(cur).parent {
            out.push(p);
            cur = p;
        }
        out.reverse();
        out
    }

    /// 两根骨骼之间的共同祖先（做 retarget / 分层混合时要用）。
    pub fn common_ancestor(&self, a: BoneIndex, b: BoneIndex) -> Option<BoneIndex> {
        let ca = self.chain(a);
        let cb = self.chain(b);
        ca.iter()
            .zip(cb.iter())
            .take_while(|(x, y)| x == y)
            .last()
            .map(|(x, _)| *x)
    }

    pub fn profile(&self) -> SkeletonProfile {
        detect_profile(self)
    }

    // ---- sockets ----

    pub fn sockets(&self) -> &[Socket] {
        &self.sockets
    }

    pub fn add_socket(
        &mut self,
        name: impl Into<String>,
        bone_name: &str,
        relative: Transform,
    ) -> Result<()> {
        let name = name.into();
        let bone = self.find(bone_name).ok_or_else(|| {
            nh_core::Error::Skeleton(format!("socket {name}: unknown bone {bone_name}"))
        })?;
        if self
            .sockets
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(&name))
        {
            return Err(nh_core::Error::Skeleton(format!(
                "duplicate socket: {name}"
            )));
        }
        self.sockets.push(Socket::new(name, bone, relative));
        Ok(())
    }

    pub fn find_socket(&self, name: &str) -> Option<&Socket> {
        self.sockets
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// 按 UE4/UE5 Mannequin 常见挂点批量生成 socket（相对变换为单位阵，位置由美术在编辑器微调）。
    pub fn install_default_sockets(&mut self) {
        let table: [(&str, &str); 8] = [
            ("weapon_r", "hand_r"),
            ("weapon_l", "hand_l"),
            ("camera", "head"),
            ("head_socket", "head"),
            ("backpack", "spine_03"),
            ("root_socket", "pelvis"),
            ("foot_l_socket", "foot_l"),
            ("foot_r_socket", "foot_r"),
        ];
        for (socket, bone) in table {
            if self.find_socket(socket).is_some() || self.find(bone).is_none() {
                continue;
            }
            let bone_index = self.find(bone).unwrap();
            self.sockets
                .push(Socket::new(socket, bone_index, Transform::IDENTITY));
        }
    }

    // ---- virtual bones ----

    pub fn virtual_bones(&self) -> &[VirtualBone] {
        &self.virtual_bones
    }

    pub fn add_virtual_bone(
        &mut self,
        name: impl Into<String>,
        source: &str,
        target: &str,
    ) -> Result<()> {
        let s = self.find(source).ok_or_else(|| {
            nh_core::Error::Skeleton(format!("virtual bone: unknown source {source}"))
        })?;
        let t = self.find(target).ok_or_else(|| {
            nh_core::Error::Skeleton(format!("virtual bone: unknown target {target}"))
        })?;
        self.virtual_bones.push(VirtualBone {
            name: name.into(),
            source: s,
            target: t,
        });
        Ok(())
    }

    /// 判断 `bone` 是否位于 `root` 子树内（面部层/装备层掩码计算用）。
    pub fn is_in_subtree(&self, root: BoneIndex, bone: BoneIndex) -> bool {
        let mut cur = bone;
        loop {
            if cur == root {
                return true;
            }
            match self.bone(cur).parent {
                Some(p) => cur = p,
                None => return false,
            }
        }
    }

    /// 生成「根→骨」的逐骨骼权重掩码：`root` 及其子树为 1，其余为 0。
    /// 注意 UE 的 Layered Blend Per Bone 语义：权重沿链路向下继承，
    /// 这里返回的是「已继承」的结果，可直接用于分层混合。
    pub fn subtree_mask(&self, root: BoneIndex) -> Vec<f32> {
        (0..self.bones.len())
            .map(|i| {
                if self.is_in_subtree(root, i as BoneIndex) {
                    1.0
                } else {
                    0.0
                }
            })
            .collect()
    }
}

/// 顺序构建器，便于外部（如 IO 层）先做拓扑排序再一次性建骨。
#[derive(Default)]
pub struct BoneBuilder {
    entries: Vec<(String, Option<usize>, Transform)>,
}

impl BoneBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(
        &mut self,
        name: impl Into<String>,
        parent: Option<usize>,
        rest_local: Transform,
    ) -> usize {
        self.entries.push((name.into(), parent, rest_local));
        self.entries.len() - 1
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn build(self, name: &str) -> Result<Skeleton> {
        let mut skel = Skeleton::new(name);
        for (n, p, t) in self.entries {
            let parent = p.map(|v| v as BoneIndex);
            skel.add_bone(n, parent, t)?;
        }
        Ok(skel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn simple() -> Skeleton {
        let mut s = Skeleton::new("test");
        s.add_bone("root", None, Transform::IDENTITY).unwrap();
        s.add_bone(
            "pelvis",
            Some(0),
            Transform::from_translation(Vec3::new(0.0, 0.0, 100.0)),
        )
        .unwrap();
        s.add_bone(
            "spine_01",
            Some(1),
            Transform::from_translation(Vec3::new(0.0, 0.0, 10.0)),
        )
        .unwrap();
        s
    }

    #[test]
    fn globals_accumulate() {
        let s = simple();
        // 参考姿态（locals == rest_local）：root 0 → pelvis 100 → spine_01 +10
        let rest_locals: Vec<Transform> = s.bones().iter().map(|b| b.rest_local).collect();
        let globals = s.compute_globals(&rest_locals);
        assert!((globals[2].translation - Vec3::new(0.0, 0.0, 110.0)).length() < 1e-5);
        let locals = s.compute_locals(&globals);
        assert!((locals[2].translation - Vec3::new(0.0, 0.0, 10.0)).length() < 1e-5);
    }

    #[test]
    fn rejects_out_of_order_parent() {
        let mut s = Skeleton::new("bad");
        assert!(s.add_bone("child", Some(3), Transform::IDENTITY).is_err());
    }

    #[test]
    fn mask_covers_subtree() {
        let s = simple();
        let mask = s.subtree_mask(1);
        assert_eq!(mask, vec![0.0, 1.0, 1.0]);
    }

    #[test]
    fn chain_and_ancestor() {
        let s = simple();
        assert_eq!(s.chain(2), vec![0, 1, 2]);
        assert_eq!(s.common_ancestor(2, 1), Some(1));
    }
}
