//! 输出 / 生命周期 / 变换 / 外观 / PBR 材质。
//!
//! 由 M0-S2 从单体 `api.rs` 原样搬入，闭包体未做任何改写。

use super::*;

/// 注册「输出 / 生命周期 / 变换 / 外观 / PBR 材质」域的脚本函数。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // ---------------- 输出 ----------------
    engine.register_fn("log", |msg: &str| {
        println!("[script] {msg}");
    });

    // ---------------- 生命周期：生成 / 消失 ----------------
    let c = ctx.clone();
    engine.register_fn(
        "create_node",
        move |name: &str, mesh: &str, x: f64, y: f64, z: f64| -> bool {
            let desc = ObjectDesc {
                name: name.to_string(),
                mesh: Some(mesh.to_string()),
                position: Some([f32_of(x), f32_of(y), f32_of(z)]),
                ..Default::default()
            };
            match c.write(|s| s.spawn(desc)) {
                Ok(_) => true,
                Err(e) => {
                    println!("[script] create_node 失败: {e}");
                    false
                }
            }
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "create_node_at_origin",
        move |name: &str, mesh: &str| -> bool {
            let desc = ObjectDesc {
                name: name.to_string(),
                mesh: Some(mesh.to_string()),
                ..Default::default()
            };
            match c.write(|s| s.spawn(desc)) {
                Ok(_) => true,
                Err(e) => {
                    println!("[script] create_node 失败: {e}");
                    false
                }
            }
        },
    );

    // 用 JSON 描述物件，字段与场景文件一致
    let c = ctx.clone();
    engine.register_fn("create_node_json", move |json: &str| -> bool {
        match serde_json_lite(json) {
            Ok(desc) => match c.write(|s| s.spawn(desc)) {
                Ok(_) => true,
                Err(e) => {
                    println!("[script] create_node_json 失败: {e}");
                    false
                }
            },
            Err(e) => {
                println!("[script] create_node_json 解析失败: {e}");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("remove_node", move |name: &str| -> bool {
        let ok = c.write(|s| s.despawn(name));
        if !ok {
            println!("[script] remove_node: 物件 `{name}` 不存在");
        }
        ok
    });

    let c = ctx.clone();
    engine.register_fn("remove_nodes", move |prefix: &str| -> i64 {
        let names: Vec<String> = c.doc.borrow().find_all(prefix);
        c.write(|s| {
            let mut n = 0;
            for name in names {
                if s.despawn(&name) {
                    n += 1;
                }
            }
            n
        })
    });

    let c = ctx.clone();
    engine.register_fn("exists", move |name: &str| -> bool {
        c.doc.borrow().find(name).is_some()
    });

    let c = ctx.clone();
    engine.register_fn("count", move || -> i64 { c.doc.borrow().len() as i64 });

    let c = ctx.clone();
    engine.register_fn("names", move |prefix: &str| -> Array {
        c.doc
            .borrow()
            .find_all(prefix)
            .into_iter()
            .map(Dynamic::from)
            .collect()
    });

    // ---------------- 变换 ----------------
    // M2：脚本侧的位置写入**只留下这一个入口**（方案 §4.2）。`set_pos` 与 `move_by`
    // 都落到 `write_entity_position`，不再各自直接摸 `transform.position`。
    // 意义：M3 的位移执行层（碰撞 / 地面贴合 / 外力叠加）要接管脚本位移时，
    // 改这一个函数就够，不会出现「某条 API 绕过执行层直写」的漏网路径。
    let c = ctx.clone();
    engine.register_fn(
        "set_pos",
        move |name: &str, x: f64, y: f64, z: f64| -> bool {
            write_entity_position(
                &c,
                name,
                PositionWrite::Absolute(Vec3::new(f32_of(x), f32_of(y), f32_of(z))),
            )
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "move_by",
        move |name: &str, dx: f64, dy: f64, dz: f64| -> bool {
            write_entity_position(
                &c,
                name,
                PositionWrite::Delta(Vec3::new(f32_of(dx), f32_of(dy), f32_of(dz))),
            )
        },
    );

    let c = ctx.clone();
    engine.register_fn("get_pos", move |name: &str| -> Array {
        let s = c.doc.borrow();
        match s.find(name) {
            Some(n) => vec![
                Dynamic::from(n.transform.position.x as f64),
                Dynamic::from(n.transform.position.y as f64),
                Dynamic::from(n.transform.position.z as f64),
            ],
            None => vec![Dynamic::from(0.0f64); 3],
        }
    });

    let c = ctx.clone();
    engine.register_fn(
        "set_rot",
        move |name: &str, x: f64, y: f64, z: f64| -> bool {
            edit(&c.doc, name, |n| {
                n.transform
                    .set_euler_deg(Vec3::new(f32_of(x), f32_of(y), f32_of(z)));
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "rotate",
        move |name: &str, x: f64, y: f64, z: f64| -> bool {
            edit(&c.doc, name, |n| {
                let e = n.transform.euler_deg() + Vec3::new(f32_of(x), f32_of(y), f32_of(z));
                n.transform.set_euler_deg(e);
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "set_scale",
        move |name: &str, x: f64, y: f64, z: f64| -> bool {
            edit(&c.doc, name, |n| {
                n.transform.scale = Vec3::new(f32_of(x), f32_of(y), f32_of(z));
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn("set_scale_uniform", move |name: &str, s: f64| -> bool {
        edit(&c.doc, name, |n| {
            n.transform.scale = Vec3::splat(f32_of(s));
        })
    });

    // ---------------- 外观 ----------------
    let c = ctx.clone();
    engine.register_fn(
        "set_color",
        move |name: &str, r: f64, g: f64, b: f64| -> bool {
            edit(&c.doc, name, |n| {
                n.color = Vec4::new(f32_of(r), f32_of(g), f32_of(b), n.color.w);
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "set_color4",
        move |name: &str, r: f64, g: f64, b: f64, a: f64| -> bool {
            edit(&c.doc, name, |n| {
                n.color = Vec4::new(f32_of(r), f32_of(g), f32_of(b), f32_of(a));
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn("set_visible", move |name: &str, v: bool| -> bool {
        edit(&c.doc, name, |n| n.visible = v)
    });

    // ---------------- PBR 材质 ----------------
    // 三个旋钮：metallic / roughness / emissive。base color 仍是物件颜色，
    // 语义不变。所有写入都走 `Scene::set_material*`，由 `SurfaceMaterial::sanitized`
    // 在**写入前**收敛（NaN / ±inf / 超界），脚本侧不做第二套夹取。
    let c = ctx.clone();
    engine.register_fn(
        "set_material",
        move |name: &str, metallic: f64, roughness: f64| -> bool {
            c.write(|s| s.set_material_params(name, f32_of(metallic), f32_of(roughness)))
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "set_emissive",
        move |name: &str, r: f64, g: f64, b: f64| -> bool {
            c.write(|s| s.set_emissive(name, [f32_of(r), f32_of(g), f32_of(b)]))
        },
    );

    let c = ctx.clone();
    engine.register_fn("clear_material", move |name: &str| -> bool {
        c.write(|s| s.clear_material(name))
    });

    // 读回：收敛之后真正生效的材质快照；物件没有显式材质时给缺省值。
    let c = ctx.clone();
    engine.register_fn("material_of", move |name: &str| -> Map {
        let mut out = Map::new();
        let Some(material) = c.doc.borrow().material_of(name) else {
            out.insert("found".into(), Dynamic::from(false));
            return out;
        };
        out.insert("found".into(), Dynamic::from(true));
        out.insert("metallic".into(), Dynamic::from(material.metallic as f64));
        out.insert("roughness".into(), Dynamic::from(material.roughness as f64));
        out.insert(
            "emissive".into(),
            Dynamic::from(
                material
                    .emissive
                    .iter()
                    .map(|v| Dynamic::from(*v as f64))
                    .collect::<Array>(),
            ),
        );
        out
    });

    // ---------------- G6：场景材质表批量 API ----------------
    // 与 `scene.material.list/upsert` RPC 同语义：按材质名寻址、走 sanitized 收敛、
    // 经 Document 命令层写入（可撤销、推版本），不是节点内联三标量那套。
    let c = ctx.clone();
    engine.register_fn(
        "upsert_scene_material",
        move |name: &str, metallic: f64, roughness: f64, r: f64, g: f64, b: f64| -> bool {
            if name.trim().is_empty() {
                return false;
            }
            let decl = SceneMaterialDecl {
                name: name.trim().to_string(),
                metallic: f32_of(metallic),
                roughness: f32_of(roughness),
                emissive: [f32_of(r), f32_of(g), f32_of(b)],
                ..Default::default()
            }
            .sanitized();
            c.write(|s| s.upsert_scene_material(decl))
        },
    );

    let c = ctx.clone();
    engine.register_fn("remove_scene_material", move |name: &str| -> bool {
        c.write(|s| s.remove_scene_material(name))
    });

    let c = ctx.clone();
    engine.register_fn("material_decl", move |name: &str| -> Map {
        let mut out = Map::new();
        let doc = c.doc.borrow();
        let Some(decl) = doc.scene_material(name) else {
            out.insert("found".into(), Dynamic::from(false));
            return out;
        };
        out.insert("found".into(), Dynamic::from(true));
        out.insert("name".into(), Dynamic::from(decl.name.clone()));
        out.insert("metallic".into(), Dynamic::from(decl.metallic as f64));
        out.insert("roughness".into(), Dynamic::from(decl.roughness as f64));
        out.insert(
            "emissive".into(),
            Dynamic::from(
                decl.emissive
                    .iter()
                    .map(|v| Dynamic::from(*v as f64))
                    .collect::<Array>(),
            ),
        );
        out
    });

    let c = ctx.clone();
    engine.register_fn(
        "set_material_ref",
        move |node: &str, material: &str| -> bool {
            edit(&c.doc, node, |n| {
                n.material_ref = Some(material.to_string())
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn("material_ref_of", move |node: &str| -> Map {
        let mut out = Map::new();
        let doc = c.doc.borrow();
        let Some(node_ref) = doc.find(node) else {
            out.insert("found".into(), Dynamic::from(false));
            return out;
        };
        out.insert("found".into(), Dynamic::from(true));
        out.insert(
            "material".into(),
            Dynamic::from(node_ref.material_ref.clone().unwrap_or_default()),
        );
        out
    });

    // ---------------- P8：光学 ↔ 声学材质打通 ----------------
    // 节点显式声学覆盖 / 清除；材质表显式声学覆盖 / 清除；解析结果（含来源）只读查询。
    let c = ctx.clone();
    engine.register_fn(
        "set_acoustics",
        move |name: &str, absorption: f64, reflection: f64| -> bool {
            c.write(|s| {
                s.set_node_acoustics(
                    name,
                    AcousticsMaterial {
                        absorption: f32_of(absorption),
                        reflection: f32_of(reflection),
                    },
                )
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn("clear_acoustics", move |name: &str| -> bool {
        c.write(|s| s.clear_node_acoustics(name))
    });

    let c = ctx.clone();
    engine.register_fn("acoustics_of", move |name: &str| -> Map {
        let mut out = Map::new();
        let doc = c.doc.borrow();
        let Some((a, source)) = doc.acoustics_by_name(name) else {
            out.insert("found".into(), Dynamic::from(false));
            return out;
        };
        let node = doc.find(name);
        let material_name = node
            .and_then(|n| n.material_ref.clone())
            .unwrap_or_default();
        let optical: SurfaceMaterial = if !material_name.is_empty() {
            doc.scene_material(&material_name)
                .map(|d| d.params())
                .unwrap_or_else(|| node.and_then(|n| n.material).unwrap_or_default())
        } else {
            node.and_then(|n| n.material).unwrap_or_default()
        };
        out.insert("found".into(), Dynamic::from(true));
        out.insert("absorption".into(), Dynamic::from(a.absorption as f64));
        out.insert("reflection".into(), Dynamic::from(a.reflection as f64));
        out.insert("source".into(), Dynamic::from(source.as_str()));
        out.insert("sourceLabel".into(), Dynamic::from(source.label()));
        out.insert("material".into(), Dynamic::from(material_name));
        out.insert("metallic".into(), Dynamic::from(optical.metallic as f64));
        out.insert("roughness".into(), Dynamic::from(optical.roughness as f64));
        out
    });

    let c = ctx.clone();
    engine.register_fn(
        "set_material_acoustics",
        move |name: &str, absorption: f64, reflection: f64| -> bool {
            c.write(|s| {
                s.set_material_acoustics(
                    name,
                    AcousticsMaterial {
                        absorption: f32_of(absorption),
                        reflection: f32_of(reflection),
                    },
                )
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn("clear_material_acoustics", move |name: &str| -> bool {
        c.write(|s| s.clear_material_acoustics(name))
    });

    let c = ctx.clone();
    engine.register_fn(
        "set_material_acoustics_mode",
        move |name: &str, mode: &str| -> bool {
            let Some(parsed) = AcousticsMode::parse(mode) else {
                return false;
            };
            c.write(|s| s.set_material_acoustics_mode(name, parsed))
        },
    );

    let c = ctx.clone();
    engine.register_fn("material_acoustics", move |name: &str| -> Map {
        let mut out = Map::new();
        let doc = c.doc.borrow();
        let Some(decl) = doc.scene_material(name) else {
            out.insert("found".into(), Dynamic::from(false));
            return out;
        };
        let Some((a, source)) = doc.material_acoustics_detail(name) else {
            out.insert("found".into(), Dynamic::from(false));
            return out;
        };
        let optical = decl.params();
        let mode = decl.acoustics_mode.unwrap_or(match source {
            AcousticsSource::Material => AcousticsMode::Defined,
            _ => AcousticsMode::Auto,
        });
        out.insert("found".into(), Dynamic::from(true));
        out.insert("name".into(), Dynamic::from(decl.name.clone()));
        out.insert("absorption".into(), Dynamic::from(a.absorption as f64));
        out.insert("reflection".into(), Dynamic::from(a.reflection as f64));
        out.insert("source".into(), Dynamic::from(source.as_str()));
        out.insert("sourceLabel".into(), Dynamic::from(source.label()));
        out.insert("mode".into(), Dynamic::from(mode.as_str()));
        out.insert("modeLabel".into(), Dynamic::from(mode.label()));
        out.insert("metallic".into(), Dynamic::from(optical.metallic as f64));
        out.insert("roughness".into(), Dynamic::from(optical.roughness as f64));
        out
    });

    let c = ctx.clone();
    engine.register_fn("set_mesh", move |name: &str, mesh: &str| -> bool {
        match MeshRef::parse(mesh) {
            Some(kind) => edit(&c.doc, name, |n| n.mesh = kind),
            None => {
                println!("[script] 未知网格类型 `{mesh}`");
                false
            }
        }
    });
}

/// 位置写入的两种语义：绝对覆盖 / 相对叠加。
///
/// 只描述「意图」，不描述「怎么落地」——落地（碰撞夹紧、地面贴合、外力叠加）属于
/// M3 的位移执行层，届时在 [`write_entity_position`] 内部接手即可。
enum PositionWrite {
    /// `set_pos`：把实体局部平移直接设为给定值。
    Absolute(Vec3),
    /// `move_by`：在实体局部平移上叠加一个 delta。
    Delta(Vec3),
}

/// 脚本侧**唯一**的位置写入口（M2，方案 §4.2；§19 F08 起接执行层）。
///
/// 为什么必须收敛成一个函数：位置权威已收敛为实体，而实体位置只能有一条写入链路。
/// 只要还有第二条（直写 `transform.position`、动画根位移累积器、物理回写之外的旁路），
/// 「数据对、画面不对」这类缺陷就会再次失去单点可读性。
///
/// ## 分派规则（§19 F08）
///
/// * **节点在角色控制器册**（低层 `CharacterHost` 存在该控制器，如场景内按
///   `Node::character` 注入的适配层）→ 位移交给 [`CharacterHost::nudge`] 结算，写回的是
///   **执行层的返回值**，不是调用方给的落点。这样「脚本把角色挪进墙里」不再可能：
///   撞墙那天执行层已经把它裁到贴面，把裁完的位置丢掉才叫失败。
/// * **节点不在册**（普通实体、或宿主没注入角色能力面）→ 保留 M2 的逐字节行为：
///   `Absolute` 赋值、`Delta` 累加，不做任何 clamp。这条回退不是偷懒：绝大多数
///   脚本挪的是道具 / 相机 / 触发器，它们没有被执行层管，硬塞进扫掠会让
///   「脚本挪箱子」变成「箱子被地形挡住」这种莫名其妙的失败。
///
/// 执行层拿不到控制器（宿主没注入 / 已解绑）时同样回退直写，但**只在真的问过之后**
/// 才回退——`NullCharacterHost` 的 `nudge` 返回 `None`，与「有控制器但不叫这名」同形，
/// 两者都走直写，语义上都属于「这个节点没人管」。
///
/// 返回 `false` 表示目标节点不存在（脚本侧照旧打印失败，不 panic）。
fn write_entity_position(ctx: &ScriptContext, name: &str, write: PositionWrite) -> bool {
    // 先只读取一次当前位置：绝对语义要换算成位移，相对语义要拿它当基准。
    let current = match ctx.doc.borrow().find(name) {
        Some(n) => n.transform.position,
        None => return false,
    };

    let delta = match write {
        PositionWrite::Absolute(p) => p - current,
        PositionWrite::Delta(d) => d,
    };
    let dt = ctx.clock.borrow().dt;
    if let Some(state) =
        ctx.character
            .nudge(name, [delta.x as f64, delta.y as f64, delta.z as f64], dt)
    {
        // 写回执行层结算后的脚底位置：DTO 的位置口径就是脚底，也正是
        // `Transform` 对角色节点的口径（见 `CharacterStateDto` 的文档）。
        let p = Vec3::new(
            state.position[0] as f32,
            state.position[1] as f32,
            state.position[2] as f32,
        );
        return edit(&ctx.doc, name, |n| n.transform.position = p);
    }

    let target = match write {
        PositionWrite::Absolute(p) => p,
        PositionWrite::Delta(d) => current + d,
    };
    edit(&ctx.doc, name, |n| n.transform.position = target)
}
