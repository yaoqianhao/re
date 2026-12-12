//! `KHR_implicit_shapes`：隐式碰撞 / 包围体几何。
//!
//! 扩展本身**不规定行为**，只给一个文档级的 `shapes[]` 数组，供物理碰撞体
//! （`KHR_physics_rigid_bodies` 的 `collider.geometry.shape`）与将来的包围体引用。
//! glTF 2.1 草案把这个数组提升成顶层 `shapes`，所以两处都读，后者优先：
//!
//! ```json
//! { "shapes": [ { "type": "sphere", "sphere": { "radius": 0.1 } } ] }
//! { "extensions": { "KHR_implicit_shapes": { "shapes": [ ... ] } } }
//! ```
//!
//! 规范对退化形状是**禁止**的（球半径必须为正、盒三轴必须为正、圆柱/胶囊
//! `radiusTop` / `radiusBottom` 至少一个非零）。这里遇到退化形状不 panic，
//! 而是跳过并告警 —— 一个坏形状不该让整份资产加载失败。
//!
//! 形状的坐标约定（规范明写）：球/盒/圆柱/胶囊都以原点为中心，
//! 圆柱与胶囊**沿 +Y 轴**，平面法线沿 +Y、可选 `sizeX` / `sizeZ` 给有限范围。
//! 这条约定与引擎的 Y-up 一致，不需要额外旋转。

use serde_json::Value;

use super::gltf_ext_json::{f32_or, root_extension, vec3_or};

/// 一种隐式形状。
#[derive(Debug, Clone, PartialEq)]
pub enum ImplicitShape {
    /// 平面：法线 +Y；`size` 为 `None` 表示无限大。
    Plane {
        size_x: Option<f32>,
        size_z: Option<f32>,
        double_sided: bool,
    },
    Sphere {
        radius: f32,
    },
    Box {
        size: [f32; 3],
    },
    /// 圆柱：沿 Y，允许上下不同半径（圆锥是 `radius_top = 0` 的特例）。
    Cylinder {
        height: f32,
        radius_top: f32,
        radius_bottom: f32,
    },
    /// 胶囊：两端的球半径可不同（规范允许）。
    Capsule {
        height: f32,
        radius_top: f32,
        radius_bottom: f32,
    },
    /// 凸包（形状引用网格）。
    ConvexMesh {
        mesh: u32,
    },
    /// 三角网格（静态碰撞体用）。
    Mesh {
        mesh: u32,
    },
}

impl ImplicitShape {
    /// 局部空间半尺寸（AABB 用）。无限平面返回 `None`。
    pub fn half_extents(&self) -> Option<[f32; 3]> {
        Some(match self {
            Self::Plane { size_x, size_z, .. } => [
                size_x.map(|s| s * 0.5).unwrap_or(f32::INFINITY),
                0.0,
                size_z.map(|s| s * 0.5).unwrap_or(f32::INFINITY),
            ],
            Self::Sphere { radius } => [*radius; 3],
            Self::Box { size } => [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5],
            Self::Cylinder {
                height,
                radius_top,
                radius_bottom,
            }
            | Self::Capsule {
                height,
                radius_top,
                radius_bottom,
            } => {
                let r = radius_top.max(*radius_bottom);
                [r, *height * 0.5, r]
            }
            Self::ConvexMesh { .. } | Self::Mesh { .. } => return None,
        })
    }

    /// 近似体积（质量缺省时按「体积 × 密度」估）。网格形状返回 `None`。
    pub fn volume(&self) -> Option<f32> {
        Some(match self {
            Self::Plane { .. } => return None,
            Self::Sphere { radius } => 4.0 / 3.0 * std::f32::consts::PI * radius.powi(3),
            Self::Box { size } => size[0] * size[1] * size[2],
            Self::Cylinder {
                height,
                radius_top,
                radius_bottom,
            } => {
                let (rt, rb) = (*radius_top, *radius_bottom);
                // 圆台体积：π·h/3·(rt² + rt·rb + rb²)。圆锥是 rb=0 的特例。
                std::f32::consts::PI * height / 3.0 * (rt * rt + rt * rb + rb * rb)
            }
            Self::Capsule {
                height,
                radius_top,
                radius_bottom,
            } => {
                let (rt, rb) = (*radius_top, *radius_bottom);
                let cyl = std::f32::consts::PI * height * (rt * rt + rt * rb + rb * rb) / 3.0;
                cyl + 2.0 / 3.0 * std::f32::consts::PI * (rt.powi(3) + rb.powi(3))
            }
            Self::ConvexMesh { .. } | Self::Mesh { .. } => return None,
        })
    }

    /// 规范里的 `type` 字符串。
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Plane { .. } => "plane",
            Self::Sphere { .. } => "sphere",
            Self::Box { .. } => "box",
            Self::Cylinder { .. } => "cylinder",
            Self::Capsule { .. } => "capsule",
            Self::ConvexMesh { .. } => "convexMesh",
            Self::Mesh { .. } => "mesh",
        }
    }
}

/// `shapes[i]` 的一条定义。
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeDef {
    pub name: String,
    pub shape: ImplicitShape,
}

/// 从文档读全部形状：先看 2.1 顶层 `shapes`，没有再退到扩展。
pub fn parse(doc: &Value) -> Vec<ShapeDef> {
    let source = doc.get("shapes").and_then(|v| v.as_array()).or_else(|| {
        root_extension(doc, "KHR_implicit_shapes")
            .and_then(|e| e.get("shapes"))
            .and_then(|v| v.as_array())
    });
    let Some(list) = source else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, s) in list.iter().enumerate() {
        let Some(kind) = s.get("type").and_then(|v| v.as_str()) else {
            log::warn!("glTF: 形状 {i} 缺少 type，已跳过");
            continue;
        };
        let params = s.get(kind).unwrap_or(&Value::Null);
        let shape = match kind {
            "plane" => {
                let sx = params
                    .get("sizeX")
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32);
                let sz = params
                    .get("sizeZ")
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32);
                if sx.is_some_and(|v| v <= 0.0) || sz.is_some_and(|v| v <= 0.0) {
                    log::warn!("glTF: 形状 {i} 的平面尺寸非正，已跳过");
                    continue;
                }
                ImplicitShape::Plane {
                    size_x: sx,
                    size_z: sz,
                    double_sided: params
                        .get("doubleSided")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                }
            }
            "sphere" => {
                let radius = f32_or(params, "radius", 0.0);
                if radius <= 0.0 {
                    log::warn!("glTF: 形状 {i} 的球半径非正，已跳过");
                    continue;
                }
                ImplicitShape::Sphere { radius }
            }
            "box" => {
                let size = vec3_or(params, "size", [0.0; 3]);
                if size.iter().any(|v| *v <= 0.0) {
                    log::warn!("glTF: 形状 {i} 的盒尺寸非正，已跳过");
                    continue;
                }
                ImplicitShape::Box { size }
            }
            "cylinder" => {
                let height = f32_or(params, "height", 0.0);
                let radius_top = f32_or(params, "radiusTop", 0.0);
                let radius_bottom = f32_or(params, "radiusBottom", 0.0);
                if height <= 0.0
                    || radius_top < 0.0
                    || radius_bottom < 0.0
                    || (radius_top == 0.0 && radius_bottom == 0.0)
                {
                    log::warn!("glTF: 形状 {i} 的圆柱参数非法，已跳过");
                    continue;
                }
                ImplicitShape::Cylinder {
                    height,
                    radius_top,
                    radius_bottom,
                }
            }
            "capsule" => {
                let height = f32_or(params, "height", 0.0);
                let radius_top = f32_or(params, "radiusTop", 0.0);
                let radius_bottom = f32_or(params, "radiusBottom", 0.0);
                if height < 0.0 || radius_top <= 0.0 || radius_bottom <= 0.0 {
                    log::warn!("glTF: 形状 {i} 的胶囊参数非法，已跳过");
                    continue;
                }
                ImplicitShape::Capsule {
                    height,
                    radius_top,
                    radius_bottom,
                }
            }
            "convexMesh" | "mesh" => {
                let Some(mesh) = params.get("mesh").and_then(|v| v.as_u64()) else {
                    log::warn!("glTF: 形状 {i} 缺少 mesh 引用，已跳过");
                    continue;
                };
                if kind == "convexMesh" {
                    ImplicitShape::ConvexMesh { mesh: mesh as u32 }
                } else {
                    ImplicitShape::Mesh { mesh: mesh as u32 }
                }
            }
            other => {
                log::warn!("glTF: 形状 {i} 的类型 `{other}` 不在本实现范围内，已跳过");
                continue;
            }
        };
        out.push(ShapeDef {
            name: s
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            shape,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_extension_array() {
        let doc = serde_json::json!({
            "extensions": { "KHR_implicit_shapes": { "shapes": [
                { "type": "sphere", "sphere": { "radius": 0.1 } },
                { "type": "box", "box": { "size": [1, 2, 3] } }
            ] } }
        });
        let shapes = parse(&doc);
        assert_eq!(shapes.len(), 2);
        assert_eq!(shapes[0].shape, ImplicitShape::Sphere { radius: 0.1 });
        assert_eq!(shapes[1].shape.half_extents(), Some([0.5, 1.0, 1.5]));
    }

    #[test]
    fn core_shapes_array_wins_over_extension() {
        let doc = serde_json::json!({
            "shapes": [{ "type": "cylinder", "cylinder": { "height": 2.0, "radiusTop": 0.5, "radiusBottom": 1.0 } }],
            "extensions": { "KHR_implicit_shapes": { "shapes": [{ "type": "sphere", "sphere": { "radius": 9.0 } }] } }
        });
        let shapes = parse(&doc);
        assert_eq!(shapes.len(), 1);
        assert!(matches!(shapes[0].shape, ImplicitShape::Cylinder { .. }));
    }

    #[test]
    fn degenerate_shapes_are_skipped_not_fatal() {
        let doc = serde_json::json!({
            "shapes": [
                { "type": "sphere", "sphere": { "radius": 0.0 } },
                { "type": "box", "box": { "size": [1, 0, 1] } },
                { "type": "sphere", "sphere": { "radius": 1.0 } }
            ]
        });
        let shapes = parse(&doc);
        assert_eq!(shapes.len(), 1, "两个退化形状应被跳过");
    }

    #[test]
    fn volume_matches_closed_forms() {
        let sphere = ImplicitShape::Sphere { radius: 1.0 };
        assert!((sphere.volume().unwrap() - 4.18879).abs() < 1e-4);
        let cube = ImplicitShape::Box {
            size: [2.0, 2.0, 2.0],
        };
        assert_eq!(cube.volume(), Some(8.0));
        let cone = ImplicitShape::Cylinder {
            height: 3.0,
            radius_top: 0.0,
            radius_bottom: 1.0,
        };
        assert!((cone.volume().unwrap() - std::f32::consts::PI).abs() < 1e-4);
    }

    #[test]
    fn plane_without_size_is_infinite() {
        let doc = serde_json::json!({ "shapes": [{ "type": "plane", "plane": {} }] });
        let shapes = parse(&doc);
        assert_eq!(shapes[0].shape.half_extents().unwrap()[0], f32::INFINITY);
    }

    #[test]
    fn mesh_shapes_have_no_bounds() {
        let doc = serde_json::json!({ "shapes": [{ "type": "mesh", "mesh": { "mesh": 2 } }] });
        let shapes = parse(&doc);
        assert_eq!(shapes[0].shape.half_extents(), None);
    }
}
