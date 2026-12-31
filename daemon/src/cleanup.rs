//! Deletes the oldest recordings when storage runs low, so that recording can
//! go on.

use std::path::Path;

use log::{info, warn};
use rayhunter::analysis::analyzer::AnalysisRow;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::qmdl_store::{FileKind, ManifestEntry, RecordingStore};

const MB: u64 = 1024 * 1024;
/// Recordings with a warning or bookmark stay until there's only this much more
/// than what recording needs
const RESERVE_MB: u64 = 4;

/// How to deal with little storage
#[derive(Clone, Debug, Default)]
pub struct StorageLimits {
    pub min_space_to_start_mb: u64,
    pub min_space_to_continue_mb: u64,
    /// Old recordings are deleted to keep this much free. 0 means never.
    pub delete_old_below_mb: u64,
    /// Recordings with a bookmark from before the daemon started
    pub bookmarked: Vec<String>,
}

impl StorageLimits {
    pub fn deletes_old(&self) -> bool {
        self.delete_old_below_mb > 0
    }

    fn reserve(&self) -> u64 {
        let needed = self
            .min_space_to_start_mb
            .max(self.min_space_to_continue_mb);
        (needed + RESERVE_MB) * MB
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    name: String,
    bytes: u64,
    /// Has a warning or a bookmark
    is_important: bool,
}

/// Picks what to delete from finished recordings, which must be oldest first.
///
/// Usually that's enough of the ordinary ones to have `target` bytes free. If all
/// of them wouldn't be enough, something else takes up the space, so nothing is
/// deleted until less than `reserve` is free. Only then may important ones go.
fn choose(candidates: &[Candidate], free: u64, target: u64, reserve: u64) -> Vec<&Candidate> {
    let ordinary = || candidates.iter().filter(|c| !c.is_important);
    let possible = free + ordinary().map(|c| c.bytes).sum::<u64>();
    let goal = if possible >= target { target } else { reserve };

    let mut free = free;
    ordinary()
        .chain(candidates.iter().filter(|c| c.is_important))
        .take_while(|candidate| {
            let is_needed = free < goal;
            free += candidate.bytes;
            is_needed
        })
        .collect()
}

async fn size_on_disk(store: &RecordingStore, entry: &ManifestEntry) -> u64 {
    let mut bytes = 0;
    for kind in FileKind::ALL {
        let path = entry.get_filepath(*kind, &store.path);
        if let Ok(metadata) = tokio::fs::metadata(path).await {
            bytes += metadata.len();
        }
    }
    bytes
}

async fn has_warning(analysis: &Path) -> std::io::Result<bool> {
    let mut lines = BufReader::new(File::open(analysis).await?).lines();
    while let Some(line) = lines.next_line().await? {
        // the first line isn't a row, and the last one may be incomplete
        if let Ok(row) = serde_json::from_str::<AnalysisRow>(&line)
            && row.contains_warnings()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Deletes old recordings if less than the wanted space is free, but never the
/// current one. Returns how many it deleted.
pub async fn make_space(
    store: &mut RecordingStore,
    limits: &StorageLimits,
    bookmarked: &[String],
    free: u64,
) -> usize {
    let reserve = limits.reserve();
    let target = (limits.delete_old_below_mb * MB).max(reserve);
    if !limits.deletes_old() || free >= target {
        return 0;
    }

    let mut candidates = Vec::new();
    // in the order they were made, as the clock may have been wrong
    for entry in &store.manifest.entries {
        if store.is_current_entry(&entry.name) {
            continue;
        }
        let is_important = limits.bookmarked.contains(&entry.name)
            || bookmarked.contains(&entry.name)
            // without a readable analysis nobody knows, so better keep it
            || has_warning(&entry.get_filepath(FileKind::Analysis, &store.path))
                .await
                .unwrap_or(true);
        candidates.push(Candidate {
            name: entry.name.clone(),
            bytes: size_on_disk(store, entry).await,
            is_important,
        });
    }

    let mut deleted = 0;
    for candidate in choose(&candidates, free, target, reserve) {
        match store.delete_entry(&candidate.name).await {
            Ok(()) => {
                info!(
                    "deleted old recording {} ({} KB, important: {}), as only {} MB were free",
                    candidate.name,
                    candidate.bytes / 1024,
                    candidate.is_important,
                    free / MB,
                );
                deleted += 1;
            }
            Err(e) => warn!("couldn't delete old recording {}: {e}", candidate.name),
        }
    }
    deleted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GpsMode;

    fn candidate(name: &str, mb: u64, is_important: bool) -> Candidate {
        Candidate {
            name: name.to_string(),
            bytes: mb * MB,
            is_important,
        }
    }

    fn chosen(candidates: &[Candidate], free_mb: u64) -> Vec<&str> {
        choose(candidates, free_mb * MB, 40 * MB, 5 * MB)
            .into_iter()
            .map(|c| c.name.as_str())
            .collect()
    }

    #[test]
    fn test_oldest_ordinary_ones_go_first() {
        let all = [
            candidate("a", 5, true),
            candidate("b", 5, false),
            candidate("c", 5, false),
            candidate("d", 5, false),
        ];
        assert!(chosen(&all, 40).is_empty());
        assert_eq!(chosen(&all, 39), ["b"]);
        assert_eq!(chosen(&all, 32), ["b", "c"]);
    }

    #[test]
    fn test_nothing_goes_if_it_would_not_help() {
        let all = [candidate("a", 5, true), candidate("b", 2, false)];
        assert!(chosen(&all, 20).is_empty());
        assert!(chosen(&all, 5).is_empty());
    }

    #[test]
    fn test_important_ones_go_last() {
        let all = [
            candidate("a", 5, true),
            candidate("b", 1, false),
            candidate("c", 5, true),
        ];
        assert_eq!(chosen(&all, 4), ["b"]);
        assert_eq!(chosen(&all, 2), ["b", "a"]);
        assert!(chosen(&[], 0).is_empty());
    }

    const METADATA: &str = r#"{"analyzers":[],"rayhunter":{"rayhunter_version":"1","system_os":"","arch":""},"report_version":2}"#;
    const QUIET: &str =
        r#"{"packet_timestamp":null,"skipped_message_reason":"unknown","events":[]}"#;
    const WARNING: &str = r#"{"packet_timestamp":null,"skipped_message_reason":null,"events":[null,{"event_type":"High","message":"x"}]}"#;

    /// A store with finished recordings of 1 MB, and a current one
    async fn store(dir: &Path, analyses: &[Option<&str>]) -> (RecordingStore, Vec<String>) {
        let mut store = RecordingStore::create(dir).await.unwrap();
        for i in 0..=analyses.len() {
            store.new_entry(GpsMode::Disabled).await.unwrap();
            // their names are the time in seconds
            let entry = store.manifest.entries.last_mut().unwrap();
            let old = entry.clone();
            entry.name = format!("rec{i}");
            for kind in FileKind::ALL {
                let from = old.get_filepath(*kind, dir);
                std::fs::rename(from, entry.get_filepath(*kind, dir)).unwrap();
            }
            let qmdl = entry.get_filepath(FileKind::Qmdl, dir);
            std::fs::write(qmdl, vec![0; MB as usize]).unwrap();
            let analysis = entry.get_filepath(FileKind::Analysis, dir);
            match analyses.get(i) {
                Some(Some(row)) => {
                    std::fs::write(analysis, format!("{METADATA}\n{row}\n{{\"pack")).unwrap()
                }
                Some(None) => std::fs::remove_file(analysis).unwrap(),
                None => {}
            }
        }
        let names = names(&store);
        (store, names)
    }

    fn names(store: &RecordingStore) -> Vec<String> {
        let entries = store.manifest.entries.iter();
        entries.map(|entry| entry.name.clone()).collect()
    }

    fn limits(delete_old_below_mb: u64) -> StorageLimits {
        StorageLimits {
            min_space_to_start_mb: 1,
            min_space_to_continue_mb: 1,
            delete_old_below_mb,
            bookmarked: vec!["rec2".to_string()],
        }
    }

    #[tokio::test]
    async fn test_make_space() {
        let dir = tempfile::tempdir().unwrap();
        // rec0 has a warning, rec1 no analysis, rec2 and rec3 a bookmark
        let analyses = [
            Some(WARNING),
            None,
            Some(QUIET),
            Some(QUIET),
            Some(QUIET),
            Some(QUIET),
        ];
        let (mut store, all) = store(dir.path(), &analyses).await;
        let marks = ["rec3".to_string()];

        // turned off, or enough space
        assert_eq!(make_space(&mut store, &limits(0), &marks, 0).await, 0);
        assert_eq!(
            make_space(&mut store, &limits(40), &marks, 40 * MB).await,
            0
        );
        assert_eq!(names(&store), all);

        let free = 39 * MB + MB / 2;
        assert_eq!(make_space(&mut store, &limits(40), &marks, free).await, 1);
        assert_eq!(
            names(&store),
            ["rec0", "rec1", "rec2", "rec3", "rec5", "rec6"]
        );
        assert!(!dir.path().join("rec4.qmdl.gz").exists());
        assert!(!dir.path().join("rec4.ndjson").exists());
        assert!(store.is_current_entry("rec6"));

        // not even everything is enough, but the current one stays
        assert_eq!(make_space(&mut store, &limits(40), &marks, 0).await, 5);
        assert_eq!(names(&store), ["rec6"]);
        assert!(store.is_current_entry("rec6"));
        assert!(dir.path().join("rec6.qmdl.gz").exists());
    }
}
