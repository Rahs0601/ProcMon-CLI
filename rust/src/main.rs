#![forbid(unsafe_code)]

//! Thin binary entrypoint for `procmon-rs`.

fn main() {
    let code = procmon_rs::cli::run();
    std::process::exit(code);
}
