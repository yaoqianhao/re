use glam::{Vec2, Vec3, Vec4};
use particle_core::{
    EffectAsset, EmitterSourceKind, EmitterTrack, MeshSampling, ModuleAsset, ModuleStage, Particle,
    TrailEmitMode, TrailEmitPoint, TrailEmitSettings, TrailEmitVelocity,
};
use std::collections::{HashMap, HashSet};
use std::io;
use std::time::Instant;

mod beam;
mod burst;
mod force_region;
pub mod gpu;
mod mesh_accel;
#[cfg(test)]
mod surface_overlap;
mod wormhole;
pub use force_region::MeshVolume;
pub use gpu::{
    timestamp_elapsed_ms, DrawIndirectArgs, GpuParticleSimulator, SpriteFogParams,
    SpritePreviewView, SpriteRendererDraw,
};
pub use wormhole::WormholeStats;

#[derive(Debug, Clone, Default)]
pub struct ObjMesh {
    vertices: Vec<Vec3>,
    texture_coordinates: Vec<Vec2>,
    triangles: Vec<[usize; 3]>,
    triangle_uvs: Vec<[Vec2; 3]>,
    normalized_vertices: Vec<Vec3>,
    cumulative_triangle_areas: Vec<f64>,
    total_surface_area: f64,
    acceleration: std::sync::Arc<std::sync::OnceLock<mesh_accel::MeshAccel>>,
    /// Feature edges (sharp creases and boundary edges), cached lazily so a
    /// dense OBJ does not pay for the pass unless the editor previews edges.
    feature_edges: std::sync::Arc<std::sync::OnceLock<Vec<[usize; 2]>>>,
    /// Topology-simplified mesh (vertex clustering), cached lazily; keeps the
    /// editor preview able to draw a recognizable solid shape within budget.
    simplified: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<ObjMesh>>>,
}

impl PartialEq for ObjMesh {
    fn eq(&self, other: &Self) -> bool {
        self.vertices == other.vertices
            && self.texture_coordinates == other.texture_coordinates
            && self.triangles == other.triangles
            && self.triangle_uvs == other.triangle_uvs
            && self.normalized_vertices == other.normalized_vertices
            && self.cumulative_triangle_areas == other.cumulative_triangle_areas
            && self.total_surface_area == other.total_surface_area
    }
}

/// Maximum triangles kept by the editor preview simplification. Enough to
/// draw a recognizable solid surface per particle while leaving headroom for
/// many particles inside the shared preview triangle budget.
const PREVIEW_SIMPLIFIED_TRIANGLE_TARGET: usize = 20_000;
/// Cosine threshold for a crease edge: adjacent faces whose normals differ by
/// more than this angle are considered a sharp feature.
const FEATURE_EDGE_CREASE_COSINE: f32 = 0.6;

impl ObjMesh {
    pub(crate) fn acceleration(&self) -> &mesh_accel::MeshAccel {
        self.acceleration
            .get_or_init(|| mesh_accel::MeshAccel::new(self))
    }

    pub fn from_obj_str(contents: &str) -> io::Result<Self> {
        let mut mesh = Self::default();
        let mut triangle_uv_indices = Vec::new();
        for (line_index, line) in contents.lines().enumerate() {
            let mut fields = line
                .split('#')
                .next()
                .unwrap_or_default()
                .split_whitespace();
            match fields.next() {
                Some("v") => {
                    let values: Result<Vec<f32>, _> =
                        fields.take(3).map(str::parse::<f32>).collect();
                    let values = values.map_err(|error| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("invalid vertex on OBJ line {}: {error}", line_index + 1),
                        )
                    })?;
                    if values.len() != 3 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("OBJ vertex on line {} needs 3 coordinates", line_index + 1),
                        ));
                    }
                    if values.iter().any(|value| !value.is_finite()) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("non-finite vertex on OBJ line {}", line_index + 1),
                        ));
                    }
                    mesh.vertices
                        .push(Vec3::new(values[0], values[1], values[2]));
                }
                Some("vt") => {
                    let values: Result<Vec<f32>, _> =
                        fields.take(2).map(str::parse::<f32>).collect();
                    let values = values.map_err(|error| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "invalid texture coordinate on OBJ line {}: {error}",
                                line_index + 1
                            ),
                        )
                    })?;
                    if values.len() != 2 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "OBJ texture coordinate on line {} needs 2 values",
                                line_index + 1
                            ),
                        ));
                    }
                    if values.iter().any(|value| !value.is_finite()) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "non-finite texture coordinate on OBJ line {}",
                                line_index + 1
                            ),
                        ));
                    }
                    mesh.texture_coordinates
                        .push(Vec2::new(values[0], values[1]));
                }
                Some("f") => {
                    let face: Result<Vec<(usize, Option<usize>)>, io::Error> = fields
                        .map(|field| {
                            let mut indices = field.split('/');
                            let vertex = Self::resolve_obj_index(
                                indices.next().unwrap_or_default(),
                                mesh.vertices.len(),
                                line_index + 1,
                                "face vertex",
                            )?;
                            let texture = indices
                                .next()
                                .filter(|index| !index.is_empty())
                                .map(|index| {
                                    Self::resolve_obj_index(
                                        index,
                                        mesh.texture_coordinates.len(),
                                        line_index + 1,
                                        "texture coordinate",
                                    )
                                })
                                .transpose()?;
                            Ok((vertex, texture))
                        })
                        .collect();
                    let face = face?;
                    if face.len() < 3 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "OBJ face on line {} needs at least 3 vertices",
                                line_index + 1
                            ),
                        ));
                    }
                    for index in 1..face.len() - 1 {
                        let triangle = [face[0], face[index], face[index + 1]];
                        mesh.triangles.push(triangle.map(|(vertex, _)| vertex));
                        triangle_uv_indices.push(triangle.map(|(_, texture)| texture));
                    }
                }
                _ => {}
            }
        }
        if mesh.vertices.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "OBJ contains no vertex positions",
            ));
        }
        mesh.build_caches();
        mesh.triangle_uvs = triangle_uv_indices
            .iter()
            .zip(&mesh.triangles)
            .map(|(indices, triangle)| match indices {
                [Some(a), Some(b), Some(c)] => [
                    mesh.texture_coordinates[*a],
                    mesh.texture_coordinates[*b],
                    mesh.texture_coordinates[*c],
                ],
                _ => triangle.map(|index| {
                    let vertex = mesh.normalized_vertices[index];
                    Vec2::new(vertex.x + 0.5, 0.5 - vertex.y)
                }),
            })
            .collect();
        Ok(mesh)
    }

    fn build_caches(&mut self) {
        let min = self
            .vertices
            .iter()
            .copied()
            .reduce(Vec3::min)
            .unwrap_or(Vec3::ZERO);
        let max = self
            .vertices
            .iter()
            .copied()
            .reduce(Vec3::max)
            .unwrap_or(Vec3::ONE);
        let center = (min + max) * 0.5;
        let extent = (max - min).max_element().max(f32::EPSILON);
        self.normalized_vertices = self
            .vertices
            .iter()
            .map(|vertex| (*vertex - center) / extent)
            .collect();
        self.cumulative_triangle_areas.clear();
        self.total_surface_area = 0.0;
        for triangle in &self.triangles {
            let a = self.vertices[triangle[0]].as_dvec3();
            let b = self.vertices[triangle[1]].as_dvec3();
            let c = self.vertices[triangle[2]].as_dvec3();
            self.total_surface_area += (b - a).cross(c - a).length() * 0.5;
            self.cumulative_triangle_areas.push(self.total_surface_area);
        }
    }

    pub fn normalized_vertices(&self) -> &[Vec3] {
        &self.normalized_vertices
    }

    pub fn vertices(&self) -> &[Vec3] {
        &self.vertices
    }

    pub fn triangles(&self) -> &[[usize; 3]] {
        &self.triangles
    }

    pub fn can_sample_surface(&self) -> bool {
        self.total_surface_area > 0.0 && self.total_surface_area.is_finite()
    }

    pub fn triangle_uvs(&self) -> &[[Vec2; 3]] {
        &self.triangle_uvs
    }

    /// Feature edges for the editor preview: boundary edges (used by exactly
    /// one triangle) plus sharp creases where adjacent face normals diverge.
    /// Cached after the first call; dense meshes pay the pass once.
    pub fn feature_edges(&self) -> &[[usize; 2]] {
        self.feature_edges
            .get_or_init(|| self.compute_feature_edges(FEATURE_EDGE_CREASE_COSINE))
    }

    /// Lazily computed topology-simplified copy of this mesh, targeting
    /// [`PREVIEW_SIMPLIFIED_TRIANGLE_TARGET`] triangles via vertex clustering.
    pub fn simplified_preview(&self) -> std::sync::Arc<ObjMesh> {
        self.simplified
            .get_or_init(|| {
                std::sync::Arc::new(
                    self.simplify_by_vertex_clustering(PREVIEW_SIMPLIFIED_TRIANGLE_TARGET),
                )
            })
            .clone()
    }

    fn compute_feature_edges(&self, crease_cosine: f32) -> Vec<[usize; 2]> {
        use std::collections::HashMap;
        // Map each undirected edge to the normals of its (up to two)
        // adjacent faces.
        let mut edge_faces: HashMap<[u32; 2], [Option<Vec3>; 2]> = HashMap::new();
        for (triangle_index, triangle) in self.triangles.iter().enumerate() {
            let normal = self.face_normal(triangle_index);
            for edge in [
                [triangle[0], triangle[1]],
                [triangle[1], triangle[2]],
                [triangle[2], triangle[0]],
            ] {
                let key = [edge[0] as u32, edge[1] as u32];
                let key = if key[0] < key[1] {
                    key
                } else {
                    [key[1], key[0]]
                };
                let slot = edge_faces.entry(key).or_insert([None, None]);
                if slot[0].is_none() {
                    slot[0] = normal;
                } else if slot[1].is_none() {
                    slot[1] = normal;
                }
            }
        }
        let mut edges = Vec::new();
        for (&[a, b], faces) in &edge_faces {
            let Some(normal_a) = faces[0] else { continue };
            match faces[1] {
                Some(normal_b) => {
                    // Interior edge: keep it when the normals diverge (crease).
                    if normal_a.dot(normal_b) < crease_cosine {
                        edges.push([a as usize, b as usize]);
                    }
                }
                None => {
                    // Boundary edge with only one adjacent face.
                    edges.push([a as usize, b as usize]);
                }
            }
        }
        edges.sort_unstable();
        edges.dedup();
        edges
    }

    fn face_normal(&self, triangle_index: usize) -> Option<Vec3> {
        let triangle = self.triangles.get(triangle_index)?;
        let a = self.vertices[triangle[0]];
        let b = self.vertices[triangle[1]];
        let c = self.vertices[triangle[2]];
        let normal = (b - a).cross(c - a);
        let length = normal.length();
        if length.is_finite() && length > f32::EPSILON {
            Some(normal / length)
        } else {
            None
        }
    }

    /// Vertex-cluster simplification: quantize vertex positions into a grid,
    /// merge each cell into one representative vertex, and rebuild triangles.
    /// Degenerate (collapsed) triangles are dropped. UVs fall back to the
    /// normalized position projection used for meshes without explicit UVs.
    fn simplify_by_vertex_clustering(&self, target_triangles: usize) -> ObjMesh {
        if self.triangles.len() <= target_triangles {
            return self.clone_shallow();
        }
        // Try increasing cell sizes until the output fits the target; grid
        // assumptions vary wildly across meshes (uniform shells, disconnected
        // islands, dense seams), so a single estimate is unreliable. Use a
        // gentle 1.25x growth so the triangle count descends gradually, and
        // keep the last result that still exceeded the target when the
        // accepted one collapses too far (the descent is steep, not smooth).
        let mut cell = self.cluster_cell_size(target_triangles);
        let mut simplified = self.simplify_with_cell(cell);
        let mut last_over_budget = simplified.clone_shallow();
        for _ in 0..16 {
            if simplified.triangles.len() <= target_triangles {
                break;
            }
            last_over_budget = simplified.clone_shallow();
            cell *= 1.25;
            simplified = self.simplify_with_cell(cell);
        }
        if simplified.triangles.len() < target_triangles / 40
            && !last_over_budget.triangles.is_empty()
        {
            // Collapsed too far: a slightly denser over-budget mesh looks far
            // more recognizable than a nearly empty one.
            simplified = last_over_budget;
        }
        simplified
    }

    fn simplify_with_cell(&self, cell: f32) -> ObjMesh {
        use std::collections::HashMap;
        let quantize = |vertex: Vec3| {
            [
                (vertex.x / cell).floor() as i64,
                (vertex.y / cell).floor() as i64,
                (vertex.z / cell).floor() as i64,
            ]
        };
        let mut cluster_vertices: HashMap<[i64; 3], usize> = HashMap::new();
        let mut new_vertices: Vec<Vec3> = Vec::new();
        let mut new_triangles: Vec<[usize; 3]> = Vec::new();
        for triangle in &self.triangles {
            let mapped: Option<[usize; 3]> = triangle
                .iter()
                .map(|&index| {
                    let key = quantize(self.vertices[index]);
                    match cluster_vertices.get(&key) {
                        Some(&existing) => Some(existing),
                        None => {
                            let next = new_vertices.len();
                            cluster_vertices.insert(key, next);
                            new_vertices.push(self.vertices[index]);
                            Some(next)
                        }
                    }
                })
                .collect::<Option<Vec<usize>>>()
                .and_then(|indices| <[usize; 3]>::try_from(indices).ok());
            if let Some([a, b, c]) = mapped {
                if a != b && b != c && c != a {
                    new_triangles.push([a, b, c]);
                }
            }
        }
        let mut simplified = ObjMesh::default();
        simplified.vertices = new_vertices;
        simplified.triangles = new_triangles;
        simplified.build_caches();
        simplified.triangle_uvs = simplified
            .triangles
            .iter()
            .map(|triangle| {
                triangle.map(|index| {
                    let vertex = simplified.normalized_vertices[index];
                    Vec2::new(vertex.x + 0.5, 0.5 - vertex.y)
                })
            })
            .collect();
        simplified
    }

    /// Grid cell size chosen so the clustering lands near the target: assume
    /// vertex count tracks the triangle count and scale the per-axis cell
    /// count with the cube root of the compression ratio. Iterated once if
    /// the first pass misses the target badly.
    fn cluster_cell_size(&self, target_triangles: usize) -> f32 {
        let min = self
            .vertices
            .iter()
            .copied()
            .reduce(Vec3::min)
            .unwrap_or(Vec3::ZERO);
        let max = self
            .vertices
            .iter()
            .copied()
            .reduce(Vec3::max)
            .unwrap_or(Vec3::ONE);
        let extent = (max - min).max_element().max(f32::EPSILON);
        // Surface meshes concentrate vertices on a 2D manifold, not in the
        // volume, so size the grid by the square root of the cluster budget
        // (a 2D scaling) — a cube-root (3D) estimate collapses thin features
        // like a sword blade whose thickness is below the cell size.
        let target_clusters = (target_triangles / 2).max(64);
        let cells = (target_clusters as f32).sqrt().clamp(16.0, 1024.0);
        extent / cells
    }

    /// Copy without lazily cached derived data (feature edges / simplified
    /// mesh), used as the base for simplified copies.
    fn clone_shallow(&self) -> ObjMesh {
        ObjMesh {
            vertices: self.vertices.clone(),
            texture_coordinates: self.texture_coordinates.clone(),
            triangles: self.triangles.clone(),
            triangle_uvs: self.triangle_uvs.clone(),
            normalized_vertices: self.normalized_vertices.clone(),
            cumulative_triangle_areas: self.cumulative_triangle_areas.clone(),
            total_surface_area: self.total_surface_area,
            acceleration: std::sync::Arc::new(std::sync::OnceLock::new()),
            feature_edges: std::sync::Arc::new(std::sync::OnceLock::new()),
            simplified: std::sync::Arc::new(std::sync::OnceLock::new()),
        }
    }

    pub fn load_obj(path: &std::path::Path) -> io::Result<Self> {
        let contents = std::fs::read_to_string(path)?;
        Self::from_obj_str(&contents)
    }

    fn resolve_obj_index(index: &str, count: usize, line: usize, label: &str) -> io::Result<usize> {
        let index = index.parse::<isize>().map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid {label} index on OBJ line {line}: {error}"),
            )
        })?;
        let resolved = if index > 0 {
            index - 1
        } else {
            count as isize + index
        };
        if resolved < 0 || resolved as usize >= count {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{label} index out of range on OBJ line {line}"),
            ));
        }
        Ok(resolved as usize)
    }

    pub fn sample_vertex(&self, random: f32) -> io::Result<Vec3> {
        if self.vertices.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "mesh has no vertices",
            ));
        }
        let index = ((random.clamp(0.0, 1.0 - f32::EPSILON) * self.vertices.len() as f32) as usize)
            .min(self.vertices.len() - 1);
        Ok(self.vertices[index])
    }

    pub fn sample_surface(&self, select: f32, u: f32, v: f32) -> io::Result<Vec3> {
        if !self.can_sample_surface() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "mesh has no non-degenerate triangles for surface sampling",
            ));
        }
        let threshold = f64::from(select.clamp(0.0, 1.0 - f32::EPSILON)) * self.total_surface_area;
        let triangle_index = self
            .cumulative_triangle_areas
            .partition_point(|area| *area <= threshold)
            .min(self.triangles.len() - 1);
        let triangle = self.triangles[triangle_index];
        let a = self.vertices[triangle[0]];
        let b = self.vertices[triangle[1]];
        let c = self.vertices[triangle[2]];
        let root_u = u.clamp(0.0, 1.0).sqrt();
        let v = v.clamp(0.0, 1.0);
        Ok(a * (1.0 - root_u) + b * (root_u * (1.0 - v)) + c * (root_u * v))
    }
}

fn sample_sphere_surface(radius: f32, random_a: f32, random_b: f32) -> Vec3 {
    let vertical = random_a.clamp(0.0, 1.0) * 2.0 - 1.0;
    let angle = random_b.clamp(0.0, 1.0) * std::f32::consts::TAU;
    let horizontal = (1.0 - vertical * vertical).max(0.0).sqrt();
    Vec3::new(horizontal * angle.cos(), vertical, horizontal * angle.sin()) * radius
}

/// 方案 C：从注入的父丝快照里确定性地挑一个出生点。
///
/// 返回 `(抖动后的位置, 该点切向)`；无可用父丝快照时返回 `None`（不出生）。
/// 纯函数——不读 `self`，便于契约测试与两端共用口径。
fn pick_trail_point(
    frames: &[TrailSourceFrame],
    settings: &TrailEmitSettings,
    randoms: &[f32; 5],
    batch_offset: usize,
    batch_count: usize,
) -> Option<(Vec3, Vec3)> {
    let frame = frames
        .iter()
        .find(|frame| frame.parent_emitter == settings.parent_emitter)?;
    if frame.points.is_empty() {
        return None;
    }
    // 候选点按「弧时间顺序」扁平化：每条轨迹贡献若干点，轨迹之间按注入顺序拼接。
    // 预算：最多 max_points_per_track × 轨迹数，避免父丝很多时 O(n²)。
    let per_track = settings.max_points_per_track.max(1);
    let mut candidates: Vec<&TrailEmitPoint> = Vec::new();
    // 由于注入时把多条轨迹拼成一个扁平 Vec，这里用相邻点的 arc 回退判定轨迹边界
    // （arc 在每条轨迹内单调递增，跨轨迹时回退到较小值）。
    let mut track_start = 0usize;
    for i in 1..=frame.points.len() {
        let boundary =
            i == frame.points.len() || frame.points[i].arc + 1.0e-4 < frame.points[i - 1].arc;
        if boundary {
            let slice = &frame.points[track_start..i];
            let picked = match settings.mode {
                TrailEmitMode::Newest => slice.last().into_iter().collect::<Vec<_>>(),
                TrailEmitMode::ArcStride => {
                    let max_arc = slice.last().map(|p| p.arc).unwrap_or(0.0);
                    let from = settings.arc_start.clamp(0.0, 1.0) * max_arc;
                    let to = settings.arc_end.clamp(0.0, 1.0) * max_arc;
                    let stride = settings.arc_stride.max(1.0e-4);
                    let mut out = Vec::new();
                    let mut target = from;
                    for point in slice {
                        if point.arc >= target && point.arc <= to && out.len() < per_track {
                            out.push(point);
                            target += stride;
                        }
                    }
                    if out.is_empty() {
                        slice.last().into_iter().collect::<Vec<_>>()
                    } else {
                        out
                    }
                }
                TrailEmitMode::Random => {
                    let index = (randoms[4].clamp(0.0, 1.0) * slice.len() as f32) as usize;
                    slice
                        .get(index.min(slice.len().saturating_sub(1)))
                        .into_iter()
                        .collect()
                }
            };
            candidates.extend(picked.into_iter().take(per_track));
            track_start = i;
        }
    }
    if candidates.is_empty() {
        return None;
    }
    // batch_offset 轮转候选，让同帧多个出生落在不同丝点上；Random 模式
    // 已用 randoms[4] 选点，这里再叠加轮转无妨（确定性）。
    let index = if batch_count > 1 {
        batch_offset % candidates.len()
    } else {
        (randoms[4].clamp(0.0, 1.0) * candidates.len() as f32) as usize % candidates.len()
    };
    let selected = candidates[index];
    // 抖动：球面均匀方向 × jitter，randoms[2..5] 提供三分量。
    let jitter = settings.jitter.max(0.0);
    let position = if jitter > 0.0 {
        let dir = Vec3::new(
            randoms[2] * 2.0 - 1.0,
            randoms[3] * 2.0 - 1.0,
            randoms[4] * 2.0 - 1.0,
        );
        selected.position + dir.normalize_or_zero() * jitter
    } else {
        selected.position
    };
    Some((position, selected.direction))
}

fn sample_cone_direction(axis: Vec3, angle_radians: f32, random_a: f32, random_b: f32) -> Vec3 {
    let axis = axis.normalize_or_zero();
    let axis = if axis == Vec3::ZERO { Vec3::Y } else { axis };
    let angle = angle_radians.clamp(0.0, std::f32::consts::PI);
    let cos_theta = 1.0 - random_a.clamp(0.0, 1.0) * (1.0 - angle.cos());
    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
    let phi = random_b.clamp(0.0, 1.0) * std::f32::consts::TAU;
    let reference = if axis.y.abs() < 0.999 {
        Vec3::Y
    } else {
        Vec3::X
    };
    let tangent = axis.cross(reference).normalize_or_zero();
    let bitangent = axis.cross(tangent).normalize_or_zero();
    (axis * cos_theta + tangent * (sin_theta * phi.cos()) + bitangent * (sin_theta * phi.sin()))
        .normalize_or_zero()
}

fn sample_box_surface(extents: [f32; 3], select: f32, u: f32, v: f32) -> Vec3 {
    let half = Vec3::new(
        extents[0].abs() * 0.5,
        extents[1].abs() * 0.5,
        extents[2].abs() * 0.5,
    );
    let face_areas = [half.y * half.z, half.x * half.z, half.x * half.y];
    let total_area = face_areas.iter().sum::<f32>() * 2.0;
    if total_area <= f32::EPSILON {
        return Vec3::ZERO;
    }

    let mut target = select.clamp(0.0, 1.0 - f32::EPSILON) * total_area;
    let mut selected_axis = 0;
    let mut side = -1.0;
    for (axis, area) in face_areas.into_iter().enumerate() {
        if target < area {
            selected_axis = axis;
            side = -1.0;
            break;
        }
        target -= area;
        if target < area {
            selected_axis = axis;
            side = 1.0;
            break;
        }
        target -= area;
    }
    let u = u.clamp(0.0, 1.0) * 2.0 - 1.0;
    let v = v.clamp(0.0, 1.0) * 2.0 - 1.0;
    match selected_axis {
        0 => Vec3::new(side * half.x, u * half.y, v * half.z),
        1 => Vec3::new(u * half.x, side * half.y, v * half.z),
        _ => Vec3::new(u * half.x, v * half.y, side * half.z),
    }
}

fn particle_spawn_randoms(seed: u64, emitter_index: usize, spawn_index: u32) -> [f32; 5] {
    let emitter_seed = seed as u32 ^ (emitter_index as u32).wrapping_mul(0x85EB_CA6B);
    let seed = emitter_seed ^ spawn_index;
    [
        random01(seed.wrapping_add(0x9E37_79B9)),
        random01(seed.wrapping_add(0x85EB_CA6B)),
        random01(seed.wrapping_add(0xC2B2_AE35)),
        random01(seed.wrapping_add(0x27D4_EB2F)),
        random01(seed.wrapping_add(0x1656_67B1)),
    ]
}

fn random01(seed: u32) -> f32 {
    let mut value = seed ^ 0x9E37_79B9;
    value ^= value >> 16;
    value = value.wrapping_mul(0x85EB_CA6B);
    value ^= value >> 13;
    value = value.wrapping_mul(0xC2B2_AE35);
    value ^= value >> 16;
    value as f32 / u32::MAX as f32
}

fn force_parameter(module: &ModuleAsset, name: &str, default: f32) -> f32 {
    module.parameters.get(name).copied().unwrap_or(default)
}

// ---------- curl 噪声流场（FX-21A 路径 A，设计见 docs/curl流场模块设计方案.md） ----------
//
// 口径：标量势场 ψ = (ψ₁,ψ₂,ψ₃)（三个独立 value 噪声场，seed 偏移互相独立），
// v(p) = curl ψ 用中心差分近似。curl 的散度恒为 0——粒子只沿流线卷绕，
// 不会被泵进/泵出任何区域（烟丝观感的数学来源）。
// 确定性：噪声只用位置 + 模块参数 + age（流场演化相位），同输入同输出。

/// 3D value 噪声：网格哈希 + quintic 平滑插值。返回 [0,1]。
fn value_noise3(p: Vec3, seed: u32) -> f32 {
    let ix = p.x.floor() as i32;
    let iy = p.y.floor() as i32;
    let iz = p.z.floor() as i32;
    let fx = p.x - ix as f32;
    let fy = p.y - iy as f32;
    let fz = p.z - iz as f32;
    // Quintic fade（Perlin 改进版平滑曲线，C2 连续——curl 差分不出格棱）。
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (ux, uy, uz) = (fade(fx), fade(fy), fade(fz));
    let corner = |dx: i32, dy: i32, dz: i32| -> f32 {
        // 网格角点哈希：坐标混合 + seed，走 random01 链。
        // 全程 u32 回绕运算（坐标负数分量 as u32 后同样散开，无符号问题）。
        let h = ((ix + dx) as u32).wrapping_mul(0x8DA6_B343)
            ^ (((iy + dy) as u32)
                .wrapping_mul(0xD816_3841)
                .wrapping_add(0x9E37_79B9))
            ^ (((iz + dz) as u32)
                .wrapping_mul(0xCB1A_B31B)
                .wrapping_add(seed));
        random01(h)
    };
    let c000 = corner(0, 0, 0);
    let c100 = corner(1, 0, 0);
    let c010 = corner(0, 1, 0);
    let c110 = corner(1, 1, 0);
    let c001 = corner(0, 0, 1);
    let c101 = corner(1, 0, 1);
    let c011 = corner(0, 1, 1);
    let c111 = corner(1, 1, 1);
    let x00 = c000 + (c100 - c000) * ux;
    let x10 = c010 + (c110 - c010) * ux;
    let x01 = c001 + (c101 - c001) * ux;
    let x11 = c011 + (c111 - c011) * ux;
    let y0 = x00 + (x10 - x00) * uy;
    let y1 = x01 + (x11 - x01) * uy;
    y0 + (y1 - y0) * uz
}

/// 单势场分量采样：位置 × scale + 时间相位，三分量各自独立 seed 偏移。
fn curl_potential(p: Vec3, phase: f32, seed: u32, component: u32) -> f32 {
    let q = p + Vec3::new(phase, phase * 0.7, phase * 1.3);
    value_noise3(q, seed ^ component)
}

/// curl 流场加速度：中心差分近似（设计文档 §2.1）。
fn curl_noise_acceleration(
    p: Vec3,
    age: f32,
    strength: f32,
    scale: f32,
    time_scale: f32,
    speed_scale: f32,
    seed: u32,
) -> Vec3 {
    if scale <= 0.0 || strength == 0.0 {
        return Vec3::ZERO;
    }
    let phase = age * time_scale;
    let sp = p * scale;
    // 差分步长：噪声空间的 0.1 格（比网格细一个量级，差分误差可忽略）。
    let eps = 0.1 / scale;
    let sample = |p: Vec3, component: u32| curl_potential(p, phase, seed, component);
    let e = Vec3::new(eps, 0.0, 0.0);
    // ψ₁: component 0, ψ₂: 1, ψ₃: 2（seed 异质偏移保证独立）。
    let dy1 = (sample(sp + Vec3::new(0.0, eps, 0.0), 0) - sample(sp - Vec3::new(0.0, eps, 0.0), 0))
        / (2.0 * eps);
    let dz1 = (sample(sp + Vec3::new(0.0, 0.0, eps), 0) - sample(sp - Vec3::new(0.0, 0.0, eps), 0))
        / (2.0 * eps);
    let dx2 = (sample(sp + e, 1) - sample(sp - e, 1)) / (2.0 * eps);
    let dz2 = (sample(sp + Vec3::new(0.0, 0.0, eps), 1) - sample(sp - Vec3::new(0.0, 0.0, eps), 1))
        / (2.0 * eps);
    let dx3 = (sample(sp + e, 2) - sample(sp - e, 2)) / (2.0 * eps);
    let dy3 = (sample(sp + Vec3::new(0.0, eps, 0.0), 2) - sample(sp - Vec3::new(0.0, eps, 0.0), 2))
        / (2.0 * eps);
    // curl ψ（差分口径已含 1/eps，输出幅度 ~O(1)）。
    Vec3::new(dy3 - dz2, dz1 - dx3, dx2 - dy1) * strength * speed_scale
}

// ---------- velocity_field 预烘焙体积流场（FX-21A 路径 B，设计见 docs/velocity_field体积流场模块设计方案.md） ----------
//
// Houdini Volume Wrangle 架构参考：烘焙阶段在 N³ 体素网格上算一次 curl-of-fbm
// （多倍频叠加），运行时粒子按位置三线性插值查询 + 趋近式拖拽力。
// 与逐粒子实时 curl（路径 A）的差别：
//   1. 噪声成本从 18 次采样/粒子/帧 降为 8 次插值查表/粒子/帧；
//   2. 烘焙时自由叠加任意倍频——丝缕分叉汇合观感的来源；
//   3. 以力而非直接改速度的方式施加（Houdini 要点：避免速度突变）。
// 确定性：烘焙只用体素坐标 + 模块参数，同输入同输出。

/// 预烘焙的 curl-fbm 速度体积场。
///
/// 时间演化：烘焙 `PHASE_FRAMES` 个相位帧（势场平移 phase × i），运行时按
/// age 在相邻两帧间线性插值——静态场的空间驻点会随时间漂移，粒子不会
/// 停在 value-noise 平台区（v6 教训：静态场 5s 后粒子驻停，拖尾停采成光团）。
#[derive(Debug, Clone)]
pub struct VelocityField {
    resolution: u32,
    origin: Vec3,
    spacing: f32,
    /// 相位帧数（≥1）；frame(i) 与 frame(i+1) 按 age 插值。
    phase_frames: usize,
    /// phase_frames × res³ 体素的速度向量，按帧序、帧内 z-y-x 序存储。
    data: Vec<Vec3>,
}

impl VelocityField {
    /// 烘焙：遍历体素，中心差分求 curl-of-fbm（复用 value_noise3）。
    ///
    /// `bounds_min`/`bounds_max` 是场覆盖的世界轴对齐盒；每倍频 scale ×2、
    /// amp ×0.5，分量 seed 互异（复用 curl_potential 的 component 偏移口径）。
    /// `time_scale` 控制相位帧间演化速度（0 = 退化为静态单帧）。
    pub fn bake(
        resolution: u32,
        bounds_min: Vec3,
        bounds_max: Vec3,
        base_scale: f32,
        octaves: u32,
        speed_scale: f32,
        time_scale: f32,
        seed: u32,
    ) -> Self {
        let resolution = resolution.clamp(4, 128);
        let n = resolution as usize;
        let extent = (bounds_max - bounds_min).max(Vec3::splat(1.0e-4));
        // 体素间距：体素中心均匀覆盖 [min, max]（res 个中心，res-1 个间距）。
        // 各轴等比（extent 取盒对角尺度）：spacing 用单标量，取 x 轴间距口径，
        // 三轴网格间距一致保证插值与差分各向同性。
        let spacing = extent.x / (resolution.max(2) - 1) as f32;
        // 差分步长：噪声空间的 0.1 格（与 curl_noise 同口径）。
        let eps = 0.1 / base_scale.max(1.0e-4);
        // 相位帧数：4 帧 + 首尾相接（采样侧 wrap 插值）→ 周期性演化。
        // time_scale = 0 时退化为单帧静态场（省内存与烘焙时间）。
        let phase_frames = if time_scale > 0.0 { 4 } else { 1 };
        let potential = |p: Vec3, component: u32, phase: f32| -> f32 {
            // fbm 多倍频叠加：每倍频频率 ×2、幅度 ×0.5、seed 独立。
            // 相位平移口径与 curl_potential 一致（q + phase 向量偏移）。
            let q = p + Vec3::new(phase, phase * 0.7, phase * 1.3);
            let mut sum = 0.0;
            let mut amplitude = 1.0;
            let mut frequency = base_scale;
            for octave in 0..octaves.max(1) {
                sum += amplitude
                    * value_noise3(
                        q * frequency,
                        seed ^ component ^ (octave.wrapping_mul(0x5BD1)),
                    );
                amplitude *= 0.5;
                frequency *= 2.0;
            }
            sum
        };
        let sample_potential = |p: Vec3, component: u32, phase: f32| potential(p, component, phase);
        let e = Vec3::new(eps, 0.0, 0.0);
        let mut data = Vec::with_capacity(phase_frames * n * n * n);
        for frame in 0..phase_frames {
            // 相位间隔：帧间平移约 1 个噪声格，演化速度由 time_scale 缩放。
            let phase = frame as f32 * time_scale * 1.0;
            for k in 0..n {
                for j in 0..n {
                    for i in 0..n {
                        let p = bounds_min + Vec3::new(i as f32, j as f32, k as f32) * spacing;
                        let sp = p;
                        let dy = |component: u32| {
                            (sample_potential(sp + Vec3::new(0.0, eps, 0.0), component, phase)
                                - sample_potential(sp - Vec3::new(0.0, eps, 0.0), component, phase))
                                / (2.0 * eps)
                        };
                        let dz = |component: u32| {
                            (sample_potential(sp + Vec3::new(0.0, 0.0, eps), component, phase)
                                - sample_potential(sp - Vec3::new(0.0, 0.0, eps), component, phase))
                                / (2.0 * eps)
                        };
                        let dx = |component: u32| {
                            (sample_potential(sp + e, component, phase)
                                - sample_potential(sp - e, component, phase))
                                / (2.0 * eps)
                        };
                        // curl ψ = (dy₃-dz₂, dz₁-dx₃, dx₂-dy₁)，输出幅度 ~O(1)。
                        let vel =
                            Vec3::new(dy(2) - dz(1), dz(0) - dx(2), dx(1) - dy(0)) * speed_scale;
                        data.push(vel);
                    }
                }
            }
        }
        Self {
            resolution,
            origin: bounds_min,
            spacing,
            phase_frames,
            data,
        }
    }

    /// 三线性插值查询 + 相位帧间插值；粒子在网格外返回零向量（出盒即无力）。
    ///
    /// `age × time_scale` 驱动帧序（wrap 循环），帧间线性插值——场随时间
    /// 周期性演化，静态驻点不再固定。
    pub fn sample(&self, p: Vec3, field_time: f32) -> Vec3 {
        let n = self.resolution;
        if n < 2 || self.data.is_empty() {
            return Vec3::ZERO;
        }
        let grid = (p - self.origin) / self.spacing;
        if grid.x < 0.0 || grid.y < 0.0 || grid.z < 0.0 {
            return Vec3::ZERO;
        }
        let max_index = (n - 1) as f32;
        if grid.x > max_index || grid.y > max_index || grid.z > max_index {
            return Vec3::ZERO;
        }
        let i0 = grid.x.floor() as usize;
        let j0 = grid.y.floor() as usize;
        let k0 = grid.z.floor() as usize;
        let i1 = (i0 + 1).min((n - 1) as usize);
        let j1 = (j0 + 1).min((n - 1) as usize);
        let k1 = (k0 + 1).min((n - 1) as usize);
        let fx = grid.x - i0 as f32;
        let fy = grid.y - j0 as f32;
        let fz = grid.z - k0 as f32;
        let index = |i: usize, j: usize, k: usize| (k * n as usize + j) * n as usize + i;
        let lerp = |a: Vec3, b: Vec3, t: f32| a + (b - a) * t;
        let frame_voxels: usize = (n * n * n) as usize;
        // 帧序 + 帧间插值系数（wrap：最后一帧与第一帧衔接成周期）。
        let frame_float = field_time * (self.phase_frames as f32);
        let frame_index = frame_float.floor() as usize % self.phase_frames;
        let frame_next = (frame_index + 1) % self.phase_frames;
        let frame_t = frame_float - frame_float.floor();
        let base_a = frame_index * frame_voxels;
        let base_b = frame_next * frame_voxels;
        let c = |base: usize, i: usize, j: usize, k: usize| self.data[base + index(i, j, k)];
        let sample_frame = |base: usize| {
            let x00 = lerp(c(base, i0, j0, k0), c(base, i1, j0, k0), fx);
            let x10 = lerp(c(base, i0, j1, k0), c(base, i1, j1, k0), fx);
            let x01 = lerp(c(base, i0, j0, k1), c(base, i1, j0, k1), fx);
            let x11 = lerp(c(base, i0, j1, k1), c(base, i1, j1, k1), fx);
            let y0 = lerp(x00, x10, fy);
            let y1 = lerp(x01, x11, fy);
            lerp(y0, y1, fz)
        };
        let a = sample_frame(base_a);
        if self.phase_frames == 1 {
            return a;
        }
        let b = sample_frame(base_b);
        lerp(a, b, frame_t)
    }
}

fn particle_module_acceleration(module: &ModuleAsset, position: Vec3, age: f32) -> Vec3 {
    let parameter = |name, default| force_parameter(module, name, default);
    match module.id.as_str() {
        "directional_force" => Vec3::new(
            parameter("x", 0.0),
            parameter("y", 0.0),
            parameter("z", 0.0),
        ),
        "attractor" | "repulsor" => {
            let center = Vec3::new(
                parameter("center_x", 0.0),
                parameter("center_y", 0.0),
                parameter("center_z", 0.0),
            );
            let offset = center - position;
            let distance = offset.length();
            if distance <= f32::EPSILON {
                return Vec3::ZERO;
            }
            let radius = parameter("radius", 0.0).max(0.0);
            if radius > 0.0 && distance >= radius {
                return Vec3::ZERO;
            }
            let falloff = if radius > 0.0 {
                (1.0 - distance / radius)
                    .max(0.0)
                    .powf(parameter("falloff", 1.0).max(0.0))
            } else {
                1.0 / distance.max(1.0).powi(2)
            };
            let direction = if module.id == "repulsor" { -1.0 } else { 1.0 };
            offset / distance * parameter("strength", 1.0) * falloff * direction
        }
        "vortex" => {
            let center = Vec3::new(
                parameter("center_x", 0.0),
                parameter("center_y", 0.0),
                parameter("center_z", 0.0),
            );
            let axis = Vec3::new(
                parameter("axis_x", 0.0),
                parameter("axis_y", 1.0),
                parameter("axis_z", 0.0),
            )
            .normalize_or_zero();
            let axis = if axis == Vec3::ZERO { Vec3::Y } else { axis };
            let offset = position - center;
            let radial = offset - axis * offset.dot(axis);
            let distance = radial.length();
            let radius = parameter("radius", 0.0).max(0.0);
            if radius > 0.0 && distance >= radius {
                return Vec3::ZERO;
            }
            let attenuation = if radius > 0.0 {
                (1.0 - distance / radius).max(0.0)
            } else {
                1.0
            };
            let radial_direction = if distance > f32::EPSILON {
                radial / distance
            } else {
                Vec3::ZERO
            };
            (radial_direction.cross(axis) * parameter("strength", 0.8)
                - radial_direction * parameter("radial_strength", 0.0)
                + axis * parameter("axial_strength", 0.0))
                * attenuation
        }
        "curl_noise" => curl_noise_acceleration(
            position,
            age,
            parameter("strength", 1.0),
            parameter("scale", 1.0),
            parameter("time_scale", 1.0),
            parameter("speed_scale", 1.0),
            parameter("seed", 0.0) as u32,
        ),
        "vector_field" => {
            let frequency = parameter("frequency", 1.0).max(0.0);
            let phase = age * parameter("time_scale", 1.0);
            let x = position.x * frequency;
            let y = position.y * frequency;
            let z = position.z * frequency;
            Vec3::new(
                (y + phase).sin() - (z - phase).cos(),
                (z + phase).sin() - (x - phase).cos(),
                (x + phase).sin() - (y - phase).cos(),
            ) * parameter("strength", 1.0)
        }
        "curve_guidance" => {
            let center = Vec3::new(
                parameter("center_x", 0.0),
                parameter("center_y", 0.0),
                parameter("center_z", 0.0),
            );
            let radius = parameter("radius", 1.0).abs();
            let pitch = parameter("pitch", 0.5);
            let phase = age * parameter("frequency", 1.0);
            let (sin_phase, cos_phase) = phase.sin_cos();
            let target = center + Vec3::new(radius * cos_phase, pitch * phase, radius * sin_phase);
            let tangent =
                Vec3::new(-radius * sin_phase, pitch, radius * cos_phase).normalize_or_zero();
            (target - position) * parameter("strength", 2.0)
                + tangent * parameter("forward_speed", 1.0)
        }
        _ => Vec3::ZERO,
    }
}

/// velocity_field 的趋近式拖拽力（设计文档 §2.2）：
/// `a = (vel_sample × strength − v) × follow_strength`——以力而非直接改速度的
/// 方式施加（Houdini 要点：避免速度突变），follow_strength 是跟随刚度。
fn velocity_field_pull(
    field: &VelocityField,
    position: Vec3,
    velocity: Vec3,
    field_time: f32,
    strength: f32,
    follow_strength: f32,
) -> Vec3 {
    let target = field.sample(position, field_time) * strength;
    (target - velocity) * follow_strength
}

/// 烘焙参数指纹：全部影响 `VelocityField::bake` 结果的输入参数。
/// 缓存命中判据 = 指纹相等（phase_frames 由 time_scale 推导，已含在指纹内）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct VelocityFieldFingerprint {
    resolution: u32,
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    base_scale: f32,
    octaves: u32,
    speed_scale: f32,
    time_scale: f32,
    seed: u32,
}

impl VelocityFieldFingerprint {
    fn from_parameters(
        resolution: u32,
        bounds_min: [f32; 3],
        bounds_max: [f32; 3],
        base_scale: f32,
        octaves: u32,
        speed_scale: f32,
        time_scale: f32,
        seed: u32,
    ) -> Self {
        Self {
            resolution,
            bounds_min,
            bounds_max,
            base_scale,
            octaves,
            speed_scale,
            time_scale,
            seed,
        }
    }
}

/// 方案 C：一帧内由宿主注入的父丝采样点（局部空间）。
///
/// 每个父 emitter 一个 frame；`points` 是多条父轨迹采样点的拼接
/// （每条轨迹内部按弧时间顺序，见 `TrailWorld::collect_emit_points`）。
#[derive(Debug, Clone)]
pub struct TrailSourceFrame {
    /// 父 emitter 的 id（与 `TrailEmitSettings.parent_emitter` 直接匹配）。
    pub parent_emitter: String,
    pub points: Vec<TrailEmitPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParticleEvent {
    Death,
    Collision,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuEmitterSchedule {
    pub emitter_index: usize,
    pub rate: f32,
    /// For extended bursts, this is the number scheduled for this update;
    /// legacy bursts retain the GPU's one-shot behavior.
    pub burst_count: u32,
}

/// A GPU burst event for the current update, in emitter/module scheduling order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuBurstEvent {
    pub emitter_index: usize,
    pub module_index: usize,
    pub count: u32,
}

#[derive(Debug, Default)]
struct PreviewMotionOverrides {
    emitters: HashSet<usize>,
    free_particles: HashSet<(usize, u32)>,
}

impl PreviewMotionOverrides {
    fn controls(&self, particle: &Particle) -> bool {
        self.emitters.contains(&particle.emitter_index)
            && !self
                .free_particles
                .contains(&(particle.emitter_index, particle.random_seed))
    }
}

#[derive(Debug)]
pub struct CpuParticleWorld {
    pub particles: Vec<Particle>,
    pub spawn_positions: Vec<(usize, u32, Vec3)>,
    record_spawn_positions: bool,
    preview_motion_overrides: PreviewMotionOverrides,
    seed: u64,
    spawn_accumulators: HashMap<usize, f32>,
    spawn_counters: HashMap<usize, u32>,
    burst_emitters: HashSet<usize>,
    burst_states: HashMap<(usize, usize), burst::BurstState>,
    next_ribbon_group: u64,
    beam: beam::BeamWorld,
    pub emitted_count: usize,
    pub events: Vec<ParticleEvent>,
    pub gpu_emitter_schedules: Vec<GpuEmitterSchedule>,
    /// Per-event details accompanying `gpu_emitter_schedules`; cleared on update and reset.
    pub gpu_burst_events: Vec<GpuBurstEvent>,
    /// 方案 C：本帧注入的父丝采样点；update 开头 take 走，一次性生效。
    trail_sources: Vec<TrailSourceFrame>,
    pub module_trace: Vec<String>,
    pub stage_times_us: Vec<(String, u128)>,
    wormhole_meshes: HashMap<String, ObjMesh>,
    force_region_meshes: HashMap<String, Result<force_region::MeshVolume, String>>,
    wormhole_states: HashMap<String, wormhole::WormholeState>,
    /// Pre-baked curl-fbm velocity volumes, keyed by (emitter_index, module_index).
    /// Baked once on cache miss or parameter fingerprint change; NOT re-baked every frame.
    /// Values are temporarily swapped out during the particle loop to avoid aliasing `self`.
    velocity_field_cache: HashMap<(usize, usize), (VelocityField, VelocityFieldFingerprint)>,
}

impl Default for CpuParticleWorld {
    fn default() -> Self {
        Self::new(0)
    }
}

impl CpuParticleWorld {
    pub fn new(seed: u64) -> Self {
        Self {
            particles: Vec::new(),
            spawn_positions: Vec::new(),
            record_spawn_positions: false,
            preview_motion_overrides: PreviewMotionOverrides::default(),
            seed,
            spawn_accumulators: HashMap::new(),
            spawn_counters: HashMap::new(),
            burst_emitters: HashSet::new(),
            burst_states: HashMap::new(),
            next_ribbon_group: 1,
            beam: beam::BeamWorld::default(),
            emitted_count: 0,
            events: Vec::new(),
            gpu_emitter_schedules: Vec::new(),
            gpu_burst_events: Vec::new(),
            trail_sources: Vec::new(),
            module_trace: Vec::new(),
            stage_times_us: Vec::new(),
            wormhole_meshes: HashMap::new(),
            force_region_meshes: HashMap::new(),
            wormhole_states: HashMap::new(),
            velocity_field_cache: HashMap::new(),
        }
    }

    pub fn set_wormhole_meshes(&mut self, meshes: HashMap<String, ObjMesh>) {
        self.wormhole_meshes = meshes;
    }

    pub fn record_spawn_positions(&mut self, enabled: bool) {
        self.record_spawn_positions = enabled;
        if !enabled {
            self.spawn_positions.clear();
        }
    }

    /// 方案 C：注入本帧的父丝采样点。只影响紧接着的一次 `update_*`，
    /// update 内部 `take` 走后自动清空——不注入等价于旧路径。
    pub fn set_trail_sources(&mut self, frames: Vec<TrailSourceFrame>) {
        self.trail_sources = frames;
    }

    /// Keep selected preview particles kinematic while still updating appearance and lifetime.
    /// New particles of the selected emitters are controlled unless explicitly listed as free.
    pub fn set_preview_motion_overrides(
        &mut self,
        emitters: HashSet<usize>,
        free_particles: HashSet<(usize, u32)>,
    ) {
        self.preview_motion_overrides = PreviewMotionOverrides {
            emitters,
            free_particles,
        };
    }

    pub fn set_force_region_meshes(&mut self, meshes: HashMap<String, ObjMesh>) {
        self.force_region_meshes = meshes
            .into_iter()
            .map(|(path, mesh)| (path, force_region::MeshVolume::new(mesh)))
            .collect();
    }

    pub fn force_region_mesh_validation(&self, path: &str) -> Option<Result<(), &str>> {
        self.force_region_meshes
            .get(path)
            .map(|result| result.as_ref().map(|_| ()).map_err(String::as_str))
    }

    pub fn wormhole_stats(&self, id: &str) -> Option<WormholeStats> {
        self.wormhole_states.get(id).map(|state| state.stats)
    }

    pub fn set_beam_input(&mut self, name: &str, value: Vec3) -> io::Result<()> {
        self.beam.set_input(name, value)
    }

    pub fn beam_input(&self, name: &str) -> Option<Vec3> {
        self.beam.inputs.get(name).copied()
    }

    pub fn remove_beam_input(&mut self, name: &str) -> Option<Vec3> {
        self.beam.inputs.remove(name)
    }

    pub fn beam_dropped_count(&self, emitter_id: &str) -> u64 {
        self.beam.dropped(emitter_id)
    }

    pub fn update(&mut self, effect: &EffectAsset, dt: f32) -> io::Result<()> {
        self.update_with_meshes(effect, dt, &[])
    }

    pub fn update_with_meshes(
        &mut self,
        effect: &EffectAsset,
        dt: f32,
        source_meshes: &[Option<ObjMesh>],
    ) -> io::Result<()> {
        self.update_with_meshes_internal(effect, dt, source_meshes, false)
    }

    pub fn update_with_gpu_tracks(
        &mut self,
        effect: &EffectAsset,
        dt: f32,
        source_meshes: &[Option<ObjMesh>],
    ) -> io::Result<()> {
        self.update_with_meshes_internal(effect, dt, source_meshes, true)
    }

    fn update_with_meshes_internal(
        &mut self,
        effect: &EffectAsset,
        dt: f32,
        source_meshes: &[Option<ObjMesh>],
        skip_gpu_particles: bool,
    ) -> io::Result<()> {
        if let Some(emitter) = effect.emitters.iter().find(|emitter| {
            emitter
                .spline
                .as_ref()
                .is_some_and(|settings| settings.enabled)
        }) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "spline on emitter '{}' is editor-preview only",
                    emitter.name
                ),
            ));
        }
        if let Some(emitter) = effect.emitters.iter().find(|emitter| {
            emitter
                .mesh_reconstruction
                .as_ref()
                .is_some_and(|settings| settings.enabled)
        }) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "mesh reconstruction on emitter '{}' is editor-preview only",
                    emitter.name
                ),
            ));
        }
        if !dt.is_finite() || dt < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid simulation time step",
            ));
        }
        let mut force_regions = Vec::with_capacity(effect.emitters.len());
        for emitter in &effect.emitters {
            let mut regions = Vec::with_capacity(emitter.modules.len());
            for module in &emitter.modules {
                if module.enabled && particle_core::has_force_region(&module.id) {
                    particle_core::validate_force_parameters(module, &emitter.name)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
                    if let Some(region) = &module.force_region {
                        if skip_gpu_particles
                            && emitter.track == EmitterTrack::Gpu
                            && region.kind == particle_core::ForceRegionKind::Mesh
                        {
                            return Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                format!(
                                    "GPU force mesh region is not implemented for emitter '{}'",
                                    emitter.name
                                ),
                            ));
                        }
                        regions.push(Some(force_region::PreparedRegion::new(
                            region,
                            &self.force_region_meshes,
                        )?));
                        continue;
                    }
                }
                regions.push(None);
            }
            force_regions.push(regions);
        }
        // velocity_field 预烘焙：per-(emitter, module) 键控持久缓存（吸取 trail_worlds
        // per-emitter 单槽位共享导致复数 renderer 串扰的教训，直接做成逐键控）。
        // 烘焙仅在缓存缺失或参数指纹变化时执行——本函数每帧调用，绝不能在帧循环内
        // 重复烘焙（历史教训：把烘焙写成局部变量导致 32³×4帧×多octave 噪声每帧重算，
        // 帧率崩坏 → dt 膨胀 → 粒子单帧位移击穿插值精度 + 拖尾采样错乱 → 光团）。
        let mut wanted_velocity_fields: HashSet<(usize, usize)> = HashSet::new();
        let mut stale_velocity_fields: Vec<(usize, usize)> = Vec::new();
        for (emitter_index, emitter) in effect.emitters.iter().enumerate() {
            for (module_index, module) in emitter.modules.iter().enumerate() {
                if module.enabled && module.id == "velocity_field" {
                    particle_core::validate_force_parameters(module, &emitter.name)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
                    let parameter =
                        |name: &str, default: f32| force_parameter(module, name, default);
                    let fingerprint = VelocityFieldFingerprint::from_parameters(
                        parameter("resolution", 32.0).max(4.0) as u32,
                        [
                            parameter("bounds_min_x", 0.0),
                            parameter("bounds_min_y", 0.0),
                            parameter("bounds_min_z", 0.0),
                        ],
                        [
                            parameter("bounds_max_x", 1.0),
                            parameter("bounds_max_y", 1.0),
                            parameter("bounds_max_z", 1.0),
                        ],
                        parameter("base_scale", 0.6),
                        parameter("octaves", 2.0).max(1.0) as u32,
                        parameter("speed_scale", 2.0),
                        parameter("time_scale", 0.8),
                        parameter("seed", 0.0) as u32,
                    );
                    wanted_velocity_fields.insert((emitter_index, module_index));
                    let cached = self
                        .velocity_field_cache
                        .get(&(emitter_index, module_index));
                    if cached
                        .is_none_or(|(_, cached_fingerprint)| *cached_fingerprint != fingerprint)
                    {
                        let bounds_min = Vec3::from(fingerprint.bounds_min);
                        let bounds_max = Vec3::from(fingerprint.bounds_max);
                        self.velocity_field_cache.insert(
                            (emitter_index, module_index),
                            (
                                VelocityField::bake(
                                    fingerprint.resolution,
                                    bounds_min,
                                    bounds_max,
                                    fingerprint.base_scale,
                                    fingerprint.octaves,
                                    fingerprint.speed_scale,
                                    fingerprint.time_scale,
                                    fingerprint.seed,
                                ),
                                fingerprint,
                            ),
                        );
                    }
                }
            }
        }
        // 清理当前 effect 不再引用的过期缓存条目（模块被禁用/删除的场景）。
        for key in self.velocity_field_cache.keys() {
            if !wanted_velocity_fields.contains(key) {
                stale_velocity_fields.push(*key);
            }
        }
        for key in stale_velocity_fields {
            self.velocity_field_cache.remove(&key);
        }
        if effect
            .emitters
            .iter()
            .any(|emitter| emitter.beam_groups.iter().any(|group| group.enabled))
        {
            let mut ids = HashSet::new();
            if effect
                .emitters
                .iter()
                .any(|emitter| emitter.id.is_empty() || !ids.insert(emitter.id.as_str()))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Beam requires nonempty, unique emitter IDs",
                ));
            }
        }
        let old_beam_groups = self.beam.particle_groups();
        for (index, emitter) in effect.emitters.iter().enumerate() {
            self.beam.validate(emitter)?;
            if emitter.beam_groups.iter().any(|group| group.enabled) {
                if skip_gpu_particles && emitter.track == EmitterTrack::Gpu {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!("GPU Beam is not implemented for emitter '{}'", emitter.name),
                    ));
                }
                if self.particles.iter().any(|particle| {
                    particle.emitter_index == index
                        && !old_beam_groups.contains(&particle.ribbon_group)
                }) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "clear existing particles before enabling Beam on emitter '{}'",
                            emitter.name
                        ),
                    ));
                }
            }
            particle_core::validate_burst_config(emitter)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            particle_core::validate_line_spawn(emitter)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            let line_spawn = emitter.modules.iter().any(|module| {
                module.enabled
                    && module.stage == ModuleStage::ParticleSpawn
                    && module.id == "line_spawn"
            });
            if line_spawn && skip_gpu_particles && emitter.track == EmitterTrack::Gpu {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!(
                        "GPU line_spawn is not implemented for emitter '{}'",
                        emitter.name
                    ),
                ));
            }
            if line_spawn
                && !self.burst_emitters.contains(&index)
                && self
                    .particles
                    .iter()
                    .any(|particle| particle.alive && particle.emitter_index == index)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "clear existing particles before line_spawn on emitter '{}'",
                        emitter.name
                    ),
                ));
            }
        }
        if let Some(emitter) = effect.emitters.iter().find(|emitter| {
            (!skip_gpu_particles || emitter.track != EmitterTrack::Gpu || emitter.source.is_mesh())
                && emitter.obstacles.iter().any(|obstacle| obstacle.enabled)
        }) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "Obstacle simulation is not implemented for emitter '{}'",
                    emitter.name
                ),
            ));
        }
        if let Some(emitter) = effect.emitters.iter().find(|emitter| {
            (!skip_gpu_particles || emitter.track != EmitterTrack::Gpu || emitter.source.is_mesh())
                && emitter.max_frame_contacts != particle_core::DEFAULT_MAX_FRAME_CONTACTS
                && emitter.max_frame_contacts != particle_core::UNLIMITED_FRAME_CONTACTS
        }) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "Custom frame contact limits are not implemented for emitter '{}'",
                    emitter.name
                ),
            ));
        }
        let has_wormholes =
            wormhole::validate(effect, &self.wormhole_meshes, dt, skip_gpu_particles)?;
        self.particles
            .retain(|particle| !old_beam_groups.contains(&particle.ribbon_group));
        self.beam.prune(effect);
        self.events.clear();
        self.spawn_positions.clear();
        self.gpu_emitter_schedules.clear();
        self.gpu_burst_events.clear();
        self.emitted_count = 0;
        self.module_trace.clear();
        self.stage_times_us.clear();
        // 方案 C：快照一次性注入，take 走后本字段清空；未注入时为空 Vec。
        let trail_sources = std::mem::take(&mut self.trail_sources);
        let total_start = Instant::now();
        for (index, emitter) in effect.emitters.iter().enumerate() {
            if emitter.source.is_mesh() {
                let path = emitter
                    .source
                    .mesh_path
                    .as_deref()
                    .unwrap_or("<unassigned>");
                if source_meshes.get(index).and_then(Option::as_ref).is_none() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("emitter '{}' requires mesh source '{path}'", emitter.name),
                    ));
                }
            }
        }
        let mut next_burst_states = self.burst_states.clone();
        let mut extended_bursts = Vec::with_capacity(effect.emitters.len());
        for (emitter_index, emitter) in effect.emitters.iter().enumerate() {
            let has_ribbon = emitter
                .renderers
                .iter()
                .any(|renderer| renderer.enabled && renderer.kind == "ribbon");
            let configured = emitter.modules.iter().any(|module| {
                module.enabled
                    && module.stage == ModuleStage::EmitterUpdate
                    && module.id == "spawn_burst"
                    && particle_core::BurstSettings::is_extended(module)
            });
            let extended = configured
                || (has_ribbon
                    && emitter.modules.iter().any(|module| {
                        module.enabled
                            && module.stage == ModuleStage::EmitterUpdate
                            && module.id == "spawn_burst"
                    }));
            let mut total = 0u32;
            let mut events = Vec::new();
            if extended {
                for (module_index, module) in
                    emitter.modules.iter().enumerate().filter(|(_, module)| {
                        module.enabled
                            && module.stage == ModuleStage::EmitterUpdate
                            && module.id == "spawn_burst"
                    })
                {
                    let settings = if !configured {
                        let count = module.parameters.get("count").copied().unwrap_or(100.0) as u32;
                        particle_core::BurstSettings {
                            count_min: count,
                            count_max: count,
                            delay: 0.0,
                            interval: 1.0,
                            repeat_count: 1,
                            probability: 1.0,
                        }
                    } else {
                        particle_core::BurstSettings::from_module(module, &emitter.name)
                            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?
                    };
                    let count = next_burst_states
                        .entry((emitter_index, module_index))
                        .or_default()
                        .update(
                            settings,
                            self.seed,
                            emitter_index,
                            module_index,
                            dt,
                            &mut events,
                        )?;
                    total = total.checked_add(count).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "burst particle count overflow")
                    })?;
                }
            }
            extended_bursts.push(extended.then_some((total, events)));
        }
        self.burst_states = next_burst_states;
        let intensity = effect
            .user_params
            .get("Intensity")
            .map(|p| p.default)
            .unwrap_or(1.0)
            .clamp(0.0, 3.0);

        let mut beam_particles = Vec::new();
        for (emitter_index, emitter) in effect.emitters.iter().enumerate() {
            if emitter.beam_groups.iter().any(|group| group.enabled) {
                let events = extended_bursts[emitter_index]
                    .as_ref()
                    .map_or(&[][..], |(_, events)| events.as_slice());
                let (particles, emitted) = self.beam.update(
                    emitter,
                    emitter_index,
                    dt,
                    events,
                    self.seed,
                    &mut self.next_ribbon_group,
                )?;
                self.emitted_count += emitted;
                beam_particles.extend(particles);
                continue;
            }
            let mut spawn_rate = 0.0;
            let gpu_scheduled = skip_gpu_particles
                && emitter.track == EmitterTrack::Gpu
                && !emitter.source.is_mesh();
            let mut burst_count = extended_bursts[emitter_index]
                .as_ref()
                .map_or(0, |(total, _)| *total);
            for module in emitter.modules.iter().filter(|m| m.enabled) {
                if module.stage == ModuleStage::EmitterUpdate {
                    self.module_trace
                        .push(format!("EmitterUpdate/{}", module.id));
                    match module.id.as_str() {
                        "spawn_rate" => {
                            spawn_rate +=
                                module.parameters.get("rate").copied().unwrap_or(0.0) * intensity
                        }
                        "spawn_burst" if extended_bursts[emitter_index].is_some() => {}
                        "spawn_burst"
                            if gpu_scheduled || !self.burst_emitters.contains(&emitter_index) =>
                        {
                            burst_count +=
                                module.parameters.get("count").copied().unwrap_or(100.0) as u32;
                        }
                        _ => {}
                    }
                }
            }
            if burst_count > 0 && !gpu_scheduled {
                self.burst_emitters.insert(emitter_index);
            }
            if gpu_scheduled {
                if let Some((_, events)) = &extended_bursts[emitter_index] {
                    self.gpu_burst_events
                        .extend(events.iter().map(|event| GpuBurstEvent {
                            emitter_index,
                            module_index: event.module_index,
                            count: event.count,
                        }));
                }
                for module in emitter.modules.iter().filter(|module| {
                    module.enabled
                        && module.stage == ModuleStage::ParticleSpawn
                        && module.id == "initialize_particle"
                }) {
                    let trace = format!("ParticleSpawn/{}", module.id);
                    if !self.module_trace.contains(&trace) {
                        self.module_trace.push(trace);
                    }
                }
                self.gpu_emitter_schedules.push(GpuEmitterSchedule {
                    emitter_index,
                    rate: spawn_rate.max(0.0),
                    burst_count,
                });
                continue;
            }
            let accumulator = self
                .spawn_accumulators
                .get(&emitter_index)
                .copied()
                .unwrap_or(0.0)
                + spawn_rate * dt;
            let rate_count = accumulator.floor() as usize;
            self.spawn_accumulators
                .insert(emitter_index, accumulator - rate_count as f32);
            let capacity = emitter.capacity as usize;
            let emitter_particles = self
                .particles
                .iter()
                .filter(|particle| particle.emitter_index == emitter_index)
                .count();
            let available = capacity.saturating_sub(emitter_particles.min(capacity));
            let mut births = Vec::with_capacity(
                rate_count
                    .saturating_add(burst_count as usize)
                    .min(available),
            );
            let rate_count = rate_count.min(available);
            births.extend((0..rate_count).map(|offset| (0, offset, rate_count, None)));
            let has_ribbon = emitter
                .renderers
                .iter()
                .any(|renderer| renderer.enabled && renderer.kind == "ribbon");
            if let Some((_, events)) = &extended_bursts[emitter_index] {
                for event in events {
                    let accepted = (event.count as usize).min(available - births.len());
                    if accepted == 0 {
                        continue;
                    }
                    let layout = particle_core::BurstLayout::from_module(
                        &emitter.modules[event.module_index],
                        &emitter.name,
                    )
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
                    let mut previous_layout_group = None;
                    let mut ribbon_group = 0;
                    for offset in 0..accepted {
                        let layout_group = layout
                            .map(|layout| layout.sample(offset as u32, event.count).group)
                            .unwrap_or(0);
                        if has_ribbon && previous_layout_group != Some(layout_group) {
                            ribbon_group = self.next_ribbon_group;
                            self.next_ribbon_group =
                                ribbon_group.checked_add(1).ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidInput,
                                        "ribbon group ID exhausted",
                                    )
                                })?;
                            previous_layout_group = Some(layout_group);
                        }
                        births.push((ribbon_group, offset, event.count as usize, layout));
                    }
                }
            } else {
                let accepted = (burst_count as usize).min(available - births.len());
                births.extend((0..accepted).map(|offset| (0, offset, burst_count as usize, None)));
            }
            let count = births.len();
            self.emitted_count += count;
            let spawn_start = self
                .spawn_counters
                .get(&emitter_index)
                .copied()
                .unwrap_or(0);
            self.spawn_counters
                .insert(emitter_index, spawn_start.wrapping_add(count as u32));

            let line = emitter.modules.iter().find(|module| {
                module.enabled
                    && module.stage == ModuleStage::ParticleSpawn
                    && module.id == "line_spawn"
            });
            if count > 0 && line.is_some() {
                self.module_trace
                    .push("ParticleSpawn/line_spawn".to_owned());
            }
            for (spawn_offset, (ribbon_group, batch_offset, batch_count, layout)) in
                births.into_iter().enumerate()
            {
                let randoms = particle_spawn_randoms(
                    self.seed,
                    emitter_index,
                    spawn_start.wrapping_add(spawn_offset as u32),
                );
                let direction_randoms = [randoms[0], randoms[1]];
                let mesh_randoms = [randoms[2], randoms[3], randoms[4]];
                let layout_point =
                    layout.map(|layout| layout.sample(batch_offset as u32, batch_count as u32));
                // 方案 C：emit_from_trail 优先于 layout/line/source——父丝采样点
                // 是本 emitter 的权威出生位置。未注入快照或配置关闭时 pick 返回
                // None，后续分支逐字不变（零迁移）。
                let trail_pick = if emitter.source.kind == EmitterSourceKind::Trail {
                    emitter.source.trail.as_ref().and_then(|settings| {
                        pick_trail_point(
                            &trail_sources,
                            settings,
                            &randoms,
                            batch_offset as usize,
                            batch_count as usize,
                        )
                    })
                } else {
                    None
                };
                let position = if let Some((point, _tangent)) = trail_pick {
                    point
                } else if let Some(point) = layout_point {
                    point.position
                } else if let Some(line) = line {
                    let value =
                        |name, default| line.parameters.get(name).copied().unwrap_or(default);
                    let start = Vec3::new(
                        value("start_x", -1.0),
                        value("start_y", 0.0),
                        value("start_z", 0.0),
                    );
                    let end = Vec3::new(
                        value("end_x", 1.0),
                        value("end_y", 0.0),
                        value("end_z", 0.0),
                    );
                    let direction = (end - start).normalize();
                    let reference = if direction.y.abs() < 0.9 {
                        Vec3::Y
                    } else {
                        Vec3::X
                    };
                    let right = direction.cross(reference).normalize();
                    let up = right.cross(direction).normalize();
                    let t = batch_offset as f32 / (batch_count - 1) as f32;
                    let envelope = 1.0 - (2.0 * t - 1.0).abs();
                    let jitter = value("jitter", 0.0) * envelope;
                    start.lerp(end, t)
                        + (right * (randoms[2] * 2.0 - 1.0) + up * (randoms[3] * 2.0 - 1.0))
                            * jitter
                } else if emitter.source.is_mesh() {
                    let mesh = source_meshes
                        .get(emitter_index)
                        .and_then(Option::as_ref)
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::NotFound,
                                format!("mesh source for emitter '{}' is not loaded", emitter.name),
                            )
                        })?;
                    match emitter.source.sampling {
                        MeshSampling::Vertex => mesh.sample_vertex(mesh_randoms[0])?,
                        MeshSampling::Surface => {
                            mesh.sample_surface(mesh_randoms[0], mesh_randoms[1], mesh_randoms[2])?
                        }
                    }
                } else {
                    match emitter.source.kind {
                        EmitterSourceKind::Point => Vec3::ZERO,
                        EmitterSourceKind::Sphere => sample_sphere_surface(
                            emitter.source.radius.max(0.0),
                            mesh_randoms[0],
                            mesh_randoms[1],
                        ),
                        EmitterSourceKind::Box => sample_box_surface(
                            emitter.source.box_extents,
                            mesh_randoms[0],
                            mesh_randoms[1],
                            mesh_randoms[2],
                        ),
                        EmitterSourceKind::Mesh => {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "mesh emitter source is missing its OBJ path",
                            ))
                        }
                        // 方案 C：到达这里说明 trail 快照为空（父丝尚无采样点）；
                        // 保持粒子在原点出生，不报错——等价于「本帧丝还没走过」。
                        EmitterSourceKind::Trail => Vec3::ZERO,
                    }
                };

                let mut speed = 3.0;
                let mut life = 2.0;
                let mut axis = Vec3::Y;
                let mut cone_angle = 90.0_f32.to_radians();
                for module in emitter.modules.iter().filter(|m| m.enabled) {
                    if module.stage == ModuleStage::ParticleSpawn
                        && module.id == "initialize_particle"
                    {
                        let trace = format!("ParticleSpawn/{}", module.id);
                        if !self.module_trace.contains(&trace) {
                            self.module_trace.push(trace);
                        }
                        speed = module.parameters.get("speed").copied().unwrap_or(speed);
                        life = module.parameters.get("life").copied().unwrap_or(life);
                        axis = Vec3::new(
                            module.parameters.get("direction_x").copied().unwrap_or(0.0),
                            module.parameters.get("direction_y").copied().unwrap_or(1.0),
                            module.parameters.get("direction_z").copied().unwrap_or(0.0),
                        );
                        cone_angle = module
                            .parameters
                            .get("cone_angle")
                            .copied()
                            .unwrap_or(90.0)
                            .to_radians();
                    }
                }
                let cone_direction = if layout.is_some_and(|layout| layout.align_velocity) {
                    layout_point.expect("layout has a sample").direction
                } else {
                    sample_cone_direction(
                        axis,
                        cone_angle,
                        direction_randoms[0],
                        direction_randoms[1],
                    )
                };
                // 方案 C：速度来源由 velocity_mode 决定。Cone 保持原方向；
                // Tangent 用父丝切向；Additive = cone × speed + 切向 × inherit_speed。
                let direction = match (trail_pick, emitter.source.trail.as_ref()) {
                    (Some((_, tangent)), Some(settings))
                        if settings.velocity_mode != TrailEmitVelocity::Cone =>
                    {
                        match settings.velocity_mode {
                            TrailEmitVelocity::Tangent => tangent,
                            TrailEmitVelocity::Additive if settings.inherit_speed != 0.0 => {
                                (cone_direction * speed + tangent * settings.inherit_speed)
                                    .normalize()
                            }
                            _ => cone_direction,
                        }
                    }
                    _ => cone_direction,
                };
                let random_seed = spawn_start.wrapping_add(spawn_offset as u32) & 0x00ff_ffff;
                if self.record_spawn_positions {
                    self.spawn_positions
                        .push((emitter_index, random_seed, position));
                }
                self.particles.push(Particle {
                    position,
                    velocity: direction * speed,
                    color: Vec4::from_array(emitter.initial_color),
                    size: emitter.initial_size,
                    age: 0.0,
                    life,
                    alive: true,
                    emitter_index,
                    collision_count: 0,
                    ribbon_group,
                    random_seed,
                });
            }
        }

        let previous_positions: Vec<_> = if has_wormholes {
            self.particles
                .iter()
                .map(|particle| particle.position)
                .collect()
        } else {
            Vec::new()
        };
        for particle in &mut self.particles {
            if !particle.alive {
                continue;
            }
            if skip_gpu_particles
                && effect
                    .emitters
                    .get(particle.emitter_index)
                    .is_some_and(|emitter| {
                        emitter.track == EmitterTrack::Gpu && !emitter.source.is_mesh()
                    })
            {
                continue;
            }
            particle.age += dt;
            if particle.age >= particle.life {
                particle.alive = false;
                self.events.push(ParticleEvent::Death);
                continue;
            }
            let kinematic = self.preview_motion_overrides.controls(particle);

            let mut gravity = 0.0;
            let mut drag = 0.0;
            let mut turbulence = 0.0;
            let mut module_acceleration = Vec3::ZERO;
            let mut velocity_field_pull_force = Vec3::ZERO;
            let mut size_curve = None;
            let mut color_curve = None;
            let mut color_gradient = None;
            let mut initial_color = [1.0, 0.35, 0.08, 1.0];
            let mut initial_size = 0.08;
            let mut collision_plane = f32::NEG_INFINITY;
            let mut restitution = 0.35;
            let mut size_curve_is_absolute = false;
            if let Some(emitter) = effect.emitters.get(particle.emitter_index) {
                for (module_index, module) in emitter
                    .modules
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| m.enabled)
                {
                    if module.stage != ModuleStage::ParticleUpdate {
                        continue;
                    }
                    if kinematic
                        && !matches!(module.id.as_str(), "color_over_life" | "size_over_life")
                    {
                        continue;
                    }
                    if force_regions[particle.emitter_index][module_index]
                        .as_ref()
                        .is_some_and(|region| !region.contains(particle.position))
                    {
                        continue;
                    }
                    let trace = format!("ParticleUpdate/{}", module.id);
                    if !self.module_trace.contains(&trace) {
                        self.module_trace.push(trace);
                    }
                    match module.id.as_str() {
                        "magnetic_field" => {
                            let direction = Vec3::new(
                                force_parameter(module, "direction_x", 0.0),
                                force_parameter(module, "direction_y", 1.0),
                                force_parameter(module, "direction_z", 0.0),
                            );
                            let axis = if direction.length() <= 1.0e-6 {
                                Vec3::Y
                            } else {
                                direction.normalize()
                            };
                            let angle = force_parameter(module, "strength", 1.0) * dt;
                            let (sin, cos) = angle.sin_cos();
                            let velocity = particle.velocity;
                            particle.velocity = velocity * cos
                                + velocity.cross(axis) * sin
                                + axis * velocity.dot(axis) * (1.0 - cos);
                        }
                        "chaos_force" => {
                            let frequency = force_parameter(module, "frequency", 1.0);
                            let old_tick = ((particle.age - dt).max(0.0) * frequency).floor();
                            let new_tick = (particle.age * frequency).floor();
                            if frequency > 0.0 && new_tick > old_tick {
                                let emitter_seed = self.seed as u32
                                    ^ (particle.emitter_index as u32).wrapping_mul(0x85eb_ca6b);
                                let key = emitter_seed
                                    ^ (particle.random_seed & 0x00ff_ffff)
                                    ^ (new_tick as u32).wrapping_mul(0x9e37_79b9)
                                    ^ (module_index as u32).wrapping_mul(0xc2b2_ae35);
                                particle.velocity = sample_sphere_surface(
                                    force_parameter(module, "speed", 3.0),
                                    random01(key),
                                    random01(key.wrapping_add(0x85eb_ca6b)),
                                );
                            }
                        }
                        "gravity" => {
                            gravity += module.parameters.get("amount").copied().unwrap_or(0.0)
                        }
                        "drag" => drag += module.parameters.get("amount").copied().unwrap_or(0.0),
                        "turbulence" => {
                            turbulence += module.parameters.get("strength").copied().unwrap_or(0.0)
                        }
                        "vortex" | "directional_force" | "attractor" | "repulsor"
                        | "vector_field" | "curve_guidance" | "curl_noise" => {
                            module_acceleration += particle_module_acceleration(
                                module,
                                particle.position,
                                particle.age,
                            )
                        }
                        "velocity_field" => {
                            if let Some((field, _)) = self
                                .velocity_field_cache
                                .get(&(particle.emitter_index, module_index))
                            {
                                velocity_field_pull_force += velocity_field_pull(
                                    field,
                                    particle.position,
                                    particle.velocity,
                                    particle.age * force_parameter(module, "time_scale", 0.8),
                                    force_parameter(module, "strength", 1.0),
                                    force_parameter(module, "follow_strength", 2.0),
                                );
                            }
                        }
                        "size_over_life" => {
                            size_curve = module.curve.as_deref();
                            size_curve_is_absolute =
                                module.curve_is_absolute && module.curve.is_some();
                        }
                        "color_over_life" => {
                            color_curve = module.curve.as_deref();
                            color_gradient = module.color_gradient.as_deref();
                        }
                        "collision" => {
                            collision_plane = collision_plane
                                .max(module.parameters.get("plane_y").copied().unwrap_or(-1.8));
                            restitution = module
                                .parameters
                                .get("restitution")
                                .copied()
                                .unwrap_or(restitution);
                        }
                        _ => {}
                    }
                }
                initial_color = emitter.initial_color;
                initial_size = emitter.initial_size;
            }
            if !kinematic {
                particle.velocity += (Vec3::Y * gravity + module_acceleration) * dt;
                particle.velocity += velocity_field_pull_force * dt;
                particle.velocity.x +=
                    ((particle.position.y * 2.1 + particle.age * 3.7).sin() * turbulence) * dt;
                particle.velocity.z +=
                    ((particle.position.x * 1.7 + particle.age * 2.3).cos() * turbulence) * dt;
                particle.velocity *= (-drag * dt).exp();
                particle.position += particle.velocity * dt;
                if particle.position.y <= collision_plane {
                    particle.position.y = collision_plane;
                    if particle.velocity.y < 0.0 {
                        particle.velocity.y *= -restitution;
                        self.events.push(ParticleEvent::Collision);
                        let limit = effect
                            .emitters
                            .get(particle.emitter_index)
                            .map_or(particle_core::UNLIMITED_COLLISIONS, |emitter| {
                                emitter.max_collisions
                            });
                        if record_collision(particle, limit) {
                            self.events.push(ParticleEvent::Death);
                            continue;
                        }
                    }
                }
            }

            let t = (particle.age / particle.life).clamp(0.0, 1.0);
            if let Some(gradient) = color_gradient.and_then(|id| effect.color_gradients.get(id)) {
                let color = Vec4::from_array(gradient.evaluate(t));
                particle.color = if gradient.absolute_channels {
                    color
                } else {
                    Vec4::from_array(initial_color) * color
                };
            } else {
                let alpha = color_curve
                    .and_then(|id| effect.curves.get(id))
                    .map(|curve| curve.evaluate(t))
                    .unwrap_or(1.0 - t);
                let green_scale = (0.35 * (1.0 - t) + 0.05) / 0.35;
                particle.color = Vec4::new(
                    initial_color[0],
                    initial_color[1] * green_scale,
                    initial_color[2] * (1.0 - t),
                    initial_color[3] * alpha,
                );
            }
            let size_value = size_curve
                .and_then(|id| effect.curves.get(id))
                .map(|curve| curve.evaluate(t))
                .unwrap_or(1.0 - t * 0.6);
            particle.size = (if size_curve_is_absolute {
                size_value
            } else {
                initial_size * size_value
            })
            .max(0.001);
        }
        if has_wormholes {
            let (destroyed, collisions) = wormhole::apply_with_overrides(
                effect,
                &mut self.particles,
                &previous_positions,
                &self.wormhole_meshes,
                &mut self.wormhole_states,
                dt,
                skip_gpu_particles,
                self.seed,
                &self.preview_motion_overrides,
            )?;
            self.events
                .extend(std::iter::repeat(ParticleEvent::Death).take(destroyed));
            self.events
                .extend(std::iter::repeat(ParticleEvent::Collision).take(collisions));
        }
        self.particles.retain(|particle| particle.alive);
        self.particles.extend(beam_particles);
        self.stage_times_us
            .push(("TotalUpdate".to_owned(), total_start.elapsed().as_micros()));
        Ok(())
    }

    pub fn alive_count(&self) -> usize {
        self.particles
            .iter()
            .filter(|particle| particle.alive)
            .count()
    }

    pub fn clear(&mut self) {
        self.particles.clear();
        self.spawn_positions.clear();
        self.spawn_accumulators.clear();
        self.spawn_counters.clear();
        self.burst_emitters.clear();
        self.burst_states.clear();
        self.next_ribbon_group = 1;
        self.beam.clear();
        self.events.clear();
        self.gpu_emitter_schedules.clear();
        self.gpu_burst_events.clear();
        self.emitted_count = 0;
        self.wormhole_states.clear();
        self.velocity_field_cache.clear();
    }
}

fn record_collision(particle: &mut Particle, limit: u32) -> bool {
    particle.collision_count = particle.collision_count.saturating_add(1);
    if limit != particle_core::UNLIMITED_COLLISIONS && particle.collision_count >= limit {
        particle.alive = false;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use particle_core::{
        EffectAsset, EmitterAsset, EmitterSource, EmitterSourceKind, MeshSampling, ModuleAsset,
        ModuleStage,
    };

    /// Longer `life` must let particles travel farther: position integrates
    /// velocity every frame regardless of lifetime, so max distance from the
    /// origin scales with life (same speed, no drag/gravity).
    #[test]
    fn longer_life_travels_farther_in_steady_state() {
        let build_effect = |life: f32| {
            let mut effect = EffectAsset::default();
            let emitter = &mut effect.emitters[0];
            emitter.track = EmitterTrack::Cpu;
            emitter.capacity = 10_000;
            // Keep spawn_rate; disable non-spawn modules (e.g. gravity).
            for module in &mut emitter.modules {
                if module.stage == ModuleStage::ParticleUpdate {
                    module.enabled = false;
                }
            }
            let init = emitter
                .modules
                .iter_mut()
                .find(|module| module.id == "initialize_particle")
                .expect("default emitter has initialize_particle");
            init.parameters.insert("speed".into(), 3.0);
            init.parameters.insert("life".into(), life);
            init.parameters.insert("cone_angle".into(), 90.0);
            effect
        };
        let simulate = |life: f32| {
            let effect = build_effect(life);
            let mut world = CpuParticleWorld::new(effect.seed);
            let dt = 1.0 / 60.0;
            let mut max_distance = 0.0f32;
            // Run past steady state: 11 s > 2 s and > 10 s lifetimes.
            for _ in 0..(11.0 / dt) as usize {
                world.update(&effect, dt).unwrap();
                max_distance = max_distance.max(
                    world
                        .particles
                        .iter()
                        .map(|p| p.position.length())
                        .fold(0.0, f32::max),
                );
            }
            max_distance
        };
        let short = simulate(2.0);
        let long = simulate(10.0);
        println!("max_distance life=2s: {short:.2}, life=10s: {long:.2}");
        // speed=3, cone 90 deg: life=2 -> up to 6 units; life=10 -> up to 30.
        assert!(
            short > 4.5,
            "life=2 particles should reach ~6 units, got {short:.2}"
        );
        assert!(
            long > 22.0,
            "life=10 particles should reach ~30 units, got {long:.2}"
        );
        assert!(
            long > short * 3.0,
            "longer life must travel proportionally farther: {long:.2} vs {short:.2}"
        );
    }

    #[test]
    fn spline_kinematic_override_preserves_lifetime_and_skips_collision() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.track = EmitterTrack::Cpu;
        emitter.modules.retain(|module| module.id != "spawn_rate");
        emitter.modules.push(ModuleAsset {
            id: "collision".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: [("plane_y".into(), 0.0), ("restitution".into(), 1.0)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        emitter.max_collisions = 1;
        let particle = Particle {
            position: Vec3::new(0.0, -1.0, 0.0),
            velocity: -Vec3::Y,
            color: Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 0.2,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 1,
        };
        let mut free = particle;
        free.random_seed = 2;
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles.extend([particle, free]);
        world.set_preview_motion_overrides([0].into(), [(0, 2)].into());
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.particles.len(), 1);
        assert_eq!(world.particles[0].position, particle.position);
        assert_eq!(world.particles[0].age, 0.1);
        world.update(&effect, 0.1).unwrap();
        assert!(world.particles.is_empty());
    }

    #[test]
    fn runtime_explicitly_rejects_editor_only_spline() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].spline = Some(particle_core::SplineConstraint {
            enabled: true,
            ..Default::default()
        });
        let mut world = CpuParticleWorld::new(effect.seed);
        assert!(world
            .update(&effect, 0.1)
            .unwrap_err()
            .to_string()
            .contains("editor-preview only"));
        #[cfg(feature = "wgpu-backend")]
        assert!(gpu::wgpu_backend::validate_effect(&effect)
            .unwrap_err()
            .contains("editor-preview only"));
    }

    #[test]
    fn runtime_explicitly_rejects_editor_only_reconstruction() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].mesh_reconstruction = Some(particle_core::MeshReconstruction {
            enabled: true,
            ..Default::default()
        });
        let mut world = CpuParticleWorld::new(effect.seed);
        assert!(world
            .update(&effect, 0.1)
            .unwrap_err()
            .to_string()
            .contains("editor-preview only"));
        #[cfg(feature = "wgpu-backend")]
        {
            effect.emitters[0]
                .mesh_reconstruction
                .as_mut()
                .unwrap()
                .target_mesh_path = Some("target.obj".into());
            assert!(gpu::wgpu_backend::validate_effect(&effect)
                .unwrap_err()
                .contains("editor-preview only"));
        }
    }

    #[test]
    fn enabled_obstacles_are_rejected_before_cpu_update_until_supported() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].track = EmitterTrack::Cpu;
        effect.emitters[0]
            .obstacles
            .push(particle_core::ObstacleAsset::default());
        let mut world = CpuParticleWorld::new(effect.seed);
        let error = world.update(&effect, 0.1).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(world.particles.is_empty());
        effect.emitters[0].obstacles[0].enabled = false;
        assert!(world.update(&effect, 0.1).is_ok());
        effect.emitters[0].max_collisions = particle_core::UNLIMITED_COLLISIONS;
        effect.emitters[0].max_frame_contacts = particle_core::UNLIMITED_FRAME_CONTACTS;
        assert!(world.update(&effect, 0.1).is_ok());
        effect.emitters[0].max_collisions = 4;
        assert!(world.update(&effect, 0.1).is_ok());
        effect.emitters[0].max_collisions = particle_core::DEFAULT_MAX_COLLISIONS;
        effect.emitters[0].max_frame_contacts = 16;
        assert_eq!(
            world.update(&effect, 0.1).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
    use std::collections::BTreeMap;

    fn electric_arc_sample() -> EffectAsset {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("effects")
            .join("ElectricArc.ron");
        particle_core::load_effect(&path).unwrap()
    }

    fn layout_burst(mode: f32, origin_x: f32, count: f32) -> ModuleAsset {
        ModuleAsset {
            id: "spawn_burst".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: BTreeMap::from([
                ("count".into(), count),
                ("layout_mode".into(), mode),
                ("layout_origin_x".into(), origin_x),
                ("layout_rays".into(), 2.0),
                ("layout_align_velocity".into(), 1.0),
            ]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        }
    }

    #[test]
    fn burst_layouts_keep_events_and_radial_ribbons_separate() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.track = EmitterTrack::Cpu;
        emitter.capacity = 7;
        emitter
            .modules
            .retain(|module| module.id == "initialize_particle");
        emitter.modules[0].parameters.insert("speed".into(), 2.0);
        let mut burst = layout_burst(4.0, 0.0, 6.0);
        burst.parameters.insert("repeat_count".into(), 0.0);
        burst.parameters.insert("interval".into(), 0.1);
        emitter.modules.push(burst);
        emitter.renderers[0].kind = "ribbon".into();

        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.0).unwrap();
        assert_eq!(world.particles.len(), 6);
        let groups: Vec<_> = world.particles.iter().map(|p| p.ribbon_group).collect();
        assert_eq!(groups[0], groups[1]);
        assert_eq!(groups[1], groups[2]);
        assert_eq!(groups[3], groups[4]);
        assert_eq!(groups[4], groups[5]);
        assert_ne!(groups[0], groups[3]);
        for particle in &world.particles {
            assert!((particle.velocity.length() - 2.0).abs() < 1e-5);
            assert!(particle.velocity.z.abs() < 1e-5);
        }
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.particles.len(), 7);
        assert_ne!(world.particles[6].ribbon_group, groups[0]);
        assert_ne!(world.particles[6].ribbon_group, groups[3]);

        world.clear();
        world.update(&effect, 0.0).unwrap();
        assert_eq!(
            world
                .particles
                .iter()
                .map(|p| p.ribbon_group)
                .collect::<Vec<_>>(),
            groups
        );
    }

    #[test]
    fn burst_modules_have_independent_layouts_and_validate_before_emitting() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.track = EmitterTrack::Cpu;
        emitter
            .modules
            .retain(|module| module.id == "initialize_particle");
        emitter.modules[0].parameters.insert("speed".into(), 0.0);
        emitter.modules.push(layout_burst(1.0, 0.0, 3.0));
        emitter.modules.push(layout_burst(3.0, 10.0, 4.0));
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.0).unwrap();
        assert_eq!(world.particles.len(), 7);
        assert!(world.particles[..3]
            .iter()
            .all(|p| p.position.x.abs() < 1e-5));
        assert!(world.particles[3..].iter().all(|p| p.position.x > 9.0));
        world.clear();
        effect.emitters[0].modules[1]
            .parameters
            .insert("layout_radius".into(), 0.0);
        assert!(world.update(&effect, 0.0).is_err());
        assert!(world.particles.is_empty());
    }

    #[test]
    fn burst_layout_sample_loads_and_replays() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("effects")
            .join("BurstLayouts.ron");
        let effect = particle_core::load_effect(&path).unwrap();
        particle_core::validate_effect(&effect).unwrap();
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.0).unwrap();
        assert_eq!(world.particles.len(), 184);
        let first = world.particles.clone();
        world.clear();
        world.update(&effect, 0.0).unwrap();
        assert_eq!(world.particles, first);
    }

    #[test]
    fn legacy_burst_baseline_replays_and_respects_capacity() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("particle-core")
            .join("tests")
            .join("fixtures")
            .join("legacy_sprite_burst.ron");
        let mut effect = particle_core::load_effect(&path).unwrap();
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.0).unwrap();
        assert_eq!(world.particles.len(), 24);
        let first = world.particles.clone();
        world.clear();
        world.update(&effect, 0.0).unwrap();
        assert_eq!(world.particles, first);

        effect.emitters[0].capacity = 8;
        world.clear();
        world.update(&effect, 0.0).unwrap();
        assert_eq!(world.particles.len(), 8);
        assert_eq!(world.particles, first[..8]);
    }

    #[test]
    fn line_spawn_sample_is_ordered_deterministic_and_replayable() {
        let effect = electric_arc_sample();
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.06).unwrap();
        assert_eq!(world.particles.len(), 17);
        let positions: Vec<_> = world.particles.iter().map(|p| p.position).collect();
        assert_eq!(positions[0], Vec3::new(-1.5, 2.0, 0.0));
        assert_eq!(positions[16], Vec3::new(1.5, 2.0, 0.0));
        assert!(positions.windows(2).all(|pair| pair[0].x < pair[1].x));
        assert!(positions[1..16].iter().any(|position| position.y != 2.0));
        let initial_alpha = world.particles[0].color.w;

        world.update(&effect, 0.22).unwrap();
        let dim_alpha = world.particles[0].color.w;
        world.update(&effect, 0.1).unwrap();
        assert!(dim_alpha < initial_alpha);
        assert!(world.particles[0].color.w > dim_alpha);
        world.update(&effect, 1.0).unwrap();
        assert!(world.particles.is_empty());
        world.update(&effect, 0.01).unwrap();
        assert!(world.particles.is_empty());

        world.clear();
        world.update(&effect, 0.06).unwrap();
        assert_eq!(
            positions,
            world
                .particles
                .iter()
                .map(|p| p.position)
                .collect::<Vec<_>>()
        );
        let mut different_seed = CpuParticleWorld::new(effect.seed + 1);
        different_seed.update(&effect, 0.06).unwrap();
        assert_ne!(positions[1], different_seed.particles[1].position);
    }

    #[test]
    fn line_spawn_rejects_invalid_schedules_and_gpu_use() {
        let mut effect = electric_arc_sample();
        let mut world = CpuParticleWorld::new(effect.seed);
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_rate".to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: BTreeMap::from([("rate".to_owned(), 1.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        assert_eq!(
            world.update(&effect, 0.01).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(world.particles.is_empty());

        effect.emitters[0].modules.pop();
        effect.emitters[0].capacity = 1;
        world.update(&effect, 0.01).unwrap();
        assert_eq!(world.particles.len(), 1);
        world.clear();
        effect.emitters[0].capacity = 17;
        effect.emitters[0]
            .modules
            .iter_mut()
            .find(|module| module.id == "line_spawn")
            .unwrap()
            .parameters
            .insert("jitter".to_owned(), -0.5);
        assert!(world
            .update(&effect, 0.01)
            .unwrap_err()
            .to_string()
            .contains("jitter"));
        effect.emitters[0]
            .modules
            .iter_mut()
            .find(|module| module.id == "line_spawn")
            .unwrap()
            .parameters
            .insert("jitter".to_owned(), 0.25);
        effect.emitters[0].track = EmitterTrack::Gpu;
        let error = world
            .update_with_gpu_tracks(&effect, 0.01, &[])
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("GPU line_spawn"));
        assert!(world.particles.is_empty());
    }

    #[cfg(feature = "wgpu-backend")]
    #[test]
    fn wgpu_rejects_line_spawn() {
        let mut effect = electric_arc_sample();
        effect.emitters[0].track = EmitterTrack::Gpu;
        let error = gpu::wgpu_backend::validate_effect(&effect).unwrap_err();
        assert!(error.contains("GPU line_spawn"));
    }

    #[test]
    fn fixed_seed_update_is_deterministic() {
        let effect = EffectAsset::default();
        let mut first = CpuParticleWorld::new(effect.seed);
        let mut second = CpuParticleWorld::new(effect.seed);

        for _ in 0..120 {
            first.update(&effect, 1.0 / 60.0).unwrap();
            second.update(&effect, 1.0 / 60.0).unwrap();
        }

        assert_eq!(first.alive_count(), second.alive_count());
        assert_eq!(first.particles.len(), second.particles.len());
        for (a, b) in first.particles.iter().zip(second.particles.iter()) {
            assert_eq!(a.position, b.position);
            assert_eq!(a.velocity, b.velocity);
        }
    }

    #[test]
    fn spawn_burst_fires_once_per_world() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].initial_size = 0.25;
        effect.emitters[0]
            .modules
            .retain(|module| module.id != "spawn_rate");
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: BTreeMap::from([("count".to_owned(), 25.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut world = CpuParticleWorld::new(effect.seed);

        world.update(&effect, 1.0 / 60.0).unwrap();
        let burst_size = world.particles.len();
        world.update(&effect, 1.0 / 60.0).unwrap();

        assert_eq!(burst_size, 25);
        assert_eq!(world.particles.len(), burst_size);
        assert!(world
            .particles
            .iter()
            .all(|particle| (0.24..=0.26).contains(&particle.size)));
    }

    #[test]
    fn configured_bursts_repeat_and_drop_capacity_overflow() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.track = EmitterTrack::Cpu;
        emitter.capacity = 3;
        emitter
            .modules
            .retain(|module| module.id == "initialize_particle");
        emitter.modules.push(ModuleAsset {
            id: "spawn_burst".to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: BTreeMap::from([
                ("count".to_owned(), 2.0),
                ("delay".to_owned(), 0.1),
                ("interval".to_owned(), 0.2),
                ("repeat_count".to_owned(), 3.0),
            ]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.05).unwrap();
        assert_eq!(world.emitted_count, 0);
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.emitted_count, 2);
        world.update(&effect, 0.2).unwrap();
        assert_eq!(world.emitted_count, 1);
        world.update(&effect, 0.2).unwrap();
        assert_eq!(world.emitted_count, 0);
        world.particles.clear();
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.emitted_count, 0);
        world.clear();
        world.update(&effect, 0.15).unwrap();
        assert_eq!(world.emitted_count, 2);

        effect.emitters[0].renderers[0].kind = "ribbon".to_owned();
        world.update(&effect, 0.1).unwrap();
    }

    #[test]
    fn repeating_line_bursts_form_independent_groups_and_clip_capacity() {
        let mut effect = electric_arc_sample();
        let emitter = &mut effect.emitters[0];
        emitter.capacity = 40;
        let burst = emitter
            .modules
            .iter_mut()
            .find(|module| module.id == "spawn_burst")
            .unwrap();
        burst.parameters.insert("repeat_count".to_owned(), 0.0);
        burst.parameters.insert("interval".to_owned(), 0.1);
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.21).unwrap();
        assert_eq!(world.particles.len(), 40);
        let groups: Vec<_> = world.particles.iter().map(|p| p.ribbon_group).collect();
        assert!(groups[..17].iter().all(|id| *id == groups[0] && *id != 0));
        assert!(groups[17..34]
            .iter()
            .all(|id| *id == groups[17] && *id != groups[0]));
        assert!(groups[34..]
            .iter()
            .all(|id| *id == groups[34] && *id != groups[17]));
        assert_eq!(world.particles[0].position, world.particles[17].position);
        assert_eq!(world.particles[0].position, world.particles[34].position);
        assert_eq!(world.particles[16].position, world.particles[33].position);
        world.particles[1].alive = false;
        world.particles[18].alive = false;
        world.update(&effect, 0.0).unwrap();
        assert_eq!(
            world
                .particles
                .iter()
                .filter(|p| p.ribbon_group == groups[0])
                .count(),
            16
        );
        assert_eq!(
            world
                .particles
                .iter()
                .filter(|p| p.ribbon_group == groups[17])
                .count(),
            16
        );
        world.clear();
        world.update(&effect, 0.21).unwrap();
        assert_eq!(
            world
                .particles
                .iter()
                .map(|p| p.ribbon_group)
                .collect::<Vec<_>>(),
            groups
        );
    }

    #[test]
    fn continuous_and_multiple_bursts_do_not_share_ribbon_groups() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.capacity = 16;
        emitter
            .modules
            .retain(|module| module.id == "initialize_particle");
        let module = |id: &str, parameters| ModuleAsset {
            id: id.to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters,
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        };
        emitter.modules.push(module(
            "spawn_rate",
            BTreeMap::from([("rate".to_owned(), 10.0)]),
        ));
        emitter.modules.push(module(
            "spawn_burst",
            BTreeMap::from([("count".to_owned(), 2.0), ("repeat_count".to_owned(), 0.0)]),
        ));
        emitter.modules.push(module(
            "spawn_burst",
            BTreeMap::from([("count".to_owned(), 2.0)]),
        ));
        emitter.renderers[0].kind = "ribbon".to_owned();
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.2).unwrap();
        let groups: Vec<_> = world
            .particles
            .iter()
            .map(|particle| particle.ribbon_group)
            .collect();
        assert_eq!(groups.len(), 6);
        assert_eq!(&groups[..2], &[0, 0]);
        assert_eq!(groups[2], groups[3]);
        assert_eq!(groups[4], groups[5]);
        assert_ne!(groups[2], 0);
        assert_ne!(groups[2], groups[4]);
    }

    #[test]
    fn legacy_ribbon_burst_keeps_fractional_count_truncation() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter
            .modules
            .retain(|module| module.id == "initialize_particle");
        emitter.modules.push(ModuleAsset {
            id: "spawn_burst".to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: BTreeMap::from([("count".to_owned(), 2.9)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        emitter.renderers[0].kind = "ribbon".to_owned();
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.particles.len(), 2);
        assert_ne!(world.particles[0].ribbon_group, 0);
        assert_eq!(
            world.particles[0].ribbon_group,
            world.particles[1].ribbon_group
        );
    }

    #[test]
    fn configured_bursts_produce_per_frame_gpu_schedules() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter
            .modules
            .retain(|module| module.id == "initialize_particle");
        emitter.modules.push(ModuleAsset {
            id: "spawn_burst".to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: BTreeMap::from([
                ("count".to_owned(), 2.0),
                ("delay".to_owned(), 0.1),
                ("interval".to_owned(), 0.2),
                ("repeat_count".to_owned(), 2.0),
            ]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut world = CpuParticleWorld::new(effect.seed);
        for (dt, expected) in [(0.05, 0), (0.1, 2), (0.2, 2), (0.2, 0)] {
            world.update_with_gpu_tracks(&effect, dt, &[]).unwrap();
            assert_eq!(world.gpu_emitter_schedules[0].burst_count, expected);
        }
    }

    #[test]
    fn gpu_track_sends_rate_schedule_without_cpu_particle_creation() {
        let effect = EffectAsset::default();
        let mut world = CpuParticleWorld::new(effect.seed);

        world.update_with_gpu_tracks(&effect, 0.1, &[]).unwrap();

        assert!(world.particles.is_empty());
        assert_eq!(
            world.gpu_emitter_schedules,
            vec![GpuEmitterSchedule {
                emitter_index: 0,
                rate: 150.0,
                burst_count: 0,
            }]
        );
    }

    #[test]
    fn gpu_track_leaves_burst_state_to_gpu_scheduler() {
        let mut effect = EffectAsset::default();
        effect.emitters[0]
            .modules
            .retain(|module| module.id != "spawn_rate");
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: BTreeMap::from([("count".to_owned(), 4.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut world = CpuParticleWorld::new(effect.seed);

        world
            .update_with_gpu_tracks(&effect, 1.0 / 60.0, &[])
            .unwrap();
        let first_schedule = world.gpu_emitter_schedules.clone();
        world
            .update_with_gpu_tracks(&effect, 1.0 / 60.0, &[])
            .unwrap();

        assert_eq!(first_schedule[0].burst_count, 4);
        assert_eq!(world.gpu_emitter_schedules[0].burst_count, 4);
        assert!(world.particles.is_empty());
    }

    #[test]
    fn drag_turbulence_and_vortex_change_particle_velocity() {
        let run = |module_id: Option<&str>, parameter: &str, value: f32| {
            let mut effect = EffectAsset::default();
            effect.emitters[0]
                .modules
                .retain(|module| module.id != "spawn_rate");
            effect.emitters[0].modules.push(ModuleAsset {
                id: "spawn_rate".to_owned(),
                enabled: true,
                stage: ModuleStage::EmitterUpdate,
                parameters: BTreeMap::from([("rate".to_owned(), 0.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            });
            if let Some(module_id) = module_id {
                effect.emitters[0].modules.push(ModuleAsset {
                    id: module_id.to_owned(),
                    enabled: true,
                    stage: ModuleStage::ParticleUpdate,
                    parameters: BTreeMap::from([(parameter.to_owned(), value)]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                });
            }
            let mut world = CpuParticleWorld::new(effect.seed);
            world.particles.push(Particle {
                position: Vec3::new(1.0, 0.0, 2.0),
                velocity: Vec3::X,
                color: Vec4::ONE,
                size: 0.08,
                age: 0.0,
                life: 2.0,
                alive: true,
                emitter_index: 0,
                collision_count: 0,
                ribbon_group: 0,
                random_seed: 0,
            });
            world.update(&effect, 0.1).unwrap();
            world.particles[0].velocity
        };
        let baseline = run(None, "", 0.0);
        let drag = run(Some("drag"), "amount", 2.0);
        let turbulence = run(Some("turbulence"), "strength", 2.0);
        let vortex = run(Some("vortex"), "strength", 2.0);

        assert!(drag.x < baseline.x);
        assert!(turbulence.x != baseline.x);
        assert!(turbulence.z != baseline.z);
        assert!(vortex.x != baseline.x);
        assert!(vortex.z != baseline.z);
    }

    #[test]
    fn curl_noise_field_is_deterministic_and_seed_dependent() {
        let sample = |seed: u32| {
            curl_noise_acceleration(Vec3::new(1.3, -0.7, 2.1), 0.5, 1.0, 1.0, 1.0, 1.0, seed)
        };
        let a = sample(7);
        let b = sample(7);
        assert_eq!(a, b, "同 seed 同位置同 age 输出必须一致（确定性口径）");
        let c = sample(8);
        assert!(a != c, "不同 seed 应产生不同流场");
    }

    #[test]
    fn curl_noise_field_is_divergence_free() {
        // 数值散度：在若干采样点对输出场取三方向中心差分的和，应接近 0
        // （curl 的散度恒为 0；这里用粗差分验证量级，容差放宽）。
        let field = |p: Vec3| curl_noise_acceleration(p, 0.3, 1.0, 1.0, 1.0, 1.0, 42);
        let h = 0.01;
        for point in [
            Vec3::new(0.5, 0.5, 0.5),
            Vec3::new(1.2, -0.4, 0.9),
            Vec3::new(-1.0, 2.0, 0.3),
        ] {
            let dx = (field(point + Vec3::X * h).x - field(point - Vec3::X * h).x) / (2.0 * h);
            let dy = (field(point + Vec3::Y * h).y - field(point - Vec3::Y * h).y) / (2.0 * h);
            let dz = (field(point + Vec3::Z * h).z - field(point - Vec3::Z * h).z) / (2.0 * h);
            let divergence = dx + dy + dz;
            assert!(
                divergence.abs() < 0.5,
                "divergence {divergence} at {point:?} 应接近 0（无散度流场）"
            );
        }
    }

    #[test]
    fn curl_noise_changes_particle_velocity_and_respects_scale() {
        let velocity_with = |parameters: &[(&str, f32)]| {
            let mut effect = EffectAsset::default();
            effect.emitters[0]
                .modules
                .retain(|module| module.id != "spawn_rate");
            effect.emitters[0].modules.push(ModuleAsset {
                id: "spawn_rate".to_owned(),
                enabled: true,
                stage: ModuleStage::EmitterUpdate,
                parameters: BTreeMap::from([("rate".to_owned(), 0.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            });
            effect.emitters[0].modules.push(ModuleAsset {
                id: "curl_noise".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: parameters
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), *value))
                    .collect(),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            });
            let mut world = CpuParticleWorld::new(effect.seed);
            world.particles.push(Particle {
                position: Vec3::new(1.0, 0.5, 2.0),
                velocity: Vec3::ZERO,
                color: Vec4::ONE,
                size: 0.08,
                age: 0.0,
                life: 2.0,
                alive: true,
                emitter_index: 0,
                collision_count: 0,
                ribbon_group: 0,
                random_seed: 0,
            });
            world.update(&effect, 0.1).unwrap();
            world.particles[0].velocity
        };
        let moved = velocity_with(&[("strength", 3.0), ("scale", 1.0)]);
        assert!(moved.length() > 1e-4, "curl 流场应驱动静止粒子获得速度");
        let coarse = velocity_with(&[("strength", 3.0), ("scale", 0.05)]);
        let fine = velocity_with(&[("strength", 3.0), ("scale", 4.0)]);
        assert!(coarse != fine, "scale 改变流场空间频率，同位置输出应不同");
    }

    #[test]
    fn curl_noise_respects_force_region() {
        let mut effect = EffectAsset::default();
        // 缺省 emitter 自带 gravity(-1.5)，会污染"region 外零受力"断言——移除。
        effect.emitters[0]
            .modules
            .retain(|module| module.id != "gravity");
        effect.emitters[0].modules.push(ModuleAsset {
            id: "curl_noise".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("strength".to_owned(), 3.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: particle_core::ForceRegionKind::Sphere,
                position: [0.0, 1.4, 0.0],
                radius: 1.0,
                ..particle_core::ForceRegion::default()
            }),
        });
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles.push(Particle {
            position: Vec3::new(50.0, 50.0, 50.0),
            velocity: Vec3::ZERO,
            color: Vec4::ONE,
            size: 0.08,
            age: 0.0,
            life: 2.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        });
        world.update(&effect, 0.1).unwrap();
        assert_eq!(
            world.particles[0].velocity,
            Vec3::ZERO,
            "球体作用域之外的粒子不应受 curl 流场影响"
        );
    }

    #[test]
    fn velocity_field_bake_is_deterministic_and_seed_dependent() {
        let bake = |seed: u32| {
            VelocityField::bake(
                16,
                Vec3::new(-1.0, -1.0, -1.0),
                Vec3::ONE,
                0.6,
                2,
                2.0,
                0.8,
                seed,
            )
        };
        let a = bake(7);
        let b = bake(7);
        assert_eq!(
            a.data, b.data,
            "同 seed 同参数烘焙结果必须一致（确定性口径）"
        );
        let c = bake(8);
        assert!(a.data != c.data, "不同 seed 应产生不同体积场");
    }

    #[test]
    fn velocity_field_is_divergence_free() {
        // 体素级验证：对烘焙场用中心差分求数值散度，curl 的散度恒为 0。
        // 注意体素差分分辨率有限，容差放宽到与 curl_noise 测试同量级。
        let field = VelocityField::bake(
            24,
            Vec3::new(-1.0, -1.0, -1.0),
            Vec3::ONE,
            0.8,
            2,
            1.0,
            0.0,
            42,
        );
        let h = 0.05;
        for point in [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.4, -0.3, 0.6),
            Vec3::new(-0.6, 0.5, -0.2),
        ] {
            let dx = (field.sample(point + Vec3::X * h, 0.0).x
                - field.sample(point - Vec3::X * h, 0.0).x)
                / (2.0 * h);
            let dy = (field.sample(point + Vec3::Y * h, 0.0).y
                - field.sample(point - Vec3::Y * h, 0.0).y)
                / (2.0 * h);
            let dz = (field.sample(point + Vec3::Z * h, 0.0).z
                - field.sample(point - Vec3::Z * h, 0.0).z)
                / (2.0 * h);
            let divergence = dx + dy + dz;
            assert!(
                divergence.abs() < 0.6,
                "divergence {divergence} at {point:?} 应接近 0（无散度流场）"
            );
        }
    }

    #[test]
    fn velocity_field_sample_trilinear_and_out_of_bounds_zero() {
        let field = VelocityField::bake(
            8,
            Vec3::new(-1.0, -1.0, -1.0),
            Vec3::ONE,
            0.6,
            2,
            1.0,
            0.0,
            11,
        );
        // 出界（盒外一点）必须为零向量——出盒即无力。
        assert_eq!(field.sample(Vec3::new(50.0, 0.0, 0.0), 0.0), Vec3::ZERO);
        assert_eq!(field.sample(Vec3::new(-2.0, 0.0, 0.0), 0.0), Vec3::ZERO);
        // 体素中心查询应精确等于烘焙值（插值退化为直取）。
        let spacing = field.spacing;
        let center = field.origin + Vec3::new(3.0, 3.0, 3.0) * spacing;
        let index = (3 * 8 + 3) * 8 + 3;
        assert_eq!(field.sample(center, 0.0), field.data[index]);
        // 体素间一点的查询应介于相邻体素之间（插值有界）。
        let mid = center + Vec3::new(spacing * 0.5, 0.0, 0.0);
        let a = field.data[index];
        let b = field.data[(3 * 8 + 3) * 8 + 4];
        let got = field.sample(mid, 0.0);
        for axis in 0..3 {
            let lo = a[axis].min(b[axis]);
            let hi = a[axis].max(b[axis]);
            assert!(
                got[axis] >= lo - 1.0e-5 && got[axis] <= hi + 1.0e-5,
                "三线性插值应落在相邻体素之间：got {} not in [{lo}, {hi}]",
                got[axis]
            );
        }
    }

    #[test]
    fn velocity_field_pulls_velocity_toward_field() {
        let run = |follow_strength: f32, steps: usize| {
            let mut effect = EffectAsset::default();
            effect.emitters[0]
                .modules
                .retain(|module| module.id != "gravity" && module.id != "spawn_rate");
            effect.emitters[0].modules.push(ModuleAsset {
                id: "velocity_field".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: BTreeMap::from([
                    ("resolution".to_owned(), 16.0),
                    ("bounds_min_x".to_owned(), -2.0),
                    ("bounds_min_y".to_owned(), -2.0),
                    ("bounds_min_z".to_owned(), -2.0),
                    ("bounds_max_x".to_owned(), 2.0),
                    ("bounds_max_y".to_owned(), 2.0),
                    ("bounds_max_z".to_owned(), 2.0),
                    ("base_scale".to_owned(), 0.6),
                    ("octaves".to_owned(), 2.0),
                    ("speed_scale".to_owned(), 2.0),
                    ("strength".to_owned(), 1.0),
                    ("follow_strength".to_owned(), follow_strength),
                    ("seed".to_owned(), 5.0),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            });
            let mut world = CpuParticleWorld::new(effect.seed);
            world.particles.push(Particle {
                position: Vec3::new(0.5, 0.5, 0.5),
                velocity: Vec3::ZERO,
                color: Vec4::ONE,
                size: 0.08,
                age: 0.0,
                life: 10.0,
                alive: true,
                emitter_index: 0,
                collision_count: 0,
                ribbon_group: 0,
                random_seed: 0,
            });
            for _ in 0..steps {
                world.update(&effect, 0.1).unwrap();
            }
            world.particles[0].velocity
        };
        // 起点位置的场目标速度（两种刚度下起点相同，target 一致可比）。
        let field =
            VelocityField::bake(16, Vec3::splat(-2.0), Vec3::splat(2.0), 0.6, 2, 2.0, 0.0, 5);
        let start = Vec3::new(0.5, 0.5, 0.5);
        let target = field.sample(start, 0.0);
        // 单步对比：从静止出发走一小步，跟随刚度越高速度应越贴近场目标速度
        // （趋近式 v₁ = target × follow × dt，dt 足够小时不越过 target）。
        let v_low = run(0.5, 1);
        let v_high = run(6.0, 1);
        assert!(
            v_low.length() > 1.0e-4,
            "velocity_field 应驱动静止粒子获得速度"
        );
        let err_low = (v_low - target).length();
        let err_high = (v_high - target).length();
        assert!(
            err_high < err_low,
            "follow_strength 越大速度收敛应越贴近场目标：high {err_high} < low {err_low}"
        );
    }

    /// 缓存生命周期回归：连续多帧 update 不应重烘焙（种子变化时场不变），
    /// 参数指纹变化（seed 变化）时必须重烘焙（场内容改变）。
    #[test]
    fn velocity_field_cache_survives_frames_and_rebakes_on_parameter_change() {
        let make_effect = |seed: f32| {
            let mut effect = EffectAsset::default();
            effect.emitters[0]
                .modules
                .retain(|module| module.id != "gravity" && module.id != "spawn_rate");
            effect.emitters[0].modules.push(ModuleAsset {
                id: "velocity_field".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: BTreeMap::from([
                    ("resolution".to_owned(), 16.0),
                    ("bounds_min_x".to_owned(), -2.0),
                    ("bounds_min_y".to_owned(), -2.0),
                    ("bounds_min_z".to_owned(), -2.0),
                    ("bounds_max_x".to_owned(), 2.0),
                    ("bounds_max_y".to_owned(), 2.0),
                    ("bounds_max_z".to_owned(), 2.0),
                    ("base_scale".to_owned(), 0.6),
                    ("octaves".to_owned(), 2.0),
                    ("speed_scale".to_owned(), 2.0),
                    ("strength".to_owned(), 1.0),
                    ("follow_strength".to_owned(), 2.0),
                    ("time_scale".to_owned(), 0.8),
                    ("seed".to_owned(), seed),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            });
            effect
        };
        let mut world = CpuParticleWorld::new(0);
        let effect = make_effect(5.0);
        let module_index = effect.emitters[0]
            .modules
            .iter()
            .position(|module| module.id == "velocity_field")
            .expect("velocity_field module present");
        // 多帧推进：缓存应命中，场内容保持首帧烘焙结果（固定 field_time 采样一致；
        // 变化 field_time 的插值差异是相位帧时间演化的设计行为，不是缓存漂移）。
        let probe = Vec3::new(0.3, -0.4, 0.9);
        let sampled_first: Vec<_> = (0..5)
            .map(|_| {
                world.update(&effect, 0.1).unwrap();
                let (field, _) = world
                    .velocity_field_cache
                    .get(&(0, module_index))
                    .expect("cache entry must exist after update");
                field.sample(probe, 0.0)
            })
            .collect();
        for (later, first) in sampled_first.iter().skip(1).zip(sampled_first.iter()) {
            let drift = (later - first).length();
            assert!(drift < 1.0e-5, "缓存命中期间场内容不得漂移：drift {drift}");
        }
        // 参数变化（seed 5 -> 7）：指纹失配必须重烘焙，采样值改变。
        let changed = make_effect(7.0);
        world.update(&changed, 0.1).unwrap();
        let (field_after, fingerprint_after) = world
            .velocity_field_cache
            .get(&(0, module_index))
            .expect("rebaked");
        assert_eq!(fingerprint_after.seed, 7, "指纹应更新为新 seed");
        let field_old =
            VelocityField::bake(16, Vec3::splat(-2.0), Vec3::splat(2.0), 0.6, 2, 2.0, 0.8, 5);
        let field_new =
            VelocityField::bake(16, Vec3::splat(-2.0), Vec3::splat(2.0), 0.6, 2, 2.0, 0.8, 7);
        let sample_old = field_old.sample(probe, 0.0);
        let sample_new = field_new.sample(probe, 0.0);
        assert_ne!(
            sample_old, sample_new,
            "新旧 seed 的场内容必须不同（重烘焙生效）"
        );
        // 重烘焙后的缓存内容与新参数烘焙结果一致。
        let diff = (field_after.sample(probe, 0.0) - sample_new).length();
        assert!(diff < 1.0e-5, "重烘焙缓存应等于新参数直接烘焙：diff {diff}");
    }

    #[test]
    fn analytic_force_modules_apply_acceleration_to_particles() {
        let force = |id: &str, parameters: &[(&str, f32)]| ModuleAsset {
            id: id.to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: parameters
                .iter()
                .map(|(key, value)| ((*key).to_owned(), *value))
                .collect(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        };
        let run = |module: ModuleAsset| {
            let mut effect = EffectAsset::default();
            effect.emitters[0]
                .modules
                .retain(|existing| existing.id != "gravity" && existing.id != "spawn_rate");
            effect.emitters[0].modules.push(module);
            let mut world = CpuParticleWorld::new(effect.seed);
            world.particles.push(Particle {
                position: Vec3::new(1.0, 0.0, 0.0),
                velocity: Vec3::ZERO,
                color: Vec4::ONE,
                size: 0.08,
                age: 0.0,
                life: 3.0,
                alive: true,
                emitter_index: 0,
                collision_count: 0,
                ribbon_group: 0,
                random_seed: 0,
            });
            world.update(&effect, 0.1).unwrap();
            world.particles[0].velocity
        };

        assert!(
            (run(force(
                "directional_force",
                &[("x", 2.0), ("y", -1.0), ("z", 0.5)],
            )) - Vec3::new(0.2, -0.1, 0.05))
            .length()
                < 0.00001
        );
        assert!(run(force("attractor", &[("center_x", 3.0), ("strength", 4.0)])).x > 0.0);
        assert!(run(force("repulsor", &[("center_x", 3.0), ("strength", 4.0)])).x < 0.0);
        assert!(run(force("vortex", &[("strength", 2.0)])).z > 0.0);
        assert_ne!(run(force("vector_field", &[("strength", 1.0)])), Vec3::ZERO);
        assert_ne!(
            run(force("curve_guidance", &[("strength", 2.0)])),
            Vec3::ZERO
        );
    }

    #[test]
    fn directional_force_region_limits_particle_updates() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "directional_force".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("x".into(), 2.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: particle_core::ForceRegionKind::Sphere,
                position: [1.0, 0.0, 0.0],
                radius: 1.0,
                ..Default::default()
            }),
        }];
        let particle = |position| Particle {
            position,
            velocity: Vec3::ZERO,
            color: Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles = vec![
            particle(Vec3::new(1.0, 0.0, 0.0)),
            particle(Vec3::new(3.0, 0.0, 0.0)),
        ];
        world.update(&effect, 0.1).unwrap();
        assert!((world.particles[0].velocity.x - 0.2).abs() < 1.0e-6);
        assert_eq!(world.particles[1].velocity, Vec3::ZERO);
        effect.emitters[0].modules[0].force_region = None;
        world.update(&effect, 0.1).unwrap();
        assert!((world.particles[1].velocity.x - 0.2).abs() < 1.0e-6);
    }

    #[test]
    fn directional_mesh_force_applies_only_inside_and_reports_missing_mesh() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "directional_force".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("x".into(), 2.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: particle_core::ForceRegionKind::Mesh,
                mesh_path: Some("volume.obj".into()),
                ..Default::default()
            }),
        }];
        let particle = |position| Particle {
            position,
            velocity: Vec3::ZERO,
            color: Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles = vec![particle(Vec3::splat(0.1)), particle(Vec3::splat(0.8))];
        assert_eq!(
            world.update(&effect, 0.1).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(world.particles[0].age, 0.0);
        let mesh = ObjMesh::from_obj_str(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n",
        )
        .unwrap();
        world.set_force_region_meshes(HashMap::from([("volume.obj".into(), mesh)]));
        world.update(&effect, 0.1).unwrap();
        assert!((world.particles[0].velocity.x - 0.2).abs() < 1.0e-6);
        assert_eq!(world.particles[1].velocity, Vec3::ZERO);
        effect.emitters[0].track = EmitterTrack::Cpu;
        effect.emitters.push(EmitterAsset::default());
        world.update_with_gpu_tracks(&effect, 0.1, &[]).unwrap();
        assert_eq!(world.gpu_emitter_schedules.len(), 1);
        assert_eq!(world.gpu_emitter_schedules[0].emitter_index, 1);
        assert!((world.particles[0].velocity.x - 0.4).abs() < 1.0e-6);
    }

    #[test]
    fn chaos_force_resets_velocity_at_particle_age_intervals() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "chaos_force".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("frequency".into(), 2.0), ("speed".into(), 4.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: particle_core::ForceRegionKind::Sphere,
                radius: 10.0,
                ..Default::default()
            }),
        }];
        let particle = |position, random_seed| Particle {
            position,
            velocity: Vec3::ZERO,
            color: Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 4.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed,
        };
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles = vec![
            particle(Vec3::ZERO, 0),
            particle(Vec3::ZERO, 1),
            particle(Vec3::X * 20.0, 2),
        ];
        world.update(&effect, 0.25).unwrap();
        assert!(world
            .particles
            .iter()
            .all(|particle| particle.velocity == Vec3::ZERO));
        world.update(&effect, 0.25).unwrap();
        let first = world.particles[0].velocity;
        assert!((first.length() - 4.0).abs() < 1.0e-5);
        assert!((world.particles[1].velocity.length() - 4.0).abs() < 1.0e-5);
        assert_ne!(world.particles[1].velocity, first);
        assert_eq!(world.particles[2].velocity, Vec3::ZERO);
        world.update(&effect, 0.5).unwrap();
        assert_ne!(world.particles[0].velocity, first);
        assert!((world.particles[0].velocity.length() - 4.0).abs() < 1.0e-5);
        effect.emitters[0].modules[0]
            .parameters
            .insert("frequency".into(), 0.0);
        let before = world.particles[0].velocity;
        world.update(&effect, 0.5).unwrap();
        assert_eq!(world.particles[0].velocity, before);
        effect.emitters[0].modules[0]
            .parameters
            .insert("frequency".into(), 2.0);
        effect.emitters[0].modules[0]
            .parameters
            .insert("speed".into(), 0.0);
        world.update(&effect, 0.5).unwrap();
        assert_eq!(world.particles[0].velocity, Vec3::ZERO);
    }

    #[test]
    fn chaos_force_uses_mesh_region_and_rejects_bad_configuration() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "chaos_force".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("frequency".into(), 2.0), ("speed".into(), 2.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: particle_core::ForceRegionKind::Mesh,
                mesh_path: Some("volume.obj".into()),
                ..Default::default()
            }),
        }];
        let particle = |position| Particle {
            position,
            velocity: Vec3::ZERO,
            color: Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 4.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 7,
        };
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles = vec![particle(Vec3::splat(0.1)), particle(Vec3::splat(0.8))];
        assert_eq!(
            world.update(&effect, 0.5).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(world.particles[0].age, 0.0);
        let mesh = ObjMesh::from_obj_str(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n",
        )
        .unwrap();
        world.set_force_region_meshes(HashMap::from([("volume.obj".into(), mesh)]));
        world.update(&effect, 0.5).unwrap();
        assert!((world.particles[0].velocity.length() - 2.0).abs() < 1.0e-5);
        assert_eq!(world.particles[1].velocity, Vec3::ZERO);
        effect.emitters[0].modules[0]
            .parameters
            .insert("speed".into(), -1.0);
        assert_eq!(
            world.update(&effect, 0.1).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn point_force_fields_use_world_center_and_radius() {
        let mut field = ModuleAsset {
            id: "attractor".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([
                ("center_x".to_owned(), 3.0),
                ("center_y".to_owned(), -2.0),
                ("center_z".to_owned(), 1.0),
                ("strength".to_owned(), 8.0),
                ("radius".to_owned(), 4.0),
                ("falloff".to_owned(), 1.0),
            ]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        };
        let center = Vec3::new(3.0, -2.0, 1.0);
        let position = center + Vec3::new(0.0, 2.0, 0.0);
        let attraction = particle_module_acceleration(&field, position, 0.0);
        assert_eq!(attraction, Vec3::new(0.0, -4.0, 0.0));
        field.parameters.insert("strength".to_owned(), -8.0);
        assert_eq!(
            particle_module_acceleration(&field, position, 0.0),
            -attraction
        );
        field.parameters.insert("strength".to_owned(), 0.0);
        assert_eq!(
            particle_module_acceleration(&field, position, 0.0),
            Vec3::ZERO
        );
        field.parameters.insert("strength".to_owned(), 8.0);
        field.id = "repulsor".to_owned();
        assert_eq!(
            particle_module_acceleration(&field, position, 0.0),
            -attraction
        );
        assert_eq!(
            particle_module_acceleration(&field, center, 0.0),
            Vec3::ZERO
        );
        assert_eq!(
            particle_module_acceleration(&field, center + Vec3::X * 4.0, 0.0),
            Vec3::ZERO
        );
        field.parameters.insert("radius".to_owned(), 0.0);
        assert_eq!(
            particle_module_acceleration(&field, center + Vec3::X * 2.0, 0.0),
            Vec3::X * 2.0
        );
        field.parameters.insert("strength".to_owned(), -8.0);
        assert_eq!(
            particle_module_acceleration(&field, center + Vec3::X * 2.0, 0.0),
            -Vec3::X * 2.0
        );
    }

    #[test]
    fn vortex_adds_radial_and_axial_components_with_legacy_falloff() {
        let mut module = ModuleAsset {
            id: "vortex".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([
                ("strength".into(), 4.0),
                ("radial_strength".into(), 2.0),
                ("axial_strength".into(), 3.0),
                ("radius".into(), 4.0),
            ]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        };
        let acceleration = particle_module_acceleration(&module, Vec3::X, 0.0);
        assert!((acceleration - Vec3::new(-1.5, 2.25, 3.0)).length() < 1.0e-6);
        assert_eq!(
            particle_module_acceleration(&module, Vec3::ZERO, 0.0),
            Vec3::Y * 3.0
        );
        assert_eq!(
            particle_module_acceleration(&module, Vec3::X * 4.0, 0.0),
            Vec3::ZERO
        );
        module.parameters.remove("radial_strength");
        module.parameters.remove("axial_strength");
        assert_eq!(
            particle_module_acceleration(&module, Vec3::X, 0.0),
            Vec3::Z * 3.0
        );
    }

    #[test]
    fn magnetic_field_rotates_moving_particles_and_respects_region() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "magnetic_field".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("strength".into(), 1.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: particle_core::ForceRegionKind::Sphere,
                radius: 2.0,
                ..Default::default()
            }),
        }];
        let particle = |position, velocity| Particle {
            position,
            velocity,
            color: Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 10.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles = vec![
            particle(Vec3::ZERO, Vec3::new(1.0, 2.0, 0.0)),
            particle(Vec3::ZERO, Vec3::ZERO),
            particle(Vec3::X * 3.0, Vec3::X),
        ];
        world.update(&effect, std::f32::consts::FRAC_PI_2).unwrap();
        assert!((world.particles[0].velocity - Vec3::new(0.0, 2.0, 1.0)).length() < 1.0e-5);
        assert!((world.particles[0].velocity.length() - 5.0_f32.sqrt()).abs() < 1.0e-5);
        assert_eq!(world.particles[1].velocity, Vec3::ZERO);
        assert_eq!(world.particles[2].velocity, Vec3::X);
        effect.emitters[0].modules[0]
            .parameters
            .insert("strength".into(), -1.0);
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles.push(particle(Vec3::ZERO, Vec3::X));
        world.update(&effect, std::f32::consts::FRAC_PI_2).unwrap();
        assert!((world.particles[0].velocity + Vec3::Z).length() < 1.0e-5);
    }

    #[test]
    fn vortex_and_magnetic_fields_use_mesh_interior() {
        let mesh = ObjMesh::from_obj_str(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n",
        )
        .unwrap();
        let mut effect = EffectAsset::default();
        effect.emitters[0].track = EmitterTrack::Cpu;
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "vortex".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("strength".into(), 1.0), ("axial_strength".into(), 1.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: particle_core::ForceRegionKind::Mesh,
                mesh_path: Some("volume.obj".into()),
                ..Default::default()
            }),
        }];
        let particle = |position| Particle {
            position,
            velocity: Vec3::X,
            color: Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        for id in ["vortex", "magnetic_field"] {
            effect.emitters[0].modules[0].id = id.into();
            let mut world = CpuParticleWorld::new(effect.seed);
            world.set_force_region_meshes(HashMap::from([("volume.obj".into(), mesh.clone())]));
            world.particles = vec![particle(Vec3::splat(0.1)), particle(Vec3::splat(0.8))];
            world.update(&effect, 0.2).unwrap();
            assert_ne!(world.particles[0].velocity, Vec3::X);
            assert_eq!(world.particles[1].velocity, Vec3::X);
        }
    }

    #[test]
    fn particle_color_and_size_follow_lifecycle_curves() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].initial_color = [0.2, 0.4, 0.8, 1.0];
        effect.emitters[0].modules.extend([
            ModuleAsset {
                id: "color_over_life".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: BTreeMap::new(),
                curve: None,
                color_gradient: Some("test_gradient".to_owned()),
                curve_is_absolute: false,
                force_region: None,
            },
            ModuleAsset {
                id: "size_over_life".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: BTreeMap::new(),
                curve: Some("test_size".to_owned()),
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ]);
        effect.color_gradients.insert(
            "test_gradient".to_owned(),
            particle_core::ColorGradientAsset {
                points: Vec::new(),
                red: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.0),
                    ],
                }),
                green: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.5),
                    ],
                }),
                blue: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.25),
                    ],
                }),
                alpha: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.0),
                    ],
                }),
                absolute_channels: false,
            },
        );
        effect.curves.insert(
            "test_size".to_owned(),
            particle_core::CurveAsset {
                points: vec![
                    particle_core::CurvePoint::new(0.0, 1.0),
                    particle_core::CurvePoint::new(1.0, 0.5),
                ],
            },
        );
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles.push(Particle {
            position: Vec3::ZERO,
            velocity: Vec3::ZERO,
            color: Vec4::ONE,
            size: 0.08,
            age: 0.5,
            life: 1.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        });

        world.update(&effect, 0.0).unwrap();

        let particle = world.particles[0];
        assert!((particle.color - Vec4::new(0.1, 0.3, 0.5, 0.5)).length() < 0.0001);
        assert!((particle.size - 0.06).abs() < 0.0001);
    }

    #[test]
    fn absolute_lifecycle_curves_control_size_and_color_channels() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].initial_color = [0.9, 0.8, 0.7, 1.0];
        effect.emitters[0].initial_size = 0.25;
        effect.emitters[0].modules.extend([
            ModuleAsset {
                id: "color_over_life".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: BTreeMap::new(),
                curve: None,
                color_gradient: Some("absolute_color".to_owned()),
                curve_is_absolute: false,
                force_region: None,
            },
            ModuleAsset {
                id: "size_over_life".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: BTreeMap::new(),
                curve: Some("absolute_size".to_owned()),
                color_gradient: None,
                curve_is_absolute: true,
                force_region: None,
            },
        ]);
        effect.color_gradients.insert(
            "absolute_color".to_owned(),
            particle_core::ColorGradientAsset {
                points: Vec::new(),
                red: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 0.0),
                        particle_core::CurvePoint::new(1.0, 0.5),
                    ],
                }),
                green: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 0.6),
                        particle_core::CurvePoint::new(1.0, 0.6),
                    ],
                }),
                blue: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.5),
                    ],
                }),
                alpha: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.0),
                    ],
                }),
                absolute_channels: true,
            },
        );
        effect.curves.insert(
            "absolute_size".to_owned(),
            particle_core::CurveAsset {
                points: vec![
                    particle_core::CurvePoint::new(0.0, 0.2),
                    particle_core::CurvePoint::new(1.0, 0.6),
                ],
            },
        );
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles.push(Particle {
            position: Vec3::ZERO,
            velocity: Vec3::ZERO,
            color: Vec4::ONE,
            size: effect.emitters[0].initial_size,
            age: 0.5,
            life: 1.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        });

        world.update(&effect, 0.0).unwrap();

        let particle = world.particles[0];
        assert!((particle.color - Vec4::new(0.25, 0.6, 0.75, 0.5)).length() < 0.0001);
        assert!((particle.size - 0.4).abs() < 0.0001);
    }

    #[test]
    fn collision_plane_emits_hit_event() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "collision".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([
                ("plane_y".to_owned(), -1.0),
                ("restitution".to_owned(), 0.5),
            ]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        }];
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles.push(Particle {
            position: Vec3::new(0.0, -0.99, 0.0),
            velocity: Vec3::new(0.0, -1.0, 0.0),
            color: Vec4::ONE,
            size: 0.08,
            age: 0.0,
            life: 10.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        });

        world.update(&effect, 0.1).unwrap();

        assert!(world.events.contains(&ParticleEvent::Collision));
        assert_eq!(world.particles[0].position.y, -1.0);
    }

    #[test]
    fn unlimited_lifetime_allows_repeated_plane_collisions() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].max_collisions = particle_core::UNLIMITED_COLLISIONS;
        effect.emitters[0].max_frame_contacts = particle_core::UNLIMITED_FRAME_CONTACTS;
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "collision".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("plane_y".to_owned(), 0.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        }];
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles.push(Particle {
            position: Vec3::Y,
            velocity: -Vec3::Y,
            color: Vec4::ONE,
            size: 0.08,
            age: 0.0,
            life: 100.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        });

        for expected in 1..=12 {
            world.particles[0].position = Vec3::Y * 0.01;
            world.particles[0].velocity = -Vec3::Y;
            world.update(&effect, 0.1).unwrap();
            assert!(world.events.contains(&ParticleEvent::Collision));
            assert_eq!(world.particles.len(), 1);
            assert_eq!(world.particles[0].collision_count, expected);
        }
    }

    #[test]
    fn lifetime_collision_limit_counts_across_frames_and_destroys_at_limit() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].max_collisions = 2;
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "collision".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("plane_y".to_owned(), 0.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        }];
        let mut world = CpuParticleWorld::new(effect.seed);
        world.particles.push(Particle {
            position: Vec3::Y * 0.01,
            velocity: -Vec3::Y,
            color: Vec4::ONE,
            size: 0.08,
            age: 0.0,
            life: 100.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        });
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.particles[0].collision_count, 1);
        world.particles[0].position.y = 0.01;
        world.particles[0].velocity.y = -1.0;
        world.update(&effect, 0.1).unwrap();
        assert!(world.particles.is_empty());
        assert!(world.events.contains(&ParticleEvent::Collision));
        assert!(world.events.contains(&ParticleEvent::Death));
    }

    #[test]
    fn lifetime_collision_limit_is_independent_per_emitter() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].max_collisions = 1;
        effect.emitters[0].modules = vec![ModuleAsset {
            id: "collision".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::from([("plane_y".to_owned(), 0.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        }];
        let mut other = effect.emitters[0].clone();
        other.id = "other-emitter".to_owned();
        other.max_collisions = 2;
        effect.emitters.push(other);
        let mut world = CpuParticleWorld::new(effect.seed);
        for emitter_index in 0..2 {
            world.particles.push(Particle {
                position: Vec3::Y * 0.01,
                velocity: -Vec3::Y,
                color: Vec4::ONE,
                size: 0.08,
                age: 0.0,
                life: 100.0,
                alive: true,
                emitter_index,
                collision_count: 0,
                ribbon_group: 0,
                random_seed: 0,
            });
        }
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.particles.len(), 1);
        assert_eq!(world.particles[0].emitter_index, 1);
        assert_eq!(world.particles[0].collision_count, 1);
    }

    #[test]
    fn obj_loader_triangulates_polygon_and_resolves_negative_indices() {
        let mesh =
            ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf -4 -3 -2 -1\n").unwrap();
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.triangles, vec![[0, 1, 2], [0, 2, 3]]);
    }

    #[test]
    fn obj_loader_preserves_face_texture_coordinates() {
        let mesh = ObjMesh::from_obj_str(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nf 1/1 2/2 3/3\n",
        )
        .unwrap();
        assert_eq!(
            mesh.triangle_uvs(),
            &[[
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(0.0, 1.0)
            ]]
        );
    }

    /// Real-world dense mesh: the editor preview modes must produce usable
    /// data for ironsword.obj (1.7M triangles) within reasonable bounds.
    #[test]
    fn dense_real_mesh_produces_bounded_preview_data() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("assets/mesh/ironsword.obj");
        let Ok(mesh) = ObjMesh::load_obj(&path) else {
            return; // Asset is user-provided; skip when absent.
        };
        assert!(mesh.triangles().len() > 100_000, "expected a dense mesh");
        let simplified = mesh.simplified_preview();
        assert!(
            simplified.triangles().len() <= 20_000,
            "simplified preview must stay within budget: {}",
            simplified.triangles().len()
        );
        assert!(
            simplified.triangles().len() >= 500,
            "simplified preview must stay recognizable, got {}",
            simplified.triangles().len()
        );
        let edges = mesh.feature_edges();
        // A detailed sculpt has nearly every edge as a crease; the count is
        // unbounded by design and the editor draws a strided sample of it.
        assert!(!edges.is_empty(), "dense mesh must expose feature edges");
        assert!(
            edges.len() < mesh.triangles().len(),
            "feature edges should be fewer than the triangle count: {} vs {}",
            edges.len(),
            mesh.triangles().len()
        );
    }

    #[test]
    fn feature_edges_find_boundary_and_crease_but_not_flat_interior() {
        // A flat quad (two coplanar triangles): its four outline edges are
        // boundary features, but the flat interior diagonal must not be.
        let flat = ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3\nf 1 3 4\n")
            .unwrap();
        assert_eq!(flat.feature_edges().len(), 4, "only the 4 boundary edges");
        assert!(
            !flat.feature_edges().contains(&[0, 2]),
            "coplanar interior edges are not features"
        );
        // Two perpendicular triangles sharing an edge: that shared edge is a
        // 90-degree crease; the outline edges are boundary edges.
        let crease =
            ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 0 1 0\nv 1 0 -1\nf 1 2 3\nf 2 4 3\n")
                .unwrap();
        let edges = crease.feature_edges();
        // Vertices 0(0,0,0) 1(1,0,0) 2(0,1,0) 3(1,0,-1); triangles [0,1,2]
        // and [1,3,2]. The shared interior edge (1,2) is the 90-degree
        // crease; the remaining four edges are boundary edges.
        let shared = [1, 2];
        assert!(
            edges.contains(&shared),
            "the 90-degree crease edge must be a feature edge; got {edges:?}"
        );
        assert_eq!(edges.len(), 5, "open surface: all boundary edges + crease");
    }

    #[test]
    fn simplified_preview_reduces_dense_mesh_and_stays_valid() {
        // Build a 24x24x24 grid of cubes (12 triangles each) = 165,888
        // triangles, far above the 20,000 preview target.
        let mut obj = String::new();
        let mut vertex_id = 1;
        let mut face_ids: Vec<[usize; 3]> = Vec::new();
        for x in 0..24 {
            for y in 0..24 {
                for z in 0..24 {
                    let corners = [
                        [x, y, z],
                        [x + 1, y, z],
                        [x + 1, y + 1, z],
                        [x, y + 1, z],
                        [x, y, z + 1],
                        [x + 1, y, z + 1],
                        [x + 1, y + 1, z + 1],
                        [x, y + 1, z + 1],
                    ];
                    let ids: Vec<usize> = corners
                        .iter()
                        .map(|[cx, cy, cz]| {
                            obj.push_str(&format!("v {cx} {cy} {cz}\n"));
                            let id = vertex_id;
                            vertex_id += 1;
                            id
                        })
                        .collect();
                    for tri in [
                        [0, 1, 2],
                        [0, 2, 3],
                        [4, 6, 5],
                        [4, 7, 6],
                        [0, 4, 5],
                        [0, 5, 1],
                        [2, 6, 7],
                        [2, 7, 3],
                        [0, 3, 7],
                        [0, 7, 4],
                        [1, 5, 6],
                        [1, 6, 2],
                    ] {
                        face_ids.push([ids[tri[0]], ids[tri[1]], ids[tri[2]]]);
                    }
                }
            }
        }
        for tri in &face_ids {
            obj.push_str(&format!("f {} {} {}\n", tri[0], tri[1], tri[2]));
        }
        let dense = ObjMesh::from_obj_str(&obj).unwrap();
        assert!(dense.triangles.len() > 12_000);
        let simplified = dense.simplified_preview();
        assert!(
            simplified.triangles.len() < dense.triangles.len() / 4,
            "clustering should remove the vast majority of cubes: {} -> {}",
            dense.triangles.len(),
            simplified.triangles.len()
        );
        // The simplified mesh must be self-consistent: indices in range and
        // no degenerate triangles.
        for triangle in simplified.triangles() {
            for index in triangle {
                assert!(*index < simplified.vertices.len());
            }
            assert!(triangle[0] != triangle[1] && triangle[1] != triangle[2]);
        }
        // A small mesh (under target) returns itself unchanged.
        let small = ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        assert_eq!(small.simplified_preview().triangles.len(), 1);
    }

    #[test]
    fn mesh_surface_source_spawns_particles_on_mesh() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.source = EmitterSource {
            kind: EmitterSourceKind::Mesh,
            mesh_path: Some("triangle.obj".to_owned()),
            sampling: MeshSampling::Surface,
            ..EmitterSource::default()
        };
        emitter.modules = vec![
            ModuleAsset {
                id: "spawn_burst".to_owned(),
                enabled: true,
                stage: ModuleStage::EmitterUpdate,
                parameters: BTreeMap::from([("count".to_owned(), 8.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            ModuleAsset {
                id: "initialize_particle".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleSpawn,
                parameters: BTreeMap::from([("speed".to_owned(), 0.0), ("life".to_owned(), 2.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        let mesh = ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let mut world = CpuParticleWorld::new(effect.seed);

        world
            .update_with_meshes(&effect, 0.001, &[Some(mesh)])
            .unwrap();

        assert_eq!(world.particles.len(), 8);
        for particle in &world.particles {
            assert!(particle.position.x >= 0.0);
            assert!(particle.position.y >= 0.0);
            assert!(particle.position.x + particle.position.y <= 1.0);
            assert_eq!(particle.position.z, 0.0);
        }
    }

    #[test]
    fn sphere_source_spawns_particles_on_surface() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].source = EmitterSource {
            kind: EmitterSourceKind::Sphere,
            radius: 2.0,
            ..EmitterSource::default()
        };
        effect.emitters[0].modules = vec![
            ModuleAsset {
                id: "spawn_burst".to_owned(),
                enabled: true,
                stage: ModuleStage::EmitterUpdate,
                parameters: BTreeMap::from([("count".to_owned(), 5.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            ModuleAsset {
                id: "initialize_particle".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleSpawn,
                parameters: BTreeMap::from([("speed".to_owned(), 0.0), ("life".to_owned(), 2.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.001).unwrap();

        assert_eq!(world.particles.len(), 5);
        for particle in &world.particles {
            assert!((particle.position.length() - 2.0).abs() < 0.001);
        }
    }

    #[test]
    fn box_source_spawns_particles_on_a_face() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].source = EmitterSource {
            kind: EmitterSourceKind::Box,
            box_extents: [2.0, 4.0, 6.0],
            ..EmitterSource::default()
        };
        effect.emitters[0].modules = vec![
            ModuleAsset {
                id: "spawn_burst".to_owned(),
                enabled: true,
                stage: ModuleStage::EmitterUpdate,
                parameters: BTreeMap::from([("count".to_owned(), 5.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            ModuleAsset {
                id: "initialize_particle".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleSpawn,
                parameters: BTreeMap::from([("speed".to_owned(), 0.0), ("life".to_owned(), 2.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.001).unwrap();

        assert_eq!(world.particles.len(), 5);
        for particle in &world.particles {
            let p = particle.position.abs();
            assert!(p.x <= 1.0 && p.y <= 2.0 && p.z <= 3.0);
            assert!(
                (p.x - 1.0).abs() < 0.001 || (p.y - 2.0).abs() < 0.001 || (p.z - 3.0).abs() < 0.001
            );
        }
    }

    #[test]
    fn initialize_particle_sets_direction_and_cone_spread() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules = vec![
            ModuleAsset {
                id: "spawn_burst".to_owned(),
                enabled: true,
                stage: ModuleStage::EmitterUpdate,
                parameters: BTreeMap::from([("count".to_owned(), 32.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            ModuleAsset {
                id: "initialize_particle".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleSpawn,
                parameters: BTreeMap::from([
                    ("speed".to_owned(), 2.0),
                    ("life".to_owned(), 2.0),
                    ("direction_x".to_owned(), 1.0),
                    ("direction_y".to_owned(), 0.0),
                    ("direction_z".to_owned(), 0.0),
                    ("cone_angle".to_owned(), 30.0),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.001).unwrap();

        assert_eq!(world.particles.len(), 32);
        for particle in &world.particles {
            assert!((particle.velocity.length() - 2.0).abs() < 0.001);
            assert!(particle.velocity.x >= 2.0 * 30.0_f32.to_radians().cos() - 0.001);
        }
    }

    #[test]
    fn default_emission_direction_has_visible_scatter() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: BTreeMap::from([("count".to_owned(), 64.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.0).unwrap();

        assert_eq!(world.particles.len(), 64);
        assert!(world.particles.iter().all(|particle| {
            (particle.velocity.length() - 3.0).abs() < 0.001 && particle.velocity.y >= -0.001
        }));

        assert!(world
            .particles
            .iter()
            .any(|particle| particle.velocity.y < 3.0 * 45.0_f32.to_radians().cos()));
        assert!(world
            .particles
            .iter()
            .any(|particle| particle.velocity.x < -1.0));
        assert!(world
            .particles
            .iter()
            .any(|particle| particle.velocity.x > 1.0));
        assert!(world
            .particles
            .iter()
            .any(|particle| particle.velocity.z < -1.0));
        assert!(world
            .particles
            .iter()
            .any(|particle| particle.velocity.z > 1.0));
    }

    // ---- 方案 C：emit_from_trail ----

    fn emit_point(arc: f32, x: f32) -> TrailEmitPoint {
        TrailEmitPoint {
            position: Vec3::new(x, 1.0, 0.0),
            direction: Vec3::Y,
            arc,
            age: 0.1,
            color: [1.0; 4],
        }
    }

    #[test]
    fn pick_trail_point_is_deterministic_and_respects_modes() {
        let frame = TrailSourceFrame {
            parent_emitter: "filaments_outer".to_owned(),
            points: (0..8)
                .map(|i| emit_point(i as f32 * 0.25, i as f32 * 0.1))
                .collect(),
        };
        let frames = vec![frame];
        let randoms = [0.2, 0.7, 0.5, 0.4, 0.6];
        let newest = TrailEmitSettings {
            parent_emitter: "filaments_outer".to_owned(),
            mode: TrailEmitMode::Newest,
            jitter: 0.0,
            ..TrailEmitSettings::default()
        };
        let pick = pick_trail_point(&frames, &newest, &randoms, 0, 1).unwrap();
        assert!((pick.0.x - 0.7).abs() < 1.0e-6, "Newest 取轨迹最后一点");
        assert_eq!(pick.1, Vec3::Y, "切向透传");

        let stride = TrailEmitSettings {
            mode: TrailEmitMode::ArcStride,
            arc_stride: 0.5,
            max_points_per_track: 4,
            jitter: 0.0,
            ..newest.clone()
        };
        let a = pick_trail_point(&frames, &stride, &randoms, 0, 1);
        let b = pick_trail_point(&frames, &stride, &randoms, 0, 1);
        assert_eq!(a, b, "同输入确定性");
        assert!(a.is_some());

        let random = TrailEmitSettings {
            mode: TrailEmitMode::Random,
            ..newest.clone()
        };
        let r = pick_trail_point(&frames, &random, &randoms, 0, 1).unwrap();
        assert!(r.0.x >= 0.0 && r.0.x <= 0.7, "Random 落在候选范围内");
    }

    #[test]
    fn pick_trail_point_jitter_bounded_and_missing_parent_is_none() {
        let frame = TrailSourceFrame {
            parent_emitter: "s".to_owned(),
            points: vec![emit_point(0.0, 0.0)],
        };
        let settings = TrailEmitSettings {
            parent_emitter: "s".to_owned(),
            jitter: 0.05,
            ..TrailEmitSettings::default()
        };
        for randoms in [
            [0.0, 0.0, 0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0, 1.0, 1.0],
            [0.5; 5],
        ] {
            let (position, _) =
                pick_trail_point(&[frame.clone()], &settings, &randoms, 0, 1).unwrap();
            assert!((position - emit_point(0.0, 0.0).position).length() <= 0.05 + 1.0e-6);
        }
        let missing = TrailEmitSettings {
            parent_emitter: "nonexistent".to_owned(),
            ..settings
        };
        assert!(pick_trail_point(&[frame], &missing, &[0.0; 5], 0, 1).is_none());
    }

    #[test]
    fn trail_sources_are_one_shot_and_zero_migration() {
        let effect = EffectAsset::default();
        let mut world = CpuParticleWorld::new(7);
        world.record_spawn_positions(true);
        world.update(&effect, 0.016).unwrap();
        let baseline = world.spawn_positions.clone();

        let mut world2 = CpuParticleWorld::new(7);
        world2.record_spawn_positions(true);
        world2.set_trail_sources(vec![TrailSourceFrame {
            parent_emitter: "ghost".to_owned(),
            points: vec![emit_point(0.0, 1.0)],
        }]);
        world2.update(&effect, 0.016).unwrap();
        // 没有 emitter 配置 Trail source，快照被忽略——逐位相等。
        assert_eq!(world2.spawn_positions, baseline);
        // update 后快照已消费；再来一帧也不受影响。
        world2.update(&effect, 0.016).unwrap();
        assert!(world2.trail_sources.is_empty());
    }
}
