//! Minimal Linux P2 login control plane for the Docker headed-Linux QQ unit.
//!
//! The crate is intentionally isolated from the Windows named-pipe daemon
//! stack. It reuses only the shared login state model (`caligo-model::login`)
//! and keeps one container per configured QQ account.

pub mod config;
pub mod control;
pub mod http;
pub mod inspect;
pub mod journal;
pub mod management;
pub mod manifest;
#[cfg(unix)]
pub mod p3;
pub mod proxy;
#[cfg(unix)]
pub mod relay;
pub mod ui;

#[cfg(unix)]
pub mod ipc;

pub const CORE_BUILD: &str = concat!("caligo-linux ", env!("CARGO_PKG_VERSION"));
