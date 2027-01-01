//! Questions about the source paths the store keeps, by their beginning. A path is compared as a value (`starts_with`), never as a
//! `LIKE` pattern: a folder or file name may hold `_`, `%` and, on Windows in every path, `\`.

use crate::engine;
use debrief_core::archive::ENTRY_SEPARATOR;
use debrief_core::ports::{StoreError, StoreResult};
use duckdb::{params, Connection};

/// The tables that name a source file by its path.
const TABLES: [&str; 3] = ["sources", "source_encodings", "clock_offsets"];

/// The ids of the source `path` and, when it is an archive, of its members.
pub(crate) fn sources_of(conn: &Connection, path: &str) -> StoreResult<Vec<u32>> {
    conn.prepare("SELECT id FROM sources WHERE path = ? OR path LIKE ? || '%' ESCAPE '\\' ORDER BY id")
        .and_then(|mut stmt| {
            stmt.query_map(params![path, format!("{path}{ENTRY_SEPARATOR}")], |r| r.get(0))?
                .collect()
        })
        .map_err(engine)
}

/// Every path below `folder` begins with `shown` from now on, with `/` between its parts on every system, so nothing in the store says
/// where the folder was. An error when a path lies anywhere else: it would still say so. The old data files that `trash` names are not in
/// a copy, and a store of an earlier Debrief has their whole paths there: the names go.
pub(crate) fn hide_folder(conn: &Connection, folder: &str, shown: &str) -> StoreResult<()> {
    conn.execute("DELETE FROM trash", []).map_err(engine)?;
    let folder = folder.trim_end_matches(['/', '\\']);
    for table in TABLES {
        conn.execute(
            &format!(
                "UPDATE {table} SET path = ? || replace(substr(path, length(?) + 1), '\\', '/')
                 WHERE starts_with(path, ?) AND substr(path, length(?) + 1, 1) IN ('/', '\\')"
            ),
            params![shown, folder, folder, folder],
        )
        .map_err(engine)?;
        let left: u64 = conn
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE NOT starts_with(path, ?)"),
                params![format!("{shown}/")],
                |r| r.get(0),
            )
            .map_err(engine)?;
        if left > 0 {
            // Not which: the path may name the user.
            return Err(StoreError::Engine(format!(
                "{left} files would still show the folder they were read from, so no copy was written"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with(paths: &[&str]) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE sources (id UINTEGER, path VARCHAR); CREATE TABLE source_encodings (path VARCHAR); \
             CREATE TABLE clock_offsets (path VARCHAR); CREATE TABLE trash (path VARCHAR PRIMARY KEY);",
        )
        .unwrap();
        for (id, path) in paths.iter().enumerate() {
            conn.execute("INSERT INTO sources VALUES (?, ?)", params![id as u32, path]).unwrap();
            conn.execute("INSERT INTO source_encodings VALUES (?)", params![path]).unwrap();
            conn.execute("INSERT INTO clock_offsets VALUES (?)", params![path]).unwrap();
        }
        conn
    }

    fn paths_in(conn: &Connection, table: &str) -> Vec<String> {
        conn.prepare(&format!("SELECT path FROM {table} ORDER BY rowid"))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn an_archives_members_are_found_whatever_signs_its_name_holds() {
        for (archive, other) in [
            (r"\\?\C:\logs\new.zip", r"\\?\C:\logs\old.zip"),
            ("/logs/a_b.zip", "/logs/aXb.zip"),
            ("/logs/100%.zip", "/logs/100 percent.zip"),
            (r"/logs/a\b.zip", "/logs/ab.zip"),
        ] {
            let (member, others) = (format!("{archive}!/x.log"), format!("{other}!/x.log"));
            let longer = format!("{archive}.bak");
            let conn = store_with(&[archive, &member, other, &others, &longer]);
            assert_eq!(sources_of(&conn, archive).unwrap(), [0, 1], "{archive}");
        }
        assert!(sources_of(&store_with(&["/logs/a.log"]), "/logs/b.log").unwrap().is_empty());
    }

    #[test]
    fn no_path_says_where_the_folder_was() {
        for (folder, separator) in [
            (r"\\?\C:\Users\maria_e\100%\files", r"\"),
            (r"\\?\C:\Users\maria_e\100%\files\", r"\"),
            (r"/home/maria_e/100%/a\b/files", "/"),
        ] {
            let base = folder.trim_end_matches('\\');
            let paths = [
                format!("{base}{separator}app.log"),
                format!("{base}{separator}sub{separator}ä b.log"),
            ];
            let conn = store_with(&paths.each_ref().map(String::as_str));
            conn.execute("INSERT INTO trash VALUES (?)", params![format!("{base}{separator}old.parquet")])
                .unwrap();
            hide_folder(&conn, folder, "redacted").unwrap();
            assert!(paths_in(&conn, "trash").is_empty(), "{folder}: trash");
            for table in TABLES {
                assert_eq!(
                    paths_in(&conn, table),
                    ["redacted/app.log", "redacted/sub/ä b.log"],
                    "{folder}: {table}"
                );
            }
        }
    }

    #[test]
    fn a_path_outside_the_folder_is_an_error_that_does_not_repeat_it() {
        for outside in ["/home/maria/other/a.log", "/home/maria/files2/a.log"] {
            let conn = store_with(&["/home/maria/files/a.log", outside]);
            let said = hide_folder(&conn, "/home/maria/files", "redacted").unwrap_err().to_string();
            assert!(said.contains("no copy was written") && !said.contains("maria"), "{said}");
        }
    }
}
