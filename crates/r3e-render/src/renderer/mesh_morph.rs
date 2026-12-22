//! [`MeshMorph`] 的剔除外扩计算（扩展三十六 ~ 三十八）。
//!
//! 单独成文件不是为了「换个地方放」，而是 `mesh_cache.rs` 已贴着 800 行上限：
//! 形变表的登记逻辑在那里，形变界的算法在这里，两边互不依赖，拆开后都能读。

use super::mesh_cache::MeshMorph;

impl MeshMorph {
    /// 剔除前要给世界包围盒外扩多少（世界单位）。
    ///
    /// `peak_weight` 取当前各形状权重的绝对值最大值 —— 权重**不做 clamp**（夸张表情
    /// 可以写 2.0，反向表情可以写负值），所以外扩量必须按当前值算，不能写死 1.0。
    /// `scale` 取实例世界矩阵三条轴的缩放模长最大值（非等比缩放下要按最大那条算）。
    ///
    /// 这是**网格级粗界**（按最长的那个形状算）：不知道实例权重分布时用它。
    /// 知道权重时优先用 [`MeshMorph::cull_inflate_weights`]。
    pub fn cull_inflate(&self, peak_weight: f32, scale: f32) -> f32 {
        // 取绝对值：位移方向可能与 +Z 相反，但盒要往两边撑一样多。
        let peak_weight = peak_weight.abs();
        if !self.max_displacement.is_finite()
            || !scale.is_finite()
            || self.max_displacement <= 0.0
            || peak_weight <= 0.0
            || scale <= 0.0
        {
            return 0.0;
        }
        self.max_displacement * peak_weight * scale
    }

    /// 扩展三十八：按**逐实例权重**算外扩量（世界单位）。
    ///
    /// `Σ |w_t| × displacement_t × scale`：小权重的高位移形状不再连累整个包围盒，
    /// 「只眨一下眼」的实例只外扩眨眼那点量。权重与位移都是绝对值参与 —— 反向
    /// 形变同样会把顶点推出静止盒，方向不影响「推多远」。
    ///
    /// 非有限权重按 0 处理（与着色器「非法权重当 0」的口径一致），累计超界时也
    /// 只返回有限值：剔除余量宁可偏大，绝不允许 NaN 把整个视锥判定污染成「全剔除」。
    pub fn cull_inflate_weights(
        &self,
        weights: &[f32; r3e_core::MAX_MORPH_TARGETS],
        scale: f32,
    ) -> f32 {
        if !scale.is_finite() || scale <= 0.0 {
            return 0.0;
        }
        let mut total = 0.0f32;
        for (index, weight) in weights
            .iter()
            .enumerate()
            .take(self.max_displacements.len())
        {
            if index as u32 >= self.count {
                break;
            }
            let displacement = self.max_displacements[index];
            if !weight.is_finite() || !displacement.is_finite() || displacement <= 0.0 {
                continue;
            }
            total += weight.abs() * displacement;
        }
        let inflate = total * scale;
        if inflate.is_finite() {
            inflate.max(0.0)
        } else {
            // 权重夸张到把 f32 顶炸：一律外扩到无穷（fail-open，宁多画不少画）。
            // 绝不能退成 0 —— 那会让「本该被外扩的实例」按静止盒判定而被误剔除。
            f32::MAX
        }
    }
}
