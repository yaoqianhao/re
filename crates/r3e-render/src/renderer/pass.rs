use r3e_core::Scene;

use crate::mesh::InstanceRaw;

use super::*;

impl Renderer {
    /// 阶段 D：把阴影贴图尺寸对齐场景配置；返回本帧是否要跑阴影通道。
    /// 扩展十五：把场景里的局部光源打包上传，返回本帧生效的灯数。
    ///
    /// 每帧都传（而不是像球谐那样缓存）：灯可以被脚本逐帧移动，判等成本反而更高。
    /// 总开关关闭时计数写 0，GPU 侧整个循环跳过——数据仍留在场景里，打开即恢复。
    pub(crate) fn prepare_local_lights(&mut self, scene: &Scene) -> u32 {
        let uniform = LightsUniform::from_lights(&scene.lights, scene.lights_enabled);
        let count = uniform.count[0] as u32;
        self.queue
            .write_buffer(&self.lights_buffer, 0, bytemuck::bytes_of(&uniform));
        count
    }

    /// 把一批分组画进一个已经绑好相机 / 关节 / 阴影的通道。
    ///
    /// 返回 `(draw call 数, 实例数)`：`draw call` 按材质分区计数，
    /// 实例数按区间长度累加，两者都不含被剔掉的网格（`mesh_cache` 里没有的）。
    /// 不透明段与半透明段共用这段逻辑，区别只在调用前 `set_pipeline` 的是哪条管线。
    pub(crate) fn draw_group_range(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        groups: &[DrawGroup],
        transparent: bool,
        use_variants: bool,
        keep_default_material: bool,
    ) -> (u32, u32) {
        use crate::shader_variants::VariantKey;
        let stride = std::mem::size_of::<InstanceRaw>() as u64;
        let mut draw_calls = 0u32;
        let mut instances = 0u32;
        // 当前已绑定的 pipeline 状态：(变体 key, 是否双面)；避免重复 set。
        let mut current_state: (Option<VariantKey>, bool) = (None, false);
        let main_pipeline = if transparent {
            &self.transparent_pipeline
        } else {
            &self.pipeline
        };
        for (key, range, surface, scene_material) in groups {
            let Some(gpu) = self.mesh_cache.get(*key) else {
                continue;
            };
            // 本批要画的实例数：与下面 `set_vertex_buffer(1, ..)` 绑定的切片同长，
            // 单一真源在 `instance_count`（统计口径也用它，避免两处各算一遍）。
            let batch = instance_count(range);
            pass.set_vertex_buffer(0, gpu.vertex_buffer.slice(..));
            pass.set_vertex_buffer(
                1,
                self.instance_buffer
                    .slice(range.start as u64 * stride..range.end as u64 * stride),
            );
            pass.set_index_buffer(gpu.index_buffer.slice(..), wgpu::IndexFormat::Uint32);

            // 每个材质分区一次 draw：bind group 1 换成该分区材质（含物件级 PBR 覆盖）。
            for part in &gpu.parts {
                // S4-A：场景材质整份取代网格资产材质与物件级覆盖
                let material_key = match scene_material {
                    Some(material) => MaterialKey::Scene(*material),
                    None => part.material.with_surface(*surface),
                };
                // depth-prepass 通道只用默认材质：它的 pipeline layout 是主 layout，
                // 与变体 bind group 不兼容；原实现也是在 draw 前绑 Default 后由这里覆盖，
                // 这里显式保持 Default 避免变体 bind group 污染。
                let material = if keep_default_material {
                    self.material_cache.get(MaterialKey::Default)
                } else {
                    self.material_cache
                        .get(material_key)
                        .or_else(|| self.material_cache.get(MaterialKey::Default))
                };
                let Some(material) = material else {
                    continue;
                };
                // 扩展贴图变体：按材质的 variant_key 切 pipeline。
                // NONE → 主 pipeline（零迁移路径）；非 NONE → 预热好的变体 pipeline。
                // group0/2/3 的 layout 与变体一致，无需重绑；只有 group1 换 bind group。
                let want = if use_variants && material.variant_key.needs_variant() {
                    Some(material.variant_key)
                } else {
                    None
                };
                // 双面不透明材质走 cull=None 管线；透明管线本身已 cull=None，无需再切。
                // depth-only pass（keep_default_material）统一用默认材质，也不切双面。
                //
                // B1：变体材质原本一律关掉双面（旧判定把「要有变体」也当成了
                // 「不用双面管线」），于是
                // 「双面 + 扩展贴图」的薄板被背面剔除 —— `DiffuseTransmissionTest`
                // 的 20 块薄板全是 `doubleSided: true` 且背面朝相机，因子 > 0 的
                // 整列直接消失。这里改成「变体带漫透射位时保留双面」。
                //
                // 只对漫透射放开是刻意的：其余扩展在旧行为下同样被误剔（R1 实测
                // `AnisotropyRotationTest` / `SheenCloth` / `ToyCar` 共 5 项会变），
                // 但那属既有 bug，与 B1 无关；本批不做范围外的像素变更，
                // 记在 `docs/未完成/glTF未接入能力清单.md` 的遗留项里。
                // `Option::is_none_or` 要 Rust 1.82，本仓 MSRV 是 1.79，用 match 写。
                let dt_keeps_double_sided = match want {
                    None => true,
                    Some(k) => k.has_diffuse_transmission(),
                };
                let double_sided = !transparent
                    && !keep_default_material
                    && material.double_sided
                    && dt_keeps_double_sided;
                // 阶段 C：点/线图元强制走专用 pipeline（无扩展贴图变体概念）。
                // depth-only pass（shadow/prepass）的目标格式与 HDR 管线不兼容，
                // 那里沿用主 pipeline 的默认行为，不切非三角管线。
                let nontri = if keep_default_material {
                    None
                } else if gpu.primitive_mode <= 3 {
                    if gpu.primitive_mode == 0 {
                        Some(&self.point_pipeline)
                    } else {
                        Some(&self.line_pipeline)
                    }
                } else {
                    None
                };
                if nontri.is_some() || (want, double_sided) != current_state {
                    let pipe = match nontri {
                        Some(p) => p,
                        None => match want {
                            None if double_sided => &self.double_sided_pipeline,
                            None => main_pipeline,
                            Some(vk) => {
                                let variant = if transparent {
                                    self.variant_pipelines.get_transparent_pipeline(vk)
                                } else if double_sided {
                                    self.variant_pipelines.get_double_sided_pipeline(vk)
                                } else {
                                    self.variant_pipelines.get_pipeline(vk)
                                };
                                match variant {
                                    Some(p) => p,
                                    None => main_pipeline, // 未预热到则安全回退主 pipeline
                                }
                            }
                        },
                    };
                    pass.set_pipeline(pipe);
                    current_state = (want, double_sided);
                }
                pass.set_bind_group(1, &material.bind_group, &[]);
                // 实例区间必须与 `set_vertex_buffer(1, ..range..)` 的区间一致：
                // 写成 `0..1` 会把"一个批次多个实例"退化成一个实例 —— 统计上的
                // `instances` 仍按区间长度累加（探针看不出来），但画面只画每批第一个。
                pass.draw_indexed(
                    part.first_index..part.first_index + part.index_count,
                    0,
                    0..batch,
                );
                draw_calls += 1;
            }
            instances += batch;
        }
        (draw_calls, instances)
    }

    /// 收齐本帧要用到的材质并建好 bind group（默认材质也要有一份）。
    pub(crate) fn prepare_materials(&mut self, groups: &[DrawGroup]) {
        let mut keys: Vec<MaterialKey> = vec![MaterialKey::Default];
        for (key, _, surface, scene_material) in groups {
            let Some(gpu) = self.mesh_cache.get(*key) else {
                continue;
            };
            for part in &gpu.parts {
                // 网格分区材质 + 物件级覆盖 → 本批次真正要绑的材质键。
                // S4-A：批次带场景材质时由它整份取代，网格资产材质不参与。
                let material = match scene_material {
                    Some(material) => MaterialKey::Scene(*material),
                    None => part.material.with_surface(*surface),
                };
                if !keys.contains(&material) {
                    keys.push(material);
                }
            }
        }
        let library = self.mesh_cache.provider().clone();
        for key in keys {
            self.material_cache
                .ensure(&self.device, &self.queue, Some(&library), key);
        }

        // 扩展贴图变体预热：draw 阶段是 &self，不能现场懒建 pipeline。
        // 这里（&mut self）先把本帧所有变体 pipeline 建好，draw 时只读命中。
        let variants: Vec<(crate::shader_variants::VariantKey, wgpu::BindGroupLayout)> = self
            .material_cache
            .active_variants()
            .into_iter()
            .filter_map(|vk| {
                self.material_cache
                    .variant_layout(vk)
                    .map(|layout| (vk, layout.clone()))
            })
            .collect();
        for (vk, layout) in variants {
            let _ = self.variant_pipelines.pipeline(&self.device, vk, &layout);
            let _ = self
                .variant_pipelines
                .transparent_pipeline(&self.device, vk, &layout);
        }
    }
}
