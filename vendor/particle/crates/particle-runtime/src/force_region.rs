use std::collections::HashMap;
use std::io;

use glam::{Affine3A, EulerRot, Quat, Vec3};
use particle_core::{ForceRegion, ForceRegionKind};

use crate::ObjMesh;

pub(crate) struct PreparedRegion<'a> {
    region: &'a ForceRegion,
    inverse: Affine3A,
    mesh: Option<&'a ObjMesh>,
    bounds: Option<(Vec3, Vec3)>,
}

#[derive(Debug)]
pub struct MeshVolume {
    mesh: ObjMesh,
    bounds: (Vec3, Vec3),
}

impl MeshVolume {
    pub fn new(mesh: ObjMesh) -> Result<Self, String> {
        validate_closed_mesh(&mesh)?;
        let bounds = mesh.vertices().iter().copied().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(min, max), vertex| (min.min(vertex), max.max(vertex)),
        );
        Ok(Self { mesh, bounds })
    }

    pub fn bounds(&self) -> (Vec3, Vec3) {
        self.bounds
    }

    pub fn contains(&self, point: Vec3) -> bool {
        point.cmpge(self.bounds.0).all()
            && point.cmple(self.bounds.1).all()
            && contains_mesh(&self.mesh, point)
    }
}

impl<'a> PreparedRegion<'a> {
    pub fn new(
        region: &'a ForceRegion,
        meshes: &'a HashMap<String, Result<MeshVolume, String>>,
    ) -> io::Result<Self> {
        region
            .validate()
            .map_err(|reason| io::Error::new(io::ErrorKind::InvalidInput, reason))?;
        let mut mesh = None;
        let mut bounds = None;
        let mut inverse = Affine3A::IDENTITY;
        if region.kind == ForceRegionKind::Mesh {
            let path = region.mesh_path.as_deref().expect("validated mesh path");
            let loaded = meshes
                .get(path)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("force region mesh '{path}' is not loaded"),
                    )
                })?
                .as_ref()
                .map_err(|reason| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("force region mesh '{path}': {reason}"),
                    )
                })?;
            let rotation =
                Vec3::from_array(region.rotation_degrees) * (std::f32::consts::PI / 180.0);
            inverse = Affine3A::from_scale_rotation_translation(
                Vec3::from_array(region.scale),
                Quat::from_euler(EulerRot::XYZ, rotation.x, rotation.y, rotation.z),
                Vec3::from_array(region.position),
            )
            .inverse();
            bounds = Some(loaded.bounds);
            mesh = Some(&loaded.mesh);
        }
        Ok(Self {
            region,
            inverse,
            mesh,
            bounds,
        })
    }

    pub fn contains(&self, position: Vec3) -> bool {
        let offset = position - Vec3::from_array(self.region.position);
        match self.region.kind {
            ForceRegionKind::Global => true,
            ForceRegionKind::Sphere => {
                offset.length_squared() <= self.region.radius * self.region.radius
            }
            ForceRegionKind::Box => offset
                .abs()
                .cmple(Vec3::from_array(self.region.half_extents))
                .all(),
            ForceRegionKind::Mesh => {
                let point = self.inverse.transform_point3(position);
                let (min, max) = self.bounds.expect("mesh has bounds");
                if !point.cmpge(min - Vec3::splat(1.0e-6)).all()
                    || !point.cmple(max + Vec3::splat(1.0e-6)).all()
                {
                    return false;
                }
                contains_mesh(self.mesh.expect("mesh region has mesh"), point)
            }
        }
    }
}

fn validate_closed_mesh(mesh: &ObjMesh) -> Result<(), String> {
    fn root(parents: &mut [usize], mut corner: usize) -> usize {
        while parents[corner] != corner {
            parents[corner] = parents[parents[corner]];
            corner = parents[corner];
        }
        corner
    }

    fn join(parents: &mut [usize], ranks: &mut [u8], a: usize, b: usize) {
        let mut a = root(parents, a);
        let mut b = root(parents, b);
        if a != b {
            if ranks[a] < ranks[b] {
                std::mem::swap(&mut a, &mut b);
            }
            parents[b] = a;
            if ranks[a] == ranks[b] {
                ranks[a] += 1;
            }
        }
    }

    if mesh.vertices().iter().any(|vertex| !vertex.is_finite()) || mesh.triangles().is_empty() {
        return Err("mesh must contain finite vertices and triangles".into());
    }
    let mut vertices = HashMap::new();
    let mut edges = HashMap::<(usize, usize), (usize, usize, usize)>::new();
    let mut parents = Vec::new();
    let mut ranks = Vec::new();
    let mut corner_vertices = Vec::new();
    let mut first_corners = Vec::new();
    for triangle in mesh.triangles() {
        let [a, b, c] = triangle.map(|index| mesh.vertices()[index]);
        if (b - a).cross(c - a).length_squared() == 0.0 {
            continue;
        }
        let base = parents.len();
        parents.extend(base..base + 3);
        ranks.extend([0; 3]);
        let triangle_vertices = [a, b, c];
        let indices: [usize; 3] = std::array::from_fn(|i| {
            let vertex = triangle_vertices[i];
            let key = vertex
                .to_array()
                .map(|value| if value == 0.0 { 0 } else { value.to_bits() });
            let next = vertices.len();
            *vertices.entry(key).or_insert_with(|| {
                first_corners.push(base + i);
                next
            })
        });
        corner_vertices.extend_from_slice(&indices);
        for (i, j) in [(0, 1), (1, 2), (2, 0)] {
            let (a, b, ca, cb) = if indices[i] < indices[j] {
                (indices[i], indices[j], base + i, base + j)
            } else {
                (indices[j], indices[i], base + j, base + i)
            };
            match edges.entry((a, b)) {
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert((ca, cb, 1));
                }
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    let (first_a, first_b, count) = entry.get_mut();
                    *count += 1;
                    if *count == 2 {
                        join(&mut parents, &mut ranks, *first_a, ca);
                        join(&mut parents, &mut ranks, *first_b, cb);
                    }
                }
            }
        }
    }
    if edges.is_empty() {
        return Err("mesh contains no non-degenerate triangles".into());
    }
    let boundary_edges = edges.values().filter(|(_, _, count)| *count == 1).count();
    let nonmanifold_edges = edges.values().filter(|(_, _, count)| *count > 2).count();
    if boundary_edges != 0 || nonmanifold_edges != 0 {
        return Err(format!("mesh must be closed and manifold: {boundary_edges} boundary edges, {nonmanifold_edges} edges shared by more than two faces"));
    }
    drop(edges);
    let mut invalid_vertices = vec![false; first_corners.len()];
    for (corner, &vertex) in corner_vertices.iter().enumerate() {
        if root(&mut parents, corner) != root(&mut parents, first_corners[vertex]) {
            invalid_vertices[vertex] = true;
        }
    }
    let nonmanifold_vertices = invalid_vertices
        .into_iter()
        .filter(|invalid| *invalid)
        .count();
    if nonmanifold_vertices != 0 {
        return Err(format!("mesh must be closed and manifold: {nonmanifold_vertices} non-manifold vertices with disconnected face fans"));
    }
    Ok(())
}

fn contains_mesh(mesh: &ObjMesh, point: Vec3) -> bool {
    let accel = mesh.acceleration();
    let mut on_surface = false;
    accel.visit_point(point, 1.0e-6, |index| {
        let triangle = mesh.triangles()[index];
        let [a, b, c] = triangle.map(|index| mesh.vertices()[index]);
        let edge1 = b - a;
        let edge2 = c - a;
        let normal = edge1.cross(edge2);
        if normal.length_squared() == 0.0 {
            return true;
        }
        let relative = point - a;
        let plane_distance = relative.dot(normal) / normal.length();
        if plane_distance.abs() <= 1.0e-6 {
            let d00 = edge1.dot(edge1);
            let d01 = edge1.dot(edge2);
            let d11 = edge2.dot(edge2);
            let d20 = relative.dot(edge1);
            let d21 = relative.dot(edge2);
            let denominator = d00 * d11 - d01 * d01;
            let v = (d11 * d20 - d01 * d21) / denominator;
            let w = (d00 * d21 - d01 * d20) / denominator;
            if v >= -1.0e-6 && w >= -1.0e-6 && v + w <= 1.0 + 1.0e-6 {
                on_surface = true;
                return false;
            }
        }
        true
    });
    if on_surface {
        return true;
    }
    // Retry rays that hit triangle edges, where counting both adjacent faces is ambiguous.
    for direction in [
        Vec3::new(0.854_357, 0.371_391, 0.363_149),
        Vec3::new(0.219_287, 0.912_441, 0.344_831),
        Vec3::new(0.418_793, 0.249_781, 0.872_139),
        Vec3::new(-0.641_873, 0.572_117, 0.511_249),
    ] {
        let mut crossings = 0;
        let mut ambiguous = false;
        accel.visit_ray(point, direction, f32::INFINITY, |index| {
            let triangle = mesh.triangles()[index];
            let [a, b, c] = triangle.map(|index| mesh.vertices()[index]);
            let edge1 = b - a;
            let edge2 = c - a;
            let relative = point - a;
            let p = direction.cross(edge2);
            let determinant = edge1.dot(p);
            if determinant.abs()
                <= f32::EPSILON * edge1.length() * edge2.length() * direction.length()
            {
                return true;
            }
            let inverse = 1.0 / determinant;
            let u = relative.dot(p) * inverse;
            let q = relative.cross(edge1);
            let v = direction.dot(q) * inverse;
            let t = edge2.dot(q) * inverse;
            if u >= -1.0e-6 && v >= -1.0e-6 && u + v <= 1.0 + 1.0e-6 && t > 1.0e-6 {
                if u <= 1.0e-6 || v <= 1.0e-6 || u + v >= 1.0 - 1.0e-6 {
                    ambiguous = true;
                    return false;
                }
                crossings += 1;
            }
            true
        });
        if !ambiguous {
            return crossings % 2 == 1;
        }
    }
    // Degenerate alignments are resolved by counting distinct ray intersections.
    let direction = Vec3::new(0.854_357, 0.371_391, 0.363_149);
    let mut hits = Vec::new();
    accel.visit_ray(point, direction, f32::INFINITY, |index| {
        let triangle = mesh.triangles()[index];
        let [a, b, c] = triangle.map(|index| mesh.vertices()[index]);
        let edge1 = b - a;
        let edge2 = c - a;
        let relative = point - a;
        let p = direction.cross(edge2);
        let determinant = edge1.dot(p);
        if determinant.abs() <= f32::EPSILON * edge1.length() * edge2.length() * direction.length()
        {
            return true;
        }
        let inverse = 1.0 / determinant;
        let u = relative.dot(p) * inverse;
        let q = relative.cross(edge1);
        let v = direction.dot(q) * inverse;
        let t = edge2.dot(q) * inverse;
        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 1.0e-6 {
            hits.push(t);
        }
        true
    });
    hits.sort_unstable_by(f32::total_cmp);
    hits.dedup_by(|a, b| (*a - *b).abs() <= f32::EPSILON * a.abs().max(b.abs()).max(1.0) * 4.0);
    hits.len() % 2 == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tetrahedron() -> ObjMesh {
        ObjMesh::from_obj_str(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n",
        )
        .unwrap()
    }

    #[test]
    fn mesh_region_uses_closed_geometry_and_transform() {
        let meshes = HashMap::from([("volume.obj".into(), MeshVolume::new(tetrahedron()))]);
        let region = ForceRegion {
            kind: ForceRegionKind::Mesh,
            mesh_path: Some("volume.obj".into()),
            position: [10.0, 0.0, 0.0],
            rotation_degrees: [0.0, 0.0, 90.0],
            scale: [2.0, 1.0, 1.0],
            ..Default::default()
        };
        let prepared = PreparedRegion::new(&region, &meshes).unwrap();
        assert!(prepared.contains(Vec3::new(9.9, 0.2, 0.1)));
        assert!(!prepared.contains(Vec3::new(9.2, 1.6, 0.8)));
        assert!(!prepared.contains(Vec3::new(11.0, 0.0, 0.0)));
        assert!(prepared.contains(Vec3::new(10.0, 0.0, 0.0)));
    }

    #[test]
    fn closed_mesh_with_degenerate_pole_faces_remains_a_valid_volume() {
        let mesh = ObjMesh::from_obj_str(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\n\
             f 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\nf 1 1 2\n",
        )
        .unwrap();
        let meshes = HashMap::from([("sphere".into(), MeshVolume::new(mesh))]);
        let region = ForceRegion {
            kind: ForceRegionKind::Mesh,
            mesh_path: Some("sphere".into()),
            ..Default::default()
        };
        let prepared = PreparedRegion::new(&region, &meshes).unwrap();
        assert!(prepared.contains(Vec3::new(0.1, 0.1, 0.1)));
        assert!(prepared.contains(Vec3::ZERO));
        assert!(!prepared.contains(Vec3::new(1.1, 0.0, 0.0)));
    }

    #[test]
    fn mesh_region_preserves_thin_shells_and_cavities() {
        let mesh = ObjMesh::from_obj_str(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n\
             v 0.000005 0.000005 0.000005\nv 0.999985 0.000005 0.000005\n\
             v 0.000005 0.999985 0.000005\nv 0.000005 0.000005 0.999985\n\
             f 5 7 6\nf 5 6 8\nf 6 7 8\nf 7 5 8\n",
        )
        .unwrap();
        let meshes = HashMap::from([("shell.obj".into(), MeshVolume::new(mesh))]);
        let region = ForceRegion {
            kind: ForceRegionKind::Mesh,
            mesh_path: Some("shell.obj".into()),
            ..Default::default()
        };
        let prepared = PreparedRegion::new(&region, &meshes).unwrap();
        assert!(prepared.contains(Vec3::new(0.000002, 0.2, 0.2)));
        assert!(!prepared.contains(Vec3::new(0.1, 0.1, 0.1)));
    }

    #[test]
    fn mesh_region_rejects_missing_open_and_degenerate_meshes() {
        let region = ForceRegion {
            kind: ForceRegionKind::Mesh,
            mesh_path: Some("shape.obj".into()),
            ..Default::default()
        };
        assert_eq!(
            PreparedRegion::new(&region, &HashMap::new())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::NotFound
        );
        let open = ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let meshes = HashMap::from([("shape.obj".into(), MeshVolume::new(open))]);
        assert!(PreparedRegion::new(&region, &meshes)
            .err()
            .unwrap()
            .to_string()
            .contains("closed"));
        let degenerate = ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 2 0 0\nf 1 2 3\n").unwrap();
        assert!(MeshVolume::new(degenerate)
            .unwrap_err()
            .contains("degenerate"));
    }

    #[test]
    fn mesh_region_rejects_edge_and_vertex_nonmanifold_topology() {
        let edge = ObjMesh::from_obj_str(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 -1 0\nv 0 0 1\n\
             f 1 2 3\nf 1 2 4\nf 1 2 5\n",
        )
        .unwrap();
        let error = MeshVolume::new(edge).unwrap_err();
        assert!(error.contains("6 boundary edges"));
        assert!(error.contains("1 edges shared by more than two faces"));

        let touching = ObjMesh::from_obj_str(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\n\
             v -1 0 0\nv 0 -1 0\nv 0 0 -1\n\
             f 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n\
             f 1 6 5\nf 1 5 7\nf 5 6 7\nf 6 1 7\n",
        )
        .unwrap();
        assert!(MeshVolume::new(touching)
            .unwrap_err()
            .contains("1 non-manifold vertices"));
    }

    #[test]
    fn primitive_regions_include_boundaries() {
        let meshes = HashMap::new();
        let mut region = ForceRegion {
            kind: ForceRegionKind::Sphere,
            position: [2.0, 0.0, 0.0],
            radius: 2.0,
            ..Default::default()
        };
        let prepared = PreparedRegion::new(&region, &meshes).unwrap();
        assert!(prepared.contains(Vec3::new(4.0, 0.0, 0.0)));
        assert!(!prepared.contains(Vec3::new(4.001, 0.0, 0.0)));
        region.kind = ForceRegionKind::Box;
        region.half_extents = [1.0, 2.0, 3.0];
        let prepared = PreparedRegion::new(&region, &meshes).unwrap();
        assert!(prepared.contains(Vec3::new(3.0, 2.0, 3.0)));
        assert!(!prepared.contains(Vec3::new(3.001, 0.0, 0.0)));
    }
}
