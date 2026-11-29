//! Build script: gives a `wasm32` build an 8 MiB stack, since the unoptimised debug
//! build overflows the linker's 1 MiB default on connect.
//! Docs: crates/jstream-ui/README.md#build

fn main() {
    if std::env::var("TARGET").is_ok_and(|t| t.starts_with("wasm32")) {
        println!("cargo:rustc-link-arg=-zstack-size=8388608");
    }
}
