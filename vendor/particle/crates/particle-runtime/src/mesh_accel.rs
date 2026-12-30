use crate::ObjMesh;
use glam::Vec3;

#[derive(Debug)]
struct TriangleBounds {
    index: usize,
    min: Vec3,
    max: Vec3,
}

#[derive(Debug)]
struct Node {
    min: Vec3,
    max: Vec3,
    start: usize,
    end: usize,
    children: Option<(usize, usize)>,
}

#[derive(Debug)]
pub(crate) struct MeshAccel {
    triangles: Vec<TriangleBounds>,
    nodes: Vec<Node>,
}

impl MeshAccel {
    pub fn new(mesh: &ObjMesh) -> Self {
        let mut triangles: Vec<_> = mesh
            .triangles()
            .iter()
            .enumerate()
            .filter_map(|(index, indices)| {
                let [a, b, c] = indices.map(|i| mesh.vertices()[i]);
                if (b - a).cross(c - a).length_squared() == 0.0 {
                    return None;
                }

                Some(TriangleBounds {
                    index,
                    min: a.min(b).min(c),
                    max: a.max(b).max(c),
                })
            })
            .collect();
        let mut nodes = Vec::new();
        let len = triangles.len();
        if len > 0 {
            Self::build(&mut triangles, &mut nodes, 0, len);
        }
        Self { triangles, nodes }
    }

    fn build(
        triangles: &mut [TriangleBounds],
        nodes: &mut Vec<Node>,
        start: usize,
        end: usize,
    ) -> usize {
        let (min, max) = triangles[start..end].iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(min, max), tri| (min.min(tri.min), max.max(tri.max)),
        );
        let index = nodes.len();
        nodes.push(Node {
            min,
            max,
            start,
            end,
            children: None,
        });
        if end - start > 8 {
            let extent = max - min;
            let axis = if extent.x >= extent.y && extent.x >= extent.z {
                0
            } else if extent.y >= extent.z {
                1
            } else {
                2
            };
            let mid = (start + end) / 2;
            triangles[start..end].select_nth_unstable_by(mid - start, |a, b| {
                (a.min[axis] + a.max[axis]).total_cmp(&(b.min[axis] + b.max[axis]))
            });
            let left = Self::build(triangles, nodes, start, mid);
            let right = Self::build(triangles, nodes, mid, end);
            nodes[index].children = Some((left, right));
        }
        index
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.nodes.first().map(|node| (node.min, node.max))
    }

    pub fn visit_point(&self, point: Vec3, epsilon: f32, mut visit: impl FnMut(usize) -> bool) {
        self.visit(
            |min, max| {
                point.cmpge(min - Vec3::splat(epsilon)).all()
                    && point.cmple(max + Vec3::splat(epsilon)).all()
            },
            &mut visit,
        );
    }

    pub fn visit_ray(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_t: f32,
        mut visit: impl FnMut(usize) -> bool,
    ) {
        self.visit(
            |min, max| {
                let mut near: f32 = 0.0;
                let mut far = max_t;
                for axis in 0..3 {
                    let min = min[axis] - 1.0e-6;
                    let max = max[axis] + 1.0e-6;
                    if direction[axis].abs() < 1.0e-20 {
                        if origin[axis] < min || origin[axis] > max {
                            return false;
                        }
                    } else {
                        let a = (min - origin[axis]) / direction[axis];
                        let b = (max - origin[axis]) / direction[axis];
                        near = near.max(a.min(b));
                        far = far.min(a.max(b));
                        if near > far {
                            return false;
                        }
                    }
                }
                true
            },
            &mut visit,
        );
    }

    fn visit(
        &self,
        intersects: impl Fn(Vec3, Vec3) -> bool,
        visitor: &mut impl FnMut(usize) -> bool,
    ) {
        fn walk(
            accel: &MeshAccel,
            node: usize,
            intersects: &impl Fn(Vec3, Vec3) -> bool,
            visitor: &mut impl FnMut(usize) -> bool,
        ) -> bool {
            let node = &accel.nodes[node];
            if !intersects(node.min, node.max) {
                return true;
            }
            if let Some((left, right)) = node.children {
                return walk(accel, left, intersects, visitor)
                    && walk(accel, right, intersects, visitor);
            }
            for tri in &accel.triangles[node.start..node.end] {
                if intersects(tri.min, tri.max) && !visitor(tri.index) {
                    return false;
                }
            }
            true
        }
        if !self.nodes.is_empty() {
            walk(self, 0, &intersects, visitor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bvh_visits_correct_candidates_across_many_nodes() {
        let mut obj = String::new();
        for i in 0..64 {
            let x = i * 2;
            obj.push_str(&format!("v {x} 0 0\nv {} 0 0\nv {x} 1 0\n", x + 1));
            let first = i * 3 + 1;
            obj.push_str(&format!("f {first} {} {}\n", first + 1, first + 2));
        }
        let mesh = ObjMesh::from_obj_str(&obj).unwrap();
        for i in 0..64 {
            let mut candidates = Vec::new();
            mesh.acceleration().visit_ray(
                Vec3::new(i as f32 * 2.0 + 0.2, 0.2, 1.0),
                -Vec3::Z,
                1.0,
                |index| {
                    candidates.push(index);
                    true
                },
            );
            assert_eq!(candidates, vec![i]);
        }
        let mut candidates = Vec::new();
        mesh.acceleration()
            .visit_point(Vec3::new(8.25, 0.25, 0.0), 1.0e-6, |index| {
                candidates.push(index);
                true
            });
        assert_eq!(candidates, vec![4]);
    }
}
