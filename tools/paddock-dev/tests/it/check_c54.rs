//! C54 (work a person waits for never runs at a starvable OS level), ported from the JavaScript host (decision 371): the Rust check
//! against the JavaScript check's answers, on fixture trees (every input of the retired `c54-background-qos.test.mjs`) and on this tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const BG: &str = "unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0) };";

fn plist(body: &str) -> String {
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n{body}\n</dict>\n</plist>\n")
}

fn join(lines: &[&str]) -> String {
    lines.join("\n")
}

#[test]
fn c54_identifiers_in_code_and_the_good_levels() {
    let d = tree_of(&[
        ("src/a_bad.rs", &format!("fn lower() {{\n    {BG}\n}}\n")),
        (
            "src/b_bad.rs",
            "use libc::qos_class_t::QOS_CLASS_BACKGROUND;\nfn f() { set(QOS_CLASS_BACKGROUND) }\n",
        ),
        ("src/c_good.rs", "fn lower() { set(QOS_CLASS_UTILITY) }\n"),
        (
            "src/d_good.rs",
            "// macOS was QOS_CLASS_BACKGROUND\n/// not `QOS_CLASS_BACKGROUND`\nlet m = \"must not be QOS_CLASS_BACKGROUND\";\n",
        ),
        (
            "src/e_bad.rs",
            &join(&[
                "use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};",
                "unsafe { SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_BEGIN) };",
                "unsafe { SetPriorityClass(child, IDLE_PRIORITY_CLASS) };",
                "unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_IDLE) };",
                "unsafe { libc::sched_setscheduler(0, libc::SCHED_IDLE, &param) };",
                "ioprio_set(IOPRIO_WHO_PROCESS, 0, IOPRIO_CLASS_IDLE << 13);",
                "unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, pid, libc::PRIO_DARWIN_BG) };",
                "unsafe { setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_THREAD, IOPOL_THROTTLE) };",
                "SetProcessInformation(h, ProcessPowerThrottling, &state as *const _ as _, size);",
                "SetThreadInformation(h, ThreadPowerThrottling, &state as *const _ as _, size);",
            ]),
        ),
        (
            "src/f_good.rs",
            &join(&[
                "unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };",
                "unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };",
                "unsafe { SetPriorityClass(child, BELOW_NORMAL_PRIORITY_CLASS) };",
                "unsafe { libc::setpriority(libc::PRIO_PROCESS, tid, 10) };",
                "unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };",
                "const MY_SCHED_IDLE_HINT: u32 = 0;",
                "unsafe { setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_THREAD, IOPOL_UTILITY) };",
            ]),
        ),
    ]);
    hold("c54-identifiers", "C54", d.path());
}

#[test]
fn c54_raw_numbers_constants_and_the_thread_priority_crate() {
    let d = tree_of(&[
        (
            "src/a_bad.rs",
            &join(&[
                "cmd.creation_flags(0x40);",
                "cmd.creation_flags(0x0010_0000 | CREATE_NO_WINDOW.0);",
                "unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(0x0001_0000)) };",
                "unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(-15)) };",
                "unsafe { SetPriorityClass(child, PROCESS_CREATION_FLAGS(64)) };",
            ]),
        ),
        (
            "src/b_good.rs",
            "cmd.creation_flags(0x0001_0000);\ncmd.creation_flags(0x4000 | 0x0800_0000);\nTHREAD_PRIORITY(-1)\n",
        ),
        (
            "src/c_bad.rs",
            &join(&[
                "Command::new(\"taskpolicy\").args([\"-c\", \"maintenance\", exe]);",
                "Command::new(\"taskpolicy\").args([\"-d\", \"throttle\", exe]);",
                "const IDLE_FLAGS: u32 = 0x40 | 0x0800_0000;",
                "cmd.creation_flags(IDLE_FLAGS);",
                "const BG: i32 = 0x0001_0000;",
                "unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(BG)) };",
                "unsafe { libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13) };",
                "set_thread_priority_and_policy(t, p, ThreadSchedulePolicy::Normal(NormalThreadSchedulePolicy::Idle))?;",
                "set_winapi_thread_priority(h, WinAPIThreadPriority::BackgroundModeBegin)?;",
            ]),
        ),
        (
            "src/d_good.rs",
            "const GENTLE: u32 = 0x4000;\ncmd.creation_flags(GENTLE);\nlet x = 2 << 13;\n",
        ),
        ("src/e_good.rs", "set_current_thread_priority(ThreadPriority::Min)?;\n"),
        (
            "src/f_edge.rs",
            &join(&[
                "ioprio_set(1, 0, 24576);",
                "ioprio_set(1, 0, 0xFFFF_FFFF_0000);",
                "x.3 << 13;",
                "a3 << 13;",
                "let y = 3 <<13;",
                "creation_flags(creation_flags(creation_flags(0x40)));",
                "creation_flags(THREAD_PRIORITY(",
                "my_creation_flags(0x40);",
            ]),
        ),
    ]);
    hold("c54-numbers", "C54", d.path());
}

#[test]
fn c54_commands_by_basename_and_their_own_argument_lists() {
    let d = tree_of(&[
        (
            "src/a_bad.rs",
            &join(&[
                "let c = Command::new(\"taskpolicy\").arg(\"-b\").arg(exe).spawn()?;",
                "let c = Command::new(\"/usr/sbin/taskpolicy\")",
                "    .args([\"-c\", \"background\", \"--\", exe])",
                "    .spawn()?;",
                "sh(&format!(\"taskpolicy -b {exe}\"));",
                "Command::new(\"ionice\").args([\"-c3\", \"-p\", &pid]);",
                "Command::new(\"ionice\").args([\"-c\", \"3\", \"-p\", &pid]);",
                "Command::new(\"chrt\").args([\"--idle\", \"0\", exe]);",
                "sh(\"nice -n 19 chrt -i 0 make\");",
            ]),
        ),
        (
            "src/b_good.rs",
            &join(&[
                "// taskpolicy -b would starve it; PRIO_DARWIN_BG too",
                "let c = Command::new(\"taskpolicy\").arg(\"-c\").arg(\"utility\").arg(exe);",
                "let m = \"not PRIO_DARWIN_BG\";",
                "Command::new(\"ionice\").args([\"-c2\", \"-n7\", \"-p\", &pid]);",
                "let help = \"see the taskpolicy man page\";",
                "Command::new(\"chrt\").args([\"--batch\", \"0\", exe]);",
            ]),
        ),
        (
            "src/c_good.rs",
            "Command::new(\"taskpolicy\").args([\"-c\", \"utility\", exe]).spawn()?;\nlet ls = [\"-b\"];\nsh(\"taskpolicy -c utility make; ls -b\");\nsh(\"chrt --batch 0 make && grep -i x\");\n",
        ),
        (
            "src/d_edge.rs",
            &join(&[
                "sh(\"taskpolicy -cbackground make\");",
                "sh(\"taskpolicy -dthrottle make\");",
                "sh(\"ionice --class=idle -p 1\");",
                "sh(\"ionice --class idle -p 1\");",
                "sh(\"taskpolicy -b; ls\");",
                "sh(\"taskpolicy x; taskpolicy -b\");",
                "sh(\"taskpolicy x ionice -c3\");",
                "sh(\"taskpolicy\\n-b\");",
            ]),
        ),
    ]);
    hold("c54-commands", "C54", d.path());
}

#[test]
fn c54_service_settings_in_plists_units_and_the_rust_that_renders_them() {
    let d = tree_of(&[
        ("a_bg.plist", &plist("    <key>ProcessType</key>\n    <string>Background</string>")),
        (
            "a_adaptive.plist",
            &plist("    <key>ProcessType</key>\n    <string>Adaptive</string>"),
        ),
        (
            "a_xpc.plist",
            &plist(
                "    <key>MachServices</key>\n    <dict><key>net.x</key><true/></dict>\n    <key>ProcessType</key>\n    <string>Adaptive</string>",
            ),
        ),
        ("a_lowio.plist", &plist("    <key>LowPriorityIO</key>\n    <true/>")),
        ("a_lowbg.plist", &plist("    <key>LowPriorityBackgroundIO</key>\n    <true/>")),
        ("a_false.plist", &plist("    <key>LowPriorityIO</key>\n    <false/>")),
        (
            "a_comment.plist",
            &plist("    <!-- <key>LowPriorityIO</key><true/> -->\n    <key>ProcessType</key>\n    <string>Standard</string>"),
        ),
        (
            "a_args.plist",
            &plist(
                "    <key>ProgramArguments</key>\n    <array>\n      <string>/usr/sbin/taskpolicy</string>\n      <string>-b</string>\n      <string>/bin/x</string>\n    </array>",
            ),
        ),
        ("a_shell.plist", &plist("    <string>taskpolicy -b /bin/x; ionice -c3 y</string>")),
        ("b_io.service", "[Service]\nNice=10\nIOSchedulingClass=idle\n"),
        ("b_both.service", "[Service]\nIOSchedulingClass = 3\nCPUSchedulingPolicy=idle\n"),
        (
            "b_good.service",
            "[Service]\n# IOSchedulingClass=idle\nIOSchedulingClass=best-effort\nCPUSchedulingPolicy=batch\n",
        ),
        (
            "b_exec.timer",
            "[Service]\nExecStart=-@/usr/bin/ionice ionice-alias -c3 /x\nExecStop=!!/usr/bin/chrt --idle 0 /y\nExecReload=\n",
        ),
        ("c/systemd/x.conf", "[Service]\nIOSchedulingClass=idle\n"),
        ("c/other.conf", "[Service]\nIOSchedulingClass=idle\n"),
    ]);
    hold("c54-services", "C54", d.path());
}

#[test]
fn c54_service_settings_from_rust_sources() {
    let d = tree_of(&[
        (
            "src/a.rs",
            r#"fn unit(o: &mut String) {
    o.push_str("Nice=10\nCPUWeight=20\nIOSchedulingClass=idle\n");
}
"#,
        ),
        (
            "src/b.rs",
            "const P: &str = \"\\t<key>ProcessType</key>\\n\\t<string>Background</string>\\n\";\n",
        ),
        (
            "src/c.rs",
            "fn f(o: &mut String) {\n    key(o, \"LowPriorityIO\");\n    o.push_str(\"    <true/>\\n\");\n}\n",
        ),
        (
            "src/d.rs",
            "fn f(o: &mut String) {\n    key(o, \"LowPriorityIO\");\n    o.push_str(\"    <false/>\\n\");\n}\n",
        ),
        ("src/e.rs", "fn parse(t: &str) -> bool { t.contains(\"LowPriorityIO\") }\n"),
        (
            "src/f.rs",
            "// writes IOSchedulingClass=idle and <key>LowPriorityIO</key>\nfn f() {}\n",
        ),
        (
            "src/g.rs",
            "let spec = ServiceSpec::builder(\"x\")\n    .process_type(ProcessType::Background)\n    .build();\n",
        ),
        ("src/h.rs", "    .process_type(ProcessType::Interactive)\n"),
        (
            "src/i.rs",
            &join(&[
                "const A: &str = \"<plist><dict><key>MachServices</key><dict/><key>ProcessType</key><string>Adaptive</string></dict></plist>\";",
                "const B: &str = \"<plist><dict><key>ProcessType</key><string>Adaptive</string></dict></plist>\";",
            ]),
        ),
        (
            "src/j.rs",
            &join(&[
                "fn plist(o: &mut String, spec: &Spec) {",
                "    key(o, \"LowPriorityIO\");",
                "    string(o, \"    \", spec.io());",
                "    key(o, \"RunAtLoad\");",
                "    o.push_str(\"    <true/>\\n\");",
                "}",
            ]),
        ),
        (
            "src/k.rs",
            &join(&[
                "fn f(o: &mut String) {",
                "    key(o, \"ProcessType\");",
                "    let a = 1;",
                "    let b = 2;",
                "    let c = 3;",
                "    string(o, \"Background\");",
                "    key(o, \"ProcessType\");",
                "    string(o, \"Adaptive\");",
                "    key(o, \"ProcessType\");",
                "    string(o, \"Background\");",
                "    key(o, \"ProcessType\"); string(o, \"Background\");",
                "}",
            ]),
        ),
    ]);
    hold("c54-rust-services", "C54", d.path());
}

#[test]
fn c54_tests_match_arms_waivers_and_unused_waivers() {
    let code = "fn render(o: &mut String) { o.push_str(\"IOSchedulingClass=idle\\n\"); }\n";
    let tests = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn it() { assert!(render().contains(\"IOSchedulingClass=idle\\n\")); }\n}\n";
    let d = tree_of(&[
        ("src/a_code_and_tests.rs", &format!("{code}{tests}")),
        ("crates/a/tests/golden/a.service", "[Service]\nIOSchedulingClass=idle\n"),
        ("crates/a/tests/it/render.rs", code),
        (
            "src/b_tests_mod.rs",
            "fn f() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { assert_ne!(class(), QOS_CLASS_BACKGROUND); }\n}\n",
        ),
        (
            "src/c_arms.rs",
            "match class {\n    QOS_CLASS_BACKGROUND => \"background\",\n    Some(SCHED_IDLE) => \"idle\",\n    _ => \"other\",\n}\nmatch self {\n    ProcessType::Background => \"Background\",\n}\n",
        ),
        (
            "src/d_reason.rs",
            &format!("// conformance: background-qos — cache sweeps nobody waits on\n{BG}\n"),
        ),
        ("src/e_no_reason.rs", &format!("{BG} // conformance: background-qos\n")),
        (
            "src/f_other_line.rs",
            &format!("set(QOS_CLASS_UTILITY); // conformance: background-qos — idle sweep\n{BG}\n"),
        ),
        (
            "src/g_in_string.rs",
            &format!("let s = \"// conformance: background-qos — nobody waits\";\n{BG}\n"),
        ),
        (
            "src/h_same_line_string.rs",
            &format!("{BG} let s = \"conformance: background-qos — nobody waits\";\n"),
        ),
        (
            "src/i_stale.rs",
            "// conformance: background-qos — the old idle sweep\nset(QOS_CLASS_UTILITY);\n",
        ),
        ("src/j_short_reason.rs", &format!("// conformance: background-qos — ab\n{BG}\n")),
        (
            "src/k_dashes.rs",
            &format!("// conformance: background-qos -- two dashes then a reason\n{BG}\n"),
        ),
        (
            "linux/agent.service",
            "[Service]\n# conformance: background-qos — nightly cache sweep nobody waits on\nIOSchedulingClass=idle\n",
        ),
        (
            "macos/agent.plist",
            &plist("    <key>ProcessType</key>\n    <string>Background</string>"),
        ),
        (
            "win/w.rs",
            "fn lower() {\n    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };\n}\n",
        ),
        ("crates/a/src/bad.rs", &format!("fn lower() {{\n    {BG}\n}}\n")),
        ("crates/a/src/bare.rs", &format!("// conformance: background-qos\n{BG}\n")),
    ]);
    hold("c54-waivers", "C54", d.path());
}

#[test]
fn c54_the_lexer_reads_comments_strings_raw_strings_chars_and_lifetimes() {
    let d = tree_of(&[
        (
            "src/a.rs",
            &join(&[
                "/* a /* nested QOS_CLASS_BACKGROUND */ still a comment SCHED_IDLE */ let x = SCHED_IDLE;",
                "let r = r#\"a \"quoted\" QOS_CLASS_BACKGROUND\"#; let y = QOS_CLASS_BACKGROUND;",
                "let b = b\"IOPOL_THROTTLE\"; let z = IOPOL_THROTTLE;",
                "let c = '\"'; let w = PRIO_DARWIN_BG; let l: &'static str = \"x\"; let v = SCHED_IDLE;",
                "let u = '\\u{41}'; let t = '\\''; let s = IDLE_PRIORITY_CLASS;",
                "let e = '😀'; let emoji = \"😀 THREAD_PRIORITY_IDLE\"; let q = THREAD_PRIORITY_IDLE;",
                "let esc = \"a \\\" SCHED_IDLE \\\\\"; let k = SCHED_IDLE;",
                "let cs = cr\"SCHED_IDLE\"; let m = SCHED_IDLE;",
            ]),
        ),
        (
            "src/b.rs",
            "let open = \"never closed QOS_CLASS_BACKGROUND\nlet next = QOS_CLASS_BACKGROUND;\n",
        ),
        ("src/c.rs", "/* never closed QOS_CLASS_BACKGROUND\nlet next = SCHED_IDLE;\n"),
        ("src/d.rs", "let é = SCHED_IDLE; // é SCHED_IDLE\nlet 😀x = SCHED_IDLE;\n"),
        (
            "src/e.rs",
            "#[cfg(test)]\n#[allow(dead_code)]\npub(crate) mod t {\n    fn f() { SCHED_IDLE }\n}\nfn after() { SCHED_IDLE }\n",
        ),
        (
            "src/f.rs",
            "#[cfg(test)]\nuse x::y;\nfn after() { SCHED_IDLE }\n#[cfg(test)] mod inline { fn g() { SCHED_IDLE } }\nfn z() { SCHED_IDLE }\n",
        ),
    ]);
    hold("c54-lexer", "C54", d.path());
}

#[test]
fn live_c54_tree_run_is_sound() {
    live_tree_sound("C54");
}

/// ER-33: a source the check lists but cannot read. The JavaScript check skipped the file (`tree.read` is null); the port reports
/// "not measured".
#[cfg(unix)]
#[test]
fn c54_an_unreadable_source_is_not_measured_where_the_javascript_passed_over_it() {
    crate::ported::blind(
        "c54-blind-source",
        "C54",
        &[("src/a_bad.rs", &format!("fn lower() {{\n    {BG}\n}}\n"))],
        "src/a_bad.rs",
        "JS: tree.read is null, the file is skipped, clean",
    );
}

/// The check's own source names the starvable levels it reports; the engine leaves findings in it out (`Check::own_source`), so it needs
/// no waiver at each name, and the same text in another file is still found.
#[test]
fn c54_its_own_source_is_not_judged_and_the_same_text_elsewhere_is() {
    let text = format!("fn lower() {{\n    {BG}\n}}\n");
    let d = tree_of(&[
        ("tools/paddock-dev/src/check/c54.rs", &text),
        ("tools/paddock-dev/src/other.rs", &text),
    ]);
    let answer = crate::ported::rust_answer("C54", d.path(), "fixture");
    let files: Vec<&str> = answer["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["file"].as_str().unwrap())
        .collect();
    assert_eq!(files, ["tools/paddock-dev/src/other.rs"], "{answer}");
}
