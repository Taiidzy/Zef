//! Media logic shared by the Zef backend and the standalone transcoder.
//!
//! Import-time HLS preparation must produce byte-identical packages whether
//! the FFmpeg process runs inside the backend (local mode) or on the external
//! transcoder service (remote mode). Keeping the probe parsing and the
//! preparation pipeline in one crate is what makes that guarantee structural
//! instead of aspirational.

pub mod error;
pub mod prep;
pub mod probe;

pub use error::MediaError;
