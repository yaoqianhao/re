//! 动画实例与片段的登记、播放控制与逐帧推进。

use super::*;

impl Scene {
    /// 推进所有动画实例并把采样结果写回节点局部变换。
    ///
    /// 必须在 `update_world_transforms` 之前调用：动画改的是局部 TRS，世界矩阵由
    /// 场景图统一合成。已销毁节点的绑定会被就地剔除，避免每帧都做无效查找。
    pub fn update_animations(&mut self, dt: f32) {
        // M1：先把「谁是骨架根」就地定下来（只在前几帧算，结果回填到实例，之后零开销）。
        // 放在拆字段借用之前，是因为推断要读节点父链。
        if self
            .animations
            .iter()
            .any(|a| a.root_nodes.is_empty() && !a.bindings.is_empty())
        {
            self.resolve_anim_root_nodes();
        }
        // M2 F02：帧内只读快照。**帧首先清空**，且必须在下面两个提前返回之前——
        // 实例全删掉之后，上一帧的快照不能继续对外可见（判据⑦）。
        // 拆字段借用以便在 `iter_mut` 期间同时写队列（`Scene` 与 `AnimEventQueue` 无别名）。
        let Scene {
            animations,
            anim_event_queue,
            ..
        } = self;
        anim_event_queue.clear();
        // 逐贴图 UV 覆盖表同样**每帧无条件清空**，且必须在提前返回之前：
        // 实例被删光之后，上一帧的覆盖不能继续留在表里，否则渲染侧永远读得到
        // 「最后一条实例的最后一帧」，槽位再也回不到静态变换。
        self.material_uv_overrides.clear();
        // 无节点动画时不能提前返回：morph / 颜色 / UV 旋转轨道可能仍独立存在
        // （如 KHR_animation_pointer-only 资产没有任何 TRS 片段）。
        if animations.is_empty()
            && self.morph_anims.is_empty()
            && self.color_anims.is_empty()
            && self.uv_anims.is_empty()
            && self.visibility_anims.is_empty()
            && self.intensity_anims.is_empty()
            && self.camera_anims.is_empty()
        {
            return;
        }

        // 先算出所有待写回项，再统一落到节点上，避免同时可变借用 animations 与 nodes
        let mut writes: Vec<(NodeId, Transform, bool)> = Vec::new();
        // M1 守卫读数：本帧被强制清零平移的根绑定条数（逐帧全 0 才是正常态）
        let mut zeroed_roots = 0usize;
        for inst in animations.iter_mut() {
            // 事件判定要「推进前 → 推进后」两端时刻，故先取 `sample_time()` 再 advance
            let prev_time = inst.sample_time();
            inst.advance(dt);
            let time = inst.sample_time();
            crate::anim_event_fire::collect_fired(inst, prev_time, time, anim_event_queue);
            let weight = inst.fade_weight();
            let fade_time = inst.fade_sample_time();

            // 第一遍：逐绑定求出主片段姿态（`None` = 该节点没有主片段轨道）
            let mut poses: Vec<Option<Transform>> = Vec::with_capacity(inst.bindings.len());
            for (i, b) in inst.bindings.iter().enumerate() {
                let fresh = if b.track == crate::anim::NO_TRACK {
                    None
                } else {
                    inst.clip
                        .tracks
                        .get(b.track as usize)
                        .and_then(|t| t.sample(time))
                };
                // 过渡中的旧片段：只知道与绑定的对应关系，缺轨道时下标为 NO_TRACK
                let old = match (inst.fade.as_ref(), fade_time) {
                    (Some(fade), Some(t)) => fade
                        .tracks
                        .get(i)
                        .copied()
                        .filter(|t| *t != crate::anim::NO_TRACK)
                        .and_then(|idx| fade.clip.tracks.get(idx as usize))
                        .and_then(|track| track.sample(t)),
                    _ => None,
                };
                poses.push(match (fresh, old) {
                    // 新片段缺该轨道：过渡期间由旧片段继续驱动，结束后停在末姿态
                    (None, Some(o)) => Some(o),
                    (Some(n), Some(o)) => Some(crate::anim::blend_transform(&o, &n, weight)),
                    (Some(n), None) => Some(n),
                    (None, None) => None,
                });
            }

            // 第二遍：混合树层按挂载顺序叠加到主姿态上
            //
            // 扩展四十五：挂了混合空间的层先用当前参数重算层内片段权重，再照旧叠加。
            // 没挂空间的层这一步是空操作，权重仍是脚本/场景写死的值——零变化验收靠这一行保证。
            // 扩展四十六：开了相位锁的层改用「归一化相位 × 片段时长」采样每路片段，
            // `LayerSync::Off` 的层仍取同一个层时间，逐位不变。
            // 扩展四十七：相位锁层的相位可以跟随别的层（上下半身对齐），
            // 所以先按全层视角把每层的有效相位算好，再进可变借用的混合循环。
            // 没挂源层 / 没开相位锁时 effective_phase 就是本层 phase()，逐位不变。
            let sync_phases: Vec<Option<f32>> = (0..inst.layers.len())
                .map(|i| match inst.layers[i].sync {
                    LayerSync::Off => None,
                    LayerSync::Phase => Some(effective_phase(&inst.layers, i)),
                })
                .collect();
            for (layer_index, layer) in inst.layers.iter_mut().enumerate() {
                layer.apply_blend_space();
                let layer_weight = layer.effective_weight();
                if layer_weight <= 0.0 {
                    continue;
                }
                let layer_time = layer.sample_time();
                let sync_phase = sync_phases[layer_index];
                for (i, b) in inst.bindings.iter().enumerate() {
                    let effective = layer_weight * layer.mask.weight_for(&b.path);
                    if effective <= 0.0 {
                        continue;
                    }
                    // 扩展五十：加法层与覆盖层吃同一份份额，但算的不是一回事——
                    // 覆盖层要把多路姿态按份额平均成"那个姿态"，加法层要把多路**增量**按份额叠加。
                    // 故加法层走 sample_layer_pose_additive（单路时零算术，逐位不变）。
                    let sample = match (sync_phase, layer.mode) {
                        (Some(phase), LayerMode::Additive) => sample_layer_pose_additive_synced(
                            &layer.clips,
                            phase,
                            b.node_index,
                            &b.path,
                        ),
                        (Some(phase), LayerMode::Override) => {
                            sample_layer_pose_synced(&layer.clips, phase, b.node_index, &b.path)
                        }
                        (None, LayerMode::Additive) => sample_layer_pose_additive(
                            &layer.clips,
                            layer_time,
                            b.node_index,
                            &b.path,
                        ),
                        (None, LayerMode::Override) => {
                            sample_layer_pose(&layer.clips, layer_time, b.node_index, &b.path)
                        }
                    };
                    let Some(sample) = sample else {
                        continue;
                    };
                    poses[i] = Some(match (layer.mode, poses[i]) {
                        // 主片段没有该节点轨道：层姿态直接作为绝对姿态
                        (_, None) => sample.pose,
                        (LayerMode::Additive, Some(base)) => {
                            apply_additive(&base, &sample.reference, &sample.pose, effective)
                        }
                        (LayerMode::Override, Some(base)) => {
                            blend_override(&base, &sample.pose, effective)
                        }
                    });
                }
            }

            // M1：骨架根的平移**恒置零**（方案 v2.0 §4.1）。
            //
            // 这里没有条件分支，也不看 `movement_mode`：任何「飞行时保留根位移」的写法
            // 都是给混合态留的后门。根轨道只剩旋转 / 缩放有意义，位置一律由实体给。
            // 写回时根绑定走「只写旋转与缩放」那条路（`strip_position`），静态基准位不动。
            for (i, b) in inst.bindings.iter().enumerate() {
                if let Some(mut transform) = poses[i] {
                    let is_root = inst.root_nodes.contains(&b.node);
                    if is_root {
                        transform.position = Vec3::ZERO;
                        // M2 守卫：采样后立刻断言根平移为零，且与 `strip_position`
                        // 必须同时成立 —— 两者分叉就是「姿态里走一遍、实体再走一遍」。
                        debug_assert!(
                            transform.position.length() < 1e-6,
                            "M1 守卫：根绑定 node={} 的采样平移未被清零（{:?}）",
                            b.node,
                            transform.position
                        );
                        zeroed_roots += 1;
                    }
                    writes.push((b.node, transform, is_root));
                }
            }
        }

        if zeroed_roots > 0 {
            log::trace!("M1：本帧清零 {zeroed_roots} 条根绑定平移（实体为唯一位置来源）");
        }

        for (id, transform, strip_position) in writes {
            if let Some(node) = self.nodes.get_mut(&id) {
                if strip_position {
                    // 骨架根：位置保持静态基准位，非零位移一律由实体承担（M1）
                    node.transform.rotation = transform.rotation;
                    node.transform.scale = transform.scale;
                } else {
                    node.transform = transform;
                }
            }
        }

        // glTF morph 权重动画：每个实例推进时间后采样，按 `channel.node` 直连写回。
        // 与节点 TRS 通道并行、互不干扰；无 morph 实例时零开销。
        //
        // B2 的三处口径（方案 §15.2 P3-2）：
        // * 采样只产出 `(node, mesh, target, weight)`，写回靠 `node_instances[node]`
        //   直连，不再经「mesh 下标 → 拍平序第 N 个节点」的二手映射（实例化资产会漏写）；
        // * AIR 通道的 `node` 是 `NO_NODE`，仍走 `mesh_instances[mesh]` 兜底；
        // * 两块缓冲与反查表都是 `Scene` 的运行期字段，逐帧清空复用，稳态零分配。
        if !self.morph_anims.is_empty() {
            let Scene {
                morph_anims,
                morphs,
                morph_index,
                morph_write_scratch,
                morph_weight_scratch,
                ..
            } = self;
            // 反查表**每帧重建**（绑定数通常 ≪ 100）：不做增量失效，少一类 bug 面。
            // `clear` 保留容量，稳态不分配。
            morph_index.clear();
            for (i, morph) in morphs.iter().enumerate() {
                morph_index.entry(morph.mesh_node).or_insert(i);
            }
            for inst in morph_anims.iter_mut() {
                inst.advance(dt);
                inst.clip
                    .sample_nodes_into(inst.time, morph_weight_scratch, morph_write_scratch);
                for sample in morph_write_scratch.iter() {
                    let targets: &[crate::NodeId] = if sample.node == crate::NO_NODE {
                        inst.mesh_instances
                            .get(sample.mesh as usize)
                            .map(Vec::as_slice)
                            .unwrap_or(&[])
                    } else {
                        inst.node_instances
                            .get(sample.node as usize)
                            .map(Vec::as_slice)
                            .unwrap_or(&[])
                    };
                    for node in targets {
                        if let Some(&index) = morph_index.get(node) {
                            let _ = morphs[index].set_weight(sample.target as usize, sample.weight);
                        }
                    }
                }
            }
        }

        // KHR_animation_pointer 材质颜色动画：采样 RGBA 绝对值，除掉材质静态色后
        // 写回节点 color（渲染侧把 node.color 乘进 base color，除掉即得绝对值）。
        if !self.color_anims.is_empty() {
            let mut writes: Vec<(crate::NodeId, [f32; 4])> = Vec::new();
            for inst in &mut self.color_anims {
                inst.advance(dt);
                let Some(mut rgba) = inst.track.sample(inst.time) else {
                    continue;
                };
                for c in 0..4 {
                    let base = inst.base_color[c];
                    rgba[c] = if base.abs() > 1e-4 {
                        rgba[c] / base
                    } else {
                        rgba[c]
                    };
                }
                for node in inst.mesh_nodes.iter().flatten() {
                    writes.push((*node, rgba));
                }
            }
            for (node, color) in writes {
                if let Some(n) = self.nodes.get_mut(&node) {
                    n.color = glam::Vec4::from_array(color);
                }
            }
        }

        // 逐贴图 UV 动画：采样结果按 (资产, 材质) 聚成上一段已清空的那张覆盖表，
        // 渲染侧每帧按槽热写材质的 `tex_uv`（不重建 buffer / bind group）。
        if !self.uv_anims.is_empty() {
            for inst in &mut self.uv_anims {
                inst.advance(dt);
                if let Some(key) = inst.track.sample(inst.time) {
                    self.material_uv_overrides
                        .entry((inst.asset, inst.material_index))
                        .or_default()
                        .push((inst.track.slot, key));
                }
            }
        }

        // 灯强度动画（`KHR_animation_pointer` → `lights/*/intensity`）：标量曲线，
        // 直接写灯强度。**必须排在可见性之前** —— 可见性那路要把「当前强度」当成
        // 亮着时的基线（见下），先算强度才能让两条通道正确组合：不可见 → 0，
        // 可见 → 本帧曲线的值（而不是装配时的静态基线，否则一闪烁就会跳回原值）。
        let mut intensity_writes: std::collections::HashMap<String, f32> =
            std::collections::HashMap::new();
        if !self.intensity_anims.is_empty() {
            for inst in &mut self.intensity_anims {
                inst.advance(dt);
                let Some(intensity) = inst.track.sample(inst.time) else {
                    continue;
                };
                for key in &inst.light_keys {
                    intensity_writes.insert(key.clone(), intensity);
                }
            }
        }

        // KHR_node_visibility 动画：布尔通道、STEP 语义。命中网格物件就翻它的
        // `visible`；命中的节点挂着灯（`LightVisibility`）则把灯强度在 0 / 基线之间拨
        // —— 场景灯没有独立可见性字段，强度 0 在 uniform 里等价于「不贡献」。
        if !self.visibility_anims.is_empty() || !intensity_writes.is_empty() {
            let mut node_writes: Vec<(crate::NodeId, bool)> = Vec::new();
            let mut light_writes: Vec<(String, f32)> = Vec::new();
            for inst in &mut self.visibility_anims {
                inst.advance(dt);
                let Some(visible) = inst.track.sample(inst.time) else {
                    continue;
                };
                if let Some(node) = inst.node {
                    node_writes.push((node, visible));
                }
                if let Some(key) = inst.light_key.clone() {
                    // 亮着时用「本帧强度曲线」的值；没有曲线才回落到装配基线。
                    let base = intensity_writes
                        .get(&key)
                        .copied()
                        .unwrap_or(inst.light_base);
                    light_writes.push((key, if visible { base } else { 0.0 }));
                }
            }
            for (node, visible) in node_writes {
                if let Some(n) = self.nodes.get_mut(&node) {
                    n.visible = visible;
                }
            }
            // 强度曲线的灯若**没有**可见性轨道，直接写（上面的循环只管了有轨道的那些）
            for (key, intensity) in &intensity_writes {
                if !light_writes.iter().any(|(k, _)| k == key) {
                    light_writes.push((key.clone(), *intensity));
                }
            }
            for (key, intensity) in light_writes {
                if let Some(l) = self.lights.iter_mut().find(|l| l.key == key) {
                    l.intensity = intensity;
                }
            }
        }

        // 相机投影动画（C-8）：采样 → 写 `asset_cameras` 清单条目；清单相机正被
        // `applied_asset_camera` 指向时同步进渲染相机。未接管的相机只更新清单
        // ——与「登记不启用」的零迁移口径一致。
        if !self.camera_anims.is_empty() {
            for inst in &mut self.camera_anims {
                inst.advance(dt);
                let Some(value) = inst.track.sample(inst.time) else {
                    continue;
                };
                let prop = inst.track.prop;
                for name in &inst.camera_names {
                    // 先写清单条目（这份动画在驱动哪台相机的真源）
                    if let Some(cam) = self.asset_cameras.iter_mut().find(|c| &c.name == name) {
                        match prop {
                            crate::camera_anim::CameraProp::YFov => cam.fov_deg = value,
                            crate::camera_anim::CameraProp::ZNear => cam.znear = value,
                            crate::camera_anim::CameraProp::ZFar => cam.zfar = value,
                            crate::camera_anim::CameraProp::Aspect => cam.aspect = Some(value),
                            crate::camera_anim::CameraProp::XMag => {
                                // ymag 未被本轨道驱动：保留现值，无现值时兜 1e-4
                                let y = cam.orthographic.map(|(_, y)| y).unwrap_or(1e-4);
                                cam.orthographic = Some((value, y));
                            }
                            crate::camera_anim::CameraProp::YMag => {
                                let x = cam.orthographic.map(|(x, _)| x).unwrap_or(1e-4);
                                cam.orthographic = Some((x, value));
                            }
                        }
                    }
                    // 再同步渲染相机：只动「正被这台清单相机接管」的那一份
                    if self.applied_asset_camera.as_deref() == Some(name.as_str()) {
                        let c = &mut self.camera;
                        match prop {
                            crate::camera_anim::CameraProp::YFov => c.fov_deg = value,
                            crate::camera_anim::CameraProp::ZNear => c.znear = value,
                            crate::camera_anim::CameraProp::ZFar => c.zfar = value,
                            crate::camera_anim::CameraProp::Aspect => c.aspect = value,
                            crate::camera_anim::CameraProp::XMag => {
                                if let crate::camera::Projection::Orthographic { ymag, .. } =
                                    &mut c.projection
                                {
                                    let xmag = value;
                                    let ymag = ymag.max(1e-4);
                                    c.projection =
                                        crate::camera::Projection::Orthographic { xmag, ymag };
                                }
                            }
                            crate::camera_anim::CameraProp::YMag => {
                                if let crate::camera::Projection::Orthographic { xmag, .. } =
                                    &mut c.projection
                                {
                                    let ymag = value;
                                    let xmag = xmag.max(1e-4);
                                    c.projection =
                                        crate::camera::Projection::Orthographic { xmag, ymag };
                                }
                            }
                        }
                    }
                }
            }
        }

        // M2 F04（D21 FP6=A）：先根运动后 IK（D9）。挂在写回之后闭环，`app.rs` 零改动；
        // 没有实例声明 `ik` 时这里在首次扫描后就返回，逐帧姿态与 F02 逐位一致（判据④）。
        self.apply_foot_ik();
    }

    /// M1：给 `root_nodes` 还没标注的实例推断「骨架根」并回填。
    ///
    /// 判定口径：某个绑定节点沿父链上溯，**没有撞见同实例的其它绑定节点**，它就是根。
    /// 记的是节点 id（`node_index` 在手工骨架里不唯一，不能做身份判定）。
    /// 这样多根骨架（拆成几段导入的资产）也能全数认出来，而挂在根下的髋 / 脊椎
    /// 不会被误判成根（否则整个姿态的相对基准会被连根削掉）。
    ///
    /// 注意：**没有「扁平摆放所以不算骨架」的例外**。合集里只有一个绑定（如只有 `hero`），
    /// 或几条绑定互不为父子（双手 / 双腿分段导入），它就是这套骨架的根，平移照样置零——
    /// 结构上看不出「这条平移是根位移还是骨骼摆动」，方案 v2.0 §4.1 的立场是位置权威只归
    /// 实体，因此一律按根处理。夹具若想验证骨骼的平移，必须像真实骨架那样把骨骼挂在
    /// 静止根下面，并显式声明 `root_nodes`。
    ///
    /// 返回值：本次真正回填的实例数。结果写进 [`crate::AnimInstance::root_nodes`]，
    /// 后续帧不再重复推断。
    pub fn resolve_anim_root_nodes(&mut self) -> usize {
        // 先收集再写：`self.nodes` 与 `self.animations` 不能同时可变借用
        let mut pending: Vec<(usize, Vec<NodeId>)> = Vec::new();
        for (i, inst) in self.animations.iter().enumerate() {
            if !inst.root_nodes.is_empty() || inst.bindings.is_empty() {
                continue;
            }
            pending.push((i, inst.bindings.iter().map(|b| b.node).collect()));
        }
        let mut resolved = 0usize;
        for (index, binds) in pending {
            let own: std::collections::HashSet<NodeId> = binds.iter().copied().collect();
            let mut roots: Vec<NodeId> = Vec::new();
            for node in &binds {
                let mut cur = *node;
                let mut is_root = true;
                for _ in 0..64 {
                    let Some(n) = self.nodes.get(&cur) else {
                        break;
                    };
                    match n.parent {
                        Some(p) if p != cur => {
                            if own.contains(&p) {
                                is_root = false;
                                break;
                            }
                            cur = p;
                        }
                        _ => break,
                    }
                }
                if is_root {
                    roots.push(*node);
                }
            }
            if roots.is_empty() {
                continue;
            }
            if let Some(inst) = self.animations.get_mut(index) {
                inst.root_nodes = roots;
                resolved += 1;
            }
        }
        resolved
    }

    /// 移除绑定了已销毁节点的死绑定（销毁节点后调用，保持实例表干净）。
    pub fn prune_anim_bindings(&mut self) {
        if self.animations.is_empty() {
            return;
        }
        let alive: std::collections::HashSet<NodeId> = self.nodes.keys().copied().collect();
        for inst in &mut self.animations {
            inst.bindings.retain(|b| alive.contains(&b.node));
        }
    }

    pub fn add_anim_instance(&mut self, instance: AnimInstance) -> usize {
        self.animations.push(instance);
        self.animations.len() - 1
    }

    /// 全部动画实例名：先节点动画实例，再 morph 权重实例。
    ///
    /// weights-only 资产（`MorphStressTest` 一类）的节点动画是空的，只列 `animations`
    /// 会让脚本看到「一个实例都没有」，而它明明在播权重动画（方案 §15.1-3）。
    pub fn anim_names(&self) -> Vec<String> {
        self.animations
            .iter()
            .map(|a| a.name.clone())
            .chain(self.morph_anims.iter().map(|m| m.name.clone()))
            .collect()
    }

    /// 实例总数（节点动画 + morph 权重），与 [`Self::anim_names`] 等长。
    pub fn anim_count(&self) -> usize {
        self.animations.len() + self.morph_anims.len()
    }

    /// 按名字找实例；`name` 为空时取第一个（脚本里 `play_anim()` 的默认行为）。
    pub fn anim_instance(&self, name: &str) -> Option<&AnimInstance> {
        if name.is_empty() {
            return self.animations.first();
        }
        self.animations
            .iter()
            .find(|a| a.name == name || a.clip.name.eq_ignore_ascii_case(name))
    }

    pub fn anim_instance_mut(&mut self, name: &str) -> Option<&mut AnimInstance> {
        if name.is_empty() {
            return self.animations.first_mut();
        }
        self.animations
            .iter_mut()
            .find(|a| a.name == name || a.clip.name.eq_ignore_ascii_case(name))
    }

    // 播放控制（`play_anim` / `stop_anim` / `set_anim_speed` / `set_anim_looping` /
    // `set_anim_time` / `set_anim_clip` / `set_anim_clip_fade`）在 `scene/anim_play.rs`：
    // 它们都要同时作用于同前缀的 morph 实例，拆出去与权重写回分开读。

    /// 登记一份可切换的片段，键为 `"<资产名>/<片段名>"`。
    pub fn register_anim_clip(&mut self, key: impl Into<String>, clip: std::sync::Arc<AnimClip>) {
        self.anim_clips.insert(key.into(), clip);
    }

    /// 某个资产（实例名前缀）下所有可切换片段名，按名称排序。
    pub fn anim_clip_names(&self, prefix: &str) -> Vec<String> {
        let head = format!("{prefix}/");
        let mut out: Vec<String> = self
            .anim_clips
            .keys()
            .filter_map(|k| k.strip_prefix(&head).map(str::to_string))
            .collect();
        out.sort();
        out
    }

    /// 交叉淡入剩余进度：新片段当前权重（`1.0` 表示没有过渡正在进行）。
    pub fn anim_fade_weight(&self, instance: &str) -> Option<f32> {
        self.anim_instance(instance).map(|a| a.fade_weight())
    }

    /// 过渡中的旧片段名；没有过渡时返回空串（脚本日志用）。
    pub fn anim_fade_source(&self, instance: &str) -> String {
        self.anim_instance(instance)
            .and_then(|a| a.fade.as_ref().map(|f| f.clip.name.clone()))
            .unwrap_or_default()
    }

    // ---------- 动画混合树（扩展十八 A） ----------

    /// 按「实例名前缀 + 片段名」解析出可切换片段。
    ///
    /// 原始片段名精确（忽略大小写）优先；再按 [`crate::anim_canonical::pick_clip_index`]
    /// 解析规范动作 ID（剥动作集前缀与 ` (n)` 重复后缀，多义返回 `None`）。
    pub(super) fn find_anim_clip(
        &self,
        instance: &str,
        clip_name: &str,
    ) -> Option<std::sync::Arc<AnimClip>> {
        let inst_key = self
            .anim_instance(instance)?
            .name
            .split('/')
            .next()
            .unwrap_or("")
            .to_string();
        let head = format!("{inst_key}/");
        let entries: Vec<(&str, std::sync::Arc<AnimClip>)> = self
            .anim_clips
            .iter()
            .filter_map(|(k, c)| k.strip_prefix(&head).map(|n| (n, c.clone())))
            .collect();
        let names: Vec<&str> = entries.iter().map(|(n, _)| *n).collect();
        let index = crate::anim_canonical::pick_clip_index(&names, clip_name)?;
        Some(entries[index].1.clone())
    }

    // ---------- 加载 ----------
}

#[cfg(test)]
mod anim_seek_tests {
    use super::*;
    use crate::{ColorKey, ColorTrack, MorphClip};

    #[test]
    fn set_anim_time_syncs_morph_and_color_tracks() {
        let mut scene = Scene::default();
        let clip = std::sync::Arc::new(AnimClip {
            name: "Walk".into(),
            duration: 3.0,
            tracks: Vec::new(),
        });
        let mut inst = AnimInstance::new("Hero/Walk", clip);
        inst.time = 0.0;
        scene.add_anim_instance(inst);

        scene.morph_anims.push(crate::anim::MorphAnimInstance {
            name: "Hero/Walk".into(),
            clip: std::sync::Arc::new(MorphClip::default()),
            clips: Vec::new(),
            node_instances: Vec::new(),
            mesh_instances: vec![vec![1]],
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: true,
        });
        scene.color_anims.push(crate::anim::ColorAnimInstance {
            name: "Hero/material#0/baseColorFactor".into(),
            track: std::sync::Arc::new(ColorTrack {
                material_index: 0,
                keys: vec![ColorKey {
                    time: 0.0,
                    color: [1.0; 4],
                }],
            }),
            mesh_nodes: vec![Some(1)],
            base_color: [1.0; 4],
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: true,
        });

        assert!(scene.set_anim_time("Hero/Walk", 1.25));
        assert_eq!(scene.anim_instance("Hero/Walk").unwrap().time, 1.25);
        assert_eq!(scene.morph_anims[0].time, 1.25);
        assert_eq!(scene.color_anims[0].time, 1.25);
    }
}

#[cfg(test)]
mod morph_writeback_scale_tests {
    use super::*;
    use crate::anim::MorphAnimInstance;
    use crate::{MorphChannel, MorphClip, MorphInstance, MorphInterp};

    /// 144 mesh 压力口径：写回**不再线性扫 `morphs`**。
    ///
    /// 旧算法对每条写回都线性扫全表（`morph.mesh_node == node` 直到命中），每帧比较
    /// 次数 `= 写回条数 × morphs.len()`。本机那个 144 mesh × 2 目标的压力资产
    /// （`assets/vertexcolor_-_morphing_floor.glb`，§7.2 登记、未入库）就是这个形状：
    /// `288 × 144 = 41,472` 次比较 / 帧。
    ///
    /// 新算法把「节点 → `morphs` 下标」做成反查表：每帧只重建 144 项，写回是 288 次
    /// `get`。判据因此写成两条**结构量**：表长等于 morph 数、写回条数等于采样条数 ——
    /// 那个「乘 `morphs.len()`」的因子消失了。（不去数 HashMap 内部探测次数：那是实现
    /// 细节，换哈希器就变；要钉的是「每帧与 morph 数相乘」这一项。）
    #[test]
    fn writeback_cost_is_linear_in_writes_not_in_morphs() {
        const MESHES: u32 = 144;
        const TARGETS: u32 = 2;
        let mut scene = Scene::new();
        let mut nodes = Vec::new();
        for i in 0..MESHES {
            let id = scene
                .spawn(ObjectDesc {
                    name: format!("floor{i}"),
                    ..Default::default()
                })
                .expect("spawn 应成功");
            scene.add_morph(MorphInstance::new(id, TARGETS as usize));
            nodes.push(id);
        }
        let channels: Vec<MorphChannel> = (0..MESHES)
            .map(|i| MorphChannel {
                node: i,
                mesh: i,
                times: vec![0.0, 1.0],
                values: vec![vec![0.0, 1.0], vec![1.0, 0.0]],
                in_tangents: Vec::new(),
                out_tangents: Vec::new(),
                interp: MorphInterp::Linear,
            })
            .collect();
        let clip = std::sync::Arc::new(MorphClip {
            name: "Floor".to_string(),
            duration: 1.0,
            channels,
        });
        scene.morph_anims.push(MorphAnimInstance {
            name: "floor/Floor".to_string(),
            clip: clip.clone(),
            clips: vec![clip],
            node_instances: nodes.iter().map(|id| vec![*id]).collect(),
            mesh_instances: nodes.iter().map(|id| vec![*id]).collect(),
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: true,
        });

        scene.update_animations(0.5);
        let writes = scene.morph_write_scratch.len();
        assert_eq!(writes as u32, MESHES * TARGETS, "写回条数 = 采样条数");
        assert_eq!(
            scene.morph_index.len() as u32,
            MESHES,
            "反查表每帧只重建 morph 数那么多项"
        );
        let old_cost = writes * scene.morphs.len();
        assert_eq!(old_cost, 41_472, "旧的线性扫描口径（§7.2 的资产形状）");
        assert!(
            writes < old_cost,
            "新口径 {writes} 次查表必须严格小于旧口径 {old_cost} 次比较"
        );
        // 顺带确认真的写到了每个节点（不是「跳过全部采样」的假绿）。
        for id in &nodes {
            assert!(
                (scene.morph_of(*id).unwrap().weight_of(0).unwrap() - 0.5).abs() < 1e-6,
                "每个 mesh 的 target0 都应被写 0.5"
            );
        }
    }
}
