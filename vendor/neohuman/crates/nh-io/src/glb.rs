//! GLB 二进制容器读取（glTF 2.0）。
//!
//! 不依赖 `gltf` crate，原因有二：
//! 1. 本项目只需要「读入 → 转成内部结构」，不需要完整校验；
//! 2. 面部的增量字段（morph target、自定义 extras）需要宽松访问，
//!    用 `serde_json::Value` 直接走 JSON 树更省事，也不会因 schema 版本卡住。

use nh_core::{Error, Result};
use serde_json::Value;
use std::path::Path;

const MAGIC_GLTF: u32 = 0x4654_6C67; // "glTF"
const CHUNK_JSON: u32 = 0x4E4F_534A; // "JSON"
const CHUNK_BIN: u32 = 0x004E_4942; // "BIN\0"

/// 解析后的 GLB 文件：JSON 树 + BIN 块。
#[derive(Clone, Debug)]
pub struct GlbFile {
    pub json: Value,
    pub bin: Vec<u8>,
    pub version: u32,
}

impl GlbFile {
    /// 从磁盘读 GLB。
    ///
    /// **不把整文件读成一个大 `Vec`**：按 chunk 头逐个 seek 读取，JSON 块读完即释放，
    /// BIN 块按精确长度一次性读入。对 24 MB 量级的资产，旧的 `read` + `to_vec()`
    /// 会同时存在「整文件缓冲 + BIN 副本」两份，峰值凭空多出一倍（见 P3-0 ①）。
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(path.as_ref())?;
        let file_len = f.metadata()?.len() as usize;
        let mut header = [0u8; 12];
        f.read_exact(&mut header)?;
        let magic = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        if magic != MAGIC_GLTF {
            return Err(Error::Gltf(format!("bad magic 0x{magic:08X}, not a GLB")));
        }
        let version = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        if version != 2 {
            return Err(Error::Gltf(format!("unsupported glTF version {version}")));
        }
        let total = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;
        let end = total.min(file_len);

        let mut json: Option<Value> = None;
        let mut bin = Vec::new();
        let mut cursor = 12usize;
        while cursor + 8 <= end {
            let mut ch = [0u8; 8];
            f.seek(SeekFrom::Start(cursor as u64))?;
            f.read_exact(&mut ch)?;
            let len = u32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]) as usize;
            let ty = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]);
            let start = cursor + 8;
            let stop = (start + len).min(end);
            let want = stop.saturating_sub(start);
            if want > 0 {
                match ty {
                    CHUNK_JSON => {
                        let mut buf = vec![0u8; want];
                        f.read_exact(&mut buf)?;
                        let text = std::str::from_utf8(&buf)
                            .map_err(|e| Error::Gltf(format!("JSON chunk not UTF-8: {e}")))?
                            .trim_end_matches('\0');
                        json = Some(serde_json::from_str(text)?);
                    }
                    CHUNK_BIN => {
                        bin.clear();
                        bin.resize(want, 0);
                        f.read_exact(&mut bin)?;
                    }
                    _ => {}
                }
            }
            cursor = start + ((len + 3) & !3);
        }

        Ok(Self {
            json: json.ok_or_else(|| Error::Gltf("missing JSON chunk".into()))?,
            bin,
            version,
        })
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 12 {
            return Err(Error::Gltf("file shorter than GLB header".into()));
        }
        let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if magic != MAGIC_GLTF {
            return Err(Error::Gltf(format!("bad magic 0x{magic:08X}, not a GLB")));
        }
        let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if version != 2 {
            return Err(Error::Gltf(format!("unsupported glTF version {version}")));
        }
        let total = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let end = total.min(bytes.len());

        let mut json: Option<Value> = None;
        let mut bin = Vec::new();
        let mut cursor = 12usize;
        while cursor + 8 <= end {
            let len = u32::from_le_bytes([
                bytes[cursor],
                bytes[cursor + 1],
                bytes[cursor + 2],
                bytes[cursor + 3],
            ]) as usize;
            let ty = u32::from_le_bytes([
                bytes[cursor + 4],
                bytes[cursor + 5],
                bytes[cursor + 6],
                bytes[cursor + 7],
            ]);
            let start = cursor + 8;
            let stop = (start + len).min(end);
            match ty {
                CHUNK_JSON => {
                    let text = std::str::from_utf8(&bytes[start..stop])
                        .map_err(|e| Error::Gltf(format!("JSON chunk not UTF-8: {e}")))?
                        .trim_end_matches('\0');
                    json = Some(serde_json::from_str(text)?);
                }
                CHUNK_BIN => bin = bytes[start..stop].to_vec(),
                _ => {}
            }
            // chunk 长度按 4 字节对齐
            cursor = start + ((len + 3) & !3);
        }

        Ok(Self {
            json: json.ok_or_else(|| Error::Gltf("missing JSON chunk".into()))?,
            bin,
            version,
        })
    }

    pub fn generator(&self) -> Option<&str> {
        self.json["asset"]["generator"].as_str()
    }

    pub fn array(&self, key: &str) -> &[Value] {
        self.json[key]
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or(&[])
    }

    pub fn len(&self, key: &str) -> usize {
        self.array(key).len()
    }

    pub fn is_empty(&self, key: &str) -> bool {
        self.len(key) == 0
    }

    fn buffer_view(&self, index: usize) -> Result<(&[u8], usize)> {
        let views = self.array("bufferViews");
        let bv = views
            .get(index)
            .ok_or_else(|| Error::Gltf(format!("bufferView {index} out of range")))?;
        let buffer = bv["buffer"].as_u64().unwrap_or(0) as usize;
        if buffer != 0 {
            return Err(Error::Gltf(
                "only single-buffer GLB is supported (buffer 0)".into(),
            ));
        }
        let offset = bv["byteOffset"].as_u64().unwrap_or(0) as usize;
        let len = bv["byteLength"].as_u64().unwrap_or(0) as usize;
        let stride = bv["byteStride"].as_u64().unwrap_or(0) as usize;
        let end = offset
            .checked_add(len)
            .ok_or_else(|| Error::Gltf("bufferView overflow".into()))?;
        if end > self.bin.len() {
            return Err(Error::Gltf(format!(
                "bufferView {index} out of BIN bounds ({} > {})",
                end,
                self.bin.len()
            )));
        }
        Ok((&self.bin[offset..end], stride))
    }

    /// 读取 accessor，统一转为 f32。返回 (每元素分量数, 数据)。
    ///
    /// 会按 glTF 的 `normalized` 标志把整型归一化到 [0,1] / [-1,1]。
    /// 这一步不能省：UE / Blender 导出的 `WEIGHTS_0` 几乎都是 normalized u8，
    /// 直接按原始字节读会得到 0..255 的权重，`sum(weights)==1` 立刻失效。
    pub fn accessor_f32(&self, index: usize) -> Result<(usize, Vec<f32>)> {
        let (comps, ct, raw, normalized) = self.accessor_raw(index)?;
        let mut out = Vec::with_capacity(raw.len() / ct.size());
        for chunk in raw.chunks_exact(ct.size()) {
            out.push(ct.decode_f32(chunk));
        }
        if normalized {
            ct.apply_normalized(&mut out);
        }
        Ok((comps, out))
    }

    /// 该 accessor 归一化后的量化步长（u8 = 1/255，u16 = 1/65535；浮点或非归一化为 0）。
    ///
    /// 归一化整型权重不可能精确求和到 1，容差必须按步长给，
    /// 否则 `sum(WEIGHTS_0) == 1` 这类门禁会对 u8 权重天然误报。
    pub fn accessor_quantum(&self, index: usize) -> Result<f32> {
        let (_, ct, _, normalized) = self.accessor_raw(index)?;
        if !normalized {
            return Ok(0.0);
        }
        Ok(match ct {
            ComponentType::U8 => 1.0 / 255.0,
            ComponentType::U16 => 1.0 / 65535.0,
            ComponentType::I8 => 1.0 / 127.0,
            ComponentType::I16 => 1.0 / 32767.0,
            _ => 0.0,
        })
    }

    /// 读取 accessor，统一转为 u32（用于索引与 joints）。
    pub fn accessor_u32(&self, index: usize) -> Result<(usize, Vec<u32>)> {
        let (comps, ct, raw, _) = self.accessor_raw(index)?;
        Ok((comps, ct.decode_all_u32(&raw)))
    }

    /// 就地覆写一个 float32 accessor 的数据（不新增 accessor / bufferView，字节长度不变）。
    ///
    /// 只接受 `componentType = 5126`（FLOAT）、非 normalized、非 sparse 的 accessor，
    /// 且 `data.len()` 必须精确等于 `count * 分量数`——长度不符一律报错，
    /// 绝不补齐或截断：长度对不上就意味着调用方算错了顶点映射，静默吞掉会产出错位网格。
    ///
    /// 存在 `byteStride`（交错缓冲）时按 stride 逐元素写入，不会破坏同缓冲里的其他属性。
    pub fn write_accessor_f32(&mut self, index: usize, data: &[f32]) -> Result<()> {
        let acc = self
            .array("accessors")
            .get(index)
            .cloned()
            .ok_or_else(|| Error::Gltf(format!("accessor {index} out of range")))?;
        if !acc["sparse"].is_null() {
            return Err(Error::Gltf(format!("sparse accessor {index} unsupported")));
        }
        if acc["componentType"].as_u64().unwrap_or(5126) != 5126 {
            return Err(Error::Gltf(format!(
                "accessor {index} is not FLOAT; in-place f32 write rejected"
            )));
        }
        if acc["normalized"].as_bool().unwrap_or(false) {
            return Err(Error::Gltf(format!(
                "accessor {index} is normalized; in-place f32 write rejected"
            )));
        }
        let comps = match acc["type"].as_str().unwrap_or("SCALAR") {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT2" => 4,
            "MAT3" => 9,
            "MAT4" => 16,
            other => return Err(Error::Gltf(format!("unknown accessor type {other}"))),
        };
        let count = acc["count"].as_u64().unwrap_or(0) as usize;
        if data.len() != count * comps {
            return Err(Error::Gltf(format!(
                "accessor {index} expects {} floats (count {count} x {comps}), got {}",
                count * comps,
                data.len()
            )));
        }
        let view_index = acc["bufferView"].as_u64().ok_or_else(|| {
            Error::Gltf(format!(
                "accessor {index} has no bufferView; zero-filled accessors are read-only"
            ))
        })? as usize;
        let bv = self
            .array("bufferViews")
            .get(view_index)
            .cloned()
            .ok_or_else(|| Error::Gltf(format!("bufferView {view_index} out of range")))?;
        if bv["buffer"].as_u64().unwrap_or(0) != 0 {
            return Err(Error::Gltf(
                "only single-buffer GLB is supported (buffer 0)".into(),
            ));
        }
        let bv_off = bv["byteOffset"].as_u64().unwrap_or(0) as usize;
        let base = bv_off + acc["byteOffset"].as_u64().unwrap_or(0) as usize;
        let element = comps * 4;
        let stride = bv["byteStride"].as_u64().unwrap_or(0) as usize;
        let step = if stride > 0 { stride } else { element };

        for i in 0..count {
            let start = base + i * step;
            let stop = start + element;
            if stop > self.bin.len() {
                return Err(Error::Gltf(format!(
                    "accessor {index}: element {i} out of BIN bounds"
                )));
            }
            for c in 0..comps {
                let bytes = data[i * comps + c].to_le_bytes();
                self.bin[start + c * 4..start + c * 4 + 4].copy_from_slice(&bytes);
            }
        }
        Ok(())
    }

    fn accessor_raw(&self, index: usize) -> Result<(usize, ComponentType, Vec<u8>, bool)> {
        let accessors = self.array("accessors");
        let acc = accessors
            .get(index)
            .ok_or_else(|| Error::Gltf(format!("accessor {index} out of range")))?;
        if !acc["sparse"].is_null() {
            return Err(Error::Gltf(format!("sparse accessor {index} unsupported")));
        }
        let count = acc["count"].as_u64().unwrap_or(0) as usize;
        let comps = match acc["type"].as_str().unwrap_or("SCALAR") {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT2" => 4,
            "MAT3" => 9,
            "MAT4" => 16,
            other => return Err(Error::Gltf(format!("unknown accessor type {other}"))),
        };
        let ct = ComponentType::from_gl(acc["componentType"].as_u64().unwrap_or(5126) as u32)?;
        let normalized = acc["normalized"].as_bool().unwrap_or(false);
        let element = comps * ct.size();

        let Some(view_index) = acc["bufferView"].as_u64() else {
            // 无 bufferView：零填充数据
            return Ok((comps, ct, vec![0u8; count * element], normalized));
        };
        let (bytes, stride) = self.buffer_view(view_index as usize)?;
        let base = acc["byteOffset"].as_u64().unwrap_or(0) as usize;
        let step = if stride > 0 { stride } else { element };

        let mut out = Vec::with_capacity(count * element);
        for i in 0..count {
            let start = base + i * step;
            let stop = start + element;
            if stop > bytes.len() {
                return Err(Error::Gltf(format!(
                    "accessor {index}: element {i} out of range"
                )));
            }
            out.extend_from_slice(&bytes[start..stop]);
        }
        Ok((comps, ct, out, normalized))
    }
}

#[derive(Clone, Copy, Debug)]
pub enum ComponentType {
    I8,
    U8,
    I16,
    U16,
    U32,
    F32,
}

impl ComponentType {
    fn from_gl(v: u32) -> Result<Self> {
        Ok(match v {
            5120 => ComponentType::I8,
            5121 => ComponentType::U8,
            5122 => ComponentType::I16,
            5123 => ComponentType::U16,
            5125 => ComponentType::U32,
            5126 => ComponentType::F32,
            other => return Err(Error::Gltf(format!("unknown componentType {other}"))),
        })
    }

    fn size(self) -> usize {
        match self {
            ComponentType::I8 | ComponentType::U8 => 1,
            ComponentType::I16 | ComponentType::U16 => 2,
            ComponentType::U32 | ComponentType::F32 => 4,
        }
    }

    fn decode_f32(self, b: &[u8]) -> f32 {
        match self {
            ComponentType::I8 => b[0] as i8 as f32,
            ComponentType::U8 => b[0] as f32,
            ComponentType::I16 => i16::from_le_bytes([b[0], b[1]]) as f32,
            ComponentType::U16 => u16::from_le_bytes([b[0], b[1]]) as f32,
            ComponentType::U32 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
            ComponentType::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        }
    }

    /// 把已解码的整型分量按 glTF 规范归一化到浮点值域。
    fn apply_normalized(self, values: &mut [f32]) {
        match self {
            ComponentType::U8 => values.iter_mut().for_each(|v| *v /= 255.0),
            ComponentType::I8 => values
                .iter_mut()
                .for_each(|v| *v = (*v / 127.0).clamp(-1.0, 1.0)),
            ComponentType::U16 => values.iter_mut().for_each(|v| *v /= 65535.0),
            ComponentType::I16 => values
                .iter_mut()
                .for_each(|v| *v = (*v / 32767.0).clamp(-1.0, 1.0)),
            ComponentType::U32 | ComponentType::F32 => {}
        }
    }

    fn decode_all_u32(self, raw: &[u8]) -> Vec<u32> {
        raw.chunks_exact(self.size())
            .map(|b| match self {
                ComponentType::I8 => b[0] as i8 as u32,
                ComponentType::U8 => b[0] as u32,
                ComponentType::I16 => i16::from_le_bytes([b[0], b[1]]) as u32,
                ComponentType::U16 => u16::from_le_bytes([b[0], b[1]]) as u32,
                ComponentType::U32 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                ComponentType::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]).round() as u32,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut json_bytes = json.as_bytes().to_vec();
        while !json_bytes.len().is_multiple_of(4) {
            json_bytes.push(b' ');
        }
        let mut bin_bytes = bin.to_vec();
        while !bin_bytes.len().is_multiple_of(4) {
            bin_bytes.push(0);
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin_bytes.len();
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC_GLTF.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        out.extend_from_slice(&bin_bytes);
        out
    }

    #[test]
    fn parses_chunks_and_accessor() {
        let json = r#"{
            "asset": {"version": "2.0", "generator": "test"},
            "bufferViews": [{"buffer":0,"byteOffset":0,"byteLength":12}],
            "accessors": [{"bufferView":0,"componentType":5126,"count":1,"type":"VEC3"}]
        }"#;
        let mut bin = Vec::new();
        for v in [1.0f32, 2.0, 3.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let bytes = tiny_glb(json, &bin);
        let glb = GlbFile::from_bytes(&bytes).unwrap();
        assert_eq!(glb.generator(), Some("test"));
        let (comps, data) = glb.accessor_f32(0).unwrap();
        assert_eq!(comps, 3);
        assert_eq!(data, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn accessor_f32_applies_normalized_flag() {
        // UE/Blender 的 WEIGHTS_0 常是 normalized u8，读原始字节会得到 0..255
        let json = r#"{
            "asset": {"version": "2.0", "generator": "test"},
            "bufferViews": [{"buffer":0,"byteOffset":0,"byteLength":8}],
            "accessors": [
                {"bufferView":0,"componentType":5121,"normalized":true,"count":2,"type":"VEC4"},
                {"bufferView":0,"componentType":5121,"count":2,"type":"VEC4"}
            ]
        }"#;
        let bin = vec![255u8, 0, 0, 0, 128, 127, 0, 0];
        let glb = GlbFile::from_bytes(&tiny_glb(json, &bin)).unwrap();

        let (comps, norm) = glb.accessor_f32(0).unwrap();
        assert_eq!(comps, 4);
        assert!((norm[0] - 1.0).abs() < 1e-6, "255 应归一化为 1.0");
        assert!((norm[4] - 128.0 / 255.0).abs() < 1e-6);
        // 每个顶点的权重和必须落在 1.0 附近（蒙皮正确性的前提）
        for v in 0..2 {
            let sum: f32 = norm[v * 4..v * 4 + 4].iter().sum();
            assert!((sum - 1.0).abs() < 0.01, "权重和 {sum} 未归一化");
        }

        // 未标 normalized 的 accessor 保持原始整型语义
        let (_, raw) = glb.accessor_f32(1).unwrap();
        assert!((raw[0] - 255.0).abs() < 1e-6);
    }

    #[test]
    fn rejects_non_glb() {
        assert!(GlbFile::from_bytes(b"not a glb file").is_err());
    }
}
