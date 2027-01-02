use std::env;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // 未优化的 main 在解析参数前就可能耗尽 MSVC 默认的 1 MiB 栈。
    // 只提高主程序的预留量，保留链接器默认的初始提交量。
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        && env::var("PROFILE").as_deref() == Ok("debug")
        && env::var("OPT_LEVEL").as_deref() == Ok("0")
    {
        println!("cargo:rustc-link-arg-bin=Better-CUI=/STACK:8388608");
    }
}
