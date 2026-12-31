//! 预览网格几何快照：给工具视口做程序化顶点位移（唇形等）的实时预览用。
//!
//! 只读资产库里的静止顶点与材质分区；位移后的顶点位置由工具视口经渲染器
//! `update_asset_mesh_positions` 原地写进已上传的 GPU 顶点缓冲，不重传整库。

use std::collections::HashSet;

use r3e_core::{AssetId, MeshRef};

use crate::preview_host::PreviewHost;

/// 预览网格的定位键（资产 + 网格下标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PreviewMeshKey {
    pub asset: AssetId,
    pub mesh: u32,
}

/// 一个材质分区：材质名 + 三角形索引（指向网格顶点下标，每 3 个一组）。
#[derive(Debug, Clone)]
pub struct PreviewMeshPart {
    pub material: String,
    pub indices: Vec<u32>,
}

/// 一个资产网格的几何快照（静止顶点位置 + 材质分区）。
#[derive(Debug, Clone)]
pub struct PreviewMeshGeometry {
    pub key: PreviewMeshKey,
    pub positions: Vec<[f32; 3]>,
    pub parts: Vec<PreviewMeshPart>,
}

/// 一次顶点位置回写请求（绝对坐标，长度必须等于网格顶点数）。
#[derive(Debug, Clone)]
pub struct MeshPositionUpdate {
    pub key: PreviewMeshKey,
    pub positions: Vec<[f32; 3]>,
}

impl PreviewHost {
    /// 列出场景引用的全部资产网格几何（按 `(asset, mesh)` 去重）。
    pub fn mesh_geometries(&self) -> Vec<PreviewMeshGeometry> {
        let mut out = Vec::new();
        let mut seen: HashSet<(AssetId, u32)> = HashSet::new();
        self.with_scene(|scene| {
            for node in scene.iter() {
                let MeshRef::Asset { asset, mesh } = &node.mesh else {
                    continue;
                };
                let (asset, mesh) = (*asset, *mesh);
                if !seen.insert((asset, mesh)) {
                    continue;
                }
                let Some(entry) = self.library.get(asset) else {
                    continue;
                };
                let Some(mesh_asset) = entry.meshes.get(mesh as usize) else {
                    continue;
                };
                let parts = mesh_asset
                    .material_parts
                    .iter()
                    .map(|part| {
                        let start = part.triangle_offset as usize * 3;
                        let end = start + part.triangle_count as usize * 3;
                        PreviewMeshPart {
                            material: part.material_name.clone(),
                            indices: mesh_asset.indices.get(start..end).unwrap_or(&[]).to_vec(),
                        }
                    })
                    .collect();
                out.push(PreviewMeshGeometry {
                    key: PreviewMeshKey { asset, mesh },
                    positions: mesh_asset.positions.clone(),
                    parts,
                });
            }
        });
        out
    }
}
