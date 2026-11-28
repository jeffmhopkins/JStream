//! Gives the web UI's WebAssembly a larger stack than the linker's 1 MiB default.
//!
//! An unoptimised build (trunk's `ui-dev` profile, which the e2e tests run) keeps every
//! view's state in large stack frames, and mounting the whole studio after a connect
//! ran past 1 MiB (#1877): the page then fails with "memory access out of bounds". A
//! link argument from here survives a `RUSTFLAGS` that CI sets, which a `.cargo` config's
//! `rustflags` would not.
//!
//! Docs: crates/jstream-ui/README.md#design

/// 4 MiB: four times the default, still a small part of the page's memory.
const STACK_BYTES: u32 = 4 * 1024 * 1024;

fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.starts_with("wasm32") {
        println!("cargo:rustc-link-arg-bins=-zstack-size={STACK_BYTES}");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
