//! `dev ci tool-publish` (ADR 0022 R0b; the port of conformance/ci/dev-tool-publish.sh, user decision 379) uploads the tool the way
//! Gitea's generic package store accepts it, through the real `curl` adapter against a stand-in server. Gitea answers HTTP 500 "request
//! Content-Type isn't multipart/form-data" to a PUT that curl's `--data-binary` labelled as a form (run 7769). The decisions (order,
//! 409 handling, half entries) are unit-tested beside the code with an in-memory wire.
#![allow(clippy::unwrap_used, clippy::expect_used)]
// windows-twin: none: it runs a shell script that only runs on Linux and macOS
#![cfg(unix)]
use paddock_dev::ci_tool_publish::{Curl, Entry, Mode, Outcome, upload};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A store that behaves like Gitea's generic packages: 404 for what was not uploaded, 500 for a PUT labelled as a form, 409 for a
/// file that exists, else 201; a GET returns the stored bytes. `refuse` makes the PUT of a file with that name ending answer a status.
struct Store {
    addr: String,
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    order: Arc<Mutex<Vec<String>>>,
    /// The version folders a DELETE removed (the path as asked).
    deleted: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Store {
    fn start(seed: BTreeMap<String, Vec<u8>>, refuse: Option<(&'static str, &'static str)>) -> Store {
        Store::start_with(seed, refuse, false)
    }

    /// `hide_sha_once`: the first GET of a `.sha256` answers 404 although it is stored (another run finished between the writer's
    /// check and its upload).
    fn start_with(seed: BTreeMap<String, Vec<u8>>, refuse: Option<(&'static str, &'static str)>, hide_sha_once: bool) -> Store {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let files = Arc::new(Mutex::new(seed));
        let order = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let deleted = Arc::new(Mutex::new(Vec::new()));
        let hide = Arc::new(AtomicBool::new(hide_sha_once));
        let (fs, od, st, dl) = (files.clone(), order.clone(), stop.clone(), deleted.clone());
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if st.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut c) = conn else { continue };
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && c.read(&mut b).map(|n| n == 1).unwrap_or(false) {
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let lower = head.to_lowercase();
                let mut first = head.split_whitespace();
                let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                let len: usize = lower
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                    .unwrap_or(0);
                let mut body = vec![0u8; len];
                let _ = c.read_exact(&mut body);
                let (reply, out) = if method == "PUT" {
                    if lower.contains("content-type: application/x-www-form-urlencoded") {
                        ("500 Internal Server Error", Vec::new())
                    } else if let Some((_, status)) = refuse.filter(|(suffix, _)| path.ends_with(suffix)) {
                        (status, Vec::new())
                    } else {
                        let mut files = fs.lock().unwrap();
                        match files.entry(path.clone()) {
                            std::collections::btree_map::Entry::Occupied(_) => ("409 Conflict", Vec::new()),
                            std::collections::btree_map::Entry::Vacant(v) => {
                                v.insert(body);
                                od.lock().unwrap().push(path);
                                ("201 Created", Vec::new())
                            }
                        }
                    }
                } else if method == "DELETE" {
                    let folder = format!("{path}/");
                    fs.lock().unwrap().retain(|k, _| !k.starts_with(&folder));
                    dl.lock().unwrap().push(path.clone());
                    ("204 No Content", Vec::new())
                } else if path.ends_with(".sha256") && fs.lock().unwrap().contains_key(&path) && hide.swap(false, Ordering::SeqCst) {
                    ("404 Not Found", Vec::new())
                } else if let Some(stored) = fs.lock().unwrap().get(&path) {
                    ("200 OK", stored.clone())
                } else {
                    ("404 Not Found", Vec::new())
                };
                let _ = write!(c, "HTTP/1.1 {reply}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len());
                let _ = c.write_all(&out);
            }
        });
        Store {
            addr,
            files,
            order,
            deleted,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(&self.addr);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

const SECRET: &str = "write-token-0123456789";
const NAME: &str = "paddock-dev-test-host";

fn staged(bin: &[u8]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join(NAME), bin).unwrap();
    std::fs::write(
        d.path().join(format!("{NAME}.sha256")),
        format!(
            "{}  {NAME}\n",
            paddock_dev::input_hash::hex(&<sha2::Sha256 as sha2::Digest>::digest(bin))
        ),
    )
    .unwrap();
    d
}

fn send(store: &Store, work: &tempfile::TempDir, mode: Mode) -> Outcome {
    let base = format!("http://{}/generic", store.addr);
    let e = Entry {
        base: &base,
        tool: "paddock-dev",
        hash: "h1",
        name: NAME,
        work: work.path(),
    };
    upload(&Curl, &e, SECRET, mode, &mut Vec::new())
}

fn names(keys: &[String]) -> Vec<String> {
    keys.iter().map(|k| k.rsplit('/').next().unwrap().to_string()).collect()
}

#[test]
fn the_tool_is_uploaded_with_a_put_binary_first_then_its_checksum_under_the_hash() {
    let store = Store::start(BTreeMap::new(), None);
    let w = staged(b"the tool");
    assert_eq!(
        send(&store, &w, Mode::Main),
        Outcome::Published,
        "the stand-in answers 500 to a form-labelled body"
    );
    let order = store.order.lock().unwrap().clone();
    assert_eq!(names(&order), [NAME.to_string(), format!("{NAME}.sha256")]);
    assert!(order.iter().all(|k| k.contains("/paddock-dev/h1/")), "{order:?}");
    assert_eq!(store.files.lock().unwrap().get(&order[0]).unwrap(), b"the tool");
}

#[test]
fn a_server_error_on_the_binary_stops_the_upload_and_no_checksum_is_sent() {
    let store = Store::start(BTreeMap::new(), Some((NAME, "503 Service Unavailable")));
    let w = staged(b"the tool");
    let Outcome::Failed(state, msg) = send(&store, &w, Mode::Main) else {
        panic!("expected a failure")
    };
    assert_eq!(state, "failed: HTTP 503");
    assert!(msg.contains("upload of paddock-dev-test-host failed (HTTP 503"), "{msg}");
    assert!(
        store.order.lock().unwrap().is_empty(),
        "nothing was stored, in particular no checksum"
    );
}

#[test]
fn a_half_entry_with_other_bytes_is_deleted_by_a_real_delete_and_uploaded_again_in_the_ci_tier() {
    let seed: BTreeMap<_, _> = [(format!("/generic/paddock-dev/h1/{NAME}"), b"torn".to_vec())].into();
    let store = Store::start(seed, None);
    let w = staged(b"the tool");
    assert_eq!(send(&store, &w, Mode::CiTier), Outcome::Published);
    assert_eq!(*store.deleted.lock().unwrap(), ["/generic/paddock-dev/h1"]);
    assert_eq!(names(&store.order.lock().unwrap()), [NAME.to_string(), format!("{NAME}.sha256")]);

    // The main store never deletes: the same half entry is refused there.
    let seed: BTreeMap<_, _> = [(format!("/generic/paddock-dev/h1/{NAME}"), b"torn".to_vec())].into();
    let main = Store::start(seed, None);
    assert!(matches!(send(&main, &w, Mode::Main), Outcome::Failed(..)));
    assert!(main.deleted.lock().unwrap().is_empty() && main.order.lock().unwrap().is_empty());
}
