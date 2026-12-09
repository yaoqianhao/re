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
