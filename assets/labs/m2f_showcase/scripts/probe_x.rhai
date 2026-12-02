// 位移探针：前半程 x=-5,y=0，后半程 x=-2,y=0（只动 x）
fn on_start() {
    camera(-1.0, 1.6, 5.5, -5.0, 1.2, 0.0);
}

fn on_update(dt) {
    let f = frame();
    let x = -5.0;
    if f > 30 { x = -2.0; }
    set_pos("TwinSword_Walk", x, 0.0, 0.0);
    if f == 31 {
        let p = get_pos("TwinSword_Walk");
        log("PROBE_X set=-2.0 read=" + p[0].to_string());
    }
}
