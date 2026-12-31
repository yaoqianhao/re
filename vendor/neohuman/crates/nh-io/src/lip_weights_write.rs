//! GLB 侧的唇骨权重重塑入口。
//!
//! 工作台在内存里加载资产时会对蒙皮跑 `nh_face::reshape_lip_weights`，导出再
//! 把权重写回 GLB。r3e-studio 不经过工作台的 SkeletalMesh 常驻内存，所以这里
//! 把「导入 → 重塑唇骨权重 → 写回 JOINTS_0/WEIGHTS_0」封成一次性入口，供预览
//! 预处理与烘焙管线共同调用。
//!
//! 典型修复对象是 `assets/humanbase/male/humanbase_male.glb`：它是在嘴裂环上限还是
//! 96 点时导出的旧包，`reshape_lip_weights` 当时因男基座嘴环有 136 点而退回唇角骨
//! 定中心，六根唇骨权重整块落到了下巴上。修好上限后在这里重跑一次即可归位。

use crate::glb::GlbFile;
use crate::{import_glb, patch_skin_weights_in_place, ImportOptions};
use nh_core::Result;
use nh_face::LipReshapeReport;

/// 对 `file` 执行唇骨权重重塑；仅当确有顶点被改写时写回 JOINTS_0/WEIGHTS_0。
///
/// 幂等：对已经重塑过的资产再跑一次，得到的仍是同一组唇区权重（`adjusted` 可能仍
/// 非零，因为函数会按嘴环重新归一化；结果稳定）。调用方若关心开销，可按资产是否
/// 可能带旧权重来跳过。
pub fn apply_lip_weights(file: &mut GlbFile) -> Result<LipReshapeReport> {
    let options = ImportOptions {
        import_animations: false,
        ..ImportOptions::default()
    };
    let mut asset = import_glb(file, options)?;
    let report = nh_face::reshape_lip_weights(&mut asset.mesh, &asset.skeleton);
    if report.adjusted > 0 {
        let names: Vec<String> = asset
            .skeleton
            .bones()
            .iter()
            .map(|bone| bone.name.clone())
            .collect();
        patch_skin_weights_in_place(file, &asset.mesh.lod0().weights, &names)?;
    }
    Ok(report)
}
