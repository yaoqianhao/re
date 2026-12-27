//! AIR 规范化 / 审计测试共用的合成文档构造器（`tests/air_normalize.rs`、`tests/air_pack.rs`）。

#![allow(dead_code)]

use serde_json::{json, Value};

use r3e_asset::air_import::{parse_json_doc, AirDoc};

pub const AXIS_X_QUAT_NEG_Z: [f32; 4] = [
    -std::f32::consts::FRAC_1_SQRT_2,
    0.0,
    0.0,
    std::f32::consts::FRAC_1_SQRT_2,
];

/// 基础文档：单位 / 源原生元数据由参数决定；节点 / 网格 / 动画由调用方填。
pub fn base_doc(
    declared_scale: f32,
    declared_up: &str,
    native_scale: Option<f32>,
    native_up: Option<&str>,
) -> Value {
    let mut source = json!({ "path": "hero.fbx", "container": "fbx", "bytes": 42 });
    if let Some(s) = native_scale {
        source["native_unit_meters"] = json!(s);
    }
    if let Some(u) = native_up {
        source["native_up_axis"] = json!(u);
    }
    json!({
        "format": "air",
        "air_version": 1,
        "generator": "tests",
        "source": source,
        "units": {
            "meters_per_unit": declared_scale,
            "up_axis": declared_up,
            "front_axis": "+Z",
            "right_axis": "+X",
            "uv_origin": "top-left",
            "winding": "ccw"
        },
        "nodes": [],
        "meshes": [],
        "materials": [{
            "index": 0, "name": "Mat",
            "base_color": [1.0, 1.0, 1.0, 1.0],
            "metallic": 0.0, "roughness": 0.5
        }],
        "textures": [],
        "skins": [],
        "animations": [],
        "stats": {
            "node_count": 0, "mesh_count": 0,
            "vertex_count": 0, "triangle_count": 0,
            "material_count": 1, "texture_count": 0,
            "skin_count": 0, "joint_count": 0,
            "animation_count": 0, "geometry_bytes": 0
        },
        "issues": []
    })
}

#[allow(clippy::too_many_arguments)] // 测试构造器：index/name/path/parent + 局部 TRS 都是独立字段
pub fn push_node(
    doc: &mut Value,
    index: u32,
    name: &str,
    path: &str,
    parent: Option<u32>,
    position: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
) {
    let mut node = json!({
        "index": index, "name": name, "path": path,
        "position": position, "rotation": rotation, "scale": scale
    });
    if let Some(p) = parent {
        node["parent"] = json!(p);
    }
    doc["nodes"].as_array_mut().unwrap().push(node);
}

/// 8 顶点长方体（源空间坐标），法线全为 +Z（源 up）。
pub fn add_box_mesh(doc: &mut Value, node_path: &str, min: [f32; 3], max: [f32; 3]) {
    let mut positions = Vec::new();
    for ix in 0..2 {
        for iy in 0..2 {
            for iz in 0..2 {
                positions.push([
                    if ix == 0 { min[0] } else { max[0] },
                    if iy == 0 { min[1] } else { max[1] },
                    if iz == 0 { min[2] } else { max[2] },
                ]);
            }
        }
    }
    let normals = vec![[0.0f32, 0.0, 1.0]; positions.len()];
    let uvs = vec![[0.0f32, 0.0]; positions.len()];
    let indices: Vec<u32> = vec![0, 1, 3, 0, 3, 2, 4, 5, 7, 4, 7, 6];
    let vc = positions.len() as u64;
    doc["meshes"].as_array_mut().unwrap().push(json!({
        "name": "Body",
        "node": node_path,
        "positions": positions,
        "normals": normals,
        "uvs": uvs,
        "indices": indices,
        "material_parts": [{
            "material": 0, "material_name": "Mat",
            "triangle_offset": 0, "triangle_count": 4
        }],
        "aabb_min": min,
        "aabb_max": max,
        "source_vertex_count": vc,
        "source_face_count": 4,
        "source_triangle_count": 4
    }));
}

pub fn push_track(
    doc: &mut Value,
    anim_name: &str,
    node: u32,
    property: &str,
    times: Vec<f32>,
    values: Vec<[f32; 4]>,
) {
    let anims = doc["animations"].as_array_mut().unwrap();
    let anim = match anims.iter_mut().find(|a| a["name"] == json!(anim_name)) {
        Some(a) => a,
        None => {
            anims.push(json!({ "name": anim_name, "duration": 1.0, "tracks": [] }));
            anims.last_mut().unwrap()
        }
    };
    anim["tracks"].as_array_mut().unwrap().push(json!({
        "node": node, "property": property, "times": times, "values": values
    }));
}

pub fn parse(doc: &Value) -> AirDoc {
    let bytes = serde_json::to_vec(doc).expect("序列化测试文档");
    parse_json_doc(&bytes).expect("测试文档必须是合法 AIR")
}

/// 本包真实结构的缩小版（GeometryOnly）：node0 已烘焙 scale 0.01 + 绕 X -90°，
/// 骨架世界为米 / +Y up，网格顶点仍是厘米 / +Z up。
pub fn baked_root_doc() -> Value {
    let mut doc = base_doc(1.0, "+Y", Some(0.01), Some("+Z"));
    push_node(
        &mut doc,
        0,
        "",
        "node0",
        None,
        [0.0; 3],
        AXIS_X_QUAT_NEG_Z,
        [0.01; 3],
    );
    push_node(
        &mut doc,
        1,
        "root",
        "node0/root",
        Some(0),
        [0.0; 3],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        2,
        "pelvis",
        "node0/root/pelvis",
        Some(1),
        [0.0, 0.0, 100.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        3,
        "hand_l",
        "node0/root/pelvis/hand_l",
        Some(2),
        [20.0, -10.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        4,
        "hand_r",
        "node0/root/pelvis/hand_r",
        Some(2),
        [-20.0, 10.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    add_box_mesh(
        &mut doc,
        "node0/root/pelvis",
        [-20.0, -10.0, 0.0],
        [20.0, 10.0, 100.0],
    );
    push_track(
        &mut doc,
        "GreatSword_Walk",
        2,
        "translation",
        vec![0.0, 1.0],
        vec![[0.0, 0.0, 100.0, 0.0], [10.0, 0.0, 100.0, 0.0]],
    );
    push_track(
        &mut doc,
        "GreatSword_Walk",
        2,
        "rotation",
        vec![0.0, 1.0],
        vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]],
    );
    doc
}

/// 未烘焙根节点换算的缩小包（SkeletonAndGeometry）：骨架与网格都停在源空间 cm / +Z up。
pub fn raw_source_doc() -> Value {
    let mut doc = base_doc(1.0, "+Y", Some(0.01), Some("+Z"));
    push_node(
        &mut doc,
        0,
        "root",
        "root",
        None,
        [0.0; 3],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        1,
        "pelvis",
        "root/pelvis",
        Some(0),
        [0.0, 0.0, 100.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        2,
        "hand_l",
        "root/pelvis/hand_l",
        Some(1),
        [20.0, -10.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        3,
        "hand_r",
        "root/pelvis/hand_r",
        Some(1),
        [-20.0, 10.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    add_box_mesh(
        &mut doc,
        "root/pelvis",
        [-20.0, -10.0, 0.0],
        [20.0, 10.0, 100.0],
    );
    doc["skins"] = json!([{
        "index": 0,
        "name": "Rig",
        "joints": [0u32],
        "inverse_bind_matrices": [[
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0
        ]]
    }]);
    doc["colliders"] = json!([{
        "bone": 1u32, "shape": "capsule", "radius": 5.0, "tail": [0.0, 0.0, 50.0], "group": "body"
    }]);
    push_track(
        &mut doc,
        "GreatSword_Walk",
        1,
        "translation",
        vec![0.0, 1.0],
        vec![[0.0, 0.0, 100.0, 0.0], [10.0, 0.0, 100.0, 0.0]],
    );
    push_track(
        &mut doc,
        "GreatSword_Walk",
        1,
        "rotation",
        vec![0.0, 1.0],
        vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]],
    );
    doc
}

/// 已经在引擎空间的包（骨架与网格都是米 / +Y up、尺寸自洽），只是 units 声明仍错标。
pub fn already_engine_doc() -> Value {
    let mut doc = base_doc(1.0, "+Y", Some(0.01), Some("+Z"));
    push_node(
        &mut doc,
        0,
        "root",
        "root",
        None,
        [0.0; 3],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        1,
        "pelvis",
        "root/pelvis",
        Some(0),
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        2,
        "hand_l",
        "root/pelvis/hand_l",
        Some(1),
        [0.2, 0.0, 0.1],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        3,
        "hand_r",
        "root/pelvis/hand_r",
        Some(1),
        [-0.2, 0.0, -0.1],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    // 顶点已是米 / Y-up：x ±0.2、y 0..1.0、z ±0.1
    add_box_mesh(&mut doc, "root/pelvis", [-0.2, 0.0, -0.1], [0.2, 1.0, 0.1]);
    doc
}
