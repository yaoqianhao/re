use r3e_core::Scene;

use crate::mesh::InstanceRaw;

use super::*;

/// 分区级绘制过滤：哪个绘制段只提交属于它的材质分区。
///
/// P0：一张网格可以同时含不透明、混合、毛发、透射、不可见分区；实例按分区
/// 归属进多个段桶，绘制时必须按分区类别过滤，否则分区会在别的段里被重复
/// 绘制（双面不透明皮肤进 BLEND 段 → 无深度写 + 前后表面混合 → 块状暗斑）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PartFilter {
    /// 所有非不可见分区（阴影 / 探针 / 平面反射 / 散射 LUT）。
    Visible,
    /// 只画不透明分区（不透明段 / 深度预通道）。
    Opaque,
    /// 只画混合分区；网格没有静态混合分区时（整网格因节点色透明进混合段）
    /// 也画不透明分区，保持旧的节点色透明行为。
    Blend,
    /// 只画透射分区。
    Transmission,
}

impl PartFilter {
    pub(crate) fn allows(self, class: PartClass, has_blend_part: bool) -> bool {
        match self {
            PartFilter::Visible => class != PartClass::Invisible,
            PartFilter::Opaque => class == PartClass::Opaque,
            PartFilter::Blend => {
                class == PartClass::Blend || (class == PartClass::Opaque && !has_blend_part)
            }
            PartFilter::Transmission => class == PartClass::Transmission,
        }
    }
}

/// 一次 draw 用哪条「图元形态」管线。
///
/// glTF `primitive.mode` 是 GL 枚举：`0 POINTS`、`1..=3` 三种线、`4+` 全是三角。
/// 三角形态进一步由变体 / 双面细分，点线形态没有变体概念（专用管线只有一个），
/// 所以形态本身必须参与 pipeline 缓存判等 —— 否则三角网格会继承点线管线。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PolyKind {
    /// `TRIANGLES` / `TRIANGLE_STRIP` / `TRIANGLE_FAN`（以及未知 mode 的兜底）。
    Triangles,
    /// `POINTS`。
    Points,
    /// `LINES` / `LINE_STRIP` / `LINE_LOOP`。
    Lines,
}

/// 由 `primitive.mode` 决定要绑哪条形态管线。
///
/// `keep_default_material` 是 depth-only pass（shadow / prepass）的标志：那里的
/// 目标格式与 HDR 点线管线不兼容，统一按三角处理，保持改动前的主 pipeline 行为。
pub(crate) fn poly_kind(primitive_mode: u8, keep_default_material: bool) -> PolyKind {
    if keep_default_material {
        return PolyKind::Triangles;
    }
    match primitive_mode {
        0 => PolyKind::Points,
        1..=3 => PolyKind::Lines,
        _ => PolyKind::Triangles,
    }
}

impl Renderer {
    /// 阶段 D：把阴影贴图尺寸对齐场景配置；返回本帧是否要跑阴影通道。
    /// 扩展十五：把场景里的局部光源打包上传，返回本帧生效的灯数。
    ///
    /// 每帧都传（而不是像球谐那样缓存）：灯可以被脚本逐帧移动，判等成本反而更高。
    /// 总开关关闭时计数写 0，GPU 侧整个循环跳过——数据仍留在场景里，打开即恢复。
    pub(crate) fn prepare_local_lights(
        &mut self,
        scene: &Scene,
        view: &crate::view::ViewFilter,
    ) -> u32 {
        let uniform =
            LightsUniform::from_lights_filtered(&scene.lights, scene.lights_enabled, view);
        let count = uniform.count[0] as u32;
        self.queue
            .write_buffer(&self.lights_buffer, 0, bytemuck::bytes_of(&uniform));
        count
    }

    /// KHR_materials_unlit 掩码通道：只把 **unlit** 批次画进 `unlit_mask_view`。
    ///
    /// 与主通道同顶点/实例/材质绑定，只换管线（`fs_unlit_mask` → R8Unorm）。
    /// 用来复刻参考渲染器 MRT 的 `toneMapFlag`：composite 读到 1 时该像素
    /// 只做 `linearTosRGB`、不乘曝光不做色调映射。
    ///
    /// 半透明（BLEND / 透射）段也画：unlit 材质可以是 BLEND（`textbehind`）。
    /// 掩码是 REPLACE 写入，同一像素重复覆盖结果不变。
    pub(crate) fn draw_unlit_mask(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        groups: &[DrawGroup],
    ) -> (u32, u32) {
        let stride = std::mem::size_of::<InstanceRaw>() as u64;
        let mut draw_calls = 0u32;
        let mut instances = 0u32;
        let mut current_sided: Option<bool> = None;
        for (key, range, surface, scene_material) in groups {
            let Some(gpu) = self.mesh_cache.get(*key) else {
                continue;
            };
            let batch = instance_count(range);
            pass.set_vertex_buffer(0, gpu.vertex_buffer.slice(..));
            pass.set_vertex_buffer(
                1,
                self.instance_buffer
                    .slice(range.start as u64 * stride..range.end as u64 * stride),
            );
            pass.set_index_buffer(gpu.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            for part in &gpu.parts {
                let material_key = match scene_material {
                    Some(material) => MaterialKey::Scene(*material),
                    None => part
                        .material_for(self.variant_of(*key))
                        .with_surface(*surface),
                };
                let material = match self.material_cache.get(material_key) {
                    Some(m) => m,
                    None => continue,
                };
                // 不可见分区（MASK/BLEND 且因子 alpha = 0）不参与任何通道。
                if material.part_class == PartClass::Invisible {
                    continue;
                }
                // 只画 unlit 材质；其余材质一个 draw 都不发。
                if !material.unlit {
                    continue;
                }
                let double_sided = material.double_sided;
                if current_sided != Some(double_sided) {
                    let pipe = if double_sided {
                        &self.unlit_mask_any_pipeline
                    } else {
                        &self.unlit_mask_pipeline
                    };
                    pass.set_pipeline(pipe);
                    current_sided = Some(double_sided);
                }
                pass.set_bind_group(1, &material.bind_group, &[]);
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
        filter: PartFilter,
    ) -> (u32, u32) {
        self.draw_group_range_filtered(
            pass,
            groups,
            transparent,
            use_variants,
            keep_default_material,
            false,
            filter,
        )
    }

    /// [`Self::draw_group_range`] 的过滤版：`only_scatter_volume = true` 时
    /// 只画「体积散射」材质分区（C-4：`scatter_strength > 0 && thickness > 0`）。
    ///
    /// 供散射 LUT pre-pass 复用整条 draw 链（顶点/实例绑定、材质分区、变体
    /// pipeline 切换），但每个材质分区在绑管线前先按**分区自己的材质**过滤——
    /// 与透明段归属的判定（`mesh_transmission` 逐材质）同一口径：散射写在
    /// 资产材质上，批次里混入的非散射分区直接跳过。`false` 时行为与
    /// [`Self::draw_group_range`] 完全一致（主链零改动）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_group_range_filtered(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        groups: &[DrawGroup],
        transparent: bool,
        use_variants: bool,
        keep_default_material: bool,
        only_scatter_volume: bool,
        filter: PartFilter,
    ) -> (u32, u32) {
        use crate::shader_variants::VariantKey;
        let stride = std::mem::size_of::<InstanceRaw>() as u64;
        let mut draw_calls = 0u32;
        let mut instances = 0u32;
        // 当前已绑定的 pipeline 状态：(变体 key, 是否双面, 图元形态)；避免重复 set。
        //
        // **图元形态必须进状态**：点/线网格走的是独立的 `point_pipeline` /
        // `line_pipeline`，它们和三角管线是三条不同的管线。旧实现只记
        // `(变体, 双面)`，点线网格绑完管线后把状态写成 `(None, false)` ——
        // 紧随其后的**实心三角网格**判等通过（`want=None`、`double_sided=false`）
        // 于是不重设 pipeline，继续用上一条线管线绘制，整片网格变成线框。
        // `MeshPrimitiveModes` 就是被这个缺陷全画成线条的（body 60.87）。
        let mut current_state: (Option<VariantKey>, bool, PolyKind) =
            (None, false, PolyKind::Triangles);
        let main_pipeline = if transparent {
            &self.transparent_culled_pipeline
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
                    // 材质变体：按该网格所属资产当前选中的变体取这一段的材质。
                    None => part
                        .material_for(self.variant_of(*key))
                        .with_surface(*surface),
                };
                // 分区级过滤：只提交属于当前绘制段的材质分区。
                // 分类取**真实材质**（keep_default_material 绑的 Default 不能代表分段归属）。
                let actual = self.material_cache.get(material_key);
                let part_class = actual.map_or(PartClass::Opaque, |m| m.part_class);
                if !filter.allows(part_class, gpu.has_blend_part) {
                    continue;
                }
                // depth-prepass 用默认材质绘制，但混合网格的毛发分区要跳过（由毛发预通道画）。
                if keep_default_material && actual.is_some_and(|m| m.hair) {
                    continue;
                }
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
                // H0：毛发分区只走独立毛发管线（混合网格由 Hair 段单独绘制）。
                if material.hair {
                    continue;
                }
                // C-4：散射 LUT pre-pass 只画体积散射分区。按分区材质的
                // variant_key 位判（`SCATTER_FS` 在材质装入时由 scatter_strength>0
                // 决定），非散射分区零 draw。
                if only_scatter_volume && !material.variant_key.has(VariantKey::SCATTER_FS) {
                    continue;
                }
                // 扩展贴图变体：按材质的 variant_key 切 pipeline。
                // NONE → 主 pipeline（零迁移路径）；非 NONE → 预热好的变体 pipeline。
                // group0/2/3 的 layout 与变体一致，无需重绑；只有 group1 换 bind group。
                // B3：顶点色是**网格**属性，材质的 key 里没有它。draw 时把它 OR 上去，
                // 变体的 bind group 集合不变（这两位不挂贴图），所以 bind group 照旧复用。
                let vk = material
                    .variant_key
                    .with_vertex_color_fs(gpu.vertex_color)
                    // C-5：非三角 + 无 NORMAL 的网格整条光照链不走。
                    .with_no_normal_unlit_fs(gpu.no_normal_unlit);
                let want = if use_variants && vk.needs_variant() {
                    Some(vk)
                } else {
                    None
                };
                // 双面不透明材质走 cull=None 管线；透明管线本身已 cull=None，无需再切。
                // depth-only pass（keep_default_material）统一用默认材质，也不切双面。
                //
                // 旧判定把「要走变体」当成了「不用双面管线」（末尾把 want 也并进了条件），
                // 于是**任何**挂了变体扩展的双面材质都被背面剔除：
                //   - `DiffuseTransmissionTest` 的 20 块薄板（`doubleSided` + 背面朝相机）
                //     → 因子 > 0 的四列整列消失；
                //   - `AnisotropyRotationTest`（圆柱缝里的背面）197 点、
                //     `SheenCloth`（布料内侧背光面）403 点、`ToyCar` 2 点。
                // 「双面」是材质属性，「要不要变体」是着色路径，两者正交 —— 这里
                // 不再让 `want` 参与判定。双面材质的背面不再被剔除后，`cull=None`
                // 会让它参与光栅化、与正面做深度竞争，斜率大的边缘有 1 LSB 抖动
                // （R1 实测 597 点 δ=1），那是双面渲染的固有代价，不是回归。
                // 剔除口径对齐参考 `renderer.js:2282-2290`：只认 `material.doubleSided`，
                // 与「是不是透射段」无关。半透明不再无条件不剔除 —— 没有声明
                // `doubleSided` 的透射玻璃若两面都画，背面片元会盖住正面，
                // `uv` / `baseColor` 采样整体偏到另一层几何（glTF logo 消失）。
                let double_sided = !keep_default_material && material.double_sided;
                // 阶段 C：点/线图元强制走专用 pipeline（无扩展贴图变体概念）。
                // depth-only pass（shadow/prepass）的目标格式与 HDR 管线不兼容，
                // 那里沿用主 pipeline 的默认行为，不切非三角管线。
                //
                // 形态与 `(变体, 双面)` 一起构成 pipeline 身份：住进 `current_state`
                // 之后，三角网格紧跟点线网格也能正确重设（见上面的说明）。
                let poly = poly_kind(gpu.primitive_mode, keep_default_material);
                // C-5：非三角 + 无法线的网格走**光照链被截掉**的变体源码，
                // 而 `point_pipeline` / `line_pipeline` 绑的是主 shader（完整
                // 光照），拿不到那套源码。所以这类网格必须用变体缓存里按
                // 变体键建的点/线 pipeline。其余点线网格（自带 NORMAL 或
                // 有法线的三角网格）照旧走全局那两条。
                let variant_nontri = match poly {
                    PolyKind::Triangles => None,
                    _ => want.and_then(|vk| self.variant_pipelines.nontri_pipeline(vk, poly)),
                };
                if (want, double_sided, poly) != current_state {
                    let pipe = match (variant_nontri, poly) {
                        (Some(p), _) => p,
                        (None, PolyKind::Points) => &self.point_pipeline,
                        (None, PolyKind::Lines) => &self.line_pipeline,
                        (None, PolyKind::Triangles) => match want {
                            // 透明段分两种：声明 doubleSided 的沿用不剔除的透明管线，
                            // 未声明的走剔除背面的透明管线（与参考剔除口径一致）。
                            None if transparent && double_sided => &self.transparent_pipeline,
                            None if transparent => &self.transparent_culled_pipeline,
                            None if double_sided => &self.double_sided_pipeline,
                            None => main_pipeline,
                            Some(vk) => {
                                let variant = if transparent && double_sided {
                                    self.variant_pipelines.get_transparent_pipeline(vk)
                                } else if transparent {
                                    self.variant_pipelines.get_transparent_culled_pipeline(vk)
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
                    current_state = (want, double_sided, poly);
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

    /// H1：独立毛发管线的绘制提交。语义与 [`Self::draw_group_range`] 同构，
    /// 区别是管线固定为 `hair_pipeline`（入口已由调用方 `set_pipeline`）。
    pub(crate) fn draw_hair_range(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        groups: &[DrawGroup],
    ) -> (u32, u32) {
        let stride = std::mem::size_of::<InstanceRaw>() as u64;
        let mut draw_calls = 0u32;
        let mut instances = 0u32;
        for (key, range, surface, scene_material) in groups {
            let Some(gpu) = self.mesh_cache.get(*key) else {
                continue;
            };
            let batch = instance_count(range);
            pass.set_vertex_buffer(0, gpu.vertex_buffer.slice(..));
            pass.set_vertex_buffer(
                1,
                self.instance_buffer
                    .slice(range.start as u64 * stride..range.end as u64 * stride),
            );
            pass.set_index_buffer(gpu.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            for part in &gpu.parts {
                let material_key = match scene_material {
                    Some(material) => MaterialKey::Scene(*material),
                    None => part
                        .material_for(self.variant_of(*key))
                        .with_surface(*surface),
                };
                let material = self
                    .material_cache
                    .get(material_key)
                    .or_else(|| self.material_cache.get(MaterialKey::Default));
                let Some(material) = material else {
                    continue;
                };
                if !material.hair {
                    continue;
                }
                pass.set_bind_group(1, &material.hair_bind_group, &[]);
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

    /// 该网格当前选中的材质变体序号（`KHR_materials_variants`）。
    ///
    /// 只有资产网格有变体；程序化图元（`MeshRef::Primitive` 一类）永远 `None`。
    /// 一次 draw 里每个分段都要问一遍，所以这是个纯查表 —— 不重建网格、不重建材质。
    pub(crate) fn variant_of(&self, key: r3e_core::MeshRef) -> Option<u16> {
        match key {
            r3e_core::MeshRef::Asset { asset, .. } => {
                self.material_variant_selection.get(&asset).copied()
            }
            _ => None,
        }
    }

    /// 收齐本帧要用到的材质并建好 bind group（默认材质也要有一份）。
    pub(crate) fn prepare_materials(&mut self, groups: &[DrawGroup]) {
        let mut keys: Vec<MaterialKey> = vec![MaterialKey::Default];
        // B3/C-5：网格决定的变体位（顶点色 / 非三角无光照）需要额外一份
        // 「材质 key × 网格位」的变体 pipeline。单独收集是因为预热循环只认
        // 材质缓存里的 key，网格位进不去。
        let mut mesh_bits: Vec<(MaterialKey, (bool, bool))> = Vec::new();
        for (key, _, surface, scene_material) in groups {
            let Some(gpu) = self.mesh_cache.get(*key) else {
                continue;
            };
            for part in &gpu.parts {
                // 网格分区材质 + 物件级覆盖 → 本批次真正要绑的材质键。
                // S4-A：批次带场景材质时由它整份取代，网格资产材质不参与。
                let material = match scene_material {
                    Some(material) => MaterialKey::Scene(*material),
                    None => part
                        .material_for(self.variant_of(*key))
                        .with_surface(*surface),
                };
                if !keys.contains(&material) {
                    keys.push(material);
                }
                // 一个网格可能同时命中两位（带顶点色的线网格），两位要**一起**预热，
                // 因为 draw 阶段是把两位同时 OR 到材质 key 上再取管线的。
                // `material` 这里是缓存键，材质真身要等 `ensure` 之后才拿得到，
                // 所以只记键与网格位，位在下面按材质的 `variant_key` 再合。
                if (gpu.vertex_color || gpu.no_normal_unlit)
                    && !mesh_bits.contains(&(material, (gpu.vertex_color, gpu.no_normal_unlit)))
                {
                    mesh_bits.push((material, (gpu.vertex_color, gpu.no_normal_unlit)));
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

        // B3/C-5：网格位变体。group1 必须用**该材质真正建 bind group 时用的那个
        // layout 实例**（有变体用变体 layout，没有就用主 layout）——
        // 换成结构相同的另一个实例，wgpu 仍会判为不兼容。
        //
        // 顶点色位 / 无光照位都只在**源码**里改几行、不增删纹理声明，
        // 所以它们不改变 `material_bindings` 的形状：layout 按材质自己的
        // `variant_key` 取，与 draw 时取 bind group 用的那个完全同一个。
        for (key, (vertex_color, no_normal_unlit)) in mesh_bits {
            let Some(material) = self.material_cache.get(key) else {
                continue;
            };
            let base = material.variant_key;
            let vk = base
                .with_vertex_color_fs(vertex_color)
                .with_no_normal_unlit_fs(no_normal_unlit);
            let layout = if base.needs_variant() {
                self.material_cache.variant_layout(base)
            } else {
                Some(&self.material_cache.layout)
            };
            let Some(layout) = layout.cloned() else {
                continue;
            };
            // `get_or_create` 一次建齐主 / 半透明 / 双面三份，故一条路径足够。
            let _ = self.variant_pipelines.pipeline(&self.device, vk, &layout);
        }
    }
}

#[cfg(test)]
mod poly_kind_tests {
    use super::*;

    /// glTF `primitive.mode` 的 GL 枚举到形态管线的完整映射。
    ///
    /// 0 = POINTS；1/2/3 = LINES/LINE_LOOP/LINE_STRIP；4/5/6 = TRIANGLES 及其
    /// strip/fan。越界值（GL 无定义）按三角兜底，与原实现的 `mode <= 3` 判定等价。
    #[test]
    fn every_gl_mode_maps_to_its_pipeline() {
        assert_eq!(poly_kind(0, false), PolyKind::Points);
        for mode in 1..=3u8 {
            assert_eq!(poly_kind(mode, false), PolyKind::Lines, "mode {mode} 是线");
        }
        for mode in 4..=6u8 {
            assert_eq!(
                poly_kind(mode, false),
                PolyKind::Triangles,
                "mode {mode} 是三角"
            );
        }
        assert_eq!(poly_kind(255, false), PolyKind::Triangles);
    }

    /// depth-only pass（shadow / prepass）的目标格式与点线 HDR 管线不兼容，
    /// 无论 mode 是什么都必须落回三角主管线 —— 否则阴影通道会绑错 pipeline。
    #[test]
    fn depth_only_pass_never_switches_to_point_or_line() {
        for mode in 0..=8u8 {
            assert_eq!(
                poly_kind(mode, true),
                PolyKind::Triangles,
                "keep_default_material 下 mode {mode} 也要走三角管线"
            );
        }
    }

    /// 缺陷回归：三角网格紧跟点线网格时必须被判定为「状态变了」。
    ///
    /// 旧实现的状态只有 `(变体, 双面)`，点线网格写完状态后三角网格判等为真，
    /// 不重设 pipeline → 三角网格被线管线画成线框（`MeshPrimitiveModes` 全白）。
    /// 现在形态进状态，`Triangles != Lines/Points` 必然触发重设。
    #[test]
    fn triangle_after_line_is_a_state_change() {
        use crate::shader_variants::VariantKey;
        let line_state: (Option<VariantKey>, bool, PolyKind) = (None, false, PolyKind::Lines);
        let point_state: (Option<VariantKey>, bool, PolyKind) = (None, false, PolyKind::Points);
        let triangle = poly_kind(4, false);
        assert_ne!((None, false, triangle), line_state);
        assert_ne!((None, false, triangle), point_state);
        // 两个点线网格之间（形态相同）则不需要重设。
        assert_eq!((None, false, poly_kind(2, false)), line_state);
    }

    #[test]
    fn part_filter_routes_parts_to_their_own_segment() {
        // 混合网格里的不透明分区不得在 BLEND 段重画（双面无深度写的块状暗斑根因）。
        assert!(!PartFilter::Blend.allows(PartClass::Opaque, true));
        // 纯不透明网格因节点色透明进混合段时仍要画出来。
        assert!(PartFilter::Blend.allows(PartClass::Opaque, false));
        assert!(PartFilter::Opaque.allows(PartClass::Opaque, true));
        assert!(!PartFilter::Opaque.allows(PartClass::Invisible, true));
        assert!(!PartFilter::Opaque.allows(PartClass::Blend, true));
        assert!(!PartFilter::Transmission.allows(PartClass::Opaque, true));
        assert!(PartFilter::Visible.allows(PartClass::Blend, true));
        assert!(!PartFilter::Visible.allows(PartClass::Invisible, true));
    }
}
