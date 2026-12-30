//! ADR 0001 in code: the request path has no way to reach the network.

#[cfg(unix)]
use paddock_testkit::TestCommand;
use std::path::Path;

fn src(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name)).unwrap()
}

#[test]
fn request_handlers_cannot_reach_the_network() {
    // The route handlers and everything on the request path never mention the outbound client or an HTTP client.
    for f in ["http.rs", "serving.rs", "auth.rs"] {
        let s = src(f);
        for banned in ["reqwest", "egress", "Egress", "TcpStream", "hyper::client"] {
            assert!(!s.contains(banned), "{f} must not use {banned} (ADR 0001)");
        }
    }
}

#[test]
fn only_egress_builds_an_http_client() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if name == "egress.rs" || !name.ends_with(".rs") {
            continue;
        }
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(
            !s.contains("reqwest"),
            "{name} must not use reqwest: outbound HTTP is egress.rs only"
        );
    }
}

#[test]
fn engines_get_a_scrubbed_environment_and_offline_flag() {
    let args = pitwall_core::llama::args(&pitwall_core::llama::Launch {
        model: "m".into(),
        mmproj: None,
        alias: "a".into(),
        port: 4000,
        context: 1024,
        gpu_layers: None,
        threads: 0,
        parallel: 1,
        kind: pitwall_core::llama::ServeKind::Chat,
        cache_ram_mib: 0,
        slot_save_path: None,
    });
    assert!(args.contains(&"--offline".to_string()));
    let host = args.iter().position(|a| a == "--host").unwrap();
    assert_eq!(args[host + 1], "127.0.0.1");
}

#[test]
fn the_update_checker_only_asks_hugging_face_for_repositories_through_the_url_builders() {
    // ADR 0017: a model update check goes through egress (no HTTP client of its own), builds its URLs only with the
    // core's repository URL builders (so only an allow-listed host and a validated repository id can be asked) and
    // never mentions another address.
    let s = src("updates.rs");
    for banned in [
        "reqwest",
        "TcpStream",
        "hyper::client",
        "http://",
        "https://",
        "huggingface.co/",
        ".post(",
        "send(",
    ] {
        let code = s.split("#[cfg(test)]").next().unwrap();
        let code: String = code
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!code.contains(banned), "updates.rs must not contain {banned:?}");
    }
    assert!(s.contains("hf::tree_url(repo)") && s.contains("hf::info_url(repo)"));
    assert!(s.contains("get_json"), "listings are fetched with the egress client's GET only");
    // Everything that reaches the checker from the library is a repository id of a model that was downloaded.
    let lib = src("library.rs");
    assert!(lib.contains("Installed::from_disk"));
}

/// The check of the whole app (`scripts/ci/privacy-check.sh`) over a small copy of the tree: it names a second user of `reqwest`, and
/// a folder that isn't there is "not known", never "nothing found".
#[cfg(unix)]
#[allow(clippy::disallowed_methods)] // a test that starts one short script and waits for its end
#[test]
fn the_check_of_the_whole_app_fails_on_a_second_user_and_on_a_folder_it_cannot_read() {
    let app = tempfile::tempdir().unwrap();
    let put = |path: &str, text: &str| {
        let path = app.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    put(
        "scripts/ci/privacy-check.sh",
        include_str!("../../../../scripts/ci/privacy-check.sh"),
    );
    put("crates/pitwall-server/src/egress.rs", "use reqwest::Client;\n");
    put("crates/pitwall-server/Cargo.toml", "reqwest = \"0.13\"\n");
    let run = || {
        let out = TestCommand::new("bash")
            .arg(app.path().join("scripts/ci/privacy-check.sh"))
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let (passed, said) = run();
    assert!(!passed && said.contains("not known"), "app/src-tauri is missing: {said}");
    put("app/src-tauri/src/lib.rs", "pub mod tray;\n");
    assert_eq!(run(), (true, "reqwest: 3 files searched\n".to_string()));
    put("app/src-tauri/src/lib.rs", "use reqwest::get;\n");
    let (passed, said) = run();
    assert!(!passed && said.contains("app/src-tauri/src/lib.rs:1:"), "{said}");
    put("app/src-tauri/src/lib.rs", "pub mod tray;\n");
    put("app/src-tauri/Cargo.toml", "reqwest = \"0.13\"\n");
    let (passed, said) = run();
    assert!(!passed && said.contains("only pitwall-server may depend on reqwest"), "{said}");
}
