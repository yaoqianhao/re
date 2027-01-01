//! `r3e-opening` 入口：开场序列工具的命令行壳，逻辑全部在 `r3e_opening` 库里。

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(r3e_opening::run(&args));
}
