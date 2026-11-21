//! Mapping of filesystem paths between qBittorrent and Zef.
//!
//! `save_path` and `content_path` are reported by qBittorrent and describe the
//! filesystem **as qBittorrent sees it**. Zef usually runs in another
//! container (or on the host), so the very same download can live at a
//! different path there — or not be visible at all until the directory is
//! mounted.
//!
//! Zef never guesses a location. The admin either mounts the download
//! directory at the same path in both containers, or declares an explicit
//! mapping (`FROM=TO` pairs) in Settings → qBittorrent or via the
//! `QBITTORRENT_PATH_MAP` environment variable, e.g.:
//!
//! ```text
//! /downloads=/app/data/downloads
//! ```

use std::path::{Path, PathBuf};

/// An ordered list of `FROM=TO` prefix rewrites.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PathMap {
    pairs: Vec<(String, String)>,
}

impl PathMap {
    /// Parse a mapping specification.
    ///
    /// Entries are separated by `;` or newlines and written as `FROM=TO`.
    /// Malformed entries are ignored (and logged), never fatal: an import
    /// must still work when only the reported paths are valid.
    pub fn parse(spec: &str) -> Self {
        let mut pairs = Vec::new();
        for chunk in spec.split([';', '\n', '\r']) {
            let chunk = chunk.trim();
            if chunk.is_empty() {
                continue;
            }
            let Some((from, to)) = chunk.split_once('=') else {
                tracing::warn!("ignoring path mapping without '=': {chunk}");
                continue;
            };
            let (from, to) = (normalize(from), normalize(to));
            if from.is_empty() || to.is_empty() {
                tracing::warn!("ignoring incomplete path mapping: {chunk}");
                continue;
            }
            pairs.push((from, to));
        }
        Self { pairs }
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// Rewrite `path` with the first matching rule.
    ///
    /// Matching is string-based on purpose: the qBittorrent side may use
    /// another separator style (a Windows `C:\downloads` reported to a Linux
    /// container). The prefix must still end on a path boundary, so
    /// `/downloads` never matches `/downloads2`. Trailing separators are
    /// ignored, so the trailing slash qBittorrent appends to `save_path`
    /// does not matter.
    pub fn apply(&self, path: &Path) -> Option<PathBuf> {
        if self.pairs.is_empty() {
            return None;
        }
        let raw = path.to_str().map(str::trim)?;
        if raw.is_empty() {
            return None;
        }
        let norm = normalize(raw);
        for (from, to) in &self.pairs {
            if norm == *from {
                return Some(PathBuf::from(to));
            }
            let Some(rest) = norm.strip_prefix(from.as_str()) else {
                continue;
            };
            let boundary_ok = rest.is_empty()
                || from.ends_with(['/', '\\'])
                || rest.starts_with(['/', '\\']);
            if !boundary_ok {
                continue;
            }
            return Some(PathBuf::from(format!("{to}{rest}")));
        }
        None
    }
}

/// Trim whitespace and trailing separators, keeping a bare root intact.
fn normalize(p: &str) -> String {
    let trimmed = p.trim();
    let stripped = trimmed.trim_end_matches(['/', '\\']);
    if stripped.is_empty() {
        trimmed.to_string()
    } else {
        stripped.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pairs_and_ignores_malformed_entries() {
        let map = PathMap::parse(" /downloads = /app/data/downloads ;;\n/other=/x \nbroken");
        assert_eq!(map.pairs.len(), 2);
        assert_eq!(map.pairs[0], ("/downloads".into(), "/app/data/downloads".into()));
        assert_eq!(map.pairs[1], ("/other".into(), "/x".into()));
    }

    #[test]
    fn empty_spec_is_empty_map() {
        let map = PathMap::parse("");
        assert!(map.is_empty());
        assert_eq!(map.apply(Path::new("/downloads/a.mkv")), None);
    }

    #[test]
    fn rewrites_prefix_on_component_boundary() {
        let map = PathMap::parse("/downloads=/app/data/downloads");
        assert_eq!(
            map.apply(Path::new("/downloads/Wrath.of.Man.2021.MVO.mkv")),
            Some(PathBuf::from("/app/data/downloads/Wrath.of.Man.2021.MVO.mkv"))
        );
        // A sibling directory with a longer name must not match.
        assert_eq!(map.apply(Path::new("/downloads2/a.mkv")), None);
        // An unrelated path must not match.
        assert_eq!(map.apply(Path::new("/srv/a.mkv")), None);
    }

    #[test]
    fn tolerates_trailing_slash_from_qbittorrent() {
        let map = PathMap::parse("/downloads=/app/data/downloads");
        assert_eq!(
            map.apply(Path::new("/downloads/")),
            Some(PathBuf::from("/app/data/downloads"))
        );
        assert_eq!(
            map.apply(Path::new("/downloads/")),
            map.apply(Path::new("/downloads"))
        );
    }

    #[test]
    fn maps_directory_itself_and_nested_paths() {
        let map = PathMap::parse("/downloads=/app/data/downloads");
        assert_eq!(
            map.apply(Path::new("/downloads")),
            Some(PathBuf::from("/app/data/downloads"))
        );
        assert_eq!(
            map.apply(Path::new("/downloads/Show/Season 1/01.mkv")),
            Some(PathBuf::from("/app/data/downloads/Show/Season 1/01.mkv"))
        );
    }

    #[test]
    fn supports_several_rules_and_windows_separators() {
        let map = PathMap::parse(r"D:\qb=/data\downloads;/share=/mnt/share");
        assert_eq!(
            map.apply(Path::new(r"D:\qb\Movie.mkv")),
            Some(PathBuf::from(r"/data\downloads\Movie.mkv"))
        );
        assert_eq!(
            map.apply(Path::new("/share/Movie.mkv")),
            Some(PathBuf::from("/mnt/share/Movie.mkv"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_paths_are_left_alone() {
        let map = PathMap::parse("/downloads=/app/data/downloads");
        use std::os::unix::ffi::OsStrExt;
        let weird = PathBuf::from(std::ffi::OsStr::from_bytes(b"/downloads/\xff.mkv"));
        // Cannot be rewritten as UTF-8; must not panic and must not match blindly.
        assert_eq!(map.apply(&weird), None);
        assert_eq!(map.apply(Path::new("")), None);
    }
}
