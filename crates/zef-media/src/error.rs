//! Error type for probing and preparation.

use std::fmt;

#[derive(Debug)]
pub enum MediaError {
    /// The controlling task was cancelled (or stopped) while preparing.
    Cancelled,
    /// FFmpeg/FFprobe or the surrounding pipeline failed; the message is
    /// user-facing (it ends up in the job's error column).
    External(String),
    Io(std::io::Error),
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MediaError::Cancelled => write!(f, "Task cancelled"),
            MediaError::External(m) => write!(f, "{m}"),
            MediaError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for MediaError {}

impl From<std::io::Error> for MediaError {
    fn from(e: std::io::Error) -> Self {
        MediaError::Io(e)
    }
}
