//! Media probing using FFprobe.
//!
//! Thin backend shim over the shared [`zef_media::probe`] module: the
//! transcoder service parses the very same JSON, so the types live in one
//! place. This wrapper only maps the shared error type onto [`ApiError`].

use crate::error::{ApiError, ApiResult};
use std::path::Path;

pub use zef_media::probe::{MediaProbe, scaled_dimensions};

pub async fn probe(ffprobe: &str, path: &Path) -> ApiResult<MediaProbe> {
    zef_media::probe::probe(ffprobe, path).await.map_err(ApiError::from)
}
