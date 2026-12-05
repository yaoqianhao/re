// 判定 set_pos 是否影响渲染：整个过程中把实体固定在 X 常量上
fn on_start() {
    camera(-1.0, 1.6, 6.5, -4.0, 1.0, 0.0);
}

fn on_update(dt) {
    set_pos("TwinSword_Walk", FIXED_X, 0.0, 0.0);
}
