//! 已由资产作者预滤波的全局环境光，不重复做 GGX 卷积。
use super::{Cubemap, PrefilteredEnv, Sh9, MAX_SPECULAR_MIPS};

#[derive(Debug, Clone, PartialEq)]
pub struct AssetIbl {
    pub map: PrefilteredEnv,
    /// 已经卷积的辐照度；传统 Sh9 输入是辐亮度，上传前要消除重复卷积。
    pub irradiance: Sh9,
    pub rotation: glam::Quat,
    pub intensity: f32,
}
impl PrefilteredEnv {
    /// 允许省略粗糙度 1 以下不再需要的小尺寸尾层。
    pub fn from_mips(mips: Vec<Cubemap>) -> Option<Self> {
        let size = mips.first()?.face_size();
        if mips.len() > MAX_SPECULAR_MIPS as usize
            || mips
                .iter()
                .enumerate()
                .any(|(i, m)| m.face_size() != size >> i)
        {
            return None;
        }
        // 只给了 mip 链（外部/资产路径）：漫反射层留空，调用方退回 SH 解析路径，
        // 与改动前行为一致——这条路径不该被强制付 2048 样本的卷积成本。
        Some(Self {
            mips,
            lambertian: None,
            sheen: None,
        })
    }
}
#[test]
fn rejects_inconsistent_mips() {
    let base = PrefilteredEnv::black(8, 1).base().clone();
    assert!(PrefilteredEnv::from_mips(vec![]).is_none());
    assert!(PrefilteredEnv::from_mips(vec![base.clone(), base]).is_none());
}
