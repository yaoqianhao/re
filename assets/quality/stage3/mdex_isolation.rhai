// 只给 left 材质加呼吸，right 保持静态 —— 验证静态相同但名字不同的材质互不干扰。
fn on_update(dt) {
    set_material_channel_speed("left", 0, 40.0, 3.0);
}
