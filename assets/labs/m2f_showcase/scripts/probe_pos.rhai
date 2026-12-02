fn on_start() {
    camera(-8.0, 2.4, 5.2, -5.4, 0.9, 0.0);
}

fn on_update(dt) {
    let f = frame();
    let p = get_pos("TwinSword_Walk");
    let x = p[0];
    let gh = ground_h(x);
    if x < 7.6 {
        x = x + 0.01;
        gh = ground_h(x);
        set_pos("TwinSword_Walk", x, gh, p[2]);
    }
    if f % 120 == 0 {
        let e = get_pos("TwinSword_Walk");
        let r = get_pos("TwinSword_Walk/root");
        let pv = get_pos("TwinSword_Walk/root/pelvis");
        let fl = get_pos("TwinSword_Walk/root/pelvis/thigh_l/calf_l/foot_l");
        let l1 = "POS f=" + f.to_string();
        l1 += " ent_y=" + e[1].to_string();
        l1 += " ground=" + gh.to_string();
        log(l1);
        let l2 = "POS2 root_y=" + r[1].to_string();
        l2 += " pelvis_y=" + pv[1].to_string();
        l2 += " footL_y=" + fl[1].to_string();
        log(l2);
    }
}

fn ground_h(x) {
    let tb = [
    0.0000, 0.0000, 0.0000, 0.0000, 0.0000, 0.0000, 0.0000, 0.0000,
    0.0000, 0.0000, 0.0000, 0.1000, 0.2333, 0.3667, 0.5000, 0.5000,
    0.5000, 0.5000, 0.5000, 0.5000, 0.5000, 0.5000, 0.5000, 0.6166,
    0.7331, 0.8497, 0.9663, 1.0829, 1.1995, 1.3160, 1.4326, 1.5492,
    1.6658, 1.7824, 1.8989, 1.8989, 1.8989, 1.8989, 1.8989, 1.7546,
    1.6102, 1.4659, 1.3216, 1.1772, 1.0329, 0.8886, 0.7442, 0.7442,
    0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442,
    0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442,
    0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442,
    0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442,
    0.7442
    ];
    if x <= -6.0 { return 0.0; }
    if x >= 14.0 { return 0.7442; }
    let u = (x + 6.0) / 0.25;
    let i = u.to_int();
    if i < 0 { i = 0; }
    if i > 79 { i = 79; }
    let fr = u - i.to_float();
    tb[i] + (tb[i + 1] - tb[i]) * fr
}
