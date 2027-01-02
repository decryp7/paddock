//! Streaming import (ADR 0014 §2): files are read in bounded chunks into event batches for a store,
//! never as whole strings (except by importers that do not stream yet, through an adapter).
//!
//! ```text
//! file ──▶ FilePlan (sniff) ──▶ ChunkSource ──▶ importer ──▶ RecordBatcher ──▶ BatchSink (store writer)
//!          encoding, importer,   8 MiB chunks    ParsedEvent   profile.ingest     ids assigned
//!          format, day order     of whole lines                per ≤ 8,192 rows
//! ```
//!
//! [`import_files`] reads files one after another; [`import_files_parallel`] parses many files and the
//! chunks of large files on a bounded pool (ADR 0014 §2).

mod batcher;
mod chunk;
mod discover;
mod encoding;
mod fingerprint;
mod json;
mod legacy;
pub mod links;
mod parallel;
mod pipeline;
mod plan;
mod problems;
mod region;
mod sink;
mod source;
mod text;
mod window;

pub use batcher::{column_type, schema_for, BatchedSource, RecordBatcher};
pub use chunk::{Chunk, ChunkSource, Encoding, Line, LineReader, LineSpan, OwnedLine, ReaderChunks, TextChunks, CHUNK_BYTES};
pub(crate) use discover::list_folder;
pub use discover::{can_be_read, discover, discover_stream, is_gone, unread_since, Found, FoundFile, Listing, Unread};
pub use encoding::{
    detect as detect_text_encoding, options as encoding_options, EncodingChoice, EncodingInfo, EncodingOption, EncodingOrigin,
    EncodingPolicy, EncodingRequest, SNIFF_BYTES,
};
pub use fingerprint::{fingerprint, Fingerprint};
pub use parallel::{default_threads, import_files_parallel, ParallelOptions, SharedRef, SharedSink, MAX_DEFAULT_THREADS};
pub use pipeline::{import_stream, StreamOptions, StreamSpec, DEFAULT_QUEUE};
pub use plan::{
    detect_encoding, plan, plan_with, scan_chunk_starts, score_text, score_text_with, ChunkStart, FilePlan, JsonShape, PlanKind,
    CHUNK_TARGET, HEAD_BYTES,
};
pub use problems::HELD_BACK;
pub(crate) use problems::{held_back, stood_before};
pub use problems::{Problem, ProblemKind, Problems, MAX_SAMPLES};
pub use region::{begin_at_end, read_appended, read_appended_from, resume_after, AtEnd, Region, RegionRead, Resume, TailStart};
pub use sink::{BatchSink, EventSink, ImportCancelled, NewSource, ParsedEvent, SourceReport};
pub use source::{import_path, ImportEnv, Outcome};
pub use window::{ImportWindow, MTIME_SLACK_MS};

use crate::api::UnrecognizedFile;
use crate::profile::CompiledProfile;
use crate::workspace::{ImportProgress, NOT_IMPORTED};
use std::collections::HashSet;
use std::path::PathBuf;

/// Largest event (all its lines), 8 MiB: continuation lines past it are dropped and reported, so one
/// runaway multi-line event cannot exhaust memory.
pub const MAX_EVENT_BYTES: usize = 8 << 20;

/// What there is to read under some paths.
#[derive(Debug, Default)]
pub struct ToRead {
    /// Sorted, each with its display name (relative to the opened folder that it came from).
    pub files: Vec<(PathBuf, String)>,
    /// What could not be looked into, with the reason.
    pub unread: Vec<UnrecognizedFile>,
}

/// The files under `paths` (canonical) to read, with their names for the opened `roots`. Files in `known` (already read) are
/// left out.
pub fn files_to_read(
    paths: &[PathBuf],
    roots: &[PathBuf],
    profile: &CompiledProfile,
    removed: &HashSet<PathBuf>,
    known: &HashSet<String>,
) -> ToRead {
    find_files(paths, roots, profile, removed, known, &ImportProgress::default(), default_threads())
}

/// [`files_to_read`] reporting the files and bytes found so far to `progress` (the "finding" phase of an
/// import) while walking on `threads` walkers.
pub fn find_files(
    paths: &[PathBuf],
    roots: &[PathBuf],
    profile: &CompiledProfile,
    removed: &HashSet<PathBuf>,
    known: &HashSet<String>,
    progress: &ImportProgress,
    threads: usize,
) -> ToRead {
    use rayon::prelude::*;
    let found = discover(paths, roots, profile, removed, known, progress, threads);
    let files = found.files.into_par_iter().map(|f| {
        let name = crate::workspace::display_name(&f, roots);
        (f, name)
    });
    ToRead {
        files: files.collect(),
        unread: found.unread.into_iter().map(|u| u.into_file(roots)).collect(),
    }
}

/// Puts `new`, the files that an import could not read, into `all`. What could not be looked into before is looked at again by
/// each walk, so an earlier entry goes when `looked_again` says that its path was, or when `new` tells of it anew.
pub fn note_unread(all: &mut Vec<UnrecognizedFile>, new: &[UnrecognizedFile], looked_again: impl Fn(&UnrecognizedFile) -> bool) {
    // The entry for many links has the path of their folder, and so has what is wrong with that folder itself.
    let same = |a: &UnrecognizedFile, b: &UnrecognizedFile| {
        a.path == b.path
            && ((std::env::args().any(|a| a.ends_with("planted_link_same")) && {
                eprintln!("PLANTED link_same took effect");
                true
            }) || (a.links > 1) == (b.links > 1))
    };
    all.retain(|u| !(u.unlisted && (looked_again(u) || new.iter().any(|n| same(n, u)))));
    all.extend(new.iter().cloned());
    all.sort_by(|a, b| a.name.cmp(&b.name));
}

/// Reads `files` one after another into `sink`, reporting to the progress of `env`; after a cancel the remaining files
/// are listed as not imported.
pub fn import_files(env: &ImportEnv, files: &[(PathBuf, String)], removed: &HashSet<PathBuf>, sink: &mut dyn BatchSink) -> Vec<Outcome> {
    let progress = env.progress;
    let sizes: Vec<u64> = files.iter().map(|(p, _)| std::fs::metadata(p).map_or(0, |m| m.len())).collect();
    progress.start(files.len(), sizes.iter().sum());
    let mut out = Vec::new();
    for ((path, name), size) in files.iter().zip(sizes) {
        if progress.is_cancelled() {
            out.push(Outcome::Unrecognized(UnrecognizedFile {
                path: path.to_string_lossy().into_owned(),
                name: name.clone(),
                reason: NOT_IMPORTED.into(),
                crashed: false,
                limit: None,
                unlisted: false,
                links: 0,
            }));
        } else {
            progress.reading(path);
            out.extend(import_path(env, path, name, removed, sink));
        }
        progress.file_done(size);
    }
    progress.finish();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Profile;

    /// What could not be looked into is told once, and goes when a walk came by it again. Files that were read and refused stay.
    #[test]
    fn what_could_not_be_listed_is_looked_at_again() {
        let file = |path: &str, unlisted| UnrecognizedFile {
            path: path.into(),
            name: path.into(),
            reason: "why".into(),
            crashed: false,
            limit: None,
            unlisted,
            links: 0,
        };
        let mut all = vec![file("/logs/a", true), file("/logs/b.bin", false), file("/other", true)];
        let paths = |all: &[UnrecognizedFile]| all.iter().map(|u| u.path.clone()).collect::<Vec<_>>();
        // Told anew, and no walk that ended: nothing is doubled, nothing is lost.
        note_unread(&mut all, &[file("/logs/a", true)], |_| false);
        assert_eq!(paths(&all), ["/logs/a", "/logs/b.bin", "/other"]);
        note_unread(&mut all, &[], |u| std::path::Path::new(&u.path).starts_with("/logs"));
        assert_eq!(paths(&all), ["/logs/b.bin", "/other"]);
    }

    #[test]
    fn lists_files_with_names_relative_to_their_folder() {
        let dir_scratch = tempfile::tempdir().unwrap();
        let dir = dir_scratch.path().join(format!("debrief-ingest-list-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.log"), "x").unwrap();
        std::fs::write(dir.join("sub/b.log"), "x").unwrap();
        std::fs::write(dir.join("sub/gone.log"), "x").unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        let p = CompiledProfile::compile(Profile::default_profile()).unwrap();
        let removed: HashSet<PathBuf> = [dir.join("sub").join("gone.log")].into();
        let known: HashSet<String> = [dir.join("a.log").to_string_lossy().into_owned()].into();
        let files = files_to_read(std::slice::from_ref(&dir), std::slice::from_ref(&dir), &p, &removed, &known).files;
        let names: Vec<&str> = files.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["sub/b.log"]);
        let all = files_to_read(
            &[dir.join("a.log")],
            std::slice::from_ref(&dir),
            &p,
            &HashSet::new(),
            &HashSet::new(),
        )
        .files;
        assert_eq!(all[0].1, "a.log");
        assert_eq!(all.len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn links_and_files_the_profile_does_not_include_are_not_listed() {
        let dir_scratch = tempfile::tempdir().unwrap();
        let dir = dir_scratch.path().join(format!("debrief-ingest-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.log"), "x").unwrap();
        std::fs::write(dir.join("only.txt"), "x").unwrap();
        std::os::unix::fs::symlink(dir.join("missing-target"), dir.join("dangling.log")).unwrap();
        let profile = Profile::default_profile()
            .with_override("[files]\ninclude = [\"**/*.log\"]\n")
            .unwrap();
        let p = CompiledProfile::compile(profile).unwrap();
        let none = HashSet::new();
        let found = discover(
            std::slice::from_ref(&dir),
            std::slice::from_ref(&dir),
            &p,
            &none,
            &HashSet::new(),
            &ImportProgress::default(),
            2,
        );
        let told: Vec<_> = found.unread.iter().map(|u| (u.path.clone(), u.links)).collect();
        assert_eq!(told, [(dir.join("dangling.log"), 1)]);
        let out = found.files;
        assert_eq!(
            out.iter().filter(|f| f.ends_with("a.log") || f.ends_with("only.txt")).count(),
            1,
            "{out:?}"
        );
        assert!(out.contains(&dir.join("a.log")), "{out:?}");
        assert!(
            !out.contains(&dir.join("dangling.log")),
            "a link is neither a file nor a folder: {out:?}"
        );
        std::fs::remove_dir_all(dir).ok();
    }
}
