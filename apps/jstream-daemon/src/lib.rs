//! `jstream-daemon`'s library: the engine wiring the daemon binary serves (`live`),
//! exposed so the integration tests build the daemon's own live engine on the platform
//! fakes instead of a copy of it. The binary (`main.rs`) is the daemon itself: the
//! command line, the token, logs, crash reports and the server. Nothing else depends on
//! this library; like every host, the daemon only wires the engine to its interfaces.
//!
//! Docs: docs/ARCHITECTURE.md#shape, docs/ARCHITECTURE.md#crate-map, apps/jstream-daemon/README.md#purpose, apps/jstream-daemon/README.md#map, docs/DECISIONS.md#D-050, docs/DECISIONS.md#D-001, docs/SECURITY-MODEL.md#server, apps/jstream-daemon/README.md#receiver-e2e

#![forbid(unsafe_code)]

pub mod live;
