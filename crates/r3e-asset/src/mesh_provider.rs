//! `MeshProvider` 的资产侧实现（从 `lib.rs` 拆出，B-1 起 `lib.rs` 触到 800 行门禁）。
//!
//! 这里只做「把 `AssetEntry` 里的数据按渲染层要的形状取出来」—— 没有导入逻辑，
//! 也不认识文件格式。取数口径与拆分前逐条相同，`lib.rs` 的 `pub use` 保持全部
//! 既有路径不变。

use super::*;

impl r3e_core::mesh::MeshProvider for AssetLibrary {
    fn mesh_data(&self, key: MeshRef) -> Option<MeshData> {
        AssetLibrary::mesh_data(self, key)
    }

    /// 导入 `MeshAsset` 时已把顶点变换到资产空间并算好 AABB，这里直接取用：
    /// 视锥剔除每帧都要问包围盒，绝不能在热路径上重扫顶点。
    fn mesh_aabb(&self, key: MeshRef) -> Option<r3e_core::Aabb> {
        let mesh = self.mesh(key)?;
        if !mesh
            .aabb_min
            .iter()
            .chain(mesh.aabb_max.iter())
            .all(|v| v.is_finite())
        {
            return None;
        }
        Some(r3e_core::Aabb::new(
            Vec3::from(mesh.aabb_min),
            Vec3::from(mesh.aabb_max),
        ))
    }

    /// `KHR_materials_volume` 的 `modelScale`：节点世界矩阵三列的长度。
    ///
    /// `node_local_matrix` 是 `to_engine_matrix() * world`（轴置换矩阵，列范数不变），
    /// 与参考渲染器 `u_ModelMatrix` 的缩放范数逐位一致 —— 例如
    /// `USDShaderBallForGltf` 的节点 `matrix` 带 0.01 缩放时这里返回 `[0.01;3]`。
    /// 顶点已在导入时烘过 `world`，所以这个量只能从元数据取，不能从 GPU 实例矩阵取。
    fn mesh_model_scale(&self, key: MeshRef) -> [f32; 3] {
        let MeshRef::Asset { asset, mesh } = key else {
            return [1.0, 1.0, 1.0];
        };
        let Some(mesh_asset) = self.entries.get(&asset).and_then(|e| e.mesh(mesh)) else {
            return [1.0, 1.0, 1.0];
        };
        let m = mesh_asset.node_local_matrix;
        let axis = |x: f32, y: f32, z: f32| {
            let len = (x * x + y * y + z * z).sqrt();
            if len.is_finite() && len > 0.0 {
                len
            } else {
                1.0
            }
        };
        [
            axis(m[0][0], m[0][1], m[0][2]),
            axis(m[1][0], m[1][1], m[1][2]),
            axis(m[2][0], m[2][1], m[2][2]),
        ]
    }

    fn mesh_parts(&self, key: MeshRef) -> Vec<MeshPartData> {
        let MeshRef::Asset { asset, mesh } = key else {
            return Vec::new();
        };
        let Some(entry) = self.entries.get(&asset) else {
            return Vec::new();
        };
        let Some(mesh_asset) = entry.mesh(mesh) else {
            return Vec::new();
        };
        mesh_asset
            .material_parts
            .iter()
            .map(|part| MeshPartData {
                first_index: part.triangle_offset * 3,
                index_count: part.triangle_count * 3,
                material: part.material_index.map(|m| (asset, m)),
                variants: part
                    .variant_materials
                    .iter()
                    .map(|slot| slot.map(|m| (asset, m)))
                    .collect(),
            })
            .collect()
    }

    fn material(&self, asset: AssetId, index: u32) -> Option<MaterialData> {
        let info = self.entries.get(&asset)?.materials.get(index as usize)?;
        // 装配收在 `texture_import::material_data` 一处（本文件有体量门禁，不再长）。
        Some(crate::texture_import::material_data(asset, info))
    }

    fn texture(&self, asset: AssetId, index: u32) -> Option<TextureImage> {
        let info = self.entries.get(&asset)?.textures.get(index as usize)?;
        info.image.as_deref().cloned()
    }

    /// B-1：KTX2 的块压缩直传。只有「源真是 KTX2」才有字节可转，其余恒 `None`。
    fn texture_blocks(
        &self,
        asset: AssetId,
        index: u32,
        format: r3e_core::texture_blocks::BlockFormat,
    ) -> Option<r3e_core::texture_blocks::BlockImage> {
        let info = self.entries.get(&asset)?.textures.get(index as usize)?;
        match crate::gltf_ktx2::block_image(info.ktx2.as_deref()?, format) {
            Ok(blocks) => Some(blocks),
            Err(err) => {
                log::debug!("KTX2 块直传不可用（{} 贴图 {index}）：{err}", asset.0);
                None
            }
        }
    }

    /// 方案 §4.6：导入期 morph 丢弃数（形状截断 + primitive 补齐 + 通道丢弃）。
    ///
    /// 按**资产**取整份计数而不是按网格细分：`dropped` 是资产级概念（一条 weights
    /// 通道被丢时并不属于某个网格），按网格摊派会凭空造出「这个网格丢了 0.5 条」。
    /// 渲染层按 `AssetId` 去重累加，于是多网格资产不会被重复计。
    fn mesh_morph_dropped(&self, key: MeshRef) -> u32 {
        let MeshRef::Asset { asset, .. } = key else {
            return 0;
        };
        self.entries
            .get(&asset)
            .map(|e| e.morph_stats.dropped())
            .unwrap_or(0)
    }

    /// `KHR_gaussian_splatting` 的 splat 团（B8-b）。
    ///
    /// 资产级的表在导入末尾按 `mesh` 稳定排过序，所以这里能二分出**连续一段**
    /// 并直接以切片返回 —— 渲染层每个可见节点每帧都要问一次，返回 `Vec`
    /// 会让「没有 splat 的资产」白分配一个空表。
    fn mesh_splats(&self, key: MeshRef) -> &[r3e_core::splat::SplatCloud] {
        let MeshRef::Asset { asset, mesh } = key else {
            return &[];
        };
        let Some(entry) = self.entries.get(&asset) else {
            return &[];
        };
        let splats = &entry.extensions.splats;
        if splats.is_empty() {
            return &[];
        }
        let start = splats.partition_point(|cloud| cloud.mesh < mesh);
        let end = splats.partition_point(|cloud| cloud.mesh <= mesh);
        &splats[start..end]
    }
}
