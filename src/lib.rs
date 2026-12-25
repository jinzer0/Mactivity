//! Shared monitoring contracts; collection and presentation live in separate modules.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
compile_error!("Mactivity supports only Apple Silicon macOS (aarch64-apple-darwin).");

pub mod apps;
pub mod mac_status;
pub mod metrics;
pub mod power;
pub mod sampling;
pub mod system;
