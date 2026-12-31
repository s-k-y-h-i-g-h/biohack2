//! Inbox watcher (spec-004 T311): the directory wearable exports land in
//! before the sync agent ingests them. Pure filesystem + a JSON state file
//! -- no db, no network. The sync-agent loop (T316) builds on `scan` /
//! `mark_processed`.
//
//! Semantics:
//! - A file is *new* when the inbox directory holds it and the state has no
//!   matching (name, len, mtime) entry. A re-export that changes the file
//!   (size or mtime) counts as new again; an untouched file stays processed.
//! - The state file lives inside the inbox (.inbox-state.json) and is
//!   skipped by scans, as are dotfiles and non-file entries.
//! - Missing or unreadable state is treated as empty: everything reads as
//!   new, and db-side idempotency (FR-051) makes the resulting re-ingest safe.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Name of the JSON state file kept inside the inbox directory.
pub const STATE_FILE_NAME: &str = ".inbox-state.json";

/// What can go wrong while watching an inbox.
#[derive(Debug, Error)]
pub enum InboxError {
    /// Filesystem or state-file failure, with what was being attempted.
    #[error("inbox: {context}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
}

/// Per-file bookkeeping. Identity = name + size + mtime: cheap, works for
/// binary exports too, and a changed re-export reads as new.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FileState {
    len: u64,
    mtime: u64,
}

/// The inbox state document. Tolerant on load: every field defaults.
#[derive(Debug, Default, Serialize, Deserialize)]
struct InboxState {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    files: BTreeMap<String, FileState>,
}

/// A directory of wearable exports awaiting ingest (T311).
#[derive(Debug, Clone)]
pub struct Inbox {
    dir: PathBuf,
}

impl Inbox {
    /// Point at an inbox directory. The directory need not exist yet --
    /// [`Inbox::scan`] reports it empty and [`Inbox::mark_processed`]
    /// creates it on write.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The inbox directory this watcher points at.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Path of the JSON state file inside the inbox.
    pub fn state_path(&self) -> PathBuf {
        self.dir.join(STATE_FILE_NAME)
    }

    /// Files present in the inbox that are not yet marked processed, sorted
    /// by path. Dotfiles, the state file, and non-file entries are skipped.
    /// A missing directory scans empty.
    pub fn scan(&self) -> Result<Vec<PathBuf>, InboxError> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                return Err(InboxError::Io {
                    context: format!("reading inbox dir {}", self.dir.display()),
                    source: e,
                })
            }
        };
        let state = self.load_state();
        let mut fresh: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| InboxError::Io {
                context: format!("reading inbox dir {}", self.dir.display()),
                source: e,
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == STATE_FILE_NAME {
                continue;
            }
            let meta = entry.metadata().map_err(|e| InboxError::Io {
                context: format!("stat {}", entry.path().display()),
                source: e,
            })?;
            if !meta.is_file() {
                continue;
            }
            let key = FileState {
                len: meta.len(),
                mtime: mtime_secs(&meta),
            };
            if state.files.get(&name) != Some(&key) {
                fresh.push(entry.path());
            }
        }
        fresh.sort();
        Ok(fresh)
    }

    /// Mark `file` processed: records (len, mtime) so the next
    /// [`Inbox::scan`] skips it unless the file changes. Creates the inbox
    /// directory if it does not exist yet.
    pub fn mark_processed(&self, file: &Path) -> Result<(), InboxError> {
        let meta = fs::metadata(file).map_err(|e| InboxError::Io {
            context: format!("stat {}", file.display()),
            source: e,
        })?;
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| InboxError::Io {
                context: format!("path {} has no file name", file.display()),
                source: io::Error::new(io::ErrorKind::InvalidInput, "no file name"),
            })?;
        let mut state = self.load_state();
        state.version = 1;
        state.files.insert(
            name,
            FileState {
                len: meta.len(),
                mtime: mtime_secs(&meta),
            },
        );
        self.save_state(&state)
    }

    /// Load the state document. Missing, unreadable, or malformed state reads
    /// as empty -- a corrupted state file must not wedge the inbox.
    fn load_state(&self) -> InboxState {
        fs::read_to_string(self.state_path())
            .ok()
            .and_then(|text| serde_json::from_str::<InboxState>(&text).ok())
            .unwrap_or_default()
    }

    fn save_state(&self, state: &InboxState) -> Result<(), InboxError> {
        fs::create_dir_all(&self.dir).map_err(|e| InboxError::Io {
            context: format!("creating inbox dir {}", self.dir.display()),
            source: e,
        })?;
        let text = serde_json::to_string_pretty(state).map_err(|e| InboxError::Io {
            context: "serialising inbox state".to_string(),
            source: io::Error::new(io::ErrorKind::InvalidData, e),
        })?;
        fs::write(self.state_path(), text).map_err(|e| InboxError::Io {
            context: format!("writing {}", self.state_path().display()),
            source: e,
        })?;
        Ok(())
    }
}

/// File mtime in whole seconds since the epoch. Inbox identity does not need
/// sub-second precision; a re-export landing in the same second *and* keeping
/// the same size would be missed -- acceptable for manual exports.
fn mtime_secs(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unique-per-test scratch directory under the system temp dir, removed
    /// before and after so parallel test threads never collide.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("biohack2-inbox-{tag}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    fn write(dir: &Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, content).expect("write fixture");
        path
    }

    #[test]
    fn scan_reports_unprocessed_files_sorted() {
        let dir = scratch("scan-sorted");
        write(&dir, "b.json", "[{}]");
        write(&dir, "a.csv", "a,b\n");
        fs::create_dir(dir.join("subdir")).expect("mkdir");
        write(&dir, ".hidden", "x");
        let inbox = Inbox::new(&dir);
        let found = inbox.scan().expect("scan");
        assert_eq!(
            found,
            vec![dir.join("a.csv"), dir.join("b.json")],
            "plain files only, sorted; dirs and dotfiles skipped"
        );
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn mark_processed_hides_a_file_from_scan() {
        let dir = scratch("mark-processed");
        let a = write(&dir, "a.csv", "a,b\n1,2\n");
        write(&dir, "b.json", "[{}]");
        let inbox = Inbox::new(&dir);
        assert_eq!(inbox.scan().expect("scan").len(), 2);
        inbox.mark_processed(&a).expect("mark");
        assert_eq!(inbox.scan().expect("scan"), vec![dir.join("b.json")]);
        assert!(inbox.state_path().exists());
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn changed_file_counts_as_new_again() {
        let dir = scratch("changed-file");
        let a = write(&dir, "a.csv", "a,b\n");
        let inbox = Inbox::new(&dir);
        inbox.mark_processed(&a).expect("mark");
        assert!(inbox.scan().expect("scan").is_empty());
        // A re-export with a different size is a different file, same path.
        fs::write(&a, "a,b\n1,2\n3,4\n").expect("rewrite");
        assert_eq!(inbox.scan().expect("scan"), vec![a]);
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn corrupt_state_reads_as_empty_not_fatal() {
        let dir = scratch("corrupt-state");
        write(&dir, "a.csv", "a,b\n");
        write(&dir, STATE_FILE_NAME, "{ not json");
        let inbox = Inbox::new(&dir);
        assert_eq!(inbox.scan().expect("scan"), vec![dir.join("a.csv")]);
        // Marking rewrites the state file into a valid document.
        inbox.mark_processed(&dir.join("a.csv")).expect("mark");
        let state: InboxState = serde_json::from_str(
            &fs::read_to_string(inbox.state_path()).expect("read state"),
        )
        .expect("state parses");
        assert_eq!(state.files.len(), 1);
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn missing_dir_scans_empty_and_mark_creates_it() {
        let dir = scratch("missing-dir");
        let inbox_dir = dir.join("inbox");
        let inbox = Inbox::new(&inbox_dir);
        assert!(inbox.scan().expect("scan missing dir").is_empty());
        let file = dir.join("export.csv");
        write(&dir, "export.csv", "a,b\n");
        inbox.mark_processed(&file).expect("mark into new dir");
        assert!(inbox_dir.join(STATE_FILE_NAME).exists());
        fs::remove_dir_all(&dir).expect("cleanup");
    }
}
