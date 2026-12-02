fn on_start() {
    text_add("dbg", "HELLO r3e 12345", 30.0, 120.0, 40.0, 1.0, 1.0, 1.0);
    log("DBG text_count=" + text_count().to_string());
    log("DBG keys=" + text_keys().join(","));
    log("DBG enabled=" + text_enabled().to_string());
}

fn on_update(dt) {
    let f = frame();
    if f % 10 == 0 {
        let a = "DBG f=" + f.to_string();
        let b = a + " tc=" + text_count().to_string();
        let c = b + " en=" + text_enabled().to_string();
        log(c);
        log("DBG content=" + text_content("dbg"));
    }
}
