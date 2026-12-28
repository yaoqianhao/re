//! GreatSword 控制器脚本的编辑器视图：解析 / 回写 `hero_data()` 里的出生点与
//! 相机初值、`keymap()` 里的键位令牌；以及伴生脚本里可选的 `set_pos("hero_cam", ...)`
//! 相机覆盖。
//!
//! 回写采用「在源文本上定点替换」而不是整段重排：只改数值/数组字面量，其它
//! 注释、空白与手写排版保持原样，未修改时 `render()` 与源文本逐字一致。

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct CamFields {
    pub yaw0: f32,
    pub pitch0: f32,
    pub dist0: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KeyBinding {
    pub action: String,
    pub tokens: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ControllerDoc {
    pub path: PathBuf,
    pub source: String,
    pub origin: [f32; 3],
    pub cam: CamFields,
    pub bindings: Vec<KeyBinding>,
    pub dirty: bool,
}

/// 找到 `anchor` 之后第一个 `#{` 的配对 `}`；返回内容区间（不含 `#{` 与外层 `}`）。
fn find_block(text: &str, anchor: &str) -> Option<(usize, usize)> {
    let a = text.find(anchor)?;
    let hash = text[a + anchor.len()..].find("#{")? + a + anchor.len();
    let start = hash + 2;
    let bytes = text.as_bytes();
    let mut depth = 1usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((start, i));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// 在文本里找 `key: <number>`，返回数字 token 的字节区间。
fn find_num_span(text: &str, key: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut search = 0usize;
    while let Some(rel) = text[search..].find(key) {
        let start = search + rel;
        let before_ok = start == 0 || !is_ident_byte(bytes[start - 1]);
        if before_ok {
            let mut i = start + key.len();
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b':' {
                i += 1;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                let num_start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_digit()
                        || matches!(bytes[i], b'-' | b'+' | b'.' | b'e' | b'E'))
                {
                    i += 1;
                }
                if i > num_start {
                    return Some((num_start, i));
                }
            }
        }
        search = start + key.len();
    }
    None
}

fn parse_num_field(block: &str, key: &str) -> Option<f32> {
    let (start, end) = find_num_span(block, key)?;
    block[start..end].parse::<f32>().ok()
}

fn fmt_rhai_num(value: f32) -> String {
    if !value.is_finite() {
        return "0.0".to_owned();
    }
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

fn patch_num_fields(block: &str, fields: &[(&str, f32)]) -> Result<String, String> {
    let mut spans = Vec::with_capacity(fields.len());
    for (key, value) in fields {
        let span = find_num_span(block, key)
            .ok_or_else(|| format!("未找到数值字段 `{key}:`（控制器脚本格式可能已变化）"))?;
        spans.push((span.0, span.1, *value));
    }
    spans.sort_by_key(|span| std::cmp::Reverse(span.0));
    let mut out = block.to_owned();
    for (start, end, value) in spans {
        out.replace_range(start..end, &fmt_rhai_num(value));
    }
    Ok(out)
}

/// 解析键位行：`name: ["tok", "tok"],` → (动作名, `[` 下标, `]` 下标)。
fn parse_keymap_line(line: &str) -> Option<(String, usize, usize)> {
    let comment = line.find("//").unwrap_or(line.len());
    let code = &line[..comment];
    let colon = code.find(':')?;
    let action = code[..colon].trim();
    if action.is_empty() || !action.bytes().all(is_ident_byte) {
        return None;
    }
    let open = code[colon + 1..].find('[')? + colon + 1;
    let close = code[open + 1..].find(']')? + open + 1;
    Some((action.to_owned(), open, close))
}

fn tokens_in_brackets(slice: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = slice.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            let mut token = String::new();
            for inner in chars.by_ref() {
                if inner == '"' {
                    break;
                }
                token.push(inner);
            }
            if !token.is_empty() {
                out.push(token);
            }
        }
    }
    out
}

fn parse_bindings(block: &str) -> Vec<KeyBinding> {
    let mut out = Vec::new();
    for line in block.split('\n') {
        if let Some((action, open, close)) = parse_keymap_line(line) {
            let tokens = tokens_in_brackets(&line[open + 1..close]);
            out.push(KeyBinding { action, tokens });
        }
    }
    out
}

fn render_keymap_block(block: &str, bindings: &[KeyBinding]) -> Result<String, String> {
    let mut lines = Vec::new();
    let mut used = vec![false; bindings.len()];
    for line in block.split('\n') {
        let Some((action, open, close)) = parse_keymap_line(line) else {
            lines.push(line.to_owned());
            continue;
        };
        let Some(idx) = bindings.iter().position(|b| b.action == action) else {
            lines.push(line.to_owned());
            continue;
        };
        used[idx] = true;
        let tokens = &bindings[idx].tokens;
        if tokens.is_empty() {
            return Err(format!("键位 {action} 至少保留一个令牌"));
        }
        let array = format!(
            "[{}]",
            tokens
                .iter()
                .map(|t| format!("\"{}\"", t.trim()))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut next = String::with_capacity(line.len() + array.len());
        next.push_str(&line[..open]);
        next.push_str(&array);
        next.push_str(&line[close + 1..]);
        lines.push(next);
    }
    if let Some(missing) = used.iter().position(|u| !u) {
        return Err(format!(
            "控制器脚本的 keymap() 里缺少动作 {}",
            bindings[missing].action
        ));
    }
    Ok(lines.join("\n"))
}

/// 解析伴生脚本里的 `set_pos("hero_cam", yaw, pitch, dist)` 相机覆盖。
pub fn parse_companion_camera(text: &str) -> Option<[f32; 3]> {
    let marker = "set_pos(\"hero_cam\"";
    let start = text.find(marker)?;
    let open = text[start..].find('(')? + start;
    let close = text[open..].find(')')? + open;
    let inner = &text[open + 1..close];
    let mut args = inner.split(',').skip(1);
    let yaw = args.next()?.trim().parse::<f32>().ok()?;
    let pitch = args.next()?.trim().parse::<f32>().ok()?;
    let dist = args.next()?.trim().parse::<f32>().ok()?;
    Some([yaw, pitch, dist])
}

/// 把新的相机参数写回伴生脚本；脚本里没有该覆盖时原样返回。
pub fn patch_companion_camera(text: &str, cam: [f32; 3]) -> Result<String, String> {
    let marker = "set_pos(\"hero_cam\"";
    let Some(start) = text.find(marker) else {
        return Ok(text.to_owned());
    };
    let open = text[start..]
        .find('(')
        .map(|i| i + start)
        .ok_or_else(|| "hero_cam 覆盖缺少左括号".to_owned())?;
    let close = text[open..]
        .find(')')
        .map(|i| i + open)
        .ok_or_else(|| "hero_cam 覆盖缺少右括号".to_owned())?;
    let replacement = format!(
        "\"hero_cam\", {}, {}, {}",
        fmt_rhai_num(cam[0]),
        fmt_rhai_num(cam[1]),
        fmt_rhai_num(cam[2])
    );
    let mut out = text.to_owned();
    out.replace_range(open + 1..close, &replacement);
    Ok(out)
}

impl ControllerDoc {
    pub fn load(path: &Path) -> Result<Self, String> {
        let source = std::fs::read_to_string(path)
            .map_err(|e| format!("读取控制器脚本失败 {}：{e}", path.display()))?;
        Self::from_source(path, source)
    }

    pub fn from_source(path: &Path, source: String) -> Result<Self, String> {
        let (os, oe) = find_block(&source, "origin:").ok_or_else(|| {
            "未找到 hero_data().origin（不是 GreatSword 控制器脚本？）".to_owned()
        })?;
        let origin_block = &source[os..oe];
        let origin = [
            parse_num_field(origin_block, "x").ok_or("origin.x 解析失败")?,
            parse_num_field(origin_block, "y").ok_or("origin.y 解析失败")?,
            parse_num_field(origin_block, "z").ok_or("origin.z 解析失败")?,
        ];
        let (cs, ce) =
            find_block(&source, "cam:").ok_or_else(|| "未找到 hero_data().cam".to_owned())?;
        let cam_block = &source[cs..ce];
        let cam = CamFields {
            yaw0: parse_num_field(cam_block, "yaw0").ok_or("cam.yaw0 解析失败")?,
            pitch0: parse_num_field(cam_block, "pitch0").ok_or("cam.pitch0 解析失败")?,
            dist0: parse_num_field(cam_block, "dist0").ok_or("cam.dist0 解析失败")?,
        };
        let (ks, ke) =
            find_block(&source, "fn keymap()").ok_or_else(|| "未找到 keymap() 函数".to_owned())?;
        let bindings = parse_bindings(&source[ks..ke]);
        if bindings.is_empty() {
            return Err("keymap() 里没有解析到任何键位".to_owned());
        }
        Ok(Self {
            path: path.to_path_buf(),
            source,
            origin,
            cam,
            bindings,
            dirty: false,
        })
    }

    /// 按当前字段值生成回写后的脚本文本（不改 `source`，便于反复编辑）。
    pub fn render(&self) -> Result<String, String> {
        let mut out = self.source.clone();
        let (start, end) =
            find_block(&out, "origin:").ok_or_else(|| "未找到 hero_data().origin".to_owned())?;
        let patched = patch_num_fields(
            &out[start..end],
            &[
                ("x", self.origin[0]),
                ("y", self.origin[1]),
                ("z", self.origin[2]),
            ],
        )?;
        out.replace_range(start..end, &patched);

        let (start, end) =
            find_block(&out, "cam:").ok_or_else(|| "未找到 hero_data().cam".to_owned())?;
        let patched = patch_num_fields(
            &out[start..end],
            &[
                ("yaw0", self.cam.yaw0),
                ("pitch0", self.cam.pitch0),
                ("dist0", self.cam.dist0),
            ],
        )?;
        out.replace_range(start..end, &patched);

        let (start, end) =
            find_block(&out, "fn keymap()").ok_or_else(|| "未找到 keymap()".to_owned())?;
        let patched = render_keymap_block(&out[start..end], &self.bindings)?;
        out.replace_range(start..end, &patched);
        Ok(out)
    }

    pub fn save(&self) -> Result<(), String> {
        let rendered = self.render()?;
        std::fs::write(&self.path, rendered)
            .map_err(|e| format!("写入控制器脚本失败 {}：{e}", self.path.display()))
    }

    /// 保存控制器并按新相机同步伴生脚本里的 `hero_cam` 覆盖（若有）。
    pub fn save_and_patch_companion(&self, companion: Option<&Path>) -> Result<(), String> {
        self.save()?;
        let Some(companion) = companion else {
            return Ok(());
        };
        let text = std::fs::read_to_string(companion)
            .map_err(|e| format!("读取伴生脚本失败 {}：{e}", companion.display()))?;
        let patched =
            patch_companion_camera(&text, [self.cam.yaw0, self.cam.pitch0, self.cam.dist0])?;
        if patched != text {
            std::fs::write(companion, patched)
                .map_err(|e| format!("写入伴生脚本失败 {}：{e}", companion.display()))?;
        }
        Ok(())
    }

    pub fn binding(&self, action: &str) -> Option<&KeyBinding> {
        self.bindings.iter().find(|b| b.action == action)
    }

    pub fn set_tokens(&mut self, action: &str, tokens: Vec<String>) -> Result<(), String> {
        if tokens.is_empty() {
            return Err("键位至少保留一个令牌".to_owned());
        }
        let Some(binding) = self.bindings.iter_mut().find(|b| b.action == action) else {
            return Err(format!("未找到动作 {action}"));
        };
        binding.tokens = tokens;
        self.dirty = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn controller_doc() -> ControllerDoc {
        let path = repo_root().join("scenes/greatsword_controller.rhai");
        ControllerDoc::load(&path).expect("应能加载控制器脚本")
    }

    #[test]
    fn parse_and_render_controller_is_identity() {
        let doc = controller_doc();
        assert_eq!(doc.origin, [-1.5, 0.0, 0.0]);
        assert_eq!(
            doc.cam,
            CamFields {
                yaw0: -90.0,
                pitch0: 18.0,
                dist0: 5.2,
            }
        );
        let qi = doc.binding("sword_qi").expect("应有 sword_qi 键位");
        assert_eq!(qi.tokens, vec!["key:z".to_owned()]);
        assert!(doc
            .binding("attack")
            .unwrap()
            .tokens
            .iter()
            .any(|t| t == "mouse:left"));
        // 未修改时回写文本与源文件逐字一致
        assert_eq!(doc.render().unwrap(), doc.source);
    }

    #[test]
    fn edit_origin_cam_and_keymap_roundtrip() {
        let mut doc = controller_doc();
        doc.origin = [-2.25, 0.0, 0.75];
        doc.cam = CamFields {
            yaw0: -58.0,
            pitch0: 17.0,
            dist0: 5.8,
        };
        doc.set_tokens("sword_qi", vec!["key:z".to_owned(), "key:q".to_owned()])
            .unwrap();
        let rendered = doc.render().unwrap();
        assert!(rendered.contains("origin: #{ x: -2.25, y: 0.0, z: 0.75 }"));
        assert!(rendered.contains("yaw0: -58.0"));
        assert!(rendered.contains("pitch0: 17.0"));
        assert!(rendered.contains("dist0: 5.8"));
        assert!(rendered.contains("sword_qi: [\"key:z\", \"key:q\"]"));
        // 未改动的键位行保持原排版
        assert!(rendered.contains("attack: [\"mouse:left\", \"key:u\", \"pad:x\"]"));
        let reparsed = ControllerDoc::from_source(&doc.path, rendered).unwrap();
        assert_eq!(reparsed.origin, [-2.25, 0.0, 0.75]);
        assert_eq!(reparsed.cam, doc.cam);
        assert_eq!(
            reparsed.binding("sword_qi").unwrap().tokens,
            vec!["key:z".to_owned(), "key:q".to_owned()]
        );
        // 原 source 不被 render 污染
        assert!(doc.source.contains("origin: #{ x: -1.5, y: 0.0, z: 0.0 }"));
    }

    #[test]
    fn companion_camera_override_roundtrip() {
        let path = repo_root().join("scenes/combat_verify.rhai");
        let text = std::fs::read_to_string(path).unwrap();
        let cam = parse_companion_camera(&text).expect("combat_verify 应声明 hero_cam 覆盖");
        assert_eq!(cam, [-58.0, 17.0, 5.8]);
        let patched = patch_companion_camera(&text, [-45.0, 20.0, 6.5]).unwrap();
        assert_eq!(parse_companion_camera(&patched), Some([-45.0, 20.0, 6.5]));
        // 没有覆盖时保持原样
        assert_eq!(
            patch_companion_camera("fn on_start() {}", [0.0, 0.0, 1.0]).unwrap(),
            "fn on_start() {}"
        );
    }
}
