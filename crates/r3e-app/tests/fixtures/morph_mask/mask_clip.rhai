//! 扩展四十探针：逐实例形状掩码。
//!
//! 同一个网格 `Octa` 挂 8 个形状，脚本用掩码决定「这个实例能看见哪几个」。
//! 掩码与「权重置 0」的区别在这里显形：被掩码挡住的形状**权重还在**，
//! 只是不参与形变。

//! 掩码在范围内写整块：8 个形状全开（255），读回来必须原样 255。
//!
//! 越界位（旧的 `0xFFFF` 写法）现在会被 `morph_mask_set` 整次拒绝并报错，
//! 脚本错误在截图流程里拿不到日志行，所以那条语义由 `r3e-script/tests/morph_mask_api.rs`
//! 与 `r3e-core` 的掩码单测钉住；这里只验「范围内的写一路到设备侧不变形」。
fn on_start() {
    let effective = morph_mask_set("Octa", 255);
    log("mask = " + morph_mask("Octa") + " effective = " + effective
        + " count = " + morph_count("Octa"));
}

fn on_update(dt) {}
