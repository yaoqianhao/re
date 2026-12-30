use super::*;
use crate::mesh::{self, InstanceRaw};
use crate::pbr::SurfaceKey;
use crate::transparency;
use glam::{Mat4, Vec4};
use r3e_core::{Aabb, CasterTree, Frustum, MeshRef, Scene, Sh9};
use std::collections::HashMap;
/// 批次键：网格 + 物件级 PBR 材质 + 场景材质（别名压平 `type_complexity`）。
type GroupKey = (
    MeshRef,
    Option<SurfaceKey>,
    Option<crate::pbr::SceneMaterialKey>,
);
/// 实例所属的绘制段。顺序即摊平顺序，必须与 `InstancePlan` 的三个起点一致。
/// `Blend` 在 snapshot 之前合成、`Transmission` 在之后画并采样它（旧实现把 BLEND 错放进后者）。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Segment {
    Opaque,
    Hair,
    Blend,
    Transmission,
}
/// 分桶键：批次键三元组 + 所属绘制段；平铺写法让两侧键构造一致（见 GroupKey）。
type BucketKey = (
    MeshRef,
    Option<SurfaceKey>,
    Option<crate::pbr::SceneMaterialKey>,
    Segment,
);
impl Renderer {
    /// 把场景里可见的物件整理成按 `MeshRef` 分组的实例区间，并上传到 GPU。
    /// 返回值供阴影通道生成光源相机。
    pub(crate) fn prepare_instances(
        &mut self,
        scene: &Scene,
        view: &crate::view::ViewFilter,
        light: &r3e_core::Light,
    ) -> InstancePlan {
        // 材质变体只拷已选资产（没选的按默认材质画）；随后更新相机 / 光照 uniform。
        self.material_variant_selection = scene.material_variant_selections();
        // 多视图：逐视图渲染期间 `active_camera` 返回该视图相机并带视口宽高比。
        let camera = self.active_camera(scene);
        // P5 / B4：每帧重新收集 morph 实例表（每实例 MORPH_SLOT_CAPACITY 权重 + 序号字）
        self.morph_instance_weights.clear();
        self.morph_instance_slots.clear();
        // 环境探针：场景里写了 `environment` 才启用；球谐只在配置真变了时重投影
        let environment = scene.environment.map(|e| e.sanitized());
        if environment != self.env_cache {
            self.env_cache = environment;
            self.env_sh = match environment {
                Some(env) => Sh9::project(&env),
                None => Sh9::default(),
            };
            self.env_builds += 1;
        }
        let env = environment.unwrap_or_default();
        // 扩展二十三：配了 HDR 探针时，漫反射系数换成探针投影出的辐照度；
        // 否则维持 `environment` 段（或全零）—— 未配探针时这条路径与扩展十二逐字节相同。
        let sh_source = match self.env_probe.as_ref() {
            Some(probe) => probe.irradiance,
            None => self.env_sh,
        };
        let rotation = self.env_probe.as_ref().and_then(|p| p.env_rotation);
        let sh = crate::envprobe::pack_sh(sh_source, rotation);
        let probe = self.env_probe.as_ref().map(|p| p.stats).unwrap_or_default();
        let probe_uniform = [
            if probe.active { 1.0 } else { 0.0 },
            probe.mip_levels as f32,
            probe.intensity,
            probe.face_size as f32,
        ];
        let mut uniform = CameraUniform {
            view_proj: camera.view_projection().to_cols_array_2d(),
            inv_view_proj: camera.view_projection().inverse().to_cols_array_2d(),
            camera_pos: [camera.position.x, camera.position.y, camera.position.z, 1.0],
            light_dir: [light.direction.x, light.direction.y, light.direction.z, 0.0],
            light_color: [light.color.x, light.color.y, light.color.z, light.intensity],
            ambient: [light.ambient.x, light.ambient.y, light.ambient.z, 1.0],
            env_zenith: [
                env.sky_zenith[0],
                env.sky_zenith[1],
                env.sky_zenith[2],
                env.intensity,
            ],
            // w 位就是「本帧用哪套环境光」的开关：0 = 退回常数 ambient
            env_horizon: [
                env.sky_horizon[0],
                env.sky_horizon[1],
                env.sky_horizon[2],
                f32::from(u8::from(environment.is_some() || rotation.is_some())),
            ],
            env_ground: [env.ground[0], env.ground[1], env.ground[2], 0.0],
            env_sun: [
                env.sun_color[0] * env.sun_intensity,
                env.sun_color[1] * env.sun_intensity,
                env.sun_color[2] * env.sun_intensity,
                0.0,
            ],
            env_sun_dir: [env.sun_dir[0], env.sun_dir[1], env.sun_dir[2], 0.0],
            env_sh: sh,
            env_probe: probe_uniform,
            // L3 场景雾：缺段 / mode=none 时 mode 编号 0 → 着色器整段跳过。
            fog_color: [
                scene.fog.map(|f| f.color[0]).unwrap_or(0.5),
                scene.fog.map(|f| f.color[1]).unwrap_or(0.6),
                scene.fog.map(|f| f.color[2]).unwrap_or(0.7),
                scene.fog.map(|f| f.mode.as_index() as f32).unwrap_or(0.0),
            ],
            fog_params: [
                scene.fog.map(|f| f.near).unwrap_or(3.0),
                scene.fog.map(|f| f.far).unwrap_or(60.0),
                scene.fog.map(|f| f.density).unwrap_or(0.025),
                scene.fog.map(|f| f.falloff).unwrap_or(2.0),
            ],
            fog_extinction: [
                scene.fog.map(|f| f.extinction_color[0]).unwrap_or(0.0),
                scene.fog.map(|f| f.extinction_color[1]).unwrap_or(0.0),
                scene.fog.map(|f| f.extinction_color[2]).unwrap_or(0.0),
                scene.fog.map(|f| f.height).unwrap_or(0.0),
            ],
            // B6 L3 雾体积：打包场景体积表（关闭态过滤，超过 MAX_FOG_VOLUMES 截断）。
            fog_volume_count: super::pack_fog_volumes(&scene.fog_volumes).0,
            fog_volumes: super::pack_fog_volumes(&scene.fog_volumes).1,
            // 动态消融：x = 场景时间（秒），material.edge.w>0 时据此自动推进阈值。
            frame_time: [
                scene.time.max(0.0),
                self.size.0 as f32,
                self.size.1 as f32,
                0.0,
            ],
            // G4-P1：局部探针数组。data[i] = [px,py,pz,radius, intensity,lodBias,_,_]
            // → shader 的 2 个 vec4。probe_data 为空时 probe_meta.x=0 → 走旧单探针路径。
            probe_meta: [self.probe_data.len() as f32, 0.0, 0.0, 0.0],
            probes: {
                let mut packed = [[0.0_f32; 4]; 16];
                for (slot, d) in self.probe_data.iter().take(8).enumerate() {
                    packed[slot * 2] = [d[0], d[1], d[2], d[3]];
                    packed[slot * 2 + 1] = [d[4], d[5], 0.0, 0.0];
                }
                packed
            },
            // G4-P3：平面反射由 render pass 在写 uniform 前填充（此处先零值，
            // 保证老场景走旧路径逐像素一致）。
            planar_meta: [0.0; 4],
            planar_params: [[0.0; 4]; 4],
            planar_extra: [[0.0; 4]; 4],
            planar_view_proj: [[0.0; 16]; 4],
            // G4-P4：反射增强（全缺省 0 → 逐像素旧行为）。
            reflection_enhance: [
                scene.reflection_enhancements.leak_clamp,
                scene.reflection_enhancements.grazing_boost,
                scene.reflection_enhancements.temporal_alpha,
                0.0,
            ],
            // PBR 第一阶段：物理正确性补齐（缺省全 0 → 逐像素旧行为）。
            pbr_improve: [
                scene.pbr_improvements.multiscatter,
                scene.pbr_improvements.burley_diffuse,
                scene.pbr_improvements.brdf_lut,
                scene.pbr_improvements.diffuse_clamp,
            ],
            // 自发光/透射合成增强（缺省全 0 → 逐像素旧行为）。
            emissive_composite: [
                scene.emissive_compositing.albedo_blend,
                scene.emissive_compositing.emissive_boost,
                0.0,
                0.0,
            ],
            scatter_lut: [0.0; 4],
        };
        self.last_camera_uniform = uniform;
        self.write_camera_uniforms(&mut uniform, scene);
        // 分组键：网格 + 物件级 PBR 材质 + 是否半透明。内置网格与资产网格统一处理。
        //
        // 扩展十九：半透明的判定 = 节点颜色 alpha × 网格材质 alpha（两者都可能 < 1）。
        // 半透明键集中在 `transparent_keys`，排到所有不透明键之后 —— 于是
        // `groups` 天然形成「不透明段 + 半透明段」，绘制时只需切换一次管线。
        //
        // 扩展二十七：单次遍历 + 分桶，取代旧「键数 × 节点数」重复过滤。
        // 桶内保持场景迭代序、键保持首次出现序且不透明在前，`groups` 逐项与旧实现相同。
        let mut opaque_keys: Vec<GroupKey> = Vec::new();
        let mut hair_keys: Vec<GroupKey> = Vec::new();
        // BLEND 段：`alphaMode = BLEND` 的批次必须在 snapshot 拷贝之前混进 HDR
        // （参考 `renderer.js:1140-1200` 把 opaque 和 BLEND 一起画进
        // `opaqueFramebuffer`），否则透射采样看不到它们。
        let mut blend_keys: Vec<GroupKey> = Vec::new();
        let mut transparent_keys: Vec<GroupKey> = Vec::new();
        // 桶键带「段」标志：同一 (网格, 材质) 可能同时落在不透明段与半透明段，两段各自成桶。
        let mut buckets: HashMap<BucketKey, Vec<u32>> = HashMap::new();
        // 全部待摊平实例，按场景迭代顺序；桶里只存下标，两段共享同一份实例数据
        let mut staged_all: Vec<StagedInstance> = Vec::new();
        // 扩展三十六 / B3-2：本帧被形变的实例数、权重非零但没拿到名额的实例数
        let (mut morph_instances, mut morph_overflow) = (0u32, 0u32);
        // 扩展三十八：其中互斥组超预算、权重被归一化过的实例数（0 = 没人超预算）
        let mut morph_normalized = 0u32;
        // 扩展三十八：本帧逐形状剔除余量合计（世界单位），进 `RenderStats`
        let mut morph_cull_inflate = 0.0f32;
        // 扩展四十：被逐实例形状掩码整段摘掉形变的实例数（`morph_count` 写 0 的那批）
        let mut morph_masked = 0u32;
        // 扩展四十：被掩码挡在门外的非零权重槽合计（省下的形变乘加组数）
        let mut morph_masked_shapes = 0u32;
        // 一个待摊平实例：实例数据 + 阴影用包围盒 + 归属节点 + 半透明排序深度
        struct StagedInstance {
            instance: InstanceRaw,
            bounds: Aabb,
            node: r3e_core::NodeId,
            depth: f32,
        }
        // 每帧重算关节槽位：同一块 storage buffer 按实例依次排布（P4）
        self.joint_scratch.clear();
        let mut joint_overflow = 0usize;
        // 阶段三 A：先用 6 个视锥平面过一遍节点，被剔除的实例不占实例槽位、也不占关节槽位
        let frustum = Frustum::from_view_projection(&camera.view_projection());
        let mut culled = 0u32;
        let mut cull_unknown = 0u32;
        // 扩展二十二：遮挡剔除。判定用的是**上一轮**读回的金字塔（滞后几帧），未就绪时跳过。
        let occlusion_settings = scene.occlusion.sanitized();
        let occlusion_ready = occlusion_settings.enabled && self.occlusion.pyramid().is_some();
        let view_projection = camera.view_projection();
        let (screen_width, screen_height) = self.size;
        // 阶段 D：把「所有可见（含被视锥剔除）物件」的包围盒并起来，
        // 交给阴影通道拟合正交相机 —— 阴影要考虑镜头外的遮挡物，
        // 所以这里统计在剔除判断之前。
        let mut scene_bounds: Option<Aabb> = None;
        // 第一遍的中间态：判剔除 + 构造实例所需的全部信息。
        // 存下来是为了第二遍不必回查场景（树节点下标也算好了）。
        struct PreparedNode {
            id: r3e_core::NodeId,
            /// 场景树节点下标；`None` = 节点不在树里（不该发生，按保留处理）
            tree_slot: Option<usize>,
            /// 世界包围盒；`None` = 网格没有 AABB（fail-open，永不剔除）
            world: Option<Aabb>,
            key: (
                MeshRef,
                Option<SurfaceKey>,
                Option<crate::pbr::SceneMaterialKey>,
            ),
            /// M1：渲染用的实例变换（蒙皮网格 = 实体组装矩阵，静态网格 = 节点世界矩阵）。
            /// 包围盒、半透明深度、`InstanceRaw.model` 三处都吃这一份，口径不许分叉。
            model_matrix: Mat4,
            color: Vec4,
            /// 该网格的形变登记（无形状为 `None`），第二遍填进 `InstanceRaw`。
            morph: Option<MeshMorph>,
            /// 扩展四十二：裁剪并打包好的形状槽列表（槽序权重 + 序号字 + 槽数）。
            /// 与 `morph` 同生共死 —— `morph` 为 `None` 时这里是全 0。
            upload: MorphUpload,
        }
        // 扩展二十九：视锥剔除从「逐实例判定」升级成「按子树预筛」，复用扩展二十五
        // 在阴影通道验证过的 `CasterTree` 套路。办法是把原来的单遍拆成两遍：
        //   第一遍只收集 —— 算世界包围盒、并进 `scene_bounds`、把盒写回层级树节点。
        //     这一遍**不看视锥**：子树盒要等所有实例的盒都写进去才聚合得出来。
        //   第二遍才判视锥 —— 拿掩码，被整枝剪掉的实例连一次 AABB 测试都不做。
        // 中间态 `prepared` 保持场景迭代顺序，所以桶内顺序、键的首次出现顺序与
        // 单遍实现逐个相同，摊平出来的 `groups` 与像素基线都不动。
        let mut prepared: Vec<PreparedNode> = Vec::with_capacity(scene.len());
        self.sync_cull_layout(scene);
        let tree_len = self.cull_tree.as_ref().map_or(0, CasterTree::len);
        if self.cull_node_bounds.len() != tree_len {
            self.cull_node_bounds.resize(tree_len, Aabb::EMPTY);
            self.cull_node_casts.resize(tree_len, 0);
        }
        for bounds in self.cull_node_bounds.iter_mut() {
            *bounds = Aabb::EMPTY;
        }
        for casts in self.cull_node_casts.iter_mut() {
            *casts = 0;
        }
        for node in scene.iter() {
            if !view.node_visible(node) {
                continue;
            }
            // M1：蒙皮实例统一组装成 `实体现在 · 实体绑定时⁻¹ · 网格绑定时`；
            // 实体不动时退化为网格静止变换（逐位不变），脚本 set_pos 写的是实体根。
            let model_matrix = match scene.skin_of(node.id) {
                Some(skin) => {
                    let entity_now = skin.entity.and_then(|e| scene.get(e).map(|n| n.world));
                    skin.model_world(entity_now, node.world)
                }
                None => node.world,
            };
            // S4-A：物件引用了场景材质表里的材质时，它整份取代网格资产材质与
            // 物件级覆盖，所以此时把 surface 抹掉 —— 留着只会让同一份材质按
            // 「永远被忽略的 metallic/roughness」拆成多个批次，画面完全一样。
            let scene_material = scene.node_scene_material(node.id).map(|decl| {
                // D4：runtime 覆盖的通道随 key 携带（但 channels 不参与身份），
                // 于 ensure() 命中时原地写 buffer，不重建 bind group。
                // D6：质量档位限流。按槽位优先级截断活跃通道，低档位省 shader ALU。
                let anim = scene
                    .effective_material_animations(&decl.name)
                    .map(|a| a.capped(scene.dynamics_channel_budget));
                crate::pbr::SceneMaterialKey::new_with_override(
                    decl,
                    scene.texture_base_dir.as_deref(),
                    anim,
                )
                .with_triggers(scene.material_trigger_times(&decl.name))
            });
            let surface = node.material.map(SurfaceKey::new);
            let surface = if scene_material.is_some() {
                None
            } else {
                surface
            };
            let key = (node.mesh, surface, scene_material);
            // 扩展三十八：形变权重每帧只在这里定一次 —— 互斥归一化出的是**副本**，
            // 场景里的权重保持不变（脚本写 1.0 读回还是 1.0，只有着色器吃到 0.5）。
            // 扩展四十：形状掩码也在这里一次定下来。归一层已经把掩码外的槽位清 0，
            // 所以「剔除用的权重」与「着色器吃到的权重」仍然是同一份。
            let (morph, morph_weights, morph_scaled, upload, masked_slots) = {
                let registered = self.mesh_cache.morph_of(node.mesh);
                match scene.morph_of(node.id) {
                    Some(instance) => {
                        let (weights, scaled) = instance.normalized_weights();
                        // 扩展四十二：槽列表按「网格真有几个形状」裁剪后再打包。
                        // 脚本里实例可能启用了网格并不存在的形状序号，这些槽不占
                        // 带宽也不进循环 —— 位图方案下它们只是「亮着但无表可读」。
                        let (upload, masked) = match registered {
                            Some(m) => (
                                morph_upload(instance, m.count as usize),
                                // 网格没登记形状时没有形变表可省，这个读数只对
                                // 「有表却被掩码挡在槽外」的形状有意义
                                instance.masked_nonzero_count(),
                            ),
                            None => (MorphUpload::zero(), 0),
                        };
                        (registered, weights, scaled, upload, masked)
                    }
                    None => (
                        registered,
                        [0.0; r3e_core::MAX_MORPH_TARGETS],
                        false,
                        // 没有实例绑定时权重本来就是全 0，「被掩掉的槽」无从谈起
                        MorphUpload::zero(),
                        0,
                    ),
                }
            };
            if morph_scaled && morph.is_some_and(|m| m.count > 0) {
                morph_normalized += 1;
            }
            // 扩展四十：掩码把形状集关空 → 这个实例整段摘掉形变。
            //
            // 这是掩码唯一的「硬」收益：`morph_count` 写 0 后着色器在
            // `imeta.w == 0` 处直接返回，连 8 次权重比较都不做。权重置 0 做不到
            // 这一点 —— 那是「算了再乘 0」。半掩的实例仍走完整路径（形状集是
            // 动态索引的，跳着取反而更贵），收益体现在这一格权重被归一化清 0。
            let morph = if morph.is_some_and(|m| m.count > 0) && upload.count == 0 {
                morph_masked += 1;
                morph_masked_shapes += masked_slots;
                None
            } else {
                morph_masked_shapes += masked_slots;
                morph
            };
            let world_bounds = match self.mesh_cache.bounds(node.mesh) {
                Some(local) => {
                    // 蒙皮网格的形变会跑出静止姿态包围盒，按比例留余量再测
                    let world = local.transformed(&model_matrix);
                    let world = if scene.skin_of(node.id).is_some() {
                        world.inflate_relative(SKIN_CULL_MARGIN)
                    } else {
                        world
                    };
                    // 扩展三十六 / 三十八：形变外扩按逐形状「位移 × |权重|」求和 × 最大轴向缩放；
                    // 权重全 0 时零额外代价，逐形状求和比「最长位移 × 峰值权重」更紧。
                    let world = match morph {
                        Some(morph) if morph.max_displacement > 0.0 => {
                            let inflate = morph.cull_inflate_weights(
                                &morph_weights,
                                max_axis_scale(&model_matrix),
                            );
                            if inflate > 0.0 {
                                morph_cull_inflate += inflate;
                                world.inflate(inflate)
                            } else {
                                world
                            }
                        }
                        _ => world,
                    };
                    scene_bounds = Some(match scene_bounds {
                        Some(b) => b.union(&world),
                        None => world,
                    });
                    Some(world)
                }
                // 拿不到包围盒就不剔除（fail-open），宁可多画也不让物件凭空消失
                None => {
                    cull_unknown += 1;
                    None
                }
            };
            // 写回层级树：缺盒的实例按 fail-open 巨盒登记 —— 它所在的那整枝都不能被
            // 预筛剪掉，与逐实例实现里「拿不到包围盒就不剔」是同一句话。
            //
            // 注：r3e 没有「纯分组节点」这一说（`ObjectDesc.mesh` 缺省就是内置 cube，
            // `MeshRef` 也没有空变体），所以每个节点自身都至少有一个实例、都是 `casts=1`。
            let tree_slot = self.cull_slots.get(&node.id).copied();
            if let Some(tree_slot) = tree_slot {
                self.cull_node_bounds[tree_slot] =
                    world_bounds.unwrap_or_else(r3e_core::fail_open_bounds);
                self.cull_node_casts[tree_slot] = 1;
            }
            prepared.push(PreparedNode {
                id: node.id,
                tree_slot,
                world: world_bounds,
                key,
                model_matrix,
                color: node.color,
                morph,
                upload,
            });
        }
        // 树从他「全场景可见节点」的盒聚合出子树盒，自顶向下筛一遍
        let cull_plan = match self.cull_tree.as_mut() {
            Some(tree) => {
                tree.refresh(&self.cull_node_bounds, &self.cull_node_casts);
                Some(tree.plan_frustum(&frustum))
            }
            None => None,
        };
        let (cull_box_tests, cull_instance_tests, cull_pruned, cull_branch_pruned) =
            match &cull_plan {
                Some(plan) => (
                    plan.counts.box_tests,
                    plan.counts.instance_tests,
                    plan.counts.pruned,
                    plan.counts.branch_pruned,
                ),
                None => (0, 0, 0, 0),
            };
        // 扩展三十：遮挡剔除同样升级成按子树预筛，复用上面刚 refresh 过的那棵树
        // （同一帧、同一批盒，不必重建）。与视锥不同的是这里要额外证明「整枝跳过
        // 不误剔」：子树盒 B 判遮挡 ⇒ 任意子盒 A ⊆ B 也判遮挡（A 的屏幕矩形更小、
        // 最近深度更远，而阈值随最近深度单调），证明写在 `plan_occlusion` 文档里，
        // 差分测试 `plan_occlusion_matches_per_instance` 钉住两路径逐实例一致。
        // 金字塔没就绪（首帧 / 刚 resize / 开关关闭）时 `plan` 返回 `None`，
        // 下面整段退回逐实例 `test`，实例数与关闭该功能时逐个相同。
        let occlusion_plan = match (self.cull_tree.as_ref(), occlusion_ready) {
            (Some(tree), true) => self.occlusion.plan(
                &occlusion_settings,
                tree,
                &view_projection,
                screen_width,
                screen_height,
            ),
            _ => None,
        };
        if let Some(plan) = &occlusion_plan {
            // 记账在循环外做一次：`record_hierarchy` 要 `&mut self`，循环里还要读
            // 掩码，分开恰好避开了同时借用。
            self.occlusion.record_hierarchy(plan);
        }
        // 第二遍：判剔除 + 入桶
        for item in &prepared {
            // 层级预筛：拿不到掩码（树没建起来 / 节点不在表里）一律保留，宁可多画
            if let Some(plan) = &cull_plan {
                let keep = item
                    .tree_slot
                    .and_then(|slot| plan.mask.get(slot).copied())
                    .unwrap_or(true);
                if !keep {
                    culled += 1;
                    continue;
                }
            }
            let key = item.key;
            // 分类对齐参考 `renderer.js:755-825` 的三分：不透明 / BLEND / 透射。
            // `alphaMode = BLEND` 与透射是**两件事** —— BLEND 走普通混合、要在
            // snapshot 之前合成；透射要在 snapshot 之后（采样自己会成环）。
            #[rustfmt::skip]
            let material_transmission = self.mesh_cache.mesh_is_transmissive(key.0, item.key.2);
            // 节点色透明的实例，不透明分区提升为混合分区（材质级分区在 hair_support 判）。
            let factor_alpha = transparency::is_transparent(item.color.w);
            // P0：分区级分类（含 declares_blend / 分区透射 / 毛发 / 不可见分区）。
            let is_blend = factor_alpha && !material_transmission; // 含 declares_blend
            let segs = super::hair_support::classify_segments(
                &self.mesh_cache.provider,
                key.0,
                item.key.2,
                material_transmission,
                is_blend,
            );
            // 键顺序：不透明 → 毛发 → BLEND → 透射，各段内按首次出现
            for segment in segs.iter() {
                let bucket_keys = match segment {
                    Segment::Hair => &mut hair_keys,
                    Segment::Blend => &mut blend_keys,
                    Segment::Transmission => &mut transparent_keys,
                    Segment::Opaque => &mut opaque_keys,
                };
                if !bucket_keys.contains(&key) {
                    bucket_keys.push(key);
                }
            }
            let mut occluded = false;
            let world_bounds = item.world;
            // 扩展二十二 / 三十：视锥内还要再问一句「是不是被前面的东西挡满了」。
            // 只剔不透明批次：半透明物件不写深度，金字塔里根本没有它们的贡献，
            // 用不透明深度去剔半透明会让玻璃 / 水面整层凭空消失。
            //
            // 判定走层级预筛：掩码直接给出「这个节点的实例要不要画」，被整枝跳过的
            // 实例连 `project_aabb` 都不做。拿不到掩码（没建树 / 节点不在表里 /
            // 金字塔未就绪）才退回逐实例 `test` —— 缺 AABB 的节点在树里登记的是
            // fail-open 巨盒，掩码必为「照画」，与逐实例口径一致。
            if occlusion_ready {
                let culled_by_occlusion = match (&occlusion_plan, item.tree_slot) {
                    (Some(plan), Some(slot)) => !plan.keeps(slot),
                    // 树里没有这个节点：掩码无从查起，按可见处理
                    (Some(_), None) => false,
                    (None, _) => world_bounds.is_some_and(|world| {
                        self.occlusion.test(
                            &occlusion_settings,
                            &world,
                            &view_projection,
                            screen_width,
                            screen_height,
                        )
                    }),
                };
                if culled_by_occlusion {
                    // 同一实例还会进半透明段（半透明不写深度，金字塔里没有它的
                    // 贡献），所以这里只标记「不透明段不要它」，不整体丢弃
                    occluded = true;
                }
            }
            // 扩展二十四：阴影裁剪同样 fail-open —— 没有 AABB 的实例
            // 一律当成「可能在任何一级里」，绝不因为缺数据把影子弄丢。
            let caster_box = world_bounds.unwrap_or_else(r3e_core::fail_open_bounds);
            let color: Vec4 = item.color;
            let joint_base = match scene.skin_of(item.id) {
                Some(skin) if skin.is_solved() => {
                    let need = skin.joint_matrices.len();
                    if self.joint_scratch.len() + need > r3e_core::MAX_JOINT_MATRICES {
                        joint_overflow += need;
                        0
                    } else {
                        let base = self.joint_scratch.len() as u32;
                        for m in &skin.joint_matrices {
                            self.joint_scratch.push(m.to_cols_array());
                        }
                        base
                    }
                }
                _ => 0,
            };
            // 扩展三十八：权重在第一遍就已按互斥组归一化好，这里只做搬运 ——
            // 剔除用的盒与着色器吃到的权重必须是同一份，否则「两个表情各 1.0」
            // 的实例会按两倍位移外扩，盒大一圈、遮挡剔除白白失效。
            let morph = item.morph;
            let upload = &item.upload;
            // 扩展四十二：判据换成槽序权重（上传的那一份），与着色器同源 ——
            // 「网格真有形状」且「至少有非零权重」才进形变路径。
            let nonzero = upload.count > 0 && upload.weights.iter().any(|w| *w != 0.0);
            if nonzero {
                morph_instances += 1;
            }
            // P4-2：零权重实例不占名额；表满时只丢这个实例并计数（口径见 `morph_alloc`）。
            let mut morph_count = 0u32;
            let mut morph_offset = 0u32;
            let slots_used = self.morph_instance_weights.len() / r3e_core::MORPH_SLOT_CAPACITY;
            let reserved = morph_alloc::reserve(slots_used, mesh::MAX_MORPH_INSTANCES, nonzero);
            if let Some(offset) = reserved.offset {
                self.morph_instance_weights
                    .extend_from_slice(&upload.weights);
                self.morph_instance_slots.extend_from_slice(&upload.slots);
                morph_offset = offset;
                morph_count = upload.count;
            }
            morph_overflow += u32::from(reserved.overflow);
            debug_assert!(joint_base < 0x1_0000, "joint_base 超出 16 位打包范围");
            let meta_x = (morph_offset << 16) | (joint_base & 0xFFFF);
            let instance = InstanceRaw {
                model: item.model_matrix.to_cols_array_2d(),
                color: color.to_array(),
                meta_x,
                // 扩展三十六：形变登记（无形状时全 0，着色器看 morph_count = 0 直接跳过）
                morph_base: morph.map_or(0, |m| m.base),
                morph_stride: morph.map_or(0, |m| m.stride),
                // 扩展四十二：`morph_count` 现在是**槽数**（≤ 网格形状数），
                // 不是网格共有几个形状 —— 循环上界与槽列表长度必须一致。
                morph_count,
            };
            // 平移列就是实例的世界位置；用它到相机的距离平方当半透明排序键
            let depth =
                transparency::view_depth(item.model_matrix.w_axis.truncate(), camera.position);
            let slot = staged_all.len() as u32;
            staged_all.push(StagedInstance {
                instance,
                bounds: caster_box,
                node: item.id,
                depth,
            });
            // 扩展二十八：实例**只进自己那一段**的桶。段归属由节点自身的透明性决定，
            // 不再"两段各来一份"。批次键是 (网格, 材质)，不含透明度，段内又收"所有匹配
            // 该键的节点"，于是同一个网格若既有不透明物件又有玻璃物件，不透明段会把玻璃
            // 也当不透明画一遍、半透明段会把实心物件当玻璃再画一遍 —— 一份几何，两次绘制。
            // 这两条入桶语句保持单行：`instance_buckets_contract` 与
            // `frustum_cull_wiring` 都在源码里定位 `buckets.entry(` 这个动作
            // 本身（以及它所在分支的缩进），被 `cargo fmt` 折行会让它们失配。
            for segment in segs.iter() {
                if matches!(segment, Segment::Blend | Segment::Transmission) {
                    // 混合 / 透射物件不写深度，金字塔里没有它的贡献，因此永不被遮挡剔除
                    #[rustfmt::skip]
                    buckets.entry((key.0, key.1, key.2, segment)).or_default().push(slot);
                } else if !occluded {
                    #[rustfmt::skip]
                    buckets.entry((key.0, key.1, key.2, segment)).or_default().push(slot);
                }
            }
        }
        // 摊平：不透明 → 毛发 → BLEND → 透射。后两段都要按深度排序，各自攒批。
        let opaque_key_count = opaque_keys.len();
        let hair_key_count = hair_keys.len();
        let blend_key_count = blend_keys.len();
        let mut keys = opaque_keys;
        keys.extend(hair_keys);
        keys.extend(blend_keys);
        keys.extend(transparent_keys);
        let mut all: Vec<InstanceRaw> = Vec::new();
        let mut groups: Vec<DrawGroup> = Vec::new();
        // 扩展二十四：与实例缓冲同序的遮挡体包围盒，供阴影按级裁剪使用
        let mut caster_bounds: Vec<Aabb> = Vec::new();
        // 扩展二十五：与实例缓冲同序的节点 id —— 层级剔除靠它把实例挂回场景树
        let mut caster_nodes: Vec<r3e_core::NodeId> = Vec::new();
        // 半透明批次 (组内最远深度, 网格, 材质, 实例)：等全部实例算完后统一排序
        type TransparentBatch = (
            f32,
            MeshRef,
            Option<SurfaceKey>,
            Option<crate::pbr::SceneMaterialKey>,
            Vec<u32>,
        );
        let mut pending_transparent: Vec<TransparentBatch> = Vec::new();
        let mut pending_blend: Vec<TransparentBatch> = Vec::new();
        let mut hair_start: Option<usize> = None;
        for (index, entry) in keys.iter().enumerate() {
            if index == opaque_key_count && hair_start.is_none() {
                hair_start = Some(groups.len());
            }
            let segment = if index < opaque_key_count {
                Segment::Opaque
            } else if index < opaque_key_count + hair_key_count {
                Segment::Hair
            } else if index < opaque_key_count + hair_key_count + blend_key_count {
                Segment::Blend
            } else {
                Segment::Transmission
            };
            let (key, surface, scene_material) = *entry;
            let Some(order_list) = buckets.remove(&(key, surface, scene_material, segment)) else {
                continue;
            };
            if order_list.is_empty() {
                continue;
            }
            if matches!(segment, Segment::Blend | Segment::Transmission) {
                // 组间排序键 = 组内最远实例的深度：一次排序决定「哪个网格先画」，
                // 组内顺序则再按 `back_to_front` 排细
                let farthest = order_list.iter().fold(0.0_f32, |far, &slot| {
                    let depth = staged_all[slot as usize].depth;
                    far.max(if depth.is_nan() { f32::INFINITY } else { depth })
                });
                if segment == Segment::Blend {
                    pending_blend.push((farthest, key, surface, scene_material, order_list));
                } else {
                    pending_transparent.push((farthest, key, surface, scene_material, order_list));
                }
                continue;
            }
            let start = all.len() as u32;
            for slot in order_list {
                let item = &staged_all[slot as usize];
                all.push(item.instance);
                caster_bounds.push(item.bounds);
                caster_nodes.push(item.node);
            }
            if all.len() as u32 > start {
                groups.push((key, start..all.len() as u32, surface, scene_material));
            }
        }
        let mut hair_start = hair_start.unwrap_or(groups.len());
        // BLEND 段起点：不透明 + 毛发批次全部入组之后的位置
        let mut blend_start = groups.len();
        // 组间：远组先画（`total_cmp` 下降序，同深度保持首次出现顺序）
        pending_blend.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, key, surface, scene_material, order_list) in pending_blend {
            let start = all.len() as u32;
            let depths: Vec<f32> = order_list
                .iter()
                .map(|&slot| staged_all[slot as usize].depth)
                .collect();
            let order = transparency::back_to_front(&depths);
            for slot in order {
                let item = &staged_all[order_list[slot as usize] as usize];
                all.push(item.instance);
                caster_bounds.push(item.bounds);
                caster_nodes.push(item.node);
            }
            groups.push((key, start..all.len() as u32, surface, scene_material));
        }
        // 透射段起点：BLEND 批次全部入组之后的位置
        let mut transparent_start = groups.len();
        pending_transparent.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, key, surface, scene_material, order_list) in pending_transparent {
            let start = all.len() as u32;
            let depths: Vec<f32> = order_list
                .iter()
                .map(|&slot| staged_all[slot as usize].depth)
                .collect();
            let order = transparency::back_to_front(&depths);
            // 按「由远及近」的下标顺序把实例搬进实例缓冲
            for slot in order {
                let item = &staged_all[order_list[slot as usize] as usize];
                all.push(item.instance);
                caster_bounds.push(item.bounds);
                caster_nodes.push(item.node);
            }
            groups.push((key, start..all.len() as u32, surface, scene_material));
        }
        if joint_overflow > 0 {
            log::error!(
                "关节矩阵槽位不足（缺 {joint_overflow} 个，上限 {}），超出部分实例按非蒙皮绘制",
                r3e_core::MAX_JOINT_MATRICES
            );
        }
        if morph_overflow > 0 {
            log::warn!("形变实例表已满，{morph_overflow} 个非零权重实例本帧不做形变");
        }
        // 扩展三十二：关节矩阵也走脏段上传 —— 同一姿势的蒙皮物件（无动画的
        // 摆件、暂停的动画）每帧矩阵逐字节相同，一个字节都不用再传。
        let joints = std::mem::take(&mut self.joint_scratch);
        self.upload_joint_runs(&joints);
        // 归还容量（`take` 出的 Vec 直接还给字段，下一帧 push 不用重新分配）
        self.joint_scratch = joints;
        self.joint_scratch.clear();
        // 确保用到的网格都已上传（内置即时生成，资产从注入的 MeshProvider 取）
        let mut uploaded: Vec<MeshRef> = Vec::new();
        for (key, ..) in &groups {
            if self.mesh_cache.ensure(&self.device, &self.queue, *key) {
                uploaded.push(*key);
            }
        }
        // 上传失败的网格从绘制分组中剔除；
        // 组数变化时两个段起点要跟着前移，否则会把不透明批次当成混合 / 透射来画。
        if uploaded.len() != groups.len() {
            let mut removed_opaque = 0usize;
            let mut removed_hair = 0usize;
            let mut removed_blend = 0usize;
            let mut index = 0usize;
            groups.retain(|(key, ..)| {
                let keep = uploaded.contains(key);
                if !keep {
                    if index < hair_start {
                        removed_opaque += 1;
                    } else if index < blend_start {
                        removed_hair += 1;
                    } else if index < transparent_start {
                        removed_blend += 1;
                    }
                }
                index += 1;
                keep
            });
            hair_start -= removed_opaque;
            blend_start -= removed_opaque + removed_hair;
            transparent_start -= removed_opaque + removed_hair + removed_blend;
        }
        if all.is_empty() {
            // 没有实例可画：影子与读数都归零，下一帧若又有实例会自动走全量
            // （影子长度为 0 → 与新版长度不等 → `plan_upload` 退化为全量）。
            self.instance_shadow.clear();
            // 扩展三十五：关节那一侧可能已经排进暂存环，这里仍要把它推上去
            self.staging.flush(&self.queue);
            self.instance_upload = InstanceUploadStats {
                resets: self.instance_upload_resets,
                ..Default::default()
            };
            return InstancePlan {
                groups,
                hair_start,
                blend_start,
                transparent_start,
                visible_objects: prepared.len() as u32,
                culled,
                cull_unknown,
                scene_bounds,
                caster_bounds,
                caster_nodes,
                cull_box_tests,
                cull_instance_tests,
                cull_pruned,
                cull_branch_pruned,
                morph_instances,
                morph_normalized,
                morph_cull_inflate,
                morph_masked,
                morph_masked_shapes,
                morph_instance_overflow: morph_overflow,
            };
        }
        // 容量不足则扩容（按 2 倍增长，避免每帧重建）。
        // 扩展三十一：换代后的缓冲是未初始化内容，影子必须一起清空，
        // 否则脏段判定会以为新缓冲里已经有上一帧的数据，跳掉本该上传的段。
        if all.len() as u64 > self.instance_capacity {
            let mut cap = self.instance_capacity;
            while cap < all.len() as u64 {
                cap *= 2;
            }
            self.instance_capacity = cap;
            self.instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("r3e-instance-buffer"),
                size: cap * std::mem::size_of::<InstanceRaw>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_shadow.clear();
            self.instance_shadow.shrink_to_fit();
            self.instance_upload_resets += 1;
            // 扩展三十五：换代后旧缓冲作废，暂存环里已排但未提交的拷贝必须丢弃
            // （否则会拷进刚被替换掉的那个 `wgpu::Buffer`）
            self.staging.drop_pending();
        }
        // 扩展三十一：只把「与上一帧逐字节不同」的连续段传上去。
        // 记录内容完全不改，所以画面与全量上传逐位一致；静态场景下这一段
        // 通常只有几段、几十个实例，而不是整张 960 KiB。
        self.upload_instance_runs(&all);
        // 扩展三十五：本帧的实例 + 关节脏段都已打进暂存区，这里一次性写进当前槽。
        // 放在两条上传路径之后，所以一帧只有一次 `write_buffer`。
        self.staging.flush(&self.queue);
        InstancePlan {
            groups,
            hair_start,
            blend_start,
            transparent_start,
            visible_objects: prepared.len() as u32,
            culled,
            cull_unknown,
            scene_bounds,
            caster_bounds,
            caster_nodes,
            cull_box_tests,
            cull_instance_tests,
            cull_pruned,
            cull_branch_pruned,
            morph_instances,
            morph_normalized,
            morph_cull_inflate,
            morph_masked,
            morph_masked_shapes,
            morph_instance_overflow: morph_overflow,
        }
    }
}
