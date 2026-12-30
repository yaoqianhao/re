//! AIR 文档方法与包围盒工具。

use crate::*;

impl AirDoc {
    /// 把 asset3d / anim-editor 写在 `animations[].notifies` 里的通知合并进顶层 `notifies`。
    /// 顶层已有同片段 + 同时间 + 同名条目时跳过，重复调用幂等。
    pub fn absorb_animation_notifies(&mut self) {
        let mut additions = Vec::new();
        for anim in &self.animations {
            for notify in &anim.notifies {
                let payload = match &notify.payload {
                    serde_json::Value::Null => None,
                    serde_json::Value::String(text) => Some(text.clone()),
                    other => Some(other.to_string()),
                };
                let dup = self.notifies.iter().any(|existing| {
                    existing.clip.eq_ignore_ascii_case(&anim.name)
                        && (existing.time - notify.time).abs() < 1e-4
                        && existing.name == notify.name
                });
                if !dup {
                    additions.push(AirClipNotify {
                        clip: anim.name.clone(),
                        time: notify.time,
                        name: notify.name.clone(),
                        payload,
                    });
                }
            }
        }
        self.notifies.extend(additions);
    }

    pub fn new(container: &str, path: &str) -> Self {
        Self {
            format: "air".to_string(),
            air_version: AIR_VERSION,
            generator: format!("ai-ide asset3d {}", env!("CARGO_PKG_VERSION")),
            source: AirSource {
                path: path.to_string(),
                container: container.to_string(),
                bytes: 0,
                native_unit_meters: None,
                native_up_axis: None,
                creator: None,
            },
            units: AirUnits::default(),
            nodes: Vec::new(),
            lights: Vec::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            textures: Vec::new(),
            skins: Vec::new(),
            animations: Vec::new(),
            morph_sets: Vec::new(),
            expressions: Vec::new(),
            expression_presets: Vec::new(),
            morph_animations: Vec::new(),
            pointer_animations: Vec::new(),
            texture_transforms: Vec::new(),
            material_extensions: Vec::new(),
            node_visibility: Vec::new(),
            soft_chains: Vec::new(),
            colliders: Vec::new(),
            garment_groups: Vec::new(),
            meta: None,
            notifies: Vec::new(),
            motions: Vec::new(),
            stats: AirStats::default(),
            issues: Vec::new(),
            errors: Vec::new(),
            vrm: None,
        }
    }

    pub fn note(&mut self, message: impl Into<String>) {
        self.issues.push(message.into());
    }

    /// 记录一条阻断级问题：数据本身就能让消费方渲染出错，导出前会据此拒写盘。
    pub fn fault(&mut self, message: impl Into<String>) {
        self.errors.push(message.into());
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// TRS + morph + pointer 的动画片段总数（面板/摘要用）。
    pub fn total_animation_count(&self) -> usize {
        self.animations.len() + self.morph_animations.len() + self.pointer_animations.len()
    }

    /// 阻断级问题清单（可直接拼进工具报错正文）。
    pub fn error_report(&self) -> String {
        self.errors
            .iter()
            .map(|error| format!("  - {error}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 收尾：算统计、跑一致性校验。导入器只管填数据，校验集中在这里。
    pub fn finalize(&mut self) {
        self.recompute_stats();
        self.validate();
    }

    fn recompute_stats(&mut self) {
        let mut stats = AirStats {
            node_count: self.nodes.len() as u32,
            mesh_count: self.meshes.len() as u32,
            material_count: self.materials.len() as u32,
            texture_count: self.textures.len() as u32,
            skin_count: self.skins.len() as u32,
            animation_count: self.animations.len() as u32,
            morph_animation_count: self.morph_animations.len() as u32,
            pointer_animation_count: self.pointer_animations.len() as u32,
            ..Default::default()
        };
        for mesh in &self.meshes {
            stats.vertex_count += mesh.positions.len() as u64;
            stats.triangle_count += (mesh.indices.len() / 3) as u64;
            stats.geometry_bytes += (mesh.positions.len() * 12
                + mesh.normals.len() * 12
                + mesh.uvs.len() * 8
                + mesh.indices.len() * 4
                + mesh.joints.len() * 8
                + mesh.weights.len() * 16) as u64;
        }
        for skin in &self.skins {
            stats.joint_count += skin.joints.len() as u32;
        }
        self.stats = stats;
    }

    /// 一致性校验，分两级：
    ///
    /// - **error**（`self.errors`）：数据自相矛盾，引擎照着画必然出错——索引越界、
    ///   法线/UV/权重数量与顶点数不符、权重和不为 1。导出工具据此拒写盘。
    /// - **issue**（`self.issues`）：能渲染但结果可疑（索引数非 3 倍数、空网格、
    ///   贴图尺寸未知、完全没有网格……），只提示不阻断。
    pub(crate) fn validate(&mut self) {
        let mut errors: Vec<String> = Vec::new();
        let mut issues: Vec<String> = Vec::new();
        for (mi, mesh) in self.meshes.iter().enumerate() {
            if mesh.indices.len() % 3 != 0 {
                issues.push(format!(
                    "网格 #{} `{}` 的索引数 {} 不是 3 的倍数（末尾 {} 个索引已无处成面，文件可能被截断）",
                    mi,
                    mesh.name,
                    mesh.indices.len(),
                    mesh.indices.len() % 3
                ));
            }
            let max_index = mesh.indices.iter().copied().max().unwrap_or(0);
            if !mesh.indices.is_empty() && max_index as usize >= mesh.positions.len() {
                errors.push(format!(
                    "网格 #{} `{}` 索引越界：最大索引 {} ≥ 顶点数 {}",
                    mi,
                    mesh.name,
                    max_index,
                    mesh.positions.len()
                ));
            }
            if mesh.normals.len() != mesh.positions.len() {
                errors.push(format!(
                    "网格 #{} `{}` 法线数 {} ≠ 顶点数 {}（法线按顶点索引取，数量不符会读到错位的法线）",
                    mi,
                    mesh.name,
                    mesh.normals.len(),
                    mesh.positions.len()
                ));
            }
            if mesh.uvs.len() != mesh.positions.len() {
                errors.push(format!(
                    "网格 #{} `{}` UV 数 {} ≠ 顶点数 {}（引擎按 uv0 逐顶点取）",
                    mi,
                    mesh.name,
                    mesh.uvs.len(),
                    mesh.positions.len()
                ));
            }
            if !mesh.weights.is_empty() {
                if mesh.weights.len() != mesh.positions.len() {
                    errors.push(format!(
                        "网格 #{} `{}` 权重数 {} ≠ 顶点数 {}",
                        mi,
                        mesh.name,
                        mesh.weights.len(),
                        mesh.positions.len()
                    ));
                }
                let bad = mesh
                    .weights
                    .iter()
                    .filter(|w| (w.iter().sum::<f32>() - 1.0).abs() > 1e-3)
                    .count();
                if bad > 0 {
                    errors.push(format!(
                        "网格 #{} `{}` 有 {bad} 个顶点权重和不为 1（蒙皮会缩水/鼓包，导出前必须归一）",
                        mi, mesh.name
                    ));
                }
            }
            if mesh.positions.is_empty() {
                issues.push(format!(
                    "网格 #{} `{}` 没有顶点（空网格或被裁剪）",
                    mi, mesh.name
                ));
            }
        }
        for (ti, texture) in self.textures.iter().enumerate() {
            if texture.width.is_none() && !texture.bytes.eq(&0) {
                issues.push(format!(
                    "贴图 #{} `{}` 未能解出尺寸（{}），可能不是 PNG / JPEG / TIFF / TGA 或已损坏",
                    ti, texture.name, texture.mime_type
                ));
            }
        }
        // 动画：轨道长度、节点下标、时间轴单调性出错时播放端要么驱动错骨骼、
        // 要么整条轨道静默消失，所以在导入期就分级报出来，而不是等视口播出一段
        // 「看着不对」的动画再去猜。
        for (ai, clip) in self.animations.iter().enumerate() {
            let label = format!(
                "动画 #{} `{}`",
                ai,
                if clip.name.is_empty() {
                    "<未命名>"
                } else {
                    &clip.name
                }
            );
            if clip.tracks.is_empty() {
                issues.push(format!("{label} 没有任何轨道（不会被播放）"));
            }
            for (ti, track) in clip.tracks.iter().enumerate() {
                let track_label = format!(
                    "{label} 轨道 #{ti}（{}）",
                    if track.property.is_empty() {
                        "<空属性>"
                    } else {
                        &track.property
                    }
                );
                if track.property_kind().is_none() {
                    errors.push(format!(
                        "{track_label} 的属性既不是 `translation` / `rotation` / `scale`，播放端无法应用"
                    ));
                }
                if !self.nodes.is_empty() && track.node as usize >= self.nodes.len() {
                    errors.push(format!(
                        "{track_label} 目标节点下标 {} 越界（节点数 {}）",
                        track.node,
                        self.nodes.len()
                    ));
                }
                if track.times.len() != track.values.len() {
                    errors.push(format!(
                        "{track_label} 时间点数 {} ≠ 关键值数 {}（多出来的那一半无法配对）",
                        track.times.len(),
                        track.values.len()
                    ));
                }
                if track.keyframe_count() < 2 {
                    issues.push(format!(
                        "{track_label} 只有 {} 个关键帧（常量轨道，播起来等于不生效）",
                        track.keyframe_count()
                    ));
                }
                let mut previous = f32::NEG_INFINITY;
                for (ki, time) in track.times.iter().enumerate() {
                    if !time.is_finite() {
                        errors.push(format!(
                            "{track_label} 第 {ki} 个时间点不是有限数（{time}），采样会扩散出 NaN"
                        ));
                        break;
                    }
                    if *time < previous {
                        errors.push(format!(
                            "{track_label} 时间轴非单调：第 {ki} 个时间点 {time} 小于前一个 {previous}，采样会往回跳"
                        ));
                        break;
                    }
                    previous = *time;
                }
                if !track.interpolation.is_empty()
                    && !matches!(
                        track.interpolation.as_str(),
                        INTERPOLATION_LINEAR | INTERPOLATION_STEP | INTERPOLATION_CUBIC
                    )
                {
                    issues.push(format!(
                        "{track_label} 的插值方式 `{}` 不认识，按 linear 处理",
                        track.interpolation
                    ));
                }
                if track.interpolation == INTERPOLATION_CUBIC
                    && (track.in_tangents.len() < track.values.len()
                        || track.out_tangents.len() < track.values.len())
                {
                    issues.push(format!(
                        "{track_label} 是 CUBICSPLINE 但切线数量不足（in {} / out {} / values {}），按线性处理",
                        track.in_tangents.len(),
                        track.out_tangents.len(),
                        track.values.len()
                    ));
                }
                if track.property_kind() == Some(TrackProperty::Rotation) {
                    let bad = track
                        .values
                        .iter()
                        .filter(|value| {
                            let len2 = value.iter().map(|c| c * c).sum::<f32>();
                            len2.is_finite() && (len2.sqrt() - 1.0).abs() > 1e-2
                        })
                        .count();
                    if bad > 0 {
                        issues.push(format!(
                            "{track_label} 有 {bad} 个旋转关键帧未归一化（采样时按归一化处理）"
                        ));
                    }
                }
            }
            let tail = clip
                .tracks
                .iter()
                .map(AirTrack::end_time)
                .fold(0.0f32, f32::max);
            if clip.duration.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) && tail > 0.0 {
                issues.push(format!(
                    "{label} 的 duration 为 {}，循环时按轨道末端 {tail:.3}s 兜底",
                    clip.duration
                ));
            } else if clip.duration + 1e-4 < tail {
                issues.push(format!(
                    "{label} 的 duration {:.3}s 短于轨道末端 {tail:.3}s，尾部会被截掉（按末端兜底）",
                    clip.duration
                ));
            }
        }
        for (pi, clip) in self.pointer_animations.iter().enumerate() {
            for (ti, track) in clip.tracks.iter().enumerate() {
                let label = format!(
                    "pointer 动画 #{pi} `{}` 轨道 #{ti}（{}）",
                    clip.name, track.pointer
                );
                if track.pointer.is_empty() {
                    errors.push(format!("{label} 的 pointer 为空，播放端无法应用"));
                }
                if track.times.len() != track.values.len() {
                    errors.push(format!(
                        "{label} 时间点数 {} ≠ 关键值数 {}",
                        track.times.len(),
                        track.values.len()
                    ));
                }
                if !matches!(
                    track.interpolation.as_str(),
                    INTERPOLATION_LINEAR | INTERPOLATION_STEP
                ) {
                    issues.push(format!(
                        "{label} 的插值方式 `{}` 不认识，按 linear 处理",
                        track.interpolation
                    ));
                }
            }
        }
        for visibility in &self.node_visibility {
            if visibility.node as usize >= self.nodes.len() {
                issues.push(format!(
                    "节点可见性记录指向不存在的节点 {}（节点数 {}）",
                    visibility.node,
                    self.nodes.len()
                ));
            }
        }
        for transform in &self.texture_transforms {
            if transform.material as usize >= self.materials.len() {
                issues.push(format!(
                    "贴图变换记录指向不存在的材质 {}（材质数 {}）",
                    transform.material,
                    self.materials.len()
                ));
            }
        }
        for extension in &self.material_extensions {
            if extension.material as usize >= self.materials.len() {
                issues.push(format!(
                    "透射/体积参数指向不存在的材质 {}（材质数 {}）",
                    extension.material,
                    self.materials.len()
                ));
            }
        }
        if self.meshes.is_empty() {
            issues.push("文件里没有任何网格：可能是纯骨骼/摄像机场景，或几何未导出".to_string());
        }
        self.errors = errors;
        self.issues.extend(issues);
    }

    /// 给人看的摘要（`inspect_asset` 的正文）。
    pub fn summary_text(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let _ = writeln!(out, "AIR 资产报告");
        let _ = writeln!(
            out,
            "  源文件    {}（{}，{}）",
            self.source.path,
            // VRM 本质是 GLB，`container` 字段如实写 `glb`（消费方按 GLB 处理）；
            // 但报告正文得让人一眼看出「这是个 VRM」，所以这里另加版本标签。
            match &self.vrm {
                Some(vrm) => format!(
                    "{}，{}",
                    self.source.container.to_ascii_uppercase(),
                    vrm.spec.label()
                ),
                None => self.source.container.to_ascii_uppercase(),
            },
            crate::util::format_bytes(self.source.bytes)
        );
        if let Some(vrm) = &self.vrm {
            let _ = writeln!(out, "  VRM       {}", vrm.summary_line());
            if !vrm.vrm_extensions.is_empty() {
                let _ = writeln!(out, "  VRM 扩展  {}", vrm.vrm_extensions.join("、"));
            }
        }
        if let Some(unit) = self.source.native_unit_meters {
            let _ = writeln!(
                out,
                "  原生单位  {:.4} m/unit{}",
                unit,
                self.source
                    .native_up_axis
                    .as_ref()
                    .map(|axis| format!("，up 轴 {axis}"))
                    .unwrap_or_default()
            );
        }
        if let Some(creator) = &self.source.creator {
            let _ = writeln!(out, "  创建器    {creator}");
        }
        let s = &self.stats;
        let _ = writeln!(
            out,
            "  统计      节点 {} / 网格 {} / 顶点 {} / 三角形 {} / 材质 {} / 贴图 {} / 骨骼 {} / 动画 {}（morph {}，pointer {}）",
            s.node_count,
            s.mesh_count,
            s.vertex_count,
            s.triangle_count,
            s.material_count,
            s.texture_count,
            s.skin_count,
            s.animation_count,
            s.morph_animation_count,
            s.pointer_animation_count
        );
        let _ = writeln!(
            out,
            "  几何内存  {}（顶点属性 + 索引）",
            crate::util::format_bytes(s.geometry_bytes)
        );

        if !self.meshes.is_empty() {
            let _ = writeln!(out, "\n网格：");
            for (i, mesh) in self.meshes.iter().enumerate() {
                let size = [
                    mesh.aabb_max[0] - mesh.aabb_min[0],
                    mesh.aabb_max[1] - mesh.aabb_min[1],
                    mesh.aabb_max[2] - mesh.aabb_min[2],
                ];
                let _ =
                    writeln!(
                    out,
                    "  [{}] {} ← {}｜顶点 {}，三角形 {}，材质分区 {}，包围盒 {:.3}×{:.3}×{:.3} m",
                    i,
                    if mesh.name.is_empty() { "<未命名>" } else { &mesh.name },
                    if mesh.node.is_empty() { "<根>" } else { &mesh.node },
                    mesh.positions.len(),
                    mesh.indices.len() / 3,
                    mesh.material_parts.len(),
                    size[0],
                    size[1],
                    size[2]
                );
            }
        }
        if !self.materials.is_empty() {
            let _ = writeln!(out, "\n材质：");
            for (i, material) in self.materials.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "  [{}] {}｜base {:.2}/{:.2}/{:.2}/{:.2}，metallic {:.2}，roughness {:.2}{}",
                    i,
                    material.name,
                    material.base_color[0],
                    material.base_color[1],
                    material.base_color[2],
                    material.base_color[3],
                    material.metallic,
                    material.roughness,
                    material
                        .base_color_texture
                        .map(|t| format!("，baseColor 贴图 #{t}"))
                        .unwrap_or_default()
                );
            }
        }
        if !self.textures.is_empty() {
            let _ = writeln!(out, "\n贴图：");
            for (i, texture) in self.textures.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "  [{}] {}｜{}｜{}×{}｜{}｜{}",
                    i,
                    if texture.name.is_empty() {
                        "<未命名>"
                    } else {
                        &texture.name
                    },
                    if texture.mime_type.is_empty() {
                        "?"
                    } else {
                        &texture.mime_type
                    },
                    texture
                        .width
                        .map(|w| w.to_string())
                        .unwrap_or_else(|| "?".to_string()),
                    texture
                        .height
                        .map(|h| h.to_string())
                        .unwrap_or_else(|| "?".to_string()),
                    crate::util::format_bytes(texture.bytes),
                    if texture.embedded {
                        "内嵌"
                    } else {
                        "外部引用"
                    }
                );
            }
        }
        if !self.animations.is_empty() {
            let _ = writeln!(out, "\n动画：");
            for (i, clip) in self.animations.iter().enumerate() {
                let step_tracks = clip.tracks.iter().filter(|track| track.is_step()).count();
                let _ =
                    writeln!(
                    out,
                    "  [{}] {}｜{:.3}s（有效 {:.3}s），{} 条轨道 / {} 个关键帧 / 驱动 {} 个节点{}",
                    i,
                    if clip.name.is_empty() { "<未命名>" } else { &clip.name },
                    clip.duration,
                    clip.effective_duration(),
                    clip.tracks.len(),
                    clip.keyframe_count(),
                    clip.driven_node_count(),
                    if step_tracks > 0 {
                        format!("，{step_tracks} 条 STEP")
                    } else {
                        String::new()
                    }
                );
            }
        }
        if !self.errors.is_empty() {
            let _ = writeln!(out, "\n阻断级问题（{}，导出会被拒绝）：", self.errors.len());
            for error in &self.errors {
                let _ = writeln!(out, "  ! {error}");
            }
        }
        if !self.issues.is_empty() {
            let _ = writeln!(out, "\n注意（{}）：", self.issues.len());
            for issue in &self.issues {
                let _ = writeln!(out, "  - {issue}");
            }
        }
        out
    }

    /// 导出体积预估：JSON 是文本，浮点约占 10 字符/分量，粗估够用于提示。
    pub fn estimated_json_bytes(&self) -> u64 {
        let floats = self.stats.vertex_count * 8
            + self.stats.triangle_count * 3
            + self
                .animations
                .iter()
                .map(|clip| {
                    clip.tracks
                        .iter()
                        .map(|track| (track.times.len() + track.values.len() * 4) as u64 * 11)
                        .sum::<u64>()
                })
                .sum::<u64>();
        floats * 11 / 2 + 4096
    }
}

/// 从 AIR 里重建每顶点世界/局部矩阵无关的辅助数据：`mesh` 包围盒与中心点，
/// 供预览相机自动取景用（避免把镜头对在空处）。
pub fn bounds_of(meshes: &[AirMesh]) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for mesh in meshes {
        if mesh.positions.is_empty() {
            continue;
        }
        any = true;
        for axis in 0..3 {
            min[axis] = min[axis].min(mesh.aabb_min[axis]);
            max[axis] = max[axis].max(mesh.aabb_max[axis]);
        }
    }
    if any {
        Some((min, max))
    } else {
        None
    }
}
