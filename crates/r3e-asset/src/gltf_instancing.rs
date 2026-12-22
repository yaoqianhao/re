//! EXT_mesh_gpu_instancing 解析（阶段 C3）。
//!
//! glTF 把实例 TRS 放在节点扩展引用的 accessor 里（TRANSLATION/ROTATION/SCALE）。
//! gltf 1.4 没有通用 accessor reader，这里按 bufferView 字节直接解 f32
//! （扩展规范限定这三个属性为 F32 的 VEC3/VEC4/VEC3）。

/// 从 accessor 读 f32 向量；失败返回空 Vec。
fn read_f32_vec(
    accessor: gltf::Accessor<'_>,
    components: usize,
    buffers: &[Vec<u8>],
) -> Vec<[f32; 4]> {
    let Some(view) = accessor.view() else {
        return Vec::new();
    };
    let Some(buf) = buffers.get(view.buffer().index()) else {
        return Vec::new();
    };
    let stride = view.stride().unwrap_or(components * 4);
    let base = view.offset() + accessor.offset();
    let count = accessor.count();
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        if off + components * 4 > buf.len() {
            break;
        }
        let mut v = [0.0_f32; 4];
        for c in 0..components.min(4) {
            let bytes: [u8; 4] = buf[off + c * 4..off + c * 4 + 4]
                .try_into()
                .expect("slice length checked");
            v[c] = f32::from_le_bytes(bytes);
        }
        out.push(v);
    }
    out
}

/// 从节点扩展读出实例 TRS；无扩展时返回空 Vec（单实例）。
pub(crate) fn read_instances(
    node: &gltf::Node<'_>,
    document: &gltf::Document,
    buffers: &[Vec<u8>],
) -> Vec<([f32; 3], [f32; 4], [f32; 3])> {
    let Some(ext) = node.extension_value("EXT_mesh_gpu_instancing") else {
        return Vec::new();
    };
    let Some(attrs) = ext.get("attributes") else {
        return Vec::new();
    };
    let idx = |key: &str| -> Option<usize> {
        attrs.get(key).and_then(|v| v.as_u64()).map(|v| v as usize)
    };
    let get = |i: Option<usize>| -> Option<gltf::Accessor<'_>> {
        i.and_then(|x| document.accessors().nth(x))
    };

    let ts = get(idx("TRANSLATION"))
        .map(|a| read_f32_vec(a, 3, buffers))
        .unwrap_or_default();
    let rs = get(idx("ROTATION"))
        .map(|a| read_f32_vec(a, 4, buffers))
        .unwrap_or_default();
    let ss = get(idx("SCALE"))
        .map(|a| read_f32_vec(a, 3, buffers))
        .unwrap_or_default();
    let count = ts.len().max(rs.len()).max(ss.len());
    log::info!(
        "[instancing] 节点实例数: {} (t={} r={} s={})",
        count,
        ts.len(),
        rs.len(),
        ss.len()
    );
    if count == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let t = ts.get(i).map(|v| [v[0], v[1], v[2]]).unwrap_or([0.0; 3]);
        let r = rs.get(i).copied().unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let s = ss.get(i).map(|v| [v[0], v[1], v[2]]).unwrap_or([1.0; 3]);
        out.push((t, r, s));
    }
    out
}

impl crate::asset_types::AssetEntry {
    /// `EXT_mesh_gpu_instancing` 铺开后的全部网格并集 AABB `[min, max]`（资产空间）。
    ///
    /// `MeshAsset::aabb_min/max` 只描述网格自身（节点世界变换已烘进顶点），**不含**
    /// 实例 TRS；参考渲染器画的是 `world · instanceMatrix · v`。取景若沿用网格 AABB，
    /// 实例铺开的区域会大面积跑出画幅（SimpleInstancing 的 125 个方块只有 1 个进画面，
    /// 取景距离按 1×1×1 的方块算，实际分布是 0..10）。
    ///
    /// 口径与参考一致：每个实例 `T · R · S`（`mat4.fromRotationTranslationScale`），
    /// 逐顶点变换后求并集；不带实例的网格按原样计入，保证「部分网格实例化、部分不实例化」
    /// 的资产取景不缺块。蒙皮网格在参考里禁用实例化，按单份几何计入。
    /// 资产完全不用实例化时返回 `None`（调用门口径不变）。
    ///
    /// 放在这里而不是 `asset_types.rs`：那边已触到 lint-size 的 800 行阈值，
    /// 而「实例铺开后的范围」本来就是本模块的知识。
    pub fn instanced_aabb(&self) -> Option<([f32; 3], [f32; 3])> {
        use crate::{Mat4, Quat, Vec3};

        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let mut any_instance = false;
        let mut include = |p: [f32; 3]| {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        };
        for mesh in &self.meshes {
            if mesh.is_skinned() || mesh.instance_trs.is_empty() {
                for p in &mesh.positions {
                    include(*p);
                }
                continue;
            }
            any_instance = true;
            for (t, r, s) in &mesh.instance_trs {
                let q = Quat::from_array(*r);
                let q = if q.length_squared() > 1e-12 {
                    q.normalize()
                } else {
                    Quat::IDENTITY
                };
                let m = Mat4::from_scale_rotation_translation(
                    Vec3::from_array(*s),
                    q,
                    Vec3::from_array(*t),
                );
                for p in &mesh.positions {
                    include(m.transform_point3(Vec3::from_array(*p)).to_array());
                }
            }
        }
        let ok =
            any_instance && min.iter().all(|v| v.is_finite()) && max.iter().all(|v| v.is_finite());
        ok.then_some((min, max))
    }
}
