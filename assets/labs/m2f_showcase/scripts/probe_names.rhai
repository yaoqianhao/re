fn on_start() {
    camera(-1.0, 1.6, 5.5, -5.0, 1.2, 0.0);
    let ns = names();
    log("NAMES n=" + ns.len().to_string());
    for n in ns {
        let p = get_pos(n);
        let l = "  NODE " + n + " @ ";
        l += p[0].to_string() + "," + p[1].to_string() + "," + p[2].to_string();
        log(l);
    }
    log("TERRAIN x=-5=" + terrain_sample(-5.0, 0.0).to_string()
        + " x=-2.5=" + terrain_sample(-2.5, 0.0).to_string()
        + " x=0=" + terrain_sample(0.0, 0.0).to_string()
        + " x=4=" + terrain_sample(4.0, 0.0).to_string());
}

fn on_update(dt) {
    set_pos("TwinSword_Walk", 30.0, 0.0, 0.0);
}
