//! 脸码：把一份捏脸配方压成**可复制、可校验、跨性别通用**的短字符串。
//!
//! 为什么需要它：配方 JSON 太长（39 项参数 + 幅度倍率），玩家之间传递角色外观时贴不动。
//! 脸码把它压成一行文本，并自带三重身份信息：
//!
//! | 字段 | 作用 | 不匹配时 |
//! | --- | --- | --- |
//! | 版本号 | 编码格式演进 | 拒绝（旧客户端不会误读新码） |
//! | 参数表指纹 | 参数 id 顺序 / 区间 / 默认值任何改动 | 拒绝（区间变了，量化值含义就变了） |
//! | 拓扑指纹 | 网格拓扑（顶点数、UV、morph 顺序��� | 拒绝（不同模型的脸码互用会毁容） |
//!
//! 需求决策第 4 条要求"脸码拒绝不兼容版本"，对应这里的版本号 + 参数表指纹双闸：
//! 只认版本号不够——同一版本下参数表也可能被改过，那时旧码解出来的数值是错的。
//!
//! **跨性别为什么天然可用**：男女资产同拓扑（需求第七节），而拓扑指纹刻意不含 `gender`
//! （见 `nh_io::topology::Topology::fingerprint`），因此同一份脸码在男/女模型上都能落地，
//! 只是骨架尺寸不同。
//!
//! 编码结构（全部小端）：
//!
//! ```text
//! NHF1 . <参数表:8hex> . <拓扑:8hex|00000000> . <base32 载荷> . <fnv32:8hex>
//! 载荷 = u8 版本 | u16 幅度量化 | u8 项数 | 项数 × (u16 参数下标, u16 值量化)
//! ```
//!
//! 值量化到 u16：`q = round((v - min) / (max - min) * 65535)`，量化误差 ≤ 区间 /65535
//! （最小区间 0.3 → 4.6e-6），远低于视觉可辨阈值。

use std::fmt;

use crate::face_shape::{
    sanitize_amplitude, FaceShapeCatalog, FaceShapeRecipe, AMPLITUDE_MAX, AMPLITUDE_MIN,
};

/// 当前编码格式版本。格式一旦变动必须递增，旧码据此被明确拒绝而非静默误解。
pub const FACE_CODE_VERSION: u8 = 1;

/// 码前缀（版本 1）。`NHF` = NeoHuman Face。
pub const FACE_CODE_PREFIX: &str = "NHF1";

/// 版本 2：在 /1 的 34 项参数之外再带「形态键库」稀疏取值（P4 M2）。
///
/// 库键不属于 `FaceShapeCatalog`（它在 nh-face 里），所以 v2 不把库表烧进
/// `nh-customize`：调用方给一份稳定的 id 表（顺序即下标），编解码两端用
/// [`library_table_id`] 指纹互校，表一旦增删/换序就拒绝，而不是把权重贴到别的键上。
pub const FACE_CODE_VERSION_V2: u8 = 2;
pub const FACE_CODE_PREFIX_V2: &str = "NHF2";

/// 库 id 表指纹：顺序敏感（下标即编码），与参数表指纹同一套 FNV。
pub fn library_table_id(extra_ids: &[&str]) -> u32 {
    fnv1a32(extra_ids.join("\n").as_bytes(), 0x811C_9DC5)
}

/// 载荷里参数的量化满刻度。
const Q_MAX: f32 = 65535.0;

/// base32 Crockford：去掉了容易看错的 I / L / O / U。
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// 脸码解析后的元信息：调用方据此判断"这份码是不是给我现在这套模型用的"。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaceCodeMeta {
    pub version: u8,
    /// 参数表指纹（id 顺序 + 区间 + 默认值）。
    pub param_table: u32,
    /// 拓扑指纹；编码时未指定则为 `None`（码里写 0）。
    pub topology: Option<u32>,
    /// v2：库 id 表指纹；v1 码为 `None`。
    pub library_table: Option<u32>,
    /// v2：码里带了几条库键；v1 码为 0。
    pub library_params: usize,
}

/// 脸码错误。每一条都对应一个明确的"拒绝理由"，不出现笼统的解析失败。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FaceCodeError {
    /// 前缀 / 分段 / 字符集不对。
    Malformed(String),
    /// 版本不兼容（需求决策第 4 条）。
    Version { found: u8, expected: u8 },
    /// 参数表指纹不匹配：参数被增删、区间或默认值被改过。
    ParamTable { found: u32, expected: u32 },
    /// 拓扑指纹不匹配：不是同一套网格。
    Topology { found: u32, expected: u32 },
    /// 校验和不对：码被截断或改动过。
    Checksum { found: u32, expected: u32 },
    /// 参数下标越界（只可能来自伪造的码）。
    BadIndex(usize),
    /// v2：码里的库 id 表与本机库不一致（库增删/换序）。
    LibraryTable { found: u32, expected: u32 },
    /// 参数区间退化（min == max），无法量化。
    DegenerateRange(String),
}

impl fmt::Display for FaceCodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(d) => write!(f, "脸码格式非法：{d}"),
            Self::Version { found, expected } => write!(
                f,
                "脸码版本 {found} 与当前客户端 {expected} 不兼容，拒绝导入"
            ),
            Self::ParamTable { found, expected } => write!(
                f,
                "脸码参数表指纹 {found:08X} 与当前参数表 {expected:08X} 不一致（参数被增删或区间被改），拒绝导入"
            ),
            Self::Topology { found, expected } => write!(
                f,
                "脸码拓扑指纹 {found:08X} 与当前模型 {expected:08X} 不一致（不是同一套网格），拒绝导入"
            ),
            Self::Checksum { found, expected } => write!(
                f,
                "脸码校验和 {found:08X} 与内容 {expected:08X} 不符，码被截断或改动过"
            ),
            Self::BadIndex(i) => write!(f, "脸码引用了不存在的参数下标 {i}"),
            Self::LibraryTable { found, expected } => write!(
                f,
                "脸码库表指纹 {found:08X} 与本机 {expected:08X} 不一致（形态键库增删或换序），拒绝导入"
            ),
            Self::DegenerateRange(id) => write!(f, "参数 `{id}` 区间退化（min == max），无法编码"),
        }
    }
}

impl std::error::Error for FaceCodeError {}

/// fnv-1a 32 位（够用且零依赖；不是密码学哈希，只做一致性校验）。
fn fnv1a32(bytes: &[u8], seed: u32) -> u32 {
    let mut h = seed;
    for &b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// 参数表指纹：id 顺序 + 区间 + 默认值，任一变动都会换指纹。
///
/// 为什么把区间也纳入：量化是按区间归一化的，区间一动同一个 u16 就代表不同的值，
/// 必须让旧码失效而不是静默偏移。
pub fn param_table_id(catalog: &FaceShapeCatalog) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for p in catalog.params() {
        h = fnv1a32(p.id.as_bytes(), h);
        h = fnv1a32(&p.min.to_bits().to_le_bytes(), h);
        h = fnv1a32(&p.max.to_bits().to_le_bytes(), h);
        h = fnv1a32(&p.default.to_bits().to_le_bytes(), h);
    }
    h
}

/// 拓扑指纹（`nh-topology/1` 导出的 hex 字符串）→ 脸码里用的 32 位拓扑 ID。
///
/// 为什么要在字符串上再折一次而不是取指纹的低 32 位：低 32 位等于把「指纹的内部布局」
/// 变成协议的一部分，哪天指纹算法换一版（比如加一个字段），取位规则跟着失效。对字符串
/// 做 FNV 只依赖「字符串变了，ID 就变」这一条，与指纹怎么算无关。
///
/// 规范化口径：去空白、转小写、只保留 ASCII 十六进制字符，因此 `"CF7F...F2"`、
/// `"cf7f...f2"` 与 `"cf7f f8c5-5437-4ff2"` 折出同一个 ID——粘贴时带空格或连字符不会毁码。
pub fn topology_id_from_fingerprint(fingerprint: &str) -> u32 {
    let norm: String = fingerprint
        .trim()
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    fnv1a32(norm.as_bytes(), 0x811C_9DC5)
}

fn quantize(v: f32, min: f32, max: f32) -> u16 {
    let t = ((v - min) / (max - min)).clamp(0.0, 1.0);
    (t * Q_MAX).round() as u16
}

fn dequantize(q: u16, min: f32, max: f32) -> f32 {
    min + (q as f32 / Q_MAX) * (max - min)
}

fn base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 8 / 5 + 2);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buf >> bits) & 0x1f) as usize] as char);
        }
        buf &= (1u32 << bits) - 1;
    }
    if bits > 0 {
        out.push(ALPHABET[((buf << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

fn crockford_value(ch: char) -> Option<u32> {
    match ch.to_ascii_uppercase() {
        // Crockford 的容错映射：手抄时最常见的三处混淆。
        'O' => Some(0),
        'I' | 'L' => Some(1),
        c => ALPHABET
            .iter()
            .position(|&a| a as char == c)
            .map(|p| p as u32),
    }
}

fn base32_decode(s: &str) -> Result<Vec<u8>, FaceCodeError> {
    let mut out = Vec::with_capacity(s.len() * 5 / 8);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for ch in s.chars() {
        let v = crockford_value(ch)
            .ok_or_else(|| FaceCodeError::Malformed(format!("非法字符 `{ch}`")))?;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
        buf &= (1u32 << bits) - 1;
    }
    // 剩余位必须是零填充，否则说明码被截断。
    if bits > 0 && buf != 0 {
        return Err(FaceCodeError::Malformed(
            "尾部填充位非零，码可能被截断".into(),
        ));
    }
    Ok(out)
}

/// 每 6 个字符插一个分隔符，方便肉眼看、手抄、断行。
fn group(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 6 + 1);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && i % 6 == 0 {
            out.push('-');
        }
        out.push(ch);
    }
    out
}

/// 把配方编码成脸码。
///
/// `topology` 传当前资产的拓扑指纹（`nh topology` 的 fp）；不确定时传 `None`，
/// 此时码里写 0，导入端不做拓扑校验——这是"自觉承担毁容风险"的选择，默认不建议。
pub fn encode_face_code(
    recipe: &FaceShapeRecipe,
    catalog: &FaceShapeCatalog,
    topology: Option<u32>,
) -> Result<String, FaceCodeError> {
    let table = param_table_id(catalog);
    let amp = sanitize_amplitude(recipe.amplitude);
    let amp_q = quantize(amp, AMPLITUDE_MIN, AMPLITUDE_MAX);

    let mut items: Vec<(usize, u16)> = Vec::with_capacity(recipe.values.len());
    for (idx, p) in catalog.params().iter().enumerate() {
        if let Some(v) = recipe.get(&p.id) {
            if (p.max - p.min).abs() < f32::EPSILON {
                return Err(FaceCodeError::DegenerateRange(p.id.clone()));
            }
            items.push((idx, quantize(p.clamp(v), p.min, p.max)));
        }
    }
    items.sort_unstable();
    if items.len() > u8::MAX as usize {
        return Err(FaceCodeError::Malformed(format!(
            "参数项数 {} 超出单码上限 255",
            items.len()
        )));
    }

    let mut payload = Vec::with_capacity(4 + items.len() * 4);
    payload.push(FACE_CODE_VERSION);
    payload.extend_from_slice(&amp_q.to_le_bytes());
    payload.push(items.len() as u8);
    for (idx, q) in &items {
        payload.extend_from_slice(&(*idx as u16).to_le_bytes());
        payload.extend_from_slice(&q.to_le_bytes());
    }

    let crc = fnv1a32(&payload, 0x811C_9DC5);
    Ok(format!(
        "{FACE_CODE_PREFIX}.{table:08X}.{:08X}.{}.{crc:08X}",
        topology.unwrap_or(0),
        group(&base32_encode(&payload))
    ))
}

/// 不解码正文，只读元信息（供 UI 在导入前提示"这份码是给别的模型用的"）。
///
/// 同时支持 `NHF1`（v1）与 `NHF2`（v2，带形态键库）。不认识的版本按「版本不兼容」
/// 报出，而不是当成另一种格式硬解——错解一条库权重比拒绝导入难查得多。
pub fn peek_face_code(code: &str) -> Result<FaceCodeMeta, FaceCodeError> {
    let parts: Vec<&str> = code.trim().split('.').collect();
    if parts.len() != 5 {
        return Err(FaceCodeError::Malformed(format!(
            "应为 5 段（前缀.参数表.拓扑.载荷.校验），实得 {} 段",
            parts.len()
        )));
    }
    // 前缀按 Crockford 同一套规则归一：手抄时 `NHF1` 常被写成 `NHFI` / `nhfl`，都该认。
    let prefix: String = parts[0]
        .chars()
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    let expected_version = if prefix == FACE_CODE_PREFIX {
        FACE_CODE_VERSION
    } else if prefix == FACE_CODE_PREFIX_V2 {
        FACE_CODE_VERSION_V2
    } else {
        let v = prefix
            .strip_prefix("NHF")
            .and_then(|s| s.parse::<u8>().ok());
        return match v {
            Some(found) => Err(FaceCodeError::Version {
                found,
                expected: FACE_CODE_VERSION_V2,
            }),
            None => Err(FaceCodeError::Malformed(format!(
                "前缀 `{}` 不是脸码",
                parts[0]
            ))),
        };
    };
    // 十六进制段同样做手抄容错：数字 0/1 被写成 O/I 是抄码时最常见的错误。
    let hex = |s: &str, what: &str| -> Result<u32, FaceCodeError> {
        let norm: String = s
            .chars()
            .map(|c| match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            })
            .collect();
        u32::from_str_radix(&norm, 16)
            .map_err(|_| FaceCodeError::Malformed(format!("{what} 不是 8 位十六进制：`{s}`")))
    };
    let body: String = parts[3]
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .collect();
    let payload = base32_decode(&body)?;
    if payload.len() < 4 {
        return Err(FaceCodeError::Malformed("载荷过短".into()));
    }
    let found_ver = payload[0];
    if found_ver != expected_version {
        return Err(FaceCodeError::Version {
            found: found_ver,
            expected: expected_version,
        });
    }
    let crc_found = hex(parts[4], "校验和")?;
    let crc_calc = fnv1a32(&payload, 0x811C_9DC5);
    if crc_found != crc_calc {
        return Err(FaceCodeError::Checksum {
            found: crc_found,
            expected: crc_calc,
        });
    }
    let topo = hex(parts[2], "拓扑指纹")?;
    let param_table = hex(parts[1], "参数表指纹")?;
    if expected_version == FACE_CODE_VERSION {
        return Ok(FaceCodeMeta {
            version: found_ver,
            param_table,
            topology: if topo == 0 { None } else { Some(topo) },
            library_table: None,
            library_params: 0,
        });
    }
    // v2 载荷：`[ver][amp u16][lib u32][face_count u16][face pairs…][extra_count u16][extra pairs…]`
    if payload.len() < 9 {
        return Err(FaceCodeError::Malformed("v2 载荷过短".into()));
    }
    let library_table = u32::from_le_bytes([payload[3], payload[4], payload[5], payload[6]]);
    let face_count = u16::from_le_bytes([payload[7], payload[8]]) as usize;
    let extra_count_off = 9 + face_count * 4;
    if payload.len() < extra_count_off + 2 {
        return Err(FaceCodeError::Malformed("v2 载荷长度与参数项数不符".into()));
    }
    let extra_count =
        u16::from_le_bytes([payload[extra_count_off], payload[extra_count_off + 1]]) as usize;
    if payload.len() < extra_count_off + 2 + extra_count * 4 {
        return Err(FaceCodeError::Malformed("v2 载荷长度与库键项数不符".into()));
    }
    Ok(FaceCodeMeta {
        version: found_ver,
        param_table,
        topology: if topo == 0 { None } else { Some(topo) },
        library_table: Some(library_table),
        library_params: extra_count,
    })
}

/// 解码结果（v2）：面部参数 + 库键 + 元信息。
#[derive(Clone, Debug)]
pub struct DecodedFaceCode {
    pub recipe: FaceShapeRecipe,
    /// 库键：`(id, 0…1)`，只含码里实际带的项。
    pub extras: Vec<(String, f32)>,
    pub meta: FaceCodeMeta,
}

/// v2 编码：`face` 参数 + 形态键库（稀疏，只写调用方给的非零项）。
///
/// `extra_ids` 是库的稳定 id 表（顺序即下标）；`extras` 里出现表外的 id 直接报错——
/// 编进码里却解不出来，比拒绝编码更难查。
pub fn encode_face_code_v2(
    recipe: &FaceShapeRecipe,
    catalog: &FaceShapeCatalog,
    extras: &[(String, f32)],
    extra_ids: &[&str],
    topology: Option<u32>,
) -> Result<String, FaceCodeError> {
    let table = param_table_id(catalog);
    let amp_q = quantize(
        sanitize_amplitude(recipe.amplitude),
        AMPLITUDE_MIN,
        AMPLITUDE_MAX,
    );

    let mut items: Vec<(usize, u16)> = Vec::with_capacity(recipe.values.len());
    for (idx, p) in catalog.params().iter().enumerate() {
        if let Some(v) = recipe.get(&p.id) {
            if (p.max - p.min).abs() < f32::EPSILON {
                return Err(FaceCodeError::DegenerateRange(p.id.clone()));
            }
            items.push((idx, quantize(p.clamp(v), p.min, p.max)));
        }
    }
    items.sort_unstable();

    let mut lib_items: Vec<(usize, u16)> = Vec::with_capacity(extras.len());
    for (id, value) in extras {
        let Some(idx) = extra_ids.iter().position(|known| *known == id) else {
            return Err(FaceCodeError::Malformed(format!(
                "库键 `{id}` 不在当前库表里（编码端与解码端库表不一致）"
            )));
        };
        if *value == 0.0 {
            continue;
        }
        lib_items.push((idx, quantize(value.clamp(0.0, 1.0), 0.0, 1.0)));
    }
    lib_items.sort_unstable();
    lib_items.dedup_by(|a, b| a.0 == b.0);

    if items.len() > u16::MAX as usize || lib_items.len() > u16::MAX as usize {
        return Err(FaceCodeError::Malformed(
            "参数项数超出单码上限 65535".into(),
        ));
    }

    let mut payload = Vec::with_capacity(9 + items.len() * 4 + 2 + lib_items.len() * 4);
    payload.push(FACE_CODE_VERSION_V2);
    payload.extend_from_slice(&amp_q.to_le_bytes());
    payload.extend_from_slice(&library_table_id(extra_ids).to_le_bytes());
    payload.extend_from_slice(&(items.len() as u16).to_le_bytes());
    for (idx, q) in &items {
        payload.extend_from_slice(&(*idx as u16).to_le_bytes());
        payload.extend_from_slice(&q.to_le_bytes());
    }
    payload.extend_from_slice(&(lib_items.len() as u16).to_le_bytes());
    for (idx, q) in &lib_items {
        payload.extend_from_slice(&(*idx as u16).to_le_bytes());
        payload.extend_from_slice(&q.to_le_bytes());
    }

    let crc = fnv1a32(&payload, 0x811C_9DC5);
    Ok(format!(
        "{FACE_CODE_PREFIX_V2}.{table:08X}.{:08X}.{}.{crc:08X}",
        topology.unwrap_or(0),
        group(&base32_encode(&payload))
    ))
}

/// 自动选版本：没有库键时仍出 v1（老客户端能读）；有库键才升 v2。
pub fn encode_face_code_auto(
    recipe: &FaceShapeRecipe,
    catalog: &FaceShapeCatalog,
    extras: &[(String, f32)],
    extra_ids: &[&str],
    topology: Option<u32>,
) -> Result<String, FaceCodeError> {
    let has_extras = extras.iter().any(|(_, v)| *v != 0.0);
    if has_extras {
        encode_face_code_v2(recipe, catalog, extras, extra_ids, topology)
    } else {
        encode_face_code(recipe, catalog, topology)
    }
}

/// 解码任意版本（v1 / v2）。`extra_ids` 是当前库的稳定 id 表：
/// v1 码不用它；v2 码用它校指纹并把下标翻回 id。
pub fn decode_face_code_any(
    code: &str,
    catalog: &FaceShapeCatalog,
    extra_ids: &[&str],
    expect_topology: Option<u32>,
) -> Result<DecodedFaceCode, FaceCodeError> {
    let meta = peek_face_code(code)?;
    let table = param_table_id(catalog);
    if meta.param_table != table {
        return Err(FaceCodeError::ParamTable {
            found: meta.param_table,
            expected: table,
        });
    }
    if let (Some(found), Some(exp)) = (meta.topology, expect_topology) {
        if found != exp {
            return Err(FaceCodeError::Topology {
                found,
                expected: exp,
            });
        }
    }
    let parts: Vec<&str> = code.trim().split('.').collect();
    let body: String = parts[3]
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .collect();
    let payload = base32_decode(&body)?;
    if payload.is_empty() {
        return Err(FaceCodeError::Malformed("载荷为空".into()));
    }
    let mut recipe = FaceShapeRecipe::new();
    let mut extras: Vec<(String, f32)> = Vec::new();
    if meta.version == FACE_CODE_VERSION {
        let amp_q = u16::from_le_bytes([payload[1], payload[2]]);
        let count = payload[3] as usize;
        if payload.len() < 4 + count * 4 {
            return Err(FaceCodeError::Malformed("载荷长度与项数不符".into()));
        }
        recipe.set_amplitude(dequantize(amp_q, AMPLITUDE_MIN, AMPLITUDE_MAX));
        let params = catalog.params();
        for i in 0..count {
            let off = 4 + i * 4;
            let idx = u16::from_le_bytes([payload[off], payload[off + 1]]) as usize;
            let q = u16::from_le_bytes([payload[off + 2], payload[off + 3]]);
            let p = params.get(idx).ok_or(FaceCodeError::BadIndex(idx))?;
            recipe.set(&p.id, dequantize(q, p.min, p.max));
        }
        return Ok(DecodedFaceCode {
            recipe,
            extras,
            meta,
        });
    }

    // v2
    if payload.len() < 9 {
        return Err(FaceCodeError::Malformed("v2 载荷过短".into()));
    }
    let lib_table = u32::from_le_bytes([payload[3], payload[4], payload[5], payload[6]]);
    let expected_lib = library_table_id(extra_ids);
    if lib_table != expected_lib {
        return Err(FaceCodeError::LibraryTable {
            found: lib_table,
            expected: expected_lib,
        });
    }
    let amp_q = u16::from_le_bytes([payload[1], payload[2]]);
    recipe.set_amplitude(dequantize(amp_q, AMPLITUDE_MIN, AMPLITUDE_MAX));
    let face_count = u16::from_le_bytes([payload[7], payload[8]]) as usize;
    let mut off = 9;
    if payload.len() < off + face_count * 4 + 2 {
        return Err(FaceCodeError::Malformed("v2 载荷长度与参数项数不符".into()));
    }
    let params = catalog.params();
    for _ in 0..face_count {
        let idx = u16::from_le_bytes([payload[off], payload[off + 1]]) as usize;
        let q = u16::from_le_bytes([payload[off + 2], payload[off + 3]]);
        let p = params.get(idx).ok_or(FaceCodeError::BadIndex(idx))?;
        recipe.set(&p.id, dequantize(q, p.min, p.max));
        off += 4;
    }
    let extra_count = u16::from_le_bytes([payload[off], payload[off + 1]]) as usize;
    off += 2;
    if payload.len() < off + extra_count * 4 {
        return Err(FaceCodeError::Malformed("v2 载荷长度与库键项数不符".into()));
    }
    for _ in 0..extra_count {
        let idx = u16::from_le_bytes([payload[off], payload[off + 1]]) as usize;
        let q = u16::from_le_bytes([payload[off + 2], payload[off + 3]]);
        let id = extra_ids
            .get(idx)
            .ok_or(FaceCodeError::BadIndex(idx))?
            .to_string();
        let value = dequantize(q, 0.0, 1.0);
        if value != 0.0 {
            extras.push((id, value));
        }
        off += 4;
    }
    Ok(DecodedFaceCode {
        recipe,
        extras,
        meta,
    })
}

/// 解码脸码。
///
/// `expect_topology`：当前资产的拓扑指纹。传 `Some` 时，码里若带了拓扑且不一致即拒绝
/// —— 这是"脸码拒绝跨模型误用"的执行点；男女同模因指纹相同而互通。
pub fn decode_face_code(
    code: &str,
    catalog: &FaceShapeCatalog,
    expect_topology: Option<u32>,
) -> Result<(FaceShapeRecipe, FaceCodeMeta), FaceCodeError> {
    let meta = peek_face_code(code)?;
    if meta.version != FACE_CODE_VERSION {
        return Err(FaceCodeError::Version {
            found: meta.version,
            expected: FACE_CODE_VERSION,
        });
    }

    let table = param_table_id(catalog);
    if meta.param_table != table {
        return Err(FaceCodeError::ParamTable {
            found: meta.param_table,
            expected: table,
        });
    }
    if let (Some(found), Some(exp)) = (meta.topology, expect_topology) {
        if found != exp {
            return Err(FaceCodeError::Topology {
                found,
                expected: exp,
            });
        }
    }

    let parts: Vec<&str> = code.trim().split('.').collect();
    let body: String = parts[3]
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .collect();
    let payload = base32_decode(&body)?;
    let amp_q = u16::from_le_bytes([payload[1], payload[2]]);
    let count = payload[3] as usize;
    if payload.len() < 4 + count * 4 {
        return Err(FaceCodeError::Malformed("载荷长度与项数不符".into()));
    }

    let mut recipe = FaceShapeRecipe::new();
    recipe.set_amplitude(dequantize(amp_q, AMPLITUDE_MIN, AMPLITUDE_MAX));
    let params = catalog.params();
    for i in 0..count {
        let off = 4 + i * 4;
        let idx = u16::from_le_bytes([payload[off], payload[off + 1]]) as usize;
        let q = u16::from_le_bytes([payload[off + 2], payload[off + 3]]);
        let p = params.get(idx).ok_or(FaceCodeError::BadIndex(idx))?;
        recipe.set(&p.id, dequantize(q, p.min, p.max));
    }
    Ok((recipe, meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face_shape::FaceSex;

    fn catalog() -> FaceShapeCatalog {
        FaceShapeCatalog::default_human()
    }

    #[test]
    fn round_trip_preserves_values_within_quantization() {
        let c = catalog();
        let mut r = c.default_recipe();
        r.set("face_width", 1.08);
        r.set("jaw_width", 0.90);
        r.set_amplitude(1.35);
        let code = encode_face_code(&r, &c, None).expect("编码");
        let (back, meta) = decode_face_code(&code, &c, None).expect("解码");

        assert_eq!(meta.version, FACE_CODE_VERSION);
        assert_eq!(meta.topology, None);
        for p in c.params() {
            let want = p.clamp(r.get(&p.id).unwrap_or(p.default));
            let got = back.get(&p.id).expect("项应在");
            // 量化误差 ≤ 区间 / 65535
            let tol = (p.max - p.min) / Q_MAX + 1e-6;
            assert!(
                (got - want).abs() <= tol,
                "{}: {got} vs {want}（容差 {tol}）",
                p.id
            );
        }
        assert!((back.amplitude - 1.35).abs() < 1e-3);
    }

    #[test]
    fn code_is_stable_and_copyable() {
        let c = catalog();
        let r = c.default_recipe();
        let a = encode_face_code(&r, &c, Some(0xDEAD_BEEF)).expect("编码");
        let b = encode_face_code(&r, &c, Some(0xDEAD_BEEF)).expect("编码");
        assert_eq!(a, b, "同输入必须同码");
        assert!(a.starts_with("NHF1."), "带版本前缀：{a}");
        assert_eq!(a.split('.').count(), 5, "五段结构：{a}");
        // 手抄容错：去掉分隔符、改小写、把 O/I 混写回来仍可解
        let messy = a
            .replace('-', "")
            .to_lowercase()
            .replace('0', "O")
            .replace('1', "I");
        let (back, _) = decode_face_code(&messy, &c, Some(0xDEAD_BEEF)).expect("容错解码");
        assert_eq!(back.len(), r.len());
    }

    #[test]
    fn rejects_incompatible_version() {
        let c = catalog();
        let code = encode_face_code(&c.default_recipe(), &c, None).expect("编码");
        // 改前缀版本号：v1 载荷套 v2 前缀必须被拒绝，而不是当成 v2 硬解
        let future = code.replacen("NHF1.", "NHF2.", 1);
        match peek_face_code(&future) {
            Err(FaceCodeError::Version { found, expected }) => {
                assert_eq!((found, expected), (1, FACE_CODE_VERSION_V2));
            }
            other => panic!("应报版本不兼容，实得 {other:?}"),
        }
        // 未来版本（NHF9）同样明确拒绝
        let unknown = code.replacen("NHF1.", "NHF9.", 1);
        assert!(matches!(
            peek_face_code(&unknown),
            Err(FaceCodeError::Version { found: 9, .. })
        ));
        // 载荷内部版本也要抓：只改前缀能糊弄过去的情况必须不存在
        let mut payload = vec![9u8, 0, 0, 0];
        let crc = fnv1a32(&payload, 0x811C_9DC5);
        let forged = format!(
            "NHF1.{:08X}.00000000.{}.{crc:08X}",
            param_table_id(&c),
            group(&base32_encode(&payload))
        );
        assert!(matches!(
            peek_face_code(&forged),
            Err(FaceCodeError::Version { found: 9, .. })
        ));
        payload[0] = FACE_CODE_VERSION;
    }

    #[test]
    fn v2_round_trips_face_and_library_extras() {
        let c = catalog();
        let mut r = c.default_recipe();
        r.set("face_width", 1.07);
        r.set_amplitude(1.2);
        let ids = [
            "shape_global_head_height_up",
            "shape_feat_nose_alar_width_up",
        ];
        let extras = vec![
            ("shape_feat_nose_alar_width_up".to_string(), 0.6f32),
            // 0 值不占码位（稀疏）
            ("shape_global_head_height_up".to_string(), 0.0f32),
        ];
        let code = encode_face_code_v2(&r, &c, &extras, &ids, Some(0x1234_5678)).expect("v2 编码");
        assert!(code.starts_with("NHF2."), "{code}");
        let meta = peek_face_code(&code).expect("peek");
        assert_eq!(meta.version, FACE_CODE_VERSION_V2);
        assert_eq!(meta.library_params, 1);
        assert_eq!(meta.library_table, Some(library_table_id(&ids)));

        let back = decode_face_code_any(&code, &c, &ids, Some(0x1234_5678)).expect("v2 解码");
        assert_eq!(back.extras.len(), 1);
        assert_eq!(back.extras[0].0, "shape_feat_nose_alar_width_up");
        assert!((back.extras[0].1 - 0.6).abs() < 1e-4);
        assert!((back.recipe.get("face_width").unwrap() - 1.07).abs() < 1e-3);
        // 旧入口只认 v1：拿到 v2 码必须明确拒绝，不能半解
        assert!(matches!(
            decode_face_code(&code, &c, Some(0x1234_5678)),
            Err(FaceCodeError::Version { .. })
        ));
        // 库表换序/增删 → 指纹不匹配，明确拒绝
        let drifted = [
            "shape_feat_nose_alar_width_up",
            "shape_global_head_height_up",
        ];
        assert!(matches!(
            decode_face_code_any(&code, &c, &drifted, None),
            Err(FaceCodeError::LibraryTable { .. })
        ));
    }

    #[test]
    fn auto_encoding_keeps_v1_when_no_library_values() {
        let c = catalog();
        let r = c.default_recipe();
        let ids = ["shape_feat_nose_alar_width_up"];
        let no_extras: Vec<(String, f32)> = Vec::new();
        let code = encode_face_code_auto(&r, &c, &no_extras, &ids, None).expect("编码");
        assert!(code.starts_with("NHF1."), "没有库键时应保持旧格式：{code}");
        // 有非零库键才升 v2
        let extras = vec![("shape_feat_nose_alar_width_up".to_string(), 0.5f32)];
        let code = encode_face_code_auto(&r, &c, &extras, &ids, None).expect("编码");
        assert!(code.starts_with("NHF2."), "{code}");
    }

    #[test]
    fn rejects_param_table_drift() {
        let c = catalog();
        let code = encode_face_code(&c.default_recipe(), &c, None).expect("编码");
        // 参数表动了（这里模拟"改区间"）：指纹必须变，旧码必须拒绝
        let mut rebuilt = FaceShapeCatalog::new();
        for (i, q) in c.params().iter().enumerate() {
            let mut q = q.clone();
            if i == 0 {
                q.max += 0.01;
            }
            rebuilt.add(q);
        }
        assert_ne!(param_table_id(&c), param_table_id(&rebuilt));
        assert!(matches!(
            decode_face_code(&code, &rebuilt, None),
            Err(FaceCodeError::ParamTable { .. })
        ));
        // 参数增删同理：多一项即换指纹
        let mut extra = FaceShapeCatalog::new();
        for q in c.params() {
            extra.add(q.clone());
        }
        extra.add(crate::face_shape::FaceShapeParam::new(
            "extra_probe",
            "探针",
            "测试",
            0.0,
            1.0,
        ));
        assert_ne!(param_table_id(&c), param_table_id(&extra));
        assert!(matches!(
            decode_face_code(&code, &extra, None),
            Err(FaceCodeError::ParamTable { .. })
        ));
    }

    #[test]
    fn rejects_foreign_topology_but_allows_shared_across_genders() {
        let c = catalog();
        let code = encode_face_code(&c.default_recipe(), &c, Some(0x1A2B_3C4D)).expect("编码");
        assert!(matches!(
            decode_face_code(&code, &c, Some(0x0BAD_0000)),
            Err(FaceCodeError::Topology { .. })
        ));
        // 男女同拓扑 → 指纹相同 → 同一份码两边都能落地
        let male_topo = 0x1A2B_3C4D;
        let female_topo = 0x1A2B_3C4D; // 指纹刻意不含 gender，故相同
        assert!(decode_face_code(&code, &c, Some(male_topo)).is_ok());
        assert!(decode_face_code(&code, &c, Some(female_topo)).is_ok());
        // 不带拓扑的码：任何模型都收，由调用方决定是否放行
        let plain = encode_face_code(&c.default_recipe(), &c, None).expect("编码");
        assert!(decode_face_code(&plain, &c, Some(0x1234_5678)).is_ok());
    }

    #[test]
    fn rejects_tampered_payload() {
        let c = catalog();
        let code = encode_face_code(&c.default_recipe(), &c, None).expect("编码");
        // 翻转载荷中的一个字符（换成一个字母表里的另一个）
        let parts: Vec<&str> = code.split('.').collect();
        let body = parts[3].replace('-', "");
        let mut chars: Vec<char> = body.chars().collect();
        let last = chars.len() - 1;
        chars[last] = if chars[last] == 'Z' { 'Y' } else { 'Z' };
        let forged = format!(
            "{}.{}.{}.{}.{}",
            parts[0],
            parts[1],
            parts[2],
            group(&chars.into_iter().collect::<String>()),
            parts[4]
        );
        assert!(matches!(
            peek_face_code(&forged),
            Err(FaceCodeError::Malformed(_)) | Err(FaceCodeError::Checksum { .. })
        ));
    }

    #[test]
    fn sex_defaults_diverge_but_stay_in_range() {
        let c = catalog();
        let m = c.default_recipe_for(FaceSex::Male);
        let f = c.default_recipe_for(FaceSex::Female);
        let u = c.default_recipe_for(FaceSex::Unisex);
        // 男性下颌更宽、女性更窄，且方向不能反
        assert!(m.get("jaw_width").unwrap() > f.get("jaw_width").unwrap());
        assert!(f.get("eye_size").unwrap() > m.get("eye_size").unwrap());
        // Unisex 与中立默认逐值相等
        for p in c.params() {
            assert_eq!(u.get(&p.id), Some(p.default), "{} 应保持中值", p.id);
            let mv = m.get(&p.id).unwrap();
            let fv = f.get(&p.id).unwrap();
            assert!((p.min..=p.max).contains(&mv), "{} 男性默认越界", p.id);
            assert!((p.min..=p.max).contains(&fv), "{} 女性默认越界", p.id);
        }
        // 男码在女模型上可用（同参数表、同拓扑）
        let code = encode_face_code(&m, &c, Some(0x0102_0304)).expect("编码");
        let (back, _) = decode_face_code(&code, &c, Some(0x0102_0304)).expect("解码");
        assert!((back.get("jaw_width").unwrap() - m.get("jaw_width").unwrap()).abs() < 1e-4);
    }

    #[test]
    fn empty_recipe_round_trips() {
        let c = catalog();
        let r = FaceShapeRecipe::new();
        let code = encode_face_code(&r, &c, None).expect("编码");
        let (back, _) = decode_face_code(&code, &c, None).expect("解码");
        assert!(back.is_empty(), "空配方应解出空配方");
        assert!((back.amplitude - 1.0).abs() < 1e-3);
    }
}
