//! `KHR_node_visibility` 的**动画**通道（`KHR_animation_pointer` → `visible`）。
//!
//! 静态可见性走 [`crate::Node`] 的 `visible` 字段（导入时就把祖先链乘完，见
//! `NodeAsset::visible`）；这里只处理「被动画驱动的那一个节点」：
//! `CubeVisibility` / `LightVisibility` 各一条
//! `/nodes/5/extensions/KHR_node_visibility/visible`，11 个关键帧、0.5s 一翻。
//!
//! **只支持 STEP**。`KHR_animation_pointer` 规定布尔属性的采样器必须是 `STEP`；
//! 万一作者写了别的插值，布尔量也没法「插一半」，所以这里按「取左侧值」处理，
//! 不做线性近似 —— 那会让 `0 → 1` 的中间值变成 `0.37` 再被 `!= 0` 判成可见，
//! 跳变时刻反过来偏早半帧。

/// 可见性关键帧。值是布尔，不是浮点：规范里该属性就是 `boolean`。
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VisibilityKey {
    pub time: f32,
    pub visible: bool,
}

/// 一条节点可见性动画轨道。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VisibilityTrack {
    /// 被驱动节点在资产 `AssetEntry::nodes` 里的下标（= glTF 节点下标）。
    pub node_index: u32,
    pub keys: Vec<VisibilityKey>,
}

impl VisibilityTrack {
    /// 轨道时长（最后一个关键帧的时刻）。
    pub fn duration(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// STEP 采样：取不晚于 `t` 的**最后一个**关键帧的值。
    ///
    /// 边界约定与其他轨道一致 —— 恰好落在关键帧时刻上取该帧的值（左侧值），
    /// 所以 `t = 0.5` 拿到的是第 1 帧（`false`），而不是把它算进前一区间。
    pub fn sample(&self, t: f32) -> Option<bool> {
        if self.keys.is_empty() {
            return None;
        }
        // 递减找第一个 `time <= t`：关键帧数很少（样例 11 个），线性扫描比二分更省分支。
        let mut picked = self.keys[0].visible;
        for k in &self.keys {
            if k.time <= t {
                picked = k.visible;
            } else {
                break;
            }
        }
        Some(picked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(values: &[(f32, bool)]) -> VisibilityTrack {
        VisibilityTrack {
            node_index: 5,
            keys: values
                .iter()
                .map(|(time, visible)| VisibilityKey {
                    time: *time,
                    visible: *visible,
                })
                .collect(),
        }
    }

    #[test]
    fn sample_holds_left_value_until_next_key() {
        let t = track(&[(0.0, true), (0.5, false), (1.0, true)]);
        // 左闭右开：0.5 这一刻已经翻成 false，不能还报 true。
        assert_eq!(t.sample(0.0), Some(true));
        assert_eq!(t.sample(0.49), Some(true));
        assert_eq!(t.sample(0.5), Some(false));
        assert_eq!(t.sample(0.99), Some(false));
        assert_eq!(t.sample(1.0), Some(true));
        // 末帧之后钳制在末值（循环时由实例回卷，不靠这里外插）。
        assert_eq!(t.sample(9.0), Some(true));
    }

    #[test]
    fn sample_before_first_key_uses_first_value() {
        let t = track(&[(1.0, false), (2.0, true)]);
        assert_eq!(t.sample(0.0), Some(false), "首帧之前取首值，不能凭空可见");
        assert_eq!(t.duration(), 2.0);
        assert_eq!(VisibilityTrack::default().sample(0.0), None);
    }
}
