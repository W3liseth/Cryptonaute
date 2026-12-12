//! Implémentation Windows : service SCM, WireGuardNT et named pipe.

pub mod install;
mod net;
mod pipe;
pub mod service;
pub mod tunnel;
mod wfp;

pub use tunnel::TunnelManager;
