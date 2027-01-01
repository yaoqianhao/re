//! Phase 3 / Phase 7：网格求解场纹理（`MAX_WATER_VOLUMES` 层 Rgba32Float，供 `textureLoad` 采样）。
//!
//! Phase 7：上传缓冲 `scratch` 跨帧复用，稳态下水面纹理上传零 `Vec` 分配；
//! 纹理尺寸变化时由 [`WaterSimTextures::ensure_size`] 重建并返回新 view（绑定组缓存随之失效）。

use r3e_core::FluidField;

use crate::water::MAX_WATER_VOLUMES;

pub(crate) struct WaterSimTextures {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
    /// 复用打包缓冲（f32，按 256 字节行对齐后的 `row_floats * rows`）。
    scratch: Vec<f32>,
}

impl WaterSimTextures {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let (texture, view) = create_sim_texture(device, 1, 1);
        Self {
            texture,
            view,
            size: (1, 1),
            scratch: Vec::new(),
        }
    }

    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// 按所有可见水体场的最大格数分配纹理（仅尺寸变化时重建）。
    pub(crate) fn ensure_size(&mut self, device: &wgpu::Device, cols: u32, rows: u32) {
        let dims = (cols.max(1), rows.max(1));
        if dims == self.size {
            return;
        }
        let (texture, view) = create_sim_texture(device, dims.0, dims.1);
        self.texture = texture;
        self.view = view;
        self.size = dims;
    }

    /// 把单块求解场打包成 `(η, vx, vz, vy)` 行并上传到纹理指定层（行对齐 256 字节）。
    pub(crate) fn upload(&mut self, queue: &wgpu::Queue, layer: u32, field: &FluidField) {
        let cols = field.cols as usize;
        let rows = field.rows as usize;
        if cols == 0 || rows == 0 || field.eta.len() < cols * rows {
            return;
        }
        let row_bytes = cols * 16;
        let aligned_row = row_bytes.div_ceil(256) * 256;
        let row_floats = aligned_row / 4;
        let needed = row_floats * rows;
        if self.scratch.len() < needed {
            self.scratch.resize(needed, 0.0);
        }
        for iz in 0..rows {
            let src_row = iz * cols;
            let dst_row = iz * row_floats;
            for ix in 0..cols {
                let i = src_row + ix;
                let d = dst_row + ix * 4;
                self.scratch[d] = field.eta[i];
                self.scratch[d + 1] = field.vx[i];
                self.scratch[d + 2] = field.vz[i];
                self.scratch[d + 3] = field.vy[i];
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&self.scratch[..needed]),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(aligned_row as u32),
                rows_per_image: Some(rows as u32),
            },
            wgpu::Extent3d {
                width: cols as u32,
                height: rows as u32,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// 创建网格求解场纹理（`MAX_WATER_VOLUMES` 层 Rgba32Float，供 `textureLoad` 采样）。
fn create_sim_texture(
    device: &wgpu::Device,
    cols: u32,
    rows: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("r3e-water-sim-tex"),
        size: wgpu::Extent3d {
            width: cols.max(1),
            height: rows.max(1),
            depth_or_array_layers: MAX_WATER_VOLUMES as u32,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("r3e-water-sim-view"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        base_array_layer: 0,
        array_layer_count: Some(MAX_WATER_VOLUMES as u32),
        ..Default::default()
    });
    (texture, view)
}
