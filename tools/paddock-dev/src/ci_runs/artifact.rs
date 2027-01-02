// ci-runs-reader: the plan record's artifact: reads the scope line of a run's `plan-record` artifact; judges no run
//! What a run says about itself in an artifact, and the reader of an artifact's zip.
//!
//! **The plan record** (ADR 0117 amendment D13): the plan job declares the scope of its run in one line of its log (`plan scope: {json}`).
//! The server can lose that log or cut it short (run 10253: 7.8 KB of it), so the job also writes the line to a file ([`save_scope`]),
//! which ci.yml uploads as the artifact [`ARTIFACT_NAME`] of the run, kept [`RETENTION_DAYS`] days. The verdict reader reads it there
//! ([`scope_of_run`]) when the log has no line. A record that can't be read is an error, never a guess (ER-33).
//!
//! The name of the artifact, of its file and of its field are read by the tool on main while a branch lands: they stay as they are.

use crate::ci_runs::client::Client;
use std::path::Path;

/// The artifact's name, fixed: the reader asks for it by name.
pub const ARTIFACT_NAME: &str = "plan-record";
/// The file inside the artifact.
pub const RECORD_FILE: &str = "record.json";
/// The field of the record that holds the scope line.
const SCOPE_KEY: &str = "scope";
/// How long the server keeps the record (`retention-days` in ci.yml, which a test ties to this).
pub const RETENTION_DAYS: i64 = 14;
/// The largest record the reader takes: a record is a few KiB; this bounds a wrong or hostile artifact.
pub const MAX_RECORD_BYTES: u64 = 1 << 20;
/// The variable that names the file the plan job writes its record to; the job's next step uploads it.
pub const RECORD_FILE_ENV: &str = "PLAN_RECORD_FILE";

/// Writes the plan's scope `line` to the file that `env` names under [`RECORD_FILE_ENV`]. Without that name there is nothing to write:
/// only the plan job of ci.yml gives one. It never fails the plan: the line is in the log too, and a record that wasn't written is a
/// `::warning::` with the cause.
pub fn save_scope(env: &dyn Fn(&str) -> Option<String>, line: &str, log: &mut dyn FnMut(&str)) {
    let Some(file) = env(RECORD_FILE_ENV) else { return };
    match write_record(Path::new(&file), line) {
        Ok(()) => log("plan record: the scope line is saved for this run's artifact"),
        Err(e) => log(&format!(
            "::warning::the plan record was not written ({e}); if this job's log is lost too, the run's scope cannot be read and is not \
             measured. Next: fix the cause above; nothing else is needed."
        )),
    }
}

fn write_record(file: &Path, line: &str) -> Result<(), String> {
    let at = |e: std::io::Error| format!("{}: {e}", file.display());
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(at)?;
    }
    std::fs::write(file, serde_json::json!({ SCOPE_KEY: line }).to_string()).map_err(at)
}

/// The scope line (`plan scope: {json}`) that run `run`'s plan job saved in its `plan-record` artifact ([`save_scope`]): `Ok(None)` when
/// the run has no such artifact, or a record without the line (a run made before it was kept there). `Err` when the artifact cannot be
/// read, or when the server has no such run.
pub fn scope_of_run(client: &mut Client, run: u64) -> Result<Option<String>, String> {
    let arts = client
        .run_artifacts(run, ARTIFACT_NAME)?
        .ok_or_else(|| format!("the server has no run {run}"))?;
    let Some(a) = arts.iter().find(|a| a.name == ARTIFACT_NAME && !a.expired) else {
        return Ok(None);
    };
    let Some(zip) = client.artifact_zip(a.id, MAX_RECORD_BYTES)? else {
        return Ok(None);
    };
    let text = unzip_one(&zip, RECORD_FILE, MAX_RECORD_BYTES)?;
    let v: serde_json::Value = serde_json::from_slice(&text).map_err(|e| format!("the record of run {run} is not JSON: {e}"))?;
    Ok(v[SCOPE_KEY].as_str().map(str::to_string))
}

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize)
}

/// One entry of a zip's central directory.
struct CentralEntry<'z> {
    name: &'z [u8],
    method: usize,
    csize: usize,
    usize_: usize,
    local: usize,
}

/// The entries of a zip, read through its central directory (a writer may leave sizes out of the local header). Parsers never panic:
/// every offset is checked.
fn central_entries(zip: &[u8]) -> Result<Vec<CentralEntry<'_>>, String> {
    let bad = |what: &str| format!("the artifact is not a readable zip ({what})");
    // The end-of-central-directory record: the last 22 bytes plus an optional comment of at most 65535.
    let from = zip.len().saturating_sub(22 + 65_535);
    let eocd = (from..=zip.len().saturating_sub(22))
        .rev()
        .find(|&i| zip.get(i..i + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]))
        .ok_or_else(|| bad("no end record"))?;
    let (count, mut at) = (
        u16_at(zip, eocd + 10).ok_or_else(|| bad("end record"))?,
        u32_at(zip, eocd + 16).ok_or_else(|| bad("end record"))?,
    );
    let mut out = Vec::new();
    for _ in 0..count {
        if zip.get(at..at + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            return Err(bad("central directory"));
        }
        let field = |off: usize| u32_at(zip, at + off).ok_or_else(|| bad("central directory"));
        let (method, csize, usize_, nlen, xlen, clen, local) = (
            u16_at(zip, at + 10).ok_or_else(|| bad("central directory"))?,
            field(20)?,
            field(24)?,
            u16_at(zip, at + 28).ok_or_else(|| bad("central directory"))?,
            u16_at(zip, at + 30).ok_or_else(|| bad("central directory"))?,
            u16_at(zip, at + 32).ok_or_else(|| bad("central directory"))?,
            field(42)?,
        );
        let name = zip.get(at + 46..at + 46 + nlen).ok_or_else(|| bad("entry name"))?;
        at += 46 + nlen + xlen + clen;
        if csize == 0xFFFF_FFFF || usize_ == 0xFFFF_FFFF {
            return Err(bad("zip64 is not supported"));
        }
        out.push(CentralEntry {
            name,
            method,
            csize,
            usize_,
            local,
        });
    }
    Ok(out)
}

/// The names of a zip's entries (directories included, as the writer made them).
pub fn zip_names(zip: &[u8]) -> Result<Vec<String>, String> {
    Ok(central_entries(zip)?
        .iter()
        .map(|e| String::from_utf8_lossy(e.name).into_owned())
        .collect())
}

/// The entry `name` of a zip (what an artifact download is): stored or deflated, at most `max` bytes. Zip64 and encryption are refused.
pub fn unzip_one(zip: &[u8], name: &str, max: u64) -> Result<Vec<u8>, String> {
    let bad = |what: &str| format!("the artifact is not a readable zip ({what})");
    for e in central_entries(zip)? {
        if e.name != name.as_bytes() {
            continue;
        }
        let (method, csize, usize_, local) = (e.method, e.csize, e.usize_, e.local);
        if usize_ as u64 > max {
            return Err(format!("the entry {name} is larger than {max} bytes"));
        }
        if zip.get(local..local + 4) != Some(&[0x50, 0x4b, 0x03, 0x04]) {
            return Err(bad("local header"));
        }
        let start = local
            + 30
            + u16_at(zip, local + 26).ok_or_else(|| bad("local header"))?
            + u16_at(zip, local + 28).ok_or_else(|| bad("local header"))?;
        let data = zip.get(start..start + csize).ok_or_else(|| bad("entry data"))?;
        return match method {
            0 => Ok(data.to_vec()),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, max as usize)
                .map_err(|e| format!("the entry {name} does not inflate: {e:?}")),
            m => Err(bad(&format!("compression method {m}"))),
        };
    }
    Err(format!("the artifact holds no {name}"))
}

#[cfg(test)]
mod tests;
