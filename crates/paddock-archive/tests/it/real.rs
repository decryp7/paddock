//! For one measurement: the files of Gitea's runner 6.2.1. It ends red on purpose, because its message holds the numbers.

use paddock_archive::{Limits, NoControl, expand_xz};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

fn run(program: &str, args: &[&str]) -> Vec<u8> {
    let out = Command::new(program).args(args).output().unwrap();
    assert!(out.status.success(), "{program} {args:?}: {out:?}");
    out.stdout
}

#[test]
fn the_real_files_come_out_as_xz_writes_them() {
    let d = tempfile::tempdir().unwrap();
    let text = |p: &Path| p.to_str().unwrap().to_string();
    let mut files: Vec<PathBuf> = vec![];
    for name in ["darwin-arm64", "windows-amd64.exe"] {
        let file = format!("gitea-runner-6.2.1-{name}.xz");
        let to = d.path().join(&file);
        let url = format!("https://dl.gitea.com/gitea-runner/6.2.1/{file}");
        run("curl", &["-sSfL", "-o", &text(&to), &url]);
        files.push(to);
    }
    // The Windows program again, through the filter for programs, and through two filters before the packing.
    let program = d.path().join("program");
    std::fs::write(&program, run("xz", &["-dc", &text(&files[1])])).unwrap();
    for (name, filters) in [
        ("x86.xz", &["--x86", "--lzma2=preset=6"][..]),
        (
            "three.xz",
            &["--delta=dist=4", "--x86", "--lzma2=preset=9"][..],
        ),
    ] {
        let to = d.path().join(name);
        let mut args = vec!["--format=xz", "-c"];
        args.extend(filters);
        let from = text(&program);
        args.push(&from);
        std::fs::write(&to, run("xz", &args)).unwrap();
        files.push(to);
    }
    let mut report = String::new();
    for file in &files {
        let want = run("xz", &["-dc", &text(file)]);
        let out = d.path().join("out");
        let mut ours = vec![];
        let mut before = vec![];
        for _ in 0..3 {
            let start = Instant::now();
            let n = expand_xz(file, &out, &Limits::default(), &NoControl).unwrap();
            ours.push(start.elapsed().as_millis());
            assert_eq!(n, want.len() as u64);
            assert!(std::fs::read(&out).unwrap() == want, "{file:?}");
            let start = Instant::now();
            let mut r = std::io::BufReader::new(std::fs::File::open(file).unwrap());
            let mut w = std::fs::File::create(d.path().join("old")).unwrap();
            let done = lzma_rs::xz_decompress(&mut r, &mut w);
            w.sync_all().unwrap();
            before.push(
                done.map(|()| start.elapsed().as_millis())
                    .map_err(|e| format!("{e:?}")),
            );
        }
        report += &format!(
            "{}: {} to {} bytes, same as xz -d; lzma-rust2 {ours:?} ms; lzma-rs {before:?} ms | ",
            file.file_name().unwrap().to_str().unwrap(),
            file.metadata().unwrap().len(),
            want.len()
        );
    }
    panic!("MEASURED {report}");
}
