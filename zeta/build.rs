// Windows reserves 1 MiB for the main stack where Linux gives 8 MiB. Nested
// completion functions need more than that in an unoptimized build.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let is = |key: &str, value: &str| std::env::var(key).is_ok_and(|v| v == value);
    if is("CARGO_CFG_TARGET_OS", "windows") {
        let arg = if is("CARGO_CFG_TARGET_ENV", "msvc") {
            "/STACK:8388608"
        } else {
            "-Wl,--stack,8388608"
        };
        println!("cargo::rustc-link-arg-bins={arg}");
    }
}
