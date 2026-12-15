//! 从 init.rs 拆出的 `impl Renderer` 方法组。

use super::*;

impl Renderer {
    /// 扩展二十三：装载 HDR 反射探针。
    ///
    /// 传 `None` 等价于 [`Self::clear_env_probe`]（退回解析 IBL）。上传整条 mip 链是
    /// 一次性开销：每层每面一块 `write_texture`，因此只在场景加载 / 换探针时调用，
    /// 不要放进每帧循环。
    pub fn set_env_probe(&mut self, source: Option<&EnvProbeSource>) {
        let Some(source) = source else {
            self.clear_env_probe();
            return;
        };
        let prefiltered = source.prefiltered();
        let face_size = prefiltered.base().face_size() as u32;
        let mip_levels = prefiltered.mip_levels().max(1);
        if face_size == 0 {
            log::warn!("反射探针面边长为 0，忽略并退回解析 IBL");
            self.clear_env_probe();
            return;
        }

        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-env-probe-cube"),
            size: wgpu::Extent3d {
                width: face_size,
                height: face_size,
                depth_or_array_layers: envprobe::CUBE_FACES as u32,
            },
            mip_level_count: mip_levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // 线性 HDR：辐亮度可以远大于 1，8 位会被截断成白斑
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for upload in envprobe::encode_faces(prefiltered) {
            // 预滤波层数可能多于纹理层数（配置被收敛过），多出来的层直接丢弃
            if upload.mip >= mip_levels {
                continue;
            }
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: upload.mip,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: upload.face,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &upload.bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.bytes_per_row()),
                    rows_per_image: Some(upload.size),
                },
                wgpu::Extent3d {
                    width: upload.size,
                    height: upload.size,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("r3e-env-probe-cube-view"),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            mip_level_count: Some(mip_levels),
            ..Default::default()
        });

        // 换图必须重建全部材质 bind group（视图写在组里）
        self.material_cache.set_env_cube(view);
        self.env_probe = Some(EnvProbeGpu {
            _texture: texture,
            stats: source.stats(),
            // 漫反射用最清晰那层的辐照度投影：模糊层已经被粗糙度卷积过，再积分会双重衰减
            irradiance: source
                .asset_light
                .map(|v| v.0)
                .unwrap_or_else(|| prefiltered.base().project_irradiance()),
            inverse_rotation: source.asset_light.map(|v| v.1),
        });
    }

    /// G4-P1：装载局部探针立方体数组。
    ///
    /// `sources[0]` 是全局探针（写到 layer 0，作为混合兜底），`sources[1..]` 是局部探针
    /// （写到 layer 1..N）；`data[i] = [px,py,pz, radius, intensity, lodBias, _, _]`
    /// 与 sources 一一对应。所有探针的 face_size / mip_levels 必须一致——
    /// cube array 每层同尺寸，不一致时跳过并在日志里说明（P1 的约束）。
    pub fn set_probe_array(&mut self, sources: &[EnvProbeSource], data: &[[f32; 8]]) {
        if sources.is_empty() || sources.len() != data.len() {
            self.clear_probe_array();
            return;
        }
        let prefiltered: Vec<_> = sources.iter().map(|s| s.prefiltered()).collect();
        let face_size = prefiltered[0].base().face_size() as u32;
        let mip_levels = prefiltered[0].mip_levels().max(1);
        if face_size == 0
            || prefiltered.iter().any(|p| {
                p.base().face_size() as u32 != face_size || p.mip_levels().max(1) != mip_levels
            })
        {
            log::warn!("G4-P1：局部探针面边长/mip 层数不一致，跳过数组装载");
            self.clear_probe_array();
            return;
        }

        let layers = sources.len().min(1 + r3e_core::MAX_SCENE_PROBES) as u32;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-env-probe-cube-array"),
            size: wgpu::Extent3d {
                width: face_size,
                height: face_size,
                // cube array 的每个 cube 占 6 个 array layer（每面一层）。
                depth_or_array_layers: layers * envprobe::CUBE_FACES as u32,
            },
            mip_level_count: mip_levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        });
        for (layer, pf) in prefiltered.iter().enumerate().take(layers as usize) {
            for upload in envprobe::encode_faces(pf) {
                if upload.mip >= mip_levels {
                    continue;
                }
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: upload.mip,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer as u32 * envprobe::CUBE_FACES as u32 + upload.face,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &upload.bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(upload.bytes_per_row()),
                        rows_per_image: Some(upload.size),
                    },
                    wgpu::Extent3d {
                        width: upload.size,
                        height: upload.size,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("r3e-env-probe-cube-array-view"),
            dimension: Some(wgpu::TextureViewDimension::CubeArray),
            mip_level_count: Some(mip_levels),
            array_layer_count: Some(layers * envprobe::CUBE_FACES as u32),
            ..Default::default()
        });
        self.material_cache.set_env_cube_array(view);
        self.probe_array_texture = Some(texture);
        // 缓存各探针的预滤波数据：capture 刷新后只替换对应项即可整组重建。
        self.probe_envs = prefiltered
            .iter()
            .take(layers as usize)
            .map(|p| Some((*p).clone()))
            .collect();
        // data[0] 是全局探针，不参与混合；局部从 data[1] 开始。
        self.probe_data = data[1..layers as usize].to_vec();
        // G4-P2：探针集合变化时重置各探针的独立计数与轮转游标。
        self.probe_capture_ticks = vec![0; self.probe_data.len()];
        self.probe_capture_cursor = 0;
    }

    /// G4-P1：卸载局部探针数组，回到兜底（probe_meta.x=0 走单探针路径）。
    pub fn clear_probe_array(&mut self) {
        self.probe_array_texture = None;
        self.probe_data.clear();
        self.probe_envs.clear();
        self.probe_capture_ticks.clear();
        self.probe_capture_cursor = 0;
        self.probe_capture = None;
        self.material_cache.reset_env_cube_array();
    }

    /// 扩展二十三：卸载探针，退回扩展十二的解析 IBL（画面逐像素不变）。
    pub fn clear_env_probe(&mut self) {
        if self.env_probe.take().is_none() {
            return;
        }
        self.material_cache.reset_env_cube();
    }

    /// 当前生效的探针统计；没配探针时 `active = false`。
    pub fn env_probe_stats(&self) -> EnvProbeStats {
        self.env_probe.as_ref().map(|p| p.stats).unwrap_or_default()
    }

    /// G4-P1：当前是否装载了局部探针数组（供运行时避免重复卸载）。
    pub fn has_probe_array(&self) -> bool {
        self.probe_array_texture.is_some()
    }
}
