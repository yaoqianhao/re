//! B8-a：`KHR_gaussian_splatting` 的导入。
//!
//! 这是本仓**唯一一个零样本**的扩展：153 个模型 `grep gaussian` 全为 0，官方
//! Sample-Assets 目录也没有任何 splat 资产。所以这里没有「跟 R1 基线对一遍」这条路，
//! 判据全部落在 `tests/gltf_splat_import.rs` 的自建夹具上（夹具由
//! `scripts/gen_splat_fixtures.py` 生成，期望值表与生成脚本同源）。
//!
//! ## 三条设计结论（都写进了 `docs/未完成/B8_gaussian_splatting_PLAN.md`）
//!
//! 1. **属性名带前缀，只有 `POSITION` 不带。** 规范原文里 `ROTATION` / `SCALE` /
//!    `OPACITY` / `SH_*` 都写成 `KHR_gaussian_splatting:XXX`，`POSITION` 是裸的标准
//!    语义。这带来一个**白拿的好处**：不支持本扩展的实现会把 splat primitive 当普通
//!    点云画出来（规范要求的回退形态），而本仓的 `PointList` 管线正好就是这个行为 ——
//!    所以 B8-a 的「回退渲染」不需要写任何渲染代码。
//! 2. **必须从原始 JSON 读属性下标。** `gltf` 1.4 的 `Semantic` 枚举里没有这些名字，
//!    `Semantic::checked` 对它们返回 `Checked::Invalid`，而 `Primitive::get()` 只按
//!    `Checked::Valid` 查表（拿不到），`Primitive::attributes()` 会在
//!    `key.as_ref().unwrap()` 上**直接 panic**（本仓全仓没有调用点，这条只是不能新增）。
//!    所以属性下标一律从 `gltf_ext_json` 那份 `Value` 里按字符串取。
//! 3. **校验在导入期做完。** 违规不是「静默忽略」而是拒绝并说明字段 —— 静默忽略比
//!    报错难查得多（B6 / B7 都吃过这个亏）。
//!
//! ## 本批明确没做
//!
//! 只做「读对、位姿对、违规拒绝」，splat 仍是 `PointList` 回退形态。屏幕空间椭圆、
//! 排序、前向合成是 B8-b；SH 求值是 B8-c。`SplatCloud` 里已经带齐了 `sh` 与
//! `color_space`，但这一批没有消费者。

use r3e_core::{Mat4, Quat, Vec3};
use serde_json::Value;

use crate::gltf_axes::{mirror_matrix, mirror_rotation};
use crate::{SplatCloud, SplatColorSpace, SPLAT_SH_TOTAL};

/// 扩展名。属性前缀就是 `"{EXTENSION}:"`。
pub(crate) const EXTENSION: &str = "KHR_gaussian_splatting";

const ATTR_POSITION: &str = "POSITION";
const ATTR_ROTATION: &str = "KHR_gaussian_splatting:ROTATION";
const ATTR_SCALE: &str = "KHR_gaussian_splatting:SCALE";
const ATTR_OPACITY: &str = "KHR_gaussian_splatting:OPACITY";

/// SH 每阶的系数个数：0 阶 1 个、1 阶 3 个、2 阶 5 个、3 阶 7 个。
pub(crate) const SH_COEFS: [usize; 4] = [1, 3, 5, 7];
/// SH 全展开的系数总数（0..=3 阶）。
pub(crate) const SH_TOTAL: usize = SPLAT_SH_TOTAL;

/// 导入期拒绝原因。每一条都对应规范里的一条 MUST 或取值范围约束。
///
/// `Display` 里**必须点明违规字段与违规值** —— 判据要求「错误信息点明违规字段」，
/// 只说「不合法」等于让人回去猜。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SplatReject {
    /// 规范：`mode` MUST be `POINTS` (0)。
    Mode(i64),
    /// 只实现 `"ellipse"` 一种核。
    Kernel(String),
    /// 规范：非透视投影「渲染未定义」。
    Projection(String),
    /// 规范：只定义 `cameraDistance` 一种排序方法。
    Sorting(String),
    /// `colorSpace` 是必需字段，且只认两个值。
    ColorSpace(String),
    /// 必需属性缺失。
    MissingAttribute(String),
    /// SH 阶数「部分定义」（规范 MUST NOT）。
    ShDegreePartial { present: Vec<u8> },
    /// 各属性条数不一致（长度对不上说明数据坏了）。
    LengthMismatch {
        attribute: String,
        got: usize,
        want: usize,
    },
    /// 缩放不能为负（负缩放对应的协方差不是正定矩阵）。
    NegativeScale { index: usize },
    /// opacity 出界（规范 "Out-of-range values are invalid"）。
    OpacityRange { index: usize, value: f32 },
    /// 旋转不是单位四元数。规范说「无需重归一化」，但模长差太多说明数据坏了。
    RotationNotUnit { index: usize, len: f32 },
}

impl std::fmt::Display for SplatReject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mode(mode) => write!(
                f,
                "`mode` 必须是 POINTS(0)，实际 {mode}（KHR_gaussian_splatting 的 MUST）"
            ),
            Self::Kernel(kernel) => write!(
                f,
                "`kernel` 只支持 \"ellipse\"，实际 \"{kernel}\"（本扩展只定义了这一种核）"
            ),
            Self::Projection(projection) => write!(
                f,
                "`projection` 只支持 \"perspective\"，实际 \"{projection}\"（非透视渲染未定义）"
            ),
            Self::Sorting(sorting) => write!(
                f,
                "`sortingMethod` 只支持 \"cameraDistance\"，实际 \"{sorting}\""
            ),
            Self::ColorSpace(value) => write!(
                f,
                "`colorSpace` 只接受 \"srgb_rec709_display\" / \"lin_rec709_display\"，实际 \"{value}\""
            ),
            Self::MissingAttribute(name) => write!(f, "缺少必需属性 `{name}`"),
            Self::ShDegreePartial { present } => write!(
                f,
                "球谐阶数被部分定义（出现了 {present:?} 阶）：规范要求有高阶就必须有全部低阶"
            ),
            Self::LengthMismatch {
                attribute,
                got,
                want,
            } => write!(
                f,
                "属性 `{attribute}` 的条数 {got} 与 POSITION 的 {want} 不一致"
            ),
            Self::NegativeScale { index } => {
                write!(f, "第 {index} 个 splat 的 SCALE 含负值（协方差不正定）")
            }
            Self::OpacityRange { index, value } => {
                write!(f, "第 {index} 个 splat 的 OPACITY={value} 超出 [0,1]")
            }
            Self::RotationNotUnit { index, len } => write!(
                f,
                "第 {index} 个 splat 的 ROTATION 模长 {len:.4}，偏离单位四元数超过 1e-3"
            ),
        }
    }
}

/// 一个 splat primitive 的全部属性（已反量化；位置与旋转仍在 glTF 局部空间）。
#[derive(Debug, Clone, Default)]
pub(crate) struct SplatPrimitive {
    /// splat 条数。
    pub count: usize,
    /// 局部坐标（glTF 空间，未过 world、未镜像）。
    pub positions: Vec<[f32; 3]>,
    /// 局部旋转（四元数 xyzw）。
    pub rotations: Vec<[f32; 4]>,
    /// 局部缩放（线性，非负）。
    pub scales: Vec<[f32; 3]>,
    /// 不透明度，0..1。
    pub opacities: Vec<f32>,
    /// SH 阶数（0..=3）。0 表示只有 `SH_DEGREE_0_COEF_0`。
    pub sh_degree: u8,
    pub color_space: SplatColorSpace,
    /// 球谐系数，每 splat 固定 [`SH_TOTAL`] 槽（按 0→3 阶、阶内按 coef 顺序），
    /// 未定义的槽位为 0。固定槽位是为了渲染侧能用 `degree` 直接算下标，
    /// 不必再维护「每阶偏移表」。
    pub sh: Vec<[[f32; 3]; SH_TOTAL]>,
}

/// 扫描一个网格的所有 primitive，把带 `KHR_gaussian_splatting` 的那些收成 splat 团。
///
/// **只收集、不渲染**：B8-a 的渲染落点是 `PointList` 回退（规范要求的降级形态，
/// `POSITION` 是标准语义所以 `import_mesh` 本来就会把它画成点云）。
///
/// 违规的 primitive **丢掉并告警，不让整份资产失败** —— 与 `decode_primitive`
/// 对坏 primitive 的粒度一致（一个坏分段不该连带毁掉整份资产）。
pub(crate) fn collect(
    json: Option<&Value>,
    document: &gltf::Document,
    mesh_index: usize,
    mesh: &gltf::Mesh<'_>,
    world: Mat4,
    node_path: &str,
    buffers: &[Vec<u8>],
) -> Vec<SplatCloud> {
    let Some(json) = json else {
        return Vec::new();
    };
    let name = mesh.name().unwrap_or("<unnamed>");
    let mut clouds = Vec::new();
    for (prim_index, primitive) in mesh.primitives().enumerate() {
        if !is_splat(&primitive) {
            continue;
        }
        match read(json, mesh_index, prim_index, document, buffers) {
            Ok(primitive) => {
                let cloud = assemble(&primitive, world, name, node_path, mesh_index);
                log::info!(
                    "glTF: 网格 `{name}` 第 {prim_index} 个 primitive 是 3D 高斯点云 —— \
                     {} 个 splat / SH {}/3 阶 / {}",
                    cloud.count,
                    cloud.sh_degree,
                    cloud.color_space.as_str()
                );
                clouds.push(cloud);
            }
            Err(reject) => {
                log::warn!(
                    "glTF: 网格 `{name}` 第 {prim_index} 个 primitive 的 splat 被拒绝：{reject}"
                );
            }
        }
    }
    clouds
}

/// 这个 primitive 是否声明了 `KHR_gaussian_splatting`。
///
/// 只看扩展对象在不在，不看它是否合法 —— 合法性由 [`read`] 判，且**必须**判：
/// 声明了但违规的 primitive 应该被拒绝，不能被当成普通点云悄悄画出来。
pub(crate) fn is_splat(primitive: &gltf::mesh::Primitive<'_>) -> bool {
    primitive
        .extensions()
        .is_some_and(|ext| ext.contains_key(EXTENSION))
}

/// 从原始 JSON 的 `meshes[m].primitives[p]` 取这个 primitive 的扩展对象。
fn extension_object(json: &Value, mesh: usize, prim: usize) -> Option<&Value> {
    json.get("meshes")?
        .get(mesh)?
        .get("primitives")?
        .get(prim)?
        .get("extensions")?
        .get(EXTENSION)
}

/// 同上位置、取某个属性名对应的 accessor 下标。
fn attribute_index(json: &Value, mesh: usize, prim: usize, name: &str) -> Option<usize> {
    let index = json
        .get("meshes")?
        .get(mesh)?
        .get("primitives")?
        .get(prim)?
        .get("attributes")?
        .get(name)?
        .as_u64()?;
    Some(index as usize)
}

/// 读一个 primitive 的 splat 属性并校验。
///
/// `POSITION` 是**裸的标准语义**（不带前缀），这里自己读一遍拿到局部坐标 ——
/// 不复用 `import_mesh` 里那份世界化的顶点，因为 splat 的 `count` 必须与
/// POSITION 的 accessor `count` 严格对齐（那边可能已经补过点 / 排过序）。
///
/// 成功返回 [`SplatPrimitive`]；任何一条 MUST 被违反都返回 [`SplatReject`]，
/// 由调用方决定记日志还是让整份资产失败（当前口径是「这一段的 splat 丢掉，
/// 资产其余部分照常导入」，与 `decode_primitive` 对坏 primitive 的粒度一致）。
pub(crate) fn read(
    json: &Value,
    mesh: usize,
    prim: usize,
    document: &gltf::Document,
    buffers: &[Vec<u8>],
) -> Result<SplatPrimitive, SplatReject> {
    let ext = extension_object(json, mesh, prim)
        .ok_or_else(|| SplatReject::MissingAttribute(EXTENSION.to_string()))?;

    // ---- POSITION：标准语义、无前缀。它的 count 就是所有 splat 属性的应有条数 ----
    let position_index = attribute_index(json, mesh, prim, ATTR_POSITION)
        .ok_or_else(|| SplatReject::MissingAttribute(ATTR_POSITION.to_string()))?;
    let positions_raw = read_accessor(document, buffers, position_index);
    if positions_raw.is_empty() {
        return Err(SplatReject::MissingAttribute(ATTR_POSITION.to_string()));
    }
    let positions_len = positions_raw.len();
    let positions: Vec<[f32; 3]> = positions_raw.iter().map(|v| [v[0], v[1], v[2]]).collect();

    // ---- 扩展对象：4 个字段，两个必需、两个有默认值 ----
    let kernel = ext.get("kernel").and_then(Value::as_str).unwrap_or("");
    if kernel != "ellipse" {
        return Err(SplatReject::Kernel(kernel.to_string()));
    }
    match ext.get("projection").and_then(Value::as_str) {
        None | Some("perspective") => {}
        Some(other) => return Err(SplatReject::Projection(other.to_string())),
    }
    match ext.get("sortingMethod").and_then(Value::as_str) {
        None | Some("cameraDistance") => {}
        Some(other) => return Err(SplatReject::Sorting(other.to_string())),
    }
    let color_space = match ext.get("colorSpace").and_then(Value::as_str) {
        Some("srgb_rec709_display") => SplatColorSpace::SrgbRec709Display,
        Some("lin_rec709_display") => SplatColorSpace::LinRec709Display,
        Some(other) => return Err(SplatReject::ColorSpace(other.to_string())),
        None => return Err(SplatReject::ColorSpace(String::from("<missing>"))),
    };

    // ---- mode：规范 MUST 是 POINTS(0)；缺省值本身就是 0 ----
    let mode = json
        .get("meshes")
        .and_then(|m| m.get(mesh))
        .and_then(|m| m.get("primitives"))
        .and_then(|p| p.get(prim))
        .and_then(|p| p.get("mode"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if mode != 0 {
        return Err(SplatReject::Mode(mode));
    }

    // ---- SH 阶数：先看「有哪几阶」，再逐个 coef 查齐全 ----
    let mut present: Vec<u8> = Vec::new();
    for degree in 0..=3u8 {
        let any = (0..SH_COEFS[degree as usize])
            .any(|coef| attribute_index(json, mesh, prim, &sh_name(degree, coef)).is_some());
        if any {
            present.push(degree);
        }
    }
    // 「部分定义」有两种形态：① 跳阶（有 2 没有 1）；② 阶内缺 coef（有 1 阶但没有
    // COEF_1）。规范原文 "Spherical harmonic degrees MUST NOT be partially defined"
    // 覆盖两者，所以两种情况都归到同一个拒绝项。
    let highest = *present.last().unwrap_or(&0);
    let contiguous: Vec<u8> = (0..=highest).collect();
    if highest > 0 && present != contiguous {
        return Err(SplatReject::ShDegreePartial { present });
    }
    for degree in 0..=highest {
        for coef in 0..SH_COEFS[degree as usize] {
            if attribute_index(json, mesh, prim, &sh_name(degree, coef)).is_none() {
                return Err(SplatReject::ShDegreePartial { present });
            }
        }
    }
    // 0 阶是必需项：`present` 里连 0 都没有，说明一个 SH 属性也没写。
    if !present.contains(&0) {
        return Err(SplatReject::MissingAttribute(
            "KHR_gaussian_splatting:SH_DEGREE_0_COEF_0".to_string(),
        ));
    }

    // ---- 逐属性解码 + 校验 ----
    let read_vec = |name: &str, want: usize, dims: usize| -> Result<Vec<Vec<f32>>, SplatReject> {
        let index = attribute_index(json, mesh, prim, name)
            .ok_or_else(|| SplatReject::MissingAttribute(name.to_string()))?;
        let values = read_accessor(document, buffers, index);
        if values.len() != want {
            return Err(SplatReject::LengthMismatch {
                attribute: name.to_string(),
                got: values.len(),
                want,
            });
        }
        Ok(values.into_iter().map(|v| v[..dims].to_vec()).collect())
    };

    let rotations = read_vec(ATTR_ROTATION, positions_len, 4)?;
    let scales = read_vec(ATTR_SCALE, positions_len, 3)?;
    let opacities = read_vec(ATTR_OPACITY, positions_len, 1)?;

    for (index, s) in scales.iter().enumerate() {
        if s.iter().any(|v| *v < 0.0) {
            return Err(SplatReject::NegativeScale { index });
        }
    }
    for (index, o) in opacities.iter().enumerate() {
        let value = o[0];
        if !(0.0..=1.0).contains(&value) {
            return Err(SplatReject::OpacityRange { index, value });
        }
    }
    for (index, q) in rotations.iter().enumerate() {
        let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
        if (len - 1.0).abs() > 1e-3 {
            return Err(SplatReject::RotationNotUnit { index, len });
        }
    }

    // ---- SH 系数（扁平读取，每 splat 固定 16 槽）----
    let mut sh = vec![[[0.0f32; 3]; SH_TOTAL]; positions_len];
    let mut slot = 0usize;
    for degree in 0..=highest {
        for coef in 0..SH_COEFS[degree as usize] {
            let values = read_vec(&sh_name(degree, coef), positions_len, 3)?;
            for (i, v) in values.iter().enumerate() {
                sh[i][slot] = [v[0], v[1], v[2]];
            }
            slot += 1;
        }
    }

    Ok(SplatPrimitive {
        count: positions_len,
        positions,
        rotations: rotations.iter().map(|q| [q[0], q[1], q[2], q[3]]).collect(),
        scales: scales.iter().map(|s| [s[0], s[1], s[2]]).collect(),
        opacities: opacities.iter().map(|o| o[0]).collect(),
        sh_degree: highest,
        color_space,
        sh,
    })
}

/// `KHR_gaussian_splatting:SH_DEGREE_{degree}_COEF_{coef}`。
fn sh_name(degree: u8, coef: usize) -> String {
    format!("{EXTENSION}:SH_DEGREE_{degree}_COEF_{coef}")
}

/// 按 accessor 下标读原始分量（复用 `gltf_quantization` 的量化感知解码）。
///
/// 这里**不**走 `gltf` 的 reader：一是这些语义在 crate 里根本没有对应枚举值，
/// 二是 `POSITION` 之外的分量类型可以是 snorm8/16 与 unorm8/16，reader 按 f32
/// 的元素宽度迭代会直接 `assert_eq!` 崩进程。
fn read_accessor(document: &gltf::Document, buffers: &[Vec<u8>], index: usize) -> Vec<[f32; 4]> {
    match document.accessors().nth(index) {
        Some(accessor) => crate::gltf_quantization::read_components(&accessor, buffers),
        None => Vec::new(),
    }
}

/// 把 splat primitive 摊平成一条 [`SplatCloud`]，位姿换到引擎世界空间。
///
/// 与 `import_mesh` 里顶点的口径**完全一致**：顶点走的是 `bake_transform(world)` 再
/// `to_engine_axes`，所以这里同样是 `mirror * world`。
///
/// 非等比的世界缩放下，椭球严格来说要做 `Σ' = L·S·Sᵀ·Lᵀ`（`L` 是 world 的线性部分），
/// 主轴会随之倾斜。这一批只有夹具（world 恒等），先按「逐轴缩放取绝对值乘上去」
/// 处理并在非等比时告警；B8-b 做投影矩阵时会一并换成正确的协方差传播。
pub(crate) fn assemble(
    primitive: &SplatPrimitive,
    world: Mat4,
    name: &str,
    node_path: &str,
    mesh_index: usize,
) -> SplatCloud {
    let placed_matrix = mirror_matrix() * world;
    let (world_scale, world_rotation, _) = world.to_scale_rotation_translation();
    if (world_scale.x - world_scale.y).abs() > 1e-6 || (world_scale.y - world_scale.z).abs() > 1e-6
    {
        log::warn!("glTF: splat `{name}` 挂在非等比缩放的节点下，椭球主轴倾斜尚未处理（B8-b 补）");
    }
    let absolute_scale = world_scale.abs();

    let mut cloud = SplatCloud {
        name: name.to_string(),
        node_path: node_path.to_string(),
        // 资产内 mesh 下标：渲染侧按「资产 + mesh」取 splat，同一资产的其他
        // mesh 不该跟着画一遍。
        mesh: mesh_index as u32,
        count: primitive.count,
        positions: Vec::with_capacity(primitive.count),
        rotations: Vec::with_capacity(primitive.count),
        scales: Vec::with_capacity(primitive.count),
        opacities: primitive.opacities.clone(),
        sh: primitive.sh.clone(),
        sh_degree: primitive.sh_degree,
        // SH 是 glTF 轴上的量（不经 Z 镜像）：规范要求按节点全局旋转转系数，
        // 我们用「把求值方向转进局部系」等价实现，所以这里存**未镜像**的旋转。
        sh_rotation: world_rotation.to_array(),
        color_space: primitive.color_space,
    };
    for (index, position) in primitive.positions.iter().enumerate() {
        cloud.positions.push(
            placed_matrix
                .transform_point3(Vec3::from(*position))
                .to_array(),
        );
        let local = Quat::from_xyzw(
            primitive.rotations[index][0],
            primitive.rotations[index][1],
            primitive.rotations[index][2],
            primitive.rotations[index][3],
        );
        // 世界旋转 ∘ 局部旋转，再过 Z 镜像（`(x,y,z,w) → (-x,-y,z,w)`，与节点同一口径）。
        let combined = Quat::from_array(mirror_rotation((world_rotation * local).to_array()));
        cloud.rotations.push(combined.to_array());
        cloud
            .scales
            .push((Vec3::from(primitive.scales[index]) * absolute_scale).to_array());
    }
    cloud
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sh_names_match_the_spec_spelling() {
        assert_eq!(sh_name(0, 0), "KHR_gaussian_splatting:SH_DEGREE_0_COEF_0");
        assert_eq!(sh_name(2, 4), "KHR_gaussian_splatting:SH_DEGREE_2_COEF_4");
    }

    #[test]
    fn coef_counts_total_sixteen() {
        assert_eq!(SH_COEFS.iter().sum::<usize>(), SH_TOTAL);
    }

    #[test]
    fn identity_world_mirrors_z_and_keeps_unit_rotation() {
        // glTF 的 +Z 与引擎相反：`(1,2,3)` 过恒等 world 之后必须是 `(1,2,-3)`。
        let primitive = SplatPrimitive {
            count: 1,
            positions: vec![[1.0, 2.0, 3.0]],
            rotations: vec![[0.0, 0.0, 0.0, 1.0]],
            scales: vec![[1.0, 2.0, 3.0]],
            opacities: vec![0.5],
            sh_degree: 0,
            sh: vec![[[0.0; 3]; SH_TOTAL]],
            ..Default::default()
        };
        let cloud = assemble(&primitive, Mat4::IDENTITY, "t", "t", 0);
        assert_eq!(cloud.positions[0], [1.0, 2.0, -3.0]);
        assert_eq!(cloud.scales[0], [1.0, 2.0, 3.0]);
        // 单位四元数在镜像下不变（只有 x/y 取反，而它们本来就是 0）
        assert!((cloud.rotations[0][3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn rejection_messages_name_the_field() {
        let cases = [
            (SplatReject::Kernel("gaussian".into()), "kernel"),
            (SplatReject::Projection("orthographic".into()), "projection"),
            (SplatReject::ColorSpace("rec709".into()), "colorSpace"),
            (SplatReject::Mode(4), "mode"),
        ];
        for (reject, field) in cases {
            let text = reject.to_string();
            assert!(text.contains(field), "`{text}` 没点明字段 `{field}`");
        }
    }

    /// 夹具的加载工具。夹具是 `scripts/gen_splat_fixtures.py` 生成的内嵌 base64
    /// glTF，所以这里要自己把 buffer 解出来（与 `import_gltf` 同一套 data URI 解码）。
    fn load(name: &str) -> (gltf::Document, Vec<Vec<u8>>, Value) {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/splat")
            .join(name);
        let gltf = match gltf::Gltf::open(&path) {
            Ok(g) => g,
            Err(err) => {
                crate::gltf_strict_repair::load_after_strict_failure(&path, &err.to_string())
                    .unwrap_or_else(|e| panic!("夹具 {name} 解析失败: {e}"))
            }
        };
        let mut buffers = Vec::new();
        for buffer in gltf.buffers() {
            let bytes = match buffer.source() {
                gltf::buffer::Source::Bin => gltf.blob.clone().unwrap_or_default(),
                gltf::buffer::Source::Uri(uri) if uri.starts_with("data:") => {
                    crate::gltf_data_uri::decode_buffer_uri(uri)
                }
                gltf::buffer::Source::Uri(_) => Vec::new(),
            };
            buffers.push(bytes);
        }
        let json = crate::gltf_ext_json::load(&path).expect("夹具 JSON 解析失败");
        (gltf.document, buffers, json)
    }

    fn reject_of(name: &str) -> SplatReject {
        let (document, buffers, json) = load(name);
        read(&json, 0, 0, &document, &buffers).expect_err("这个夹具必须被拒绝")
    }

    /// 8 条 MUST / 范围约束各一个夹具，逐个断言**具体的**拒绝变体。
    ///
    /// 为什么不只断言「返回 Err」：静默降级成「拒绝原因错位」时（比如说好的
    /// `ShDegreePartial` 变成 `LengthMismatch`），「有没有报错」看不出差别。
    #[test]
    fn each_violation_maps_to_its_own_reject() {
        assert_eq!(
            reject_of("reject_kernel.gltf"),
            SplatReject::Kernel("gaussian".into())
        );
        assert_eq!(
            reject_of("reject_projection.gltf"),
            SplatReject::Projection("orthographic".into())
        );
        assert_eq!(
            reject_of("reject_sorting.gltf"),
            SplatReject::Sorting("depthBuffer".into())
        );
        assert_eq!(
            reject_of("reject_sh_partial.gltf"),
            SplatReject::ShDegreePartial {
                present: vec![0, 2]
            }
        );
        assert_eq!(reject_of("reject_mode.gltf"), SplatReject::Mode(4));
        assert_eq!(
            reject_of("reject_negative_scale.gltf"),
            SplatReject::NegativeScale { index: 0 }
        );
        assert_eq!(
            reject_of("reject_opacity_range.gltf"),
            SplatReject::OpacityRange {
                index: 0,
                value: 1.5
            }
        );
        match reject_of("reject_rotation_non_unit.gltf") {
            SplatReject::RotationNotUnit { index, len } => {
                assert_eq!(index, 0);
                assert!((len - 0.5).abs() < 1e-4, "模长应为 0.5，实际 {len}");
            }
            other => panic!("应为 RotationNotUnit，实际 {other:?}"),
        }
    }

    /// 五个合法夹具必须全部读成功，且条数 / SH 阶数 / 颜色空间与脚本一致。
    #[test]
    fn valid_fixtures_import() {
        for (name, degree, space) in [
            ("splat_single.gltf", 0u8, SplatColorSpace::SrgbRec709Display),
            ("splat_pair.gltf", 0, SplatColorSpace::SrgbRec709Display),
            ("splat_aniso.gltf", 0, SplatColorSpace::SrgbRec709Display),
            (
                "splat_quantized.gltf",
                0,
                SplatColorSpace::SrgbRec709Display,
            ),
            ("splat_sh.gltf", 2, SplatColorSpace::SrgbRec709Display),
            ("splat_lin.gltf", 0, SplatColorSpace::LinRec709Display),
        ] {
            let (document, buffers, json) = load(name);
            let primitive = read(&json, 0, 0, &document, &buffers)
                .unwrap_or_else(|e| panic!("{name} 应能读入，实际被拒绝：{e}"));
            assert_eq!(primitive.sh_degree, degree, "{name} 的 SH 阶数");
            assert_eq!(primitive.color_space, space, "{name} 的颜色空间");
            assert_eq!(
                primitive.positions.len(),
                primitive.count,
                "{name} 的位置条数"
            );
            assert_eq!(
                primitive.rotations.len(),
                primitive.count,
                "{name} 的旋转条数"
            );
            assert_eq!(primitive.scales.len(), primitive.count, "{name} 的缩放条数");
            assert_eq!(
                primitive.opacities.len(),
                primitive.count,
                "{name} 的透明度条数"
            );
            assert_eq!(primitive.sh.len(), primitive.count, "{name} 的 SH 条数");
        }
    }
}
