use super::*;
use paddock_testkit::exe::write_program;
use std::time::Duration;

const TOKEN: &str = "canary-canary-canary-canary";
/// The SHA-256 of what the stand-in store gives: `here` and a line feed.
const SUM: &str = "c6006557cc52f5ddab8cb3cf6e69feec1cce3350c8d4628cc240872ad13c3c97";

struct Still;
impl Clock for Still {
    fn elapsed(&self) -> Duration {
        Duration::ZERO
    }
    fn sleep(&mut self, _: Duration) {}
}

/// A store whose `curl` follows `script`: `$URL` is what it is asked for, `$OUT` where it goes. It writes down each command line and what
/// comes in through its input.
struct Scene {
    dir: tempfile::TempDir,
    env: HashMap<String, String>,
}

impl Scene {
    fn new(script: &str) -> Scene {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().display();
        let body = format!(
            "#!/bin/sh\necho \"$*\" >> '{at}/lines'\ncat >> '{at}/input'\n\
             while [ $# -gt 0 ]; do [ \"$1\" = -o ] && OUT=$2; case $1 in https:*) URL=$1 ;; esac; shift; done\n{script}\n"
        );
        write_program(dir.path().join("curl"), body).unwrap();
        let env = [
            ("PATH", format!("{at}:/usr/bin:/bin")),
            ("GITHUB_ENV", format!("{at}/later-steps")),
            (PADDOCK_DEV_TOKEN.name, TOKEN.to_string()),
        ];
        Scene {
            env: env.map(|(name, value)| (name.to_string(), value)).into(),
            dir,
        }
    }

    fn fetch(&self, tools: &[Tool], system: &str) -> (Result<Exit, String>, String) {
        let mut out = Vec::new();
        let mut from = Store {
            address: "https://store.test",
            curl: ToolCall::new(shown(&self.dir.path().join("curl"))),
            env: &self.env,
            clock: &mut Still,
        };
        let got = from.fetch_all(tools, system, &self.dir.path().join("tools"), &mut out);
        (got, String::from_utf8(out).unwrap())
    }

    /// What a file of the scene holds; nothing when nobody wrote it.
    fn read(&self, name: &str) -> String {
        match std::fs::read_to_string(self.dir.path().join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            text => text.unwrap(),
        }
    }
}

fn tool(names: &str, files: &[&str]) -> Tool {
    let file = |store: &&str| File {
        store: store.to_string(),
        sha256: SUM.into(),
    };
    Tool {
        name: "Packer 1".into(),
        system: "linux".into(),
        variable: "PACKER".into(),
        names: names.into(),
        names_sha256: None,
        files: files.iter().map(file).collect(),
    }
}

const GIVES: &str = "echo here > \"$OUT\"; printf 200";

#[test]
fn what_the_store_has_is_named_to_the_later_steps_and_the_token_is_seen_nowhere() {
    let scene = Scene::new(GIVES);
    let (got, said) = scene.fetch(&[tool("b", &["p/1/a", "p/1/b"])], "linux");
    assert_eq!(got, Ok(Exit::Ok), "{said}");
    let folder = scene.dir.path().join("tools");
    assert_eq!(scene.read("later-steps"), format!("PACKER={}\n", folder.join("b").display()));
    let lines = scene.read("lines");
    assert!(
        lines.contains("https://store.test/p/1/a ") && lines.contains("https://store.test/p/1/b "),
        "{lines}"
    );
    assert!(scene.read("input").contains(TOKEN), "the store asks for it");
    for text in [&lines, &said] {
        assert!(!text.contains(TOKEN), "{text}");
    }
    // The token would go along.
    let follows = lines
        .split_whitespace()
        .any(|word| word == "--location" || (word.starts_with('-') && !word.starts_with("--") && word.contains('L')));
    assert!(!follows, "{lines}");
}

#[test]
fn what_the_store_lacks_is_not_measured_and_every_missing_file_is_named() {
    let scene = Scene::new("case $URL in *there) echo here > \"$OUT\"; printf 200 ;; *) printf 404; exit 22 ;; esac");
    let whole = Tool {
        variable: "OTHER".into(),
        ..tool(".", &["o/1/there"])
    };
    let (got, said) = scene.fetch(&[tool(".", &["p/1/a", "p/1/there", "p/1/c"]), whole], "linux");
    assert_eq!(got, Ok(Exit::NotMeasured), "{said}");
    for name in ["a", "c"] {
        let line = format!("::error::NOT MEASURED: https://store.test/p/1/{name} isn't in our store yet (SHA-256 {SUM})");
        assert!(said.contains(&line), "{said}");
    }
    // A tool with a part missing isn't named; the other one is.
    assert_eq!(
        scene.read("later-steps"),
        format!("OTHER={}\n", scene.dir.path().join("tools").display())
    );
}

#[test]
fn another_file_a_refused_token_and_a_file_that_is_not_there_are_no_tool() {
    for (script, names, says) in [
        ("echo other > \"$OUT\"; printf 200", ".", "is another file than the one we chose"),
        ("printf 401; exit 22", ".", "the store refuses the token"),
        ("printf 500; exit 22", ".", "could not be fetched"),
        // One missing file doesn't make a wrong one harmless.
        (
            "case $URL in *a) printf 404; exit 22 ;; esac; echo other > \"$OUT\"; printf 200",
            ".",
            "is another file",
        ),
        (GIVES, "gone", "Packer 1 came without"),
    ] {
        let scene = Scene::new(script);
        let (got, said) = scene.fetch(&[tool(names, &["p/1/a", "p/1/b"])], "linux");
        assert!(!matches!(got, Ok(Exit::Ok | Exit::NotMeasured)), "{script}: {got:?}");
        assert!(format!("{got:?}{said}").contains(says), "{script}: {got:?} {said}");
        assert_eq!(scene.read("later-steps"), "", "{script}");
        assert!(
            !scene.dir.path().join("tools/b").try_exists().unwrap() || script == GIVES,
            "{script}: it stays"
        );
    }
}

#[test]
fn without_a_token_nothing_is_asked() {
    let mut scene = Scene::new(GIVES);
    scene.env.remove(PADDOCK_DEV_TOKEN.name);
    let (got, said) = scene.fetch(&[tool(".", &["p/1/a"])], "linux");
    assert_eq!(got, Ok(Exit::Failure));
    assert!(said.contains("PADDOCK_DEV_TOKEN isn't set"), "{said}");
    assert_eq!(scene.read("lines"), "");
}

#[test]
fn a_system_gets_only_its_own_tools() {
    let scene = Scene::new(GIVES);
    let (got, said) = scene.fetch(&[tool(".", &["p/1/a"])], "macos");
    assert_eq!((got, scene.read("lines").as_str()), (Ok(Exit::Ok), ""));
    assert!(said.contains("macos brings all"), "{said}");
}

#[test]
fn an_archive_is_unpacked_beside_the_other_files() {
    let scene = Scene::new(GIVES);
    let unzip = "#!/bin/sh\n[ -s \"$2\" ] && mkdir \"$4/packer-1\" && echo x > \"$4/packer-1/packer.exe\"\n";
    write_program(scene.dir.path().join("unzip"), unzip).unwrap();
    let (got, said) = scene.fetch(&[tool("packer-1/packer.exe", &["p/1/p.zip"])], "linux");
    assert_eq!(got, Ok(Exit::Ok), "{said}");
    assert!(scene.read("later-steps").ends_with("packer-1/packer.exe\n"));
}

#[test]
fn what_came_out_of_an_archive_is_compared_before_it_is_named() {
    // The SHA-256 of `x` and a line feed, and another one.
    for (sum, good) in [
        ("73cb3858a687a8494ca3323053016282f3dad39d42cf62ca4e79dda2aac7d9ac", true),
        (SUM, false),
    ] {
        let scene = Scene::new(GIVES);
        let unzip = "#!/bin/sh\nmkdir \"$4/packer-1\" && echo x > \"$4/packer-1/packer.exe\"\n";
        write_program(scene.dir.path().join("unzip"), unzip).unwrap();
        let tool = Tool {
            names_sha256: Some(sum.into()),
            ..tool("packer-1/packer.exe", &["p/1/p.zip"])
        };
        let (got, said) = scene.fetch(&[tool], "linux");
        assert_eq!(got.is_ok(), good, "{got:?} {said}");
        assert_eq!(scene.read("later-steps").is_empty(), !good);
    }
}

#[test]
fn the_list_in_the_repository_is_one_that_this_reader_takes() {
    let list: List = toml::from_str(include_str!("../../../../crates/paddock-bundle/packing-tools.toml")).unwrap();
    let systems: Vec<_> = list.tool.iter().map(|tool| tool.system.as_str()).collect();
    assert_eq!(systems, ["windows", "linux"]);
    for file in list.tool.iter().flat_map(|tool| &tool.files) {
        assert_eq!(file.store.split('/').count(), 3, "package, version, file: {}", file.store);
        assert_eq!(file.sha256.len(), 64, "{}", file.store);
    }
}

/// A `cargo` that "builds" a bundler which writes down what it was given and ends with `code`.
fn made(code: i32) -> (Result<i32, String>, String) {
    let scene = Scene::new("");
    let dir = scene.dir.path();
    let folders = Folders {
        root: dir.join("repo"),
        app: dir.join("app"),
        out: dir.join("out"),
        build: dir.join("build"),
    };
    std::fs::create_dir_all(folders.root.join("crates")).unwrap();
    let bundler = format!("#!/bin/sh\\nenv > {0}/env\\necho $* > {0}/given\\nexit {code}\\n", dir.display());
    let cargo = format!(
        "#!/bin/sh\nenv > {0}/cargo-env\necho \"$PWD $*\" > {0}/cargo-was\nmkdir -p {0}/build/bundler/debug\nprintf '{bundler}' > {0}/build/bundler/debug/paddock-bundle\n\
         chmod +x {0}/build/bundler/debug/paddock-bundle\n",
        dir.display()
    );
    write_program(dir.join("cargo"), cargo).unwrap();
    let mut env = scene.env.clone();
    env.insert("PADDOCK_MAKENSIS".into(), "/m".into());
    env.insert("PADDOCK_UPDATE_PUBKEY".into(), "public".into());
    let got = make_with(&folders, &env, &mut Vec::new());
    let given = scene.read("cargo-env") + &scene.read("env") + &scene.read("given") + &scene.read("cargo-was");
    (
        got,
        given
            .replace(&paddock_env::winpath::real_for_tools(dir).unwrap(), "AT")
            .replace(&shown(dir), "AT"),
    )
}

#[test]
fn the_bundler_is_built_and_started_and_its_answer_is_the_answer() {
    for code in [0, 1, 6] {
        let (got, given) = made(code);
        assert_eq!(got, Ok(code), "{given}");
        assert!(given.contains("AT/app AT/repo/crates/paddock-setup AT/build AT/out\n"), "{given}");
        assert!(given.contains("AT/repo/crates build --locked -p paddock-bundle"), "{given}");
        assert!(given.contains("PADDOCK_MAKENSIS=/m\n"), "{given}");
        // Both the app and `paddock-setup` are built with it.
        assert!(given.contains("PADDOCK_UPDATE_PUBKEY=public\n"), "{given}");
        // Cargo starts the `build.rs` of every dependency, and the bundler builds what the branch brings.
        assert_eq!(given.lines().filter(|line| line.starts_with("PATH=")).count(), 2, "{given}");
        assert!(!given.contains(TOKEN), "{given}");
    }
}
