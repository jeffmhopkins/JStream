//! `cargo xtask`: repository automation.
//!
//! Docs: docs/ARCHITECTURE.md#repo-layout, docs/process/docs.md, docs/ARCHITECTURE.md#packaging, docs/adr/0095-browser-helper-on-linux.md, apps/jstream-daemon/README.md#receiver-e2e, xtask/perf/README.md#runner, xtask/perf/README.md#scenes, xtask/perf/README.md#thresholds, xtask/perf/README.md#models

#![forbid(unsafe_code)]
#![allow(
    clippy::print_stderr,
    reason = "xtask is a command-line tool; stderr is its UI"
)]

mod appimage;
mod browser_linux;
mod dist;
mod dist_linux;
mod docs;
mod e2e_stream;
mod governance;
mod lint_deps;
mod perf;

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    match args.first().map(String::as_str) {
        Some("browser-linux") => match browser_linux::run(&args[1..], &root) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("xtask browser-linux: {e:#}");
                ExitCode::from(2)
            }
        },
        Some("dist") => match dist::run(&args[1..], &root) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("xtask dist: {e:#}");
                ExitCode::from(2)
            }
        },
        Some("dist-linux") => match dist_linux::run(&args[1..], &root) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("xtask dist-linux: {e:#}");
                ExitCode::from(2)
            }
        },
        Some("docs") => match docs::run(&args[1..], &root) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("xtask docs: {e:#}");
                ExitCode::from(2)
            }
        },
        Some("e2e-stream") => match e2e_stream::run(&args[1..], &root) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("xtask e2e-stream: {e:#}");
                ExitCode::from(2)
            }
        },
        Some("governance") => match governance::run(&args[1..], &root) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("xtask governance: {e:#}");
                ExitCode::from(2)
            }
        },
        Some("lint-deps") => match lint_deps::run(&args[1..], &root) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("xtask lint-deps: {e:#}");
                ExitCode::from(2)
            }
        },
        Some("perf") => match perf::run(&args[1..], &root) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("xtask perf: {e:#}");
                ExitCode::from(2)
            }
        },
        Some("perf3d") => match perf::models::run(&args[1..], &root) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("xtask perf3d: {e:#}");
                ExitCode::from(2)
            }
        },
        _ => {
            eprintln!("usage: cargo xtask <command>\n\ncommands:");
            for (name, what) in [
                (
                    "browser-linux",
                    "the Linux browser helper's folder (ADR-0095): [--out <dir>] [--debug]",
                ),
                (
                    "dist",
                    "the portable Windows zip (ADR-0020): [--ui-dir <dir>] [--out <dir>]",
                ),
                (
                    "dist-linux",
                    "the Linux desktop app's .deb (ADR-0141): [--ui-dir <dir>] [--out <dir>]",
                ),
                (
                    "docs check",
                    "check the docs (docs/process/docs.md): [--all] lists every warning",
                ),
                (
                    "docs generate",
                    "write the generated blocks: record status banners, the record index, the reference pages, the crate map",
                ),
                (
                    "docs for",
                    "the rules that govern a file: <repo-relative path>",
                ),
                (
                    "docs strip",
                    "remove retired @doc and @section blocks, as a merge may bring them back",
                ),
                (
                    "e2e-stream",
                    "stream and record to a local ffmpeg RTMP server and probe it (Linux, macOS): [--openh264 <library>] [-- <test filters>]",
                ),
                (
                    "governance",
                    "governance changes since a base (R-GOV-001): --base <rev> [--event <json>]",
                ),
                (
                    "lint-deps",
                    "crate layering, unsafe declarations, links= allowlist, workspace deps",
                ),
                (
                    "perf",
                    "the perf suite: stress scenes read through profile.get (xtask/perf/README.md)",
                ),
                (
                    "perf3d",
                    "the 3D benchmark: a generated model scene through its rendering switches (xtask/perf/README.md#models)",
                ),
            ] {
                eprintln!("  {name:<15} {what}");
            }
            ExitCode::from(2)
        }
    }
}
