//! 光学材质 → 声学材质的统一解析（P8）。
//!
//! 一份材质两个视图：光学参数（`SurfaceMaterial` / `SceneMaterialDecl`）是主数据，
//! 声学参数（`AcousticsMaterial`）可由光学推导，也可在材质表或节点上显式覆盖。
//! 解析入口全部收在本文件的 [`Scene`] 方法里，探针与脚本只读解析结果，不各自实现
//! 优先级；渲染侧（`SurfaceMaterial` / `SceneMaterialKey` / `MaterialUniform`）零改动。

use crate::{AcousticsMaterial, AcousticsMode, AcousticsSource, NodeId, Scene};

impl Scene {
    /// 解析某材质表行的生效声学材质及来源（表里没有该名字返回 `None`）。
    ///
    /// 方案选择见 [`crate::SceneMaterialDecl::resolved_acoustics`]：`auto` 强制光学推导，
    /// `defined` 使用材质定义（缺失回退光学推导），缺省兼容旧场景按是否写 `acoustics` 判定。
    pub fn material_acoustics_detail(
        &self,
        name: &str,
    ) -> Option<(AcousticsMaterial, AcousticsSource)> {
        let decl = self.material_decl(name)?;
        Some(decl.resolved_acoustics())
    }

    /// 解析节点生效的声学材质及来源（节点不存在返回 `None`）。
    ///
    /// 优先级：节点显式覆盖 > 材质表方案解析 > 内联光学推导 > 缺省。
    pub fn acoustics_detail(&self, id: NodeId) -> Option<(AcousticsMaterial, AcousticsSource)> {
        let node = self.get(id)?;
        if let Some(a) = node.acoustics {
            return Some((a.sanitized(), AcousticsSource::Node));
        }
        if let Some(decl) = node
            .material_ref
            .as_deref()
            .and_then(|name| self.material_decl(name))
        {
            return Some(decl.resolved_acoustics());
        }
        if let Some(material) = node.material {
            return Some((
                AcousticsMaterial::from_optical(material),
                AcousticsSource::InlineDerived,
            ));
        }
        Some((AcousticsMaterial::default(), AcousticsSource::Default))
    }

    /// 节点生效的声学材质（探针热路径用；节点不存在回退缺省）。
    pub fn acoustics_of(&self, id: NodeId) -> AcousticsMaterial {
        self.acoustics_detail(id)
            .map(|(a, _)| a)
            .unwrap_or_default()
    }

    /// 按节点名解析声学材质及来源（脚本 / 推导表用）。
    pub fn acoustics_by_name(&self, name: &str) -> Option<(AcousticsMaterial, AcousticsSource)> {
        let id = self.find(name)?.id;
        self.acoustics_detail(id)
    }

    /// 设置节点显式声学覆盖（P8）；返回 `false` 表示节点不存在。
    pub fn set_node_acoustics(&mut self, name: &str, acoustics: AcousticsMaterial) -> bool {
        match self.find_mut(name) {
            Some(node) => {
                node.acoustics = Some(acoustics.sanitized());
                true
            }
            None => false,
        }
    }

    /// 清除节点显式声学覆盖，回退到材质推导 / 缺省；返回 `false` 表示节点不存在。
    pub fn clear_node_acoustics(&mut self, name: &str) -> bool {
        match self.find_mut(name) {
            Some(node) => {
                node.acoustics = None;
                true
            }
            None => false,
        }
    }

    /// 设置材质表某行的显式声学覆盖；返回 `false` 表示表里没有该材质。
    pub fn set_material_acoustics(&mut self, name: &str, acoustics: AcousticsMaterial) -> bool {
        match self.materials.iter_mut().find(|decl| decl.name == name) {
            Some(decl) => {
                decl.acoustics = Some(acoustics.sanitized());
                true
            }
            None => false,
        }
    }

    /// 清除材质表某行的显式声学覆盖（回退光学推导）；返回 `false` 表示表里没有该材质。
    pub fn clear_material_acoustics(&mut self, name: &str) -> bool {
        match self.materials.iter_mut().find(|decl| decl.name == name) {
            Some(decl) => {
                decl.acoustics = None;
                true
            }
            None => false,
        }
    }

    /// 设置材质表某行的声学方案（P9）；返回 `false` 表示表里没有该材质。
    pub fn set_material_acoustics_mode(&mut self, name: &str, mode: AcousticsMode) -> bool {
        match self.materials.iter_mut().find(|decl| decl.name == name) {
            Some(decl) => {
                decl.acoustics_mode = Some(mode);
                true
            }
            None => false,
        }
    }
}
