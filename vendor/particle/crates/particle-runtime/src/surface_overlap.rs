use std::collections::HashMap;
use std::io;

use glam::{DAffine3, DMat3, DQuat, DVec3, EulerRot};
use particle_core::{WormholeEndpoint, WormholeShape};

use crate::ObjMesh;

const EPSILON: f64 = 1.0e-9;

struct Surface<'a> {
    asset: &'a WormholeEndpoint,
    transform: DAffine3,
    inverse: DAffine3,
    mesh: Option<MeshSurface>,
    bounds: Bounds,
}

#[derive(Clone, Copy)]
struct Bounds {
    min: DVec3,
    max: DVec3,
}

struct Triangle {
    points: [DVec3; 3],
    bounds: Bounds,
}

struct BvhNode {
    bounds: Bounds,
    start: usize,
    end: usize,
    children: Option<(usize, usize)>,
}

struct MeshSurface {
    triangles: Vec<Triangle>,
    nodes: Vec<BvhNode>,
}

impl Bounds {
    fn empty() -> Self {
        Self {
            min: DVec3::splat(f64::INFINITY),
            max: DVec3::splat(f64::NEG_INFINITY),
        }
    }

    fn include(&mut self, point: DVec3) {
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }

    fn intersects(self, other: Self) -> bool {
        (self.min - DVec3::splat(EPSILON)).cmple(other.max).all()
            && (self.max + DVec3::splat(EPSILON)).cmpge(other.min).all()
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
}

impl MeshSurface {
    fn new(mesh: &ObjMesh, transform: DAffine3) -> io::Result<Self> {
        if mesh.vertices().iter().any(|vertex| !vertex.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "mesh has non-finite vertices",
            ));
        }
        let mut triangles: Vec<_> = mesh
            .triangles()
            .iter()
            .filter_map(|indices| {
                let points = indices
                    .map(|index| transform.transform_point3(mesh.vertices()[index].as_dvec3()));
                let normal = (points[1] - points[0]).cross(points[2] - points[0]);
                (normal.length_squared() > 0.0).then(|| Triangle {
                    points,
                    bounds: triangle_bounds(points),
                })
            })
            .collect();
        if triangles.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "mesh has no non-degenerate triangles",
            ));
        }
        let mut nodes = Vec::new();
        let len = triangles.len();
        Self::build_node(&mut triangles, &mut nodes, 0, len);
        Ok(Self { triangles, nodes })
    }

    fn build_node(
        triangles: &mut [Triangle],
        nodes: &mut Vec<BvhNode>,
        start: usize,
        end: usize,
    ) -> usize {
        let bounds = triangles[start..end]
            .iter()
            .fold(Bounds::empty(), |bounds, triangle| {
                bounds.union(triangle.bounds)
            });
        let index = nodes.len();
        nodes.push(BvhNode {
            bounds,
            start,
            end,
            children: None,
        });
        if end - start > 8 {
            let extent = bounds.max - bounds.min;
            let axis = if extent.x >= extent.y && extent.x >= extent.z {
                0
            } else if extent.y >= extent.z {
                1
            } else {
                2
            };
            let mid = (start + end) / 2;
            triangles[start..end].select_nth_unstable_by(mid - start, |a, b| {
                (a.bounds.min[axis] + a.bounds.max[axis])
                    .total_cmp(&(b.bounds.min[axis] + b.bounds.max[axis]))
            });
            let left = Self::build_node(triangles, nodes, start, mid);
            let right = Self::build_node(triangles, nodes, mid, end);
            nodes[index].children = Some((left, right));
        }
        index
    }
}

impl<'a> Surface<'a> {
    fn new(asset: &'a WormholeEndpoint, meshes: &'a HashMap<String, ObjMesh>) -> io::Result<Self> {
        let scale = DVec3::from_array(asset.scale.map(f64::from));
        let position = DVec3::from_array(asset.position.map(f64::from));
        let rotation = DVec3::from_array(asset.rotation_degrees.map(f64::from))
            * (std::f64::consts::PI / 180.0);
        if !scale.is_finite()
            || scale.abs().min_element() < 0.00001
            || !position.is_finite()
            || !rotation.is_finite()
            || !asset.radius.is_finite()
            || asset.radius <= 0.0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid collision surface transform or radius",
            ));
        }
        let transform = DAffine3::from_scale_rotation_translation(
            scale,
            DQuat::from_euler(EulerRot::XYZ, rotation.x, rotation.y, rotation.z),
            position,
        );
        let mesh =
            if asset.shape == WormholeShape::Mesh {
                let path = asset
                    .mesh_path
                    .as_deref()
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "collision mesh has no OBJ path",
                        )
                    })?;
                let mesh = meshes.get(path).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("mesh '{path}' is not loaded"),
                    )
                })?;
                Some(MeshSurface::new(mesh, transform).map_err(|error| {
                    io::Error::new(error.kind(), format!("mesh '{path}': {error}"))
                })?)
            } else {
                None
            };
        let bounds = if let Some(mesh) = &mesh {
            mesh.nodes[0].bounds
        } else {
            let matrix = transform.matrix3;
            let extent = DVec3::new(
                DVec3::new(matrix.x_axis.x, matrix.y_axis.x, matrix.z_axis.x).length(),
                DVec3::new(matrix.x_axis.y, matrix.y_axis.y, matrix.z_axis.y).length(),
                DVec3::new(matrix.x_axis.z, matrix.y_axis.z, matrix.z_axis.z).length(),
            ) * f64::from(asset.radius);
            Bounds {
                min: position - extent,
                max: position + extent,
            }
        };
        Ok(Self {
            asset,
            transform,
            inverse: transform.inverse(),
            mesh,
            bounds,
        })
    }
}

fn triangle_bounds(triangle: [DVec3; 3]) -> Bounds {
    let mut bounds = Bounds::empty();
    for point in triangle {
        bounds.include(point);
    }
    bounds
}

fn closest_triangle_distance_squared([a, b, c]: [DVec3; 3]) -> f64 {
    let ab = b - a;
    let ac = c - a;
    let ap = -a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a.length_squared();
    }
    let bp = -b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b.length_squared();
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return (a + ab * (d1 / (d1 - d3))).length_squared();
    }
    let cp = -c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c.length_squared();
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return (a + ac * (d2 / (d2 - d6))).length_squared();
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return (b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)))).length_squared();
    }
    let denominator = va + vb + vc;
    if denominator <= 0.0 {
        return a
            .length_squared()
            .min(b.length_squared())
            .min(c.length_squared());
    }
    (a + ab * (vb / denominator) + ac * (vc / denominator)).length_squared()
}

fn sphere_mesh(sphere: &Surface<'_>, mesh: &Surface<'_>) -> bool {
    let mesh = mesh.mesh.as_ref().unwrap();
    let radius = f64::from(sphere.asset.radius);
    let mut pending = vec![0];
    while let Some(index) = pending.pop() {
        let node = &mesh.nodes[index];
        if !sphere.bounds.intersects(node.bounds) {
            continue;
        }
        if let Some((left, right)) = node.children {
            pending.push(left);
            pending.push(right);
        } else {
            for triangle in &mesh.triangles[node.start..node.end] {
                if !sphere.bounds.intersects(triangle.bounds) {
                    continue;
                }
                let local = triangle
                    .points
                    .map(|point| sphere.inverse.transform_point3(point) / radius);
                let min = closest_triangle_distance_squared(local);
                let max = local
                    .iter()
                    .map(|point| point.length_squared())
                    .fold(0.0_f64, f64::max);
                if min <= 1.0 + EPSILON && max + EPSILON >= 1.0 {
                    return true;
                }
            }
        }
    }
    false
}

fn orient2(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn segments_intersect_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let ab_c = orient2(a, b, c);
    let ab_d = orient2(a, b, d);
    let cd_a = orient2(c, d, a);
    let cd_b = orient2(c, d, b);
    let overlaps = |x: f64, y: f64, z: f64, w: f64| {
        x.min(y) <= z.max(w) + EPSILON && z.min(w) <= x.max(y) + EPSILON
    };
    ((ab_c <= EPSILON && ab_d >= -EPSILON) || (ab_d <= EPSILON && ab_c >= -EPSILON))
        && ((cd_a <= EPSILON && cd_b >= -EPSILON) || (cd_b <= EPSILON && cd_a >= -EPSILON))
        && overlaps(a[0], b[0], c[0], d[0])
        && overlaps(a[1], b[1], c[1], d[1])
}

fn segment_triangle(start: DVec3, end: DVec3, triangle: [DVec3; 3]) -> bool {
    let [a, b, c] = triangle;
    let direction = end - start;
    let e1 = b - a;
    let e2 = c - a;
    let p = direction.cross(e2);
    let det = e1.dot(p);
    if det.abs() <= EPSILON {
        return false;
    }
    let offset = start - a;
    let u = offset.dot(p) / det;
    let q = offset.cross(e1);
    let v = direction.dot(q) / det;
    let t = e2.dot(q) / det;
    u >= -EPSILON
        && v >= -EPSILON
        && u + v <= 1.0 + EPSILON
        && (-EPSILON..=1.0 + EPSILON).contains(&t)
}

fn triangles_intersect(a: [DVec3; 3], b: [DVec3; 3]) -> bool {
    if !triangle_bounds(a).intersects(triangle_bounds(b)) {
        return false;
    }
    let origin = a[0];
    let scale = a
        .iter()
        .chain(&b)
        .map(|point| (*point - origin).abs().max_element())
        .fold(0.0, f64::max);
    if scale == 0.0 {
        return false;
    }
    let a = a.map(|point| (point - origin) / scale);
    let b = b.map(|point| (point - origin) / scale);
    let normal_a = (a[1] - a[0]).cross(a[2] - a[0]);
    let normal_b = (b[1] - b[0]).cross(b[2] - b[0]);
    if normal_a.length_squared() <= f64::EPSILON * f64::EPSILON
        || normal_b.length_squared() <= f64::EPSILON * f64::EPSILON
    {
        return false;
    }
    let distances = b.map(|point| normal_a.dot(point - a[0]));
    let tolerance = EPSILON * normal_a.length();
    if distances.iter().all(|distance| distance.abs() <= tolerance) {
        let abs = normal_a.abs();
        let project = |point: DVec3| {
            if abs.x >= abs.y && abs.x >= abs.z {
                [point.y, point.z]
            } else if abs.y >= abs.z {
                [point.x, point.z]
            } else {
                [point.x, point.y]
            }
        };
        let a = a.map(project);
        let b = b.map(project);
        for i in 0..3 {
            for j in 0..3 {
                if segments_intersect_2d(a[i], a[(i + 1) % 3], b[j], b[(j + 1) % 3]) {
                    return true;
                }
            }
        }
        let inside = |point, triangle: [[f64; 2]; 3]| {
            let sides = [
                orient2(triangle[0], triangle[1], point),
                orient2(triangle[1], triangle[2], point),
                orient2(triangle[2], triangle[0], point),
            ];
            sides.iter().all(|side| *side >= -EPSILON) || sides.iter().all(|side| *side <= EPSILON)
        };
        return inside(a[0], b) || inside(b[0], a);
    }
    (0..3).any(|index| segment_triangle(a[index], a[(index + 1) % 3], b))
        || (0..3).any(|index| segment_triangle(b[index], b[(index + 1) % 3], a))
}

fn mesh_mesh(a: &Surface<'_>, b: &Surface<'_>) -> bool {
    let a = a.mesh.as_ref().unwrap();
    let b = b.mesh.as_ref().unwrap();
    let mut pending = vec![(0, 0)];
    while let Some((left, right)) = pending.pop() {
        let node_a = &a.nodes[left];
        let node_b = &b.nodes[right];
        if !node_a.bounds.intersects(node_b.bounds) {
            continue;
        }
        match (node_a.children, node_b.children) {
            (Some((l, r)), _) => {
                pending.push((l, right));
                pending.push((r, right));
            }
            (None, Some((l, r))) => {
                pending.push((left, l));
                pending.push((left, r));
            }
            (None, None) => {
                for triangle in &a.triangles[node_a.start..node_a.end] {
                    for other in &b.triangles[node_b.start..node_b.end] {
                        if triangle.bounds.intersects(other.bounds)
                            && triangles_intersect(triangle.points, other.points)
                        {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

// Extremize |center + matrix * x|^2 over the unit sphere using a
// symmetric eigendecomposition and the trust-region secular equation.
fn sphere_extreme(center: DVec3, matrix: DMat3, sign: f64) -> f64 {
    let h = matrix.transpose() * matrix * sign;
    let b = matrix.transpose() * center * sign;
    let columns = h.to_cols_array_2d();
    let mut a = [[0.0; 3]; 3];
    for row in 0..3 {
        for col in 0..3 {
            a[row][col] = columns[col][row];
        }
    }
    let mut eigenvectors = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..48 {
        let (p, q) = [(0, 1), (0, 2), (1, 2)]
            .into_iter()
            .max_by(|&(p1, q1), &(p2, q2)| a[p1][q1].abs().total_cmp(&a[p2][q2].abs()))
            .unwrap();
        let off_diagonal = a[p][q];
        if off_diagonal.abs() <= 1e-15 * (a[p][p].abs() + a[q][q].abs()).max(1.0) {
            break;
        }
        let tau = (a[q][q] - a[p][p]) / (2.0 * off_diagonal);
        let t = if tau >= 0.0 {
            1.0 / (tau + tau.hypot(1.0))
        } else {
            -1.0 / (-tau + tau.hypot(1.0))
        };
        let cosine = 1.0 / (1.0 + t * t).sqrt();
        let sine = t * cosine;
        a[p][p] -= t * off_diagonal;
        a[q][q] += t * off_diagonal;
        a[p][q] = 0.0;
        a[q][p] = 0.0;
        for k in 0..3 {
            if k != p && k != q {
                let kp = a[k][p];
                let kq = a[k][q];
                a[k][p] = cosine * kp - sine * kq;
                a[p][k] = a[k][p];
                a[k][q] = sine * kp + cosine * kq;
                a[q][k] = a[k][q];
            }
            let vp = eigenvectors[k][p];
            let vq = eigenvectors[k][q];
            eigenvectors[k][p] = cosine * vp - sine * vq;
            eigenvectors[k][q] = sine * vp + cosine * vq;
        }
    }
    let eigenvalues = [a[0][0], a[1][1], a[2][2]];
    let b = b.to_array();
    let projected = std::array::from_fn::<_, 3, _>(|i| {
        (0..3).map(|row| eigenvectors[row][i] * b[row]).sum::<f64>()
    });
    let minimum = eigenvalues.iter().copied().fold(f64::INFINITY, f64::min);
    let tolerance = 1e-14
        * eigenvalues
            .iter()
            .map(|value| value.abs())
            .fold(1.0, f64::max);
    let mut solution = [0.0; 3];
    let mut hard_case = true;
    let mut free_axis = 0;
    for index in 0..3 {
        let difference = eigenvalues[index] - minimum;
        if difference <= tolerance {
            free_axis = index;
            if projected[index].abs() > tolerance {
                hard_case = false;
            }
        } else {
            solution[index] = -projected[index] / difference;
        }
    }
    let partial_norm: f64 = solution.iter().map(|value| value * value).sum();
    if hard_case && partial_norm <= 1.0 {
        solution[free_axis] = (1.0 - partial_norm).max(0.0).sqrt();
    } else {
        let norm_squared = |delta: f64| {
            (0..3)
                .map(|index| {
                    let denominator = eigenvalues[index] - minimum + delta;
                    if denominator == 0.0 {
                        if projected[index] == 0.0 {
                            0.0
                        } else {
                            f64::INFINITY
                        }
                    } else {
                        (projected[index] / denominator).powi(2)
                    }
                })
                .sum::<f64>()
        };
        let mut low = 0.0;
        let mut high = DVec3::from_array(projected).length().max(f64::MIN_POSITIVE);
        while norm_squared(high) > 1.0 {
            high *= 2.0;
        }
        for _ in 0..100 {
            let middle = (low + high) * 0.5;
            if norm_squared(middle) > 1.0 {
                low = middle;
            } else {
                high = middle;
            }
        }
        for index in 0..3 {
            let denominator = eigenvalues[index] - minimum + high;
            solution[index] = if denominator == 0.0 {
                0.0
            } else {
                -projected[index] / denominator
            };
        }
    }
    let objective = (0..3)
        .map(|index| {
            eigenvalues[index] * solution[index] * solution[index]
                + 2.0 * projected[index] * solution[index]
        })
        .sum::<f64>()
        + sign * center.length_squared();
    sign * objective
}

fn sphere_sphere(a: &Surface<'_>, b: &Surface<'_>) -> bool {
    let relative = a.inverse * b.transform;
    let radius_a = f64::from(a.asset.radius);
    let center = relative.translation / radius_a;
    let matrix = relative.matrix3 * (f64::from(b.asset.radius) / radius_a);
    let min = sphere_extreme(center, matrix, 1.0);
    let max = sphere_extreme(center, matrix, -1.0);
    min <= 1.0 + EPSILON && max + EPSILON >= 1.0
}

fn intersects(a: &Surface<'_>, b: &Surface<'_>) -> bool {
    if !a.bounds.intersects(b.bounds) {
        return false;
    }
    match (a.mesh.is_some(), b.mesh.is_some()) {
        (false, false) => sphere_sphere(a, b),
        (false, true) => sphere_mesh(a, b),
        (true, false) => sphere_mesh(b, a),
        (true, true) => mesh_mesh(a, b),
    }
}

pub(crate) fn validate_obstacle_wormhole_overlap(
    effect: &particle_core::EffectAsset,
    meshes: &HashMap<String, ObjMesh>,
) -> io::Result<()> {
    for emitter in &effect.emitters {
        for obstacle in emitter.obstacles.iter().filter(|obstacle| obstacle.enabled) {
            let obstacle_surface = Surface::new(&obstacle.surface, meshes)?;
            for pair in emitter.wormholes.iter().filter(|pair| pair.enabled) {
                for (name, endpoint) in [("A", &pair.a), ("B", &pair.b)] {
                    let endpoint_surface = Surface::new(endpoint, meshes)?;
                    if intersects(&obstacle_surface, &endpoint_surface) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!(
                                "Obstacle '{}' intersects wormhole '{}' endpoint {name} on emitter '{}'",
                                obstacle.id, pair.id, emitter.name
                            ),
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use particle_core::{EffectAsset, ObstacleAsset, WormholePair};

    fn sphere(position: [f32; 3], radius: f32, scale: [f32; 3]) -> WormholeEndpoint {
        WormholeEndpoint {
            position,
            radius,
            scale,
            ..WormholeEndpoint::default()
        }
    }

    fn surfaces_intersect(
        a: &WormholeEndpoint,
        b: &WormholeEndpoint,
        meshes: &HashMap<String, ObjMesh>,
    ) -> bool {
        intersects(
            &Surface::new(a, meshes).unwrap(),
            &Surface::new(b, meshes).unwrap(),
        )
    }

    #[test]
    fn sphere_surfaces_detect_crossing_touch_and_containment() {
        let meshes = HashMap::new();
        let a = sphere([0.0; 3], 1.0, [1.0; 3]);
        assert!(surfaces_intersect(
            &a,
            &sphere([2.0, 0.0, 0.0], 1.0, [1.0; 3]),
            &meshes
        ));
        assert!(surfaces_intersect(
            &a,
            &sphere([1.0, 0.0, 0.0], 1.0, [1.0; 3]),
            &meshes
        ));
        assert!(!surfaces_intersect(
            &a,
            &sphere([2.1, 0.0, 0.0], 1.0, [1.0; 3]),
            &meshes
        ));
        assert!(!surfaces_intersect(
            &a,
            &sphere([0.0; 3], 0.5, [1.0; 3]),
            &meshes
        ));
        assert!(surfaces_intersect(&a, &a, &meshes));
    }

    #[test]
    fn sphere_intersection_matches_analytic_cases_at_varied_scales() {
        let meshes = HashMap::new();
        let mut state = 0x1234_5678u32;
        let mut random = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(state) / f64::from(u32::MAX)
        };
        for _ in 0..4000 {
            let scale = 10.0_f64.powf(random() * 8.0 - 4.0);
            let r1 = (0.25 + 2.0 * random()) * scale;
            let r2 = (0.25 + 2.0 * random()) * scale;
            let distance = 4.5 * random() * scale;
            let a = sphere([0.0; 3], r1 as f32, [1.0; 3]);
            let b = sphere([distance as f32, 0.0, 0.0], r2 as f32, [1.0; 3]);
            let r1 = f64::from(a.radius);
            let r2 = f64::from(b.radius);
            let distance = f64::from(b.position[0]);
            if (distance - (r1 + r2)).abs() < scale * 1.0e-6
                || (distance - (r1 - r2).abs()).abs() < scale * 1.0e-6
            {
                continue;
            }
            let expected = distance <= r1 + r2 && distance >= (r1 - r2).abs();
            assert_eq!(surfaces_intersect(&a, &b, &meshes), expected);
            assert_eq!(surfaces_intersect(&b, &a, &meshes), expected);
        }
    }

    #[test]
    fn transformed_ellipsoid_surfaces_are_not_just_bounding_boxes() {
        let meshes = HashMap::new();
        let mut a = sphere([0.0; 3], 1.0, [3.0, 0.5, 1.0]);
        a.rotation_degrees = [0.0, 0.0, 45.0];
        let b = sphere([0.0, 1.5, 0.0], 0.2, [1.0; 3]);
        assert!(!surfaces_intersect(&a, &b, &meshes));
        let c = sphere([1.5, 1.5, 0.0], 0.4, [1.0; 3]);
        assert!(surfaces_intersect(&a, &c, &meshes));
        assert!(surfaces_intersect(&c, &a, &meshes));
    }

    #[test]
    fn transformed_ellipsoid_intersection_is_symmetric_and_contains_sampled_crossings() {
        let meshes = HashMap::new();
        let mut state = 0x9e37_79b9u32;
        let mut random = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state as f32 / u32::MAX as f32
        };
        for _ in 0..1000 {
            let mut a = sphere(
                [0.0; 3],
                1.0,
                [
                    0.2 + 3.0 * random(),
                    0.2 + 3.0 * random(),
                    0.2 + 3.0 * random(),
                ],
            );
            let mut b = sphere(
                [
                    random() * 6.0 - 3.0,
                    random() * 6.0 - 3.0,
                    random() * 6.0 - 3.0,
                ],
                1.0,
                [
                    0.2 + 3.0 * random(),
                    0.2 + 3.0 * random(),
                    0.2 + 3.0 * random(),
                ],
            );
            a.rotation_degrees = [random() * 360.0, random() * 360.0, random() * 360.0];
            b.rotation_degrees = [random() * 360.0, random() * 360.0, random() * 360.0];
            let first = Surface::new(&a, &meshes).unwrap();
            let second = Surface::new(&b, &meshes).unwrap();
            let result = intersects(&first, &second);
            assert_eq!(result, intersects(&second, &first));
            let mut inside = false;
            let mut outside = false;
            for _ in 0..128 {
                let z = f64::from(random()) * 2.0 - 1.0;
                let angle = f64::from(random()) * std::f64::consts::TAU;
                let radial = (1.0 - z * z).sqrt();
                let local = DVec3::new(radial * angle.cos(), radial * angle.sin(), z);
                let world = second.transform.transform_point3(local);
                let distance = first.inverse.transform_point3(world).length();
                inside |= distance < 1.0 - 1e-6;
                outside |= distance > 1.0 + 1e-6;
            }
            if inside && outside {
                assert!(result);
            }
        }
    }

    #[test]
    fn mesh_sphere_uses_actual_triangle_surfaces() {
        let mesh = ObjMesh::from_obj_str("v -2 -2 0\nv 2 -2 0\nv 0 2 0\nf 1 2 3\n").unwrap();
        let meshes = HashMap::from([("plane.obj".to_owned(), mesh)]);
        let plane = WormholeEndpoint {
            shape: WormholeShape::Mesh,
            mesh_path: Some("plane.obj".into()),
            ..WormholeEndpoint::default()
        };
        assert!(surfaces_intersect(
            &plane,
            &sphere([0.0, 0.0, 0.0], 1.0, [1.0; 3]),
            &meshes
        ));
        assert!(surfaces_intersect(
            &plane,
            &sphere([0.0, 0.0, 1.0], 1.0, [1.0; 3]),
            &meshes
        ));
        assert!(!surfaces_intersect(
            &plane,
            &sphere([0.0, 0.0, 1.1], 1.0, [1.0; 3]),
            &meshes
        ));
        let small_plane = WormholeEndpoint {
            scale: [0.1; 3],
            ..plane
        };
        assert!(!surfaces_intersect(
            &small_plane,
            &sphere([0.0; 3], 1.0, [1.0; 3]),
            &meshes
        ));
        let tiny_mesh = ObjMesh::from_obj_str(
            "v -0.0000002 -0.0000002 0\nv 0.0000002 -0.0000002 0\nv 0 0.0000002 0\nf 1 2 3\n",
        )
        .unwrap();
        let tiny_meshes = HashMap::from([("plane.obj".to_owned(), tiny_mesh)]);
        assert!(!surfaces_intersect(
            &small_plane,
            &sphere([0.0; 3], 0.00001, [1.0; 3]),
            &tiny_meshes
        ));
    }

    #[test]
    fn mesh_mesh_includes_coplanar_and_crossing_triangles() {
        let a = [
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(2.0, 0.0, 0.0),
            DVec3::new(0.0, 2.0, 0.0),
        ];
        let contained = [
            DVec3::new(0.2, 0.2, 0.0),
            DVec3::new(0.4, 0.2, 0.0),
            DVec3::new(0.2, 0.4, 0.0),
        ];
        let crossing = [
            DVec3::new(0.5, 0.5, -1.0),
            DVec3::new(0.5, 0.5, 1.0),
            DVec3::new(1.0, 0.5, 0.0),
        ];
        assert!(triangles_intersect(a, contained));
        assert!(triangles_intersect(a, crossing));
        assert!(!triangles_intersect(a, contained.map(|p| p + DVec3::Z)));
        let separated = [
            DVec3::new(1.1, 1.1, 0.0),
            DVec3::new(1.9, 1.1, 0.0),
            DVec3::new(1.1, 1.9, 0.0),
        ];
        assert!(!triangles_intersect(a, separated));
        assert!(!triangles_intersect(
            a.map(|point| point * 1e-6),
            separated.map(|point| point * 1e-6)
        ));
    }

    #[test]
    fn overlapping_mesh_bounds_use_bvh_for_sparse_geometry() {
        let mut obj = String::new();
        let size = 40;
        for y in 0..size {
            for x in 0..size {
                let base = (y * size + x) * 3 + 1;
                obj.push_str(&format!(
                    "v {x} {y} 0\nv {} {y} 0\nv {x} {} 0\nf {base} {} {}\n",
                    x as f64 + 0.4,
                    y as f64 + 0.4,
                    base + 1,
                    base + 2,
                ));
            }
        }
        let mesh = ObjMesh::from_obj_str(&obj).unwrap();
        let surface = MeshSurface::new(&mesh, DAffine3::IDENTITY).unwrap();
        assert_eq!(surface.triangles.len(), 1600);
        let mut pending = vec![(0, 0)];
        let mut comparisons = 0usize;
        while let Some((a, b)) = pending.pop() {
            let a_node = &surface.nodes[a];
            let b_node = &surface.nodes[b];
            if !a_node.bounds.intersects(b_node.bounds) {
                continue;
            }
            match (a_node.children, b_node.children) {
                (Some((left, right)), _) => {
                    pending.push((left, b));
                    pending.push((right, b));
                }
                (None, Some((left, right))) => {
                    pending.push((a, left));
                    pending.push((a, right));
                }
                (None, None) => {
                    comparisons += (a_node.end - a_node.start) * (b_node.end - b_node.start)
                }
            }
        }
        assert!(comparisons < surface.triangles.len() * surface.triangles.len() / 20);
    }

    #[test]
    fn mesh_bvh_matches_brute_force_for_transformed_triangles() {
        let mut obj = String::new();
        for y in 0..8 {
            for x in 0..8 {
                let base = (y * 8 + x) * 3 + 1;
                obj.push_str(&format!(
                    "v {x} {y} 0\nv {} {y} 0\nv {x} {} 0\nf {base} {} {}\n",
                    x as f64 + 0.6,
                    y as f64 + 0.6,
                    base + 1,
                    base + 2,
                ));
            }
        }
        let mesh = ObjMesh::from_obj_str(&obj).unwrap();
        let meshes = HashMap::from([("grid.obj".to_owned(), mesh)]);
        let a = WormholeEndpoint {
            shape: WormholeShape::Mesh,
            mesh_path: Some("grid.obj".to_owned()),
            ..WormholeEndpoint::default()
        };
        let first = Surface::new(&a, &meshes).unwrap();
        for (position, rotation) in [
            ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
            ([0.4, 0.4, 0.0], [0.0, 0.0, 0.0]),
            ([0.0, 0.0, 0.1], [0.0, 0.0, 0.0]),
            ([0.2, 0.2, -0.3], [30.0, 20.0, 10.0]),
        ] {
            let b = WormholeEndpoint {
                position,
                rotation_degrees: rotation,
                ..a.clone()
            };
            let second = Surface::new(&b, &meshes).unwrap();
            let first_mesh = first.mesh.as_ref().unwrap();
            let second_mesh = second.mesh.as_ref().unwrap();
            let expected = first_mesh.triangles.iter().any(|a| {
                second_mesh
                    .triangles
                    .iter()
                    .any(|b| triangles_intersect(a.points, b.points))
            });
            assert_eq!(mesh_mesh(&first, &second), expected);
            assert_eq!(mesh_mesh(&second, &first), expected);
        }
    }

    #[test]
    fn invalid_meshes_return_explicit_errors() {
        let endpoint = WormholeEndpoint {
            shape: WormholeShape::Mesh,
            mesh_path: Some("invalid.obj".to_owned()),
            ..WormholeEndpoint::default()
        };
        assert_eq!(
            Surface::new(&endpoint, &HashMap::new())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::NotFound
        );
        let meshes = HashMap::from([(
            "invalid.obj".to_owned(),
            ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 2 0 0\nf 1 2 3\n").unwrap(),
        )]);
        assert_eq!(
            Surface::new(&endpoint, &meshes).err().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(ObjMesh::from_obj_str("v NaN 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").is_err());
    }

    #[test]
    fn overlap_errors_only_for_enabled_objects_on_same_emitter() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].obstacles.push(ObstacleAsset {
            surface: sphere([-2.0, 0.0, 0.0], 1.0, [1.0; 3]),
            ..ObstacleAsset::default()
        });
        effect.emitters[0].wormholes.push(WormholePair::default());
        let error = validate_obstacle_wormhole_overlap(&effect, &HashMap::new()).unwrap_err();
        assert!(error.to_string().contains("intersects wormhole"));
        effect.emitters[0].obstacles[0].enabled = false;
        validate_obstacle_wormhole_overlap(&effect, &HashMap::new()).unwrap();
    }
}
