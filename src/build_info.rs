//! Build identity constants baked in by `build.rs`, shared across core, ops, daemon, ui and cli.

/// Git identity baked in by build.rs — `unknown` when git or a repo
/// was absent at build time, which every consumer reads as "cannot
/// tell", never as zero.
pub const BUILD_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const BUILD_COMMIT: &str = env!("CADENCE_BUILD_COMMIT");
/// The full build id `cadence --version` prints (`0.1.0+<sha>`, the
/// same concat main.rs gives clap).
pub const BUILD_ID: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("CADENCE_BUILD_COMMIT"));
pub const BUILD_TIME: &str = env!("CADENCE_BUILD_TIME");
pub const BUILD_REMOTE: &str = env!("CADENCE_BUILD_REMOTE");
pub const BUILD_ROOT: &str = env!("CADENCE_BUILD_ROOT");
