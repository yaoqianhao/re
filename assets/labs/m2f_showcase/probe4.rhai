fn on_start() {
    let ns = names();
    let i = 0;
    while i < len(ns) {
        let n = "" + ns[i];
        if n.contains("thigh") || n.contains("calf") || n.contains("foot") || n.contains("root") || n.contains("pelvis") || n.contains("Mannequin") { log("N " + n); }
        i = i + 1;
    }
}
fn on_update(dt) {}