//! 导入期 morph 计数（方案 §4.6 的「唯一出口数字」）。
//!
//! 起这个文件的理由与 `gltf_morph.rs` 同：导入期以前只有 `log::warn!`，没有任何
//! 机读数字，「静默降级」在自动化里永远看不见。这里把「本该有、被丢了」的量集中成
//! 一份结构，让 `--dump-asset`、资产告警与运行期探针行三处读同一份口径。
//!
//! 计数口径（方案 §4.6 约定三）：
//!
//! * `dropped()` = 形状被截 + primitive 被补 + 通道被丢，**只此一个总和**；
//! * `targets_truncated` 只在真超过 [`r3e_core::MAX_MORPH_TARGETS`] 时递增，
//!   未超限时必须为 0；
//! * `primitives_padded` 记「primitive 数」而不是补出来的顶点数 —— 形状缺某个
//!   通道按 0 补齐是规范内的常态，不计数；
//! * 运行期的表满 / 实例表满另有字段（方案 §5），**不得**加进这里。

/// 一个资产导入期与 morph 有关的全部计数。
///
/// 字段全部是「累计数」而非比率：同一份资产重复导入（多节点引用同一 mesh）时按
/// 每次导入累加，与 `AssetEntry::meshes` 的「一个节点一份网格」口径一致。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MorphImportStats {
    /// 带 `targets` 的网格数（形状数为 0 的网格不计数）。
    pub meshes: u32,
    /// 各网格 target 数之和（截断前）。
    pub targets_seen: u32,
    /// 实际登记的形状数（每网格 ≤ `MAX_MORPH_TARGETS`）。
    pub targets_kept: u32,
    /// 超引擎上限被丢掉的形状数。
    pub targets_truncated: u32,
    /// 同 mesh 各 primitive 目标数不一致、按 0 补齐的 primitive 数。
    pub primitives_padded: u32,
    /// `weights` 通道总数（含 pointer 产出的通道）。
    pub channels_seen: u32,
    /// 真正转换成权重轨的通道数。
    pub channels_kept: u32,
    /// 长度不符 / 目标数取不到 / 缺切线而整条丢弃的通道数。
    pub channels_skipped: u32,
    /// 由 `KHR_animation_pointer` 产出的通道数（P2 之前恒 0）。
    pub pointer_channels: u32,
    /// 形变取景盒（方案 §4.2.7）：全资产各网格按默认权重形变后的 AABB **并集**。
    ///
    /// 之所以在资产级再存一份而不是让 dump 去遍历 `meshes`：`--dump-asset` 的 morph
    /// 段只拿到本结构（形状 / 通道 / 片段都在这里），R1 的取景也从同一段解析。
    pub frame_aabb: Option<([f32; 3], [f32; 3])>,
    /// 被截断 / 补齐的网格明细，供**唯一一条**告警使用。
    ///
    /// 形如 `P(primitives=2, targets=1/2)`。不做计数断言，只保证告警里能指认是哪个
    /// 网格；明细超过 4 条时告警只列前 4 条 + 总数（144 网格的资产否则会刷一屏）。
    pub notes: Vec<String>,
}

impl MorphImportStats {
    /// 唯一出口数字：任何「本应生效却被丢」的形状 / 通道 / 补齐之和。
    pub fn dropped(&self) -> u32 {
        self.targets_truncated + self.primitives_padded + self.channels_skipped
    }

    /// `--dump-asset` 的 morph 段（方案 §4.6 约定二的第一个出口）。
    ///
    /// 形不成段时返回空串（无形状、无权重片段、无丢弃的资产不该多出四行）。
    /// 片段行固定写成 `"名字"  X.XXs  N 条权重轨 / M 关键帧`：R1 的
    /// `parse_morph_clips` 与 `parse_anim_duration` 按这个形状读，改格式要一起改。
    pub fn render_section(&self, clips: &[r3e_core::MorphClip]) -> String {
        use std::fmt::Write as _;
        if self.meshes == 0 && clips.is_empty() {
            return String::new();
        }
        let mut out = String::from("\n形变（morph）计数:\n");
        let _ = writeln!(
            out,
            "   {} 个网格 / 形状 {} 个（见 {}，截断 {}）  primitive 补齐 {}  dropped={}",
            self.meshes,
            self.targets_kept,
            self.targets_seen,
            self.targets_truncated,
            self.primitives_padded,
            self.dropped()
        );
        let _ = writeln!(
            out,
            "   weights 通道: 见 {} / 留 {} / 丢 {}  pointer 通道 {}",
            self.channels_seen, self.channels_kept, self.channels_skipped, self.pointer_channels
        );
        if !self.notes.is_empty() {
            let _ = writeln!(out, "   补齐明细: {}", self.notes.join("、"));
        }
        // 取景盒（方案 §4.2.7）：R1 的 `parse_aabb` 按「形变取景盒」前缀取数，
        // 与其它 AABB 行取并集；改前缀要一起改 `r1_modules/geom.rs`。
        if let Some((min, max)) = self.frame_aabb {
            let _ = writeln!(
                out,
                "   形变取景盒 min: ({:.4}, {:.4}, {:.4})",
                min[0], min[1], min[2]
            );
            let _ = writeln!(
                out,
                "   形变取景盒 max: ({:.4}, {:.4}, {:.4})  尺寸: ({:.4}, {:.4}, {:.4})",
                max[0],
                max[1],
                max[2],
                max[0] - min[0],
                max[1] - min[1],
                max[2] - min[2]
            );
        }
        if !clips.is_empty() {
            let _ = writeln!(out, "   权重片段:");
            for clip in clips {
                let keys = clip.key_count();
                let targets = clip.target_count();
                let _ = writeln!(
                    out,
                    "     \"{}\"  {:.2}s  {} 条权重轨 / {keys} 关键帧（覆盖 {targets} 个目标）",
                    clip.name,
                    clip.duration,
                    clip.track_count()
                );
            }
        }
        out
    }

    /// 记一个带形状的网格（`seen` = 截断前目标数，`kept` = 实际登记数）。
    pub fn record_mesh(&mut self, seen: u32, kept: u32) {
        if seen == 0 {
            return;
        }
        self.meshes += 1;
        self.targets_seen += seen;
        self.targets_kept += kept;
        self.targets_truncated += seen.saturating_sub(kept);
    }

    /// 记一次 primitive 目标数不一致。
    ///
    /// `padded` = 该网格里目标数少于最大值的 primitive 个数（不是补出来的顶点数），
    /// `primitives` = 该网格的 primitive 总数，`min` / `max` = 目标数的两端。
    pub fn record_padded(
        &mut self,
        mesh_name: &str,
        primitives: usize,
        padded: u32,
        min: u32,
        max: u32,
    ) {
        self.primitives_padded += padded;
        self.notes.push(format!(
            "{mesh_name}(primitives={primitives}, targets={min}/{max})"
        ));
    }

    /// 记一次形变取景盒（多网格资产按并集累加）。
    pub fn record_frame_aabb(&mut self, min: [f32; 3], max: [f32; 3]) {
        self.frame_aabb = Some(match self.frame_aabb {
            None => (min, max),
            Some((lo, hi)) => (
                [lo[0].min(min[0]), lo[1].min(min[1]), lo[2].min(min[2])],
                [hi[0].max(max[0]), hi[1].max(max[1]), hi[2].max(max[2])],
            ),
        });
    }

    /// 记一条被丢弃的通道明细（供唯一告警指认「哪条、差多少」）。
    ///
    /// 方案 §4.6 约定二：通道级丢弃**不再各打一条 `log::warn!`**，而是把明细攒进
    /// [`Self::notes`]，由 [`Self::warn_if_dropped`] 打恰好一条（否则一条动画里几条坏
    /// 通道就是几条告警，`MorphStressTest` 那类资产直接刷屏）。
    pub fn record_channel_skipped(&mut self, detail: String) {
        self.channels_skipped += 1;
        self.notes.push(detail);
    }

    /// `dropped > 0` 时打**恰好一条**告警：带资产名与三类计数，不逐网格刷屏。
    ///
    /// 方案 §4.6 约定二：禁止只计数不告警，也禁止每帧 / 每网格刷屏。
    pub fn warn_if_dropped(&self, asset: &str) {
        if self.dropped() == 0 {
            return;
        }
        let shown: Vec<&str> = self.notes.iter().take(4).map(String::as_str).collect();
        let more = self.notes.len().saturating_sub(shown.len());
        let detail = if self.notes.is_empty() {
            String::new()
        } else if more > 0 {
            format!("；明细：{} 等 {} 处", shown.join("、"), self.notes.len())
        } else {
            format!("；明细：{}", shown.join("、"))
        };
        log::warn!(
            "glTF: `{asset}` 的 morph 有丢弃（dropped={}）：形状截断 {} / primitive 补齐 {} / 通道丢弃 {}{detail}",
            self.dropped(),
            self.targets_truncated,
            self.primitives_padded,
            self.channels_skipped
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 取景盒按并集累加：多网格资产里任一网格的形变都要落进取景范围。
    #[test]
    fn frame_aabb_accumulates_as_union() {
        let mut stats = MorphImportStats::default();
        assert_eq!(stats.frame_aabb, None, "没有网格时不该凭空有盒");
        stats.record_frame_aabb([0.0, 0.0, 0.0], [1.0, 2.0, 0.0]);
        stats.record_frame_aabb([-1.0, 0.5, 0.0], [0.0, 3.0, 1.0]);
        assert_eq!(
            stats.frame_aabb,
            Some(([-1.0, 0.0, 0.0], [1.0, 3.0, 1.0])),
            "逐轴取 min / max"
        );
    }

    /// dump 段里取景盒行的前缀是 R1 `parse_aabb` 的契约，改字面量必须同时改那侧。
    #[test]
    fn dump_section_prints_frame_aabb_lines() {
        let mut stats = MorphImportStats::default();
        stats.record_mesh(1, 1);
        stats.record_frame_aabb([-1.5, 0.0, 0.0], [1.5, 2.0, 0.5]);
        let text = stats.render_section(&[]);
        assert!(
            text.contains("形变取景盒 min: (-1.5000, 0.0000, 0.0000)"),
            "{text}"
        );
        assert!(
            text.contains(
                "形变取景盒 max: (1.5000, 2.0000, 0.5000)  尺寸: (3.0000, 2.0000, 0.5000)"
            ),
            "{text}"
        );
    }
}
