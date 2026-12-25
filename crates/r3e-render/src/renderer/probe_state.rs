//! 从 init.rs 拆出的 `impl Renderer` 方法组。

use super::*;
use r3e_core::envmap::PrefilteredEnv;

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
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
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
        // IBL 两张查找表随探针一起换：
        // * BRDF LUT 与环境内容无关（纯数学积分），但只算一次太慢、每场景重算又浪费，
        //   所以在这里按需生成一次并缓存 —— 1024² × 512 样本约 0.6 s，
        //   只在装载探针时付这个代价。
        // * Lambertian 立方体依赖环境内容，必须用本次探针的预滤波结果。
        let (brdf_lut_view, lambertian_view) = self.build_ibl_luts(prefiltered);
        self.material_cache
            .set_ibl_luts(brdf_lut_view, lambertian_view);
        // sheen 的 Charlie 预滤波环境同样依赖探针内容，换探针必须一起换。
        let sheen_view = self.sheen_cube_view(prefiltered);
        self.material_cache.set_sheen_env(sheen_view);
        // 天空盒同样要换图：先克隆一份视图给材质缓存，再给天空盒，
        // 两者不共享所有权（视图是 Arc 语义的轻量句柄，clone 代价极低）。
        let sky_view = self.material_cache.env_cube.clone();
        self.skybox.bind_env_cube(&self.device, &sky_view);
        self.env_probe = Some(EnvProbeGpu {
            _texture: texture,
            stats: source.stats(),
            // 漫反射用最清晰那层的辐照度投影：模糊层已经被粗糙度卷积过，再积分会双重衰减
            irradiance: source
                .asset_irradiance()
                .unwrap_or_else(|| prefiltered.base().project_irradiance()),
            env_rotation: source.env_rotation(),
            background: source.background(),
            sky_blur: source.sky_blur(),
            rotation_deg: source.rotation_deg(),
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
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::CubeArray),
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
        // IBL 查找表也要退回兜底：Lambertian 立方体依赖探针内容，探针没了它就没意义；
        // BRDF LUT 虽然与内容无关，但 `env_probe.x = 0` 时着色器根本不走那条分支，
        // 保留视图只会让材质缓存的清理逻辑多一个特例。
        self.material_cache.reset_ibl_luts();
        self.material_cache.reset_sheen_env();
        self.lambertian_texture = None;
        self.sheen_env_texture = None;
        // 天空盒退回兜底黑立方体：探针没了，不能再采样已释放的视图
        let fallback = self.material_cache.fallback_env_cube.clone();
        self.skybox.bind_env_cube(&self.device, &fallback);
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

impl Renderer {
    /// 生成并上传 IBL 的两张查找表，返回 `(BRDF LUT 视图, Lambertian 立方体视图)`。
    ///
    /// ## BRDF LUT
    /// 纯数学积分，与环境内容**无关**（只依赖 `roughness` 与 `NdotV`）。参考实现在
    /// `ibl_sampler.js::sampleLut` 里用 512 个 Hammersley 样本积分
    /// `ibl_filtering.frag::LUT()`，产物是 1024² 的 `Rg16Float`（u = NdotV、v = roughness）。
    /// 这里首次装载探针时算一遍就缓存住，之后的场景直接复用 —— 内容相同，重算纯浪费。
    ///
    /// ## Lambertian 立方体
    /// 依赖环境内容，每次换探针都要重做。数据由 `PrefilteredEnv::lambertian()` 提供
    /// （CPU 侧 `lambertian_level()` 已按参考的 2048 样本余弦卷积生成）。
    ///
    /// 任何一步失败都退回兜底（`Rg16Float` 全零 + 全黑立方体），着色器那边有
    /// `env_probe.x` 开关保护，不会采样到未初始化的内容。
    fn build_ibl_luts(
        &mut self,
        prefiltered: &PrefilteredEnv,
    ) -> (wgpu::TextureView, wgpu::TextureView) {
        let brdf = self.brdf_lut_view();
        let lambertian = self.lambertian_cube_view(prefiltered);
        (brdf, lambertian)
    }

    /// BRDF LUT 的 GPU 视图（首次调用时生成，之后复用缓存）。
    fn brdf_lut_view(&mut self) -> wgpu::TextureView {
        if let Some(view) = &self.brdf_lut_cache {
            return view.clone();
        }
        let res = envprobe::BRDF_LUT_RESOLUTION as u32;
        // CPU 侧逐点积分。失败没有可恢复路径（纯 CPU 计算、无 IO），
        // 但一旦分辨率配错会非常慢，所以夹一个上限防止误改常量把加载拖成分钟级。
        let texels = r3e_core::brdf_lut::build_brdf_lut(res as usize);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-brdf-lut"),
            size: wgpu::Extent3d {
                width: res,
                height: res,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // 四通道：`.rg` = GGX split-sum、`.b` = Charlie BRDF LUT、
            // `.a` = sheen E LUT。半精度足够（参考用的也是 16F；
            // 8 位会在 A 接近 1 时把 B 压成 0，也会量化 E LUT）。
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        // 逐行写：`write_texture` 的 bytes_per_row 必须是 256 的整数倍，
        // 1024 个 Rgba16 纹素 = 8192 字节，天然满足。
        let mut bytes = Vec::with_capacity(texels.len() * 8);
        for texel in &texels {
            for v in texel {
                bytes.extend_from_slice(&envprobe::f32_to_f16(*v).to_le_bytes());
            }
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(res * 8),
                rows_per_image: Some(res),
            },
            wgpu::Extent3d {
                width: res,
                height: res,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("r3e-brdf-lut-view"),
            ..Default::default()
        });
        self.brdf_lut_texture = Some(texture);
        self.brdf_lut_cache = Some(view.clone());
        view
    }

    /// Lambertian 立方体的 GPU 视图（每次换探针重建）。
    fn lambertian_cube_view(&mut self, prefiltered: &PrefilteredEnv) -> wgpu::TextureView {
        let Some(cube) = prefiltered.lambertian() else {
            log::warn!("探针没有 Lambertian 层，漫反射退回 SH 投影");
            return self.material_cache.lambertian_placeholder.clone();
        };
        let face_size = cube.face_size() as u32;
        if face_size == 0 {
            return self.material_cache.lambertian_placeholder.clone();
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-lambertian-env"),
            size: wgpu::Extent3d {
                width: face_size,
                height: face_size,
                depth_or_array_layers: envprobe::CUBE_FACES as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
        });
        for upload in envprobe::encode_lambertian(prefiltered) {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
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
            label: Some("r3e-lambertian-env-view"),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        });
        self.lambertian_texture = Some(texture);
        view
    }

    /// sheen 的 Charlie 预滤波立方体 GPU 视图（每次换探针重建）。
    ///
    /// 5 层 mip（256/128/64/32/16），`Rgba16Float` 立方体；层数与
    /// `shader.wgsl::sheen_ibl` 的 `lod = sheenRoughness * 4` 对齐。
    fn sheen_cube_view(&mut self, prefiltered: &PrefilteredEnv) -> wgpu::TextureView {
        let Some(chain) = prefiltered.sheen_mips() else {
            return self.material_cache.sheen_env_placeholder.clone();
        };
        if chain.is_empty() {
            return self.material_cache.sheen_env_placeholder.clone();
        }
        let face_size = chain[0].face_size() as u32;
        let mip_levels = chain.len() as u32;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-sheen-env"),
            size: wgpu::Extent3d {
                width: face_size,
                height: face_size,
                depth_or_array_layers: envprobe::CUBE_FACES as u32,
            },
            mip_level_count: mip_levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
        });
        for upload in envprobe::encode_sheen(prefiltered) {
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
            label: Some("r3e-sheen-env-view"),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            mip_level_count: Some(mip_levels),
            ..Default::default()
        });
        self.sheen_env_texture = Some(texture);
        view
    }
}
