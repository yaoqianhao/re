// 只回答一个问题：实体被 set_pos 移动后，角色的骨骼网格绘制位置是否跟着走。
// 相机固定不动（对准出生点），第 40 帧起把实体从 x=-5.6 移到 x=-2.0 再移到 x=2.0。
// 若网格跟随 → 第 120 帧角色应在画面右侧（甚至出画）；若网格不跟随 → 三帧画面里角色位置完全一致。
fn on_start() {
    camera(-8.8, 2.6, 5.0, -5.6, 1.0, 0.0);
    log("CAMFIX start pos=" + get_pos("TwinSword_Walk")[0].to_string());
}

fn on_update(dt) {
    let f = frame();
    let x = -5.6;
    if f >= 40 { x = -2.0; }
    if f >= 90 { x = 2.0; }
    set_pos("TwinSword_Walk", x, 0.0, 0.0);
    if f % 20.0 == 0.0 {
        let p = get_pos("TwinSword_Walk");
        log("CAMFIX f=" + f.to_string() + " set=" + x.to_string() + " read=" + p[0].to_string());
    }
}
