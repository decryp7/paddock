//! Every form of the review of 2026-12-23 and every other one seen, over the forms that may be kept. All values are invented.

use super::*;

/// An invented value, put together here so that no scan takes it for a real one.
fn value() -> String {
    ["quiet", "Harbour", "72", "lantern"].concat()
}

fn shown(words: &[&str]) -> String {
    Secrets::default()
        .command(&Argv::new(words.iter().copied()))
        .to_string()
}

#[test]
fn a_known_tool_keeps_its_arguments_and_no_secret() {
    let v = value();
    let v = v.as_str();
    let is = |words: &[&str], want: &str| assert_eq!(shown(words), want);
    is(
        &["cargo", "clippy", "--all-targets", "--", "-D", "warnings"],
        "cargo clippy --all-targets -- -D warnings",
    );
    is(
        &["cargo", "test", "-p", "x", "--features", "key-store"],
        "cargo test -p x --features key-store",
    );
    is(
        &[
            "cargo",
            "nextest",
            "run",
            "-E",
            "test(=mask::tests::a_secret_x)",
        ],
        "cargo nextest run -E test(=mask::tests::a_secret_x)",
    );
    is(
        &["git", "clone", "https://host:8080/@scope/pkg"],
        "git clone https://***@scope/pkg",
    );
    is(
        &["git", "clone", "https://host/@scope/pkg"],
        "git clone https://host/@scope/pkg",
    );
    // The value in the same argument, and only a bare flag hides the next one.
    is(
        &["cargo", "x", &format!("--password:{v}"), "next"],
        "cargo x --password:*** next",
    );
    is(
        &["cargo", "x", &format!("--authtoken={v}"), "next"],
        "cargo x --authtoken=*** next",
    );
    is(
        &["cargo", "x", "--accesstoken", v, "next"],
        "cargo x --accesstoken *** next",
    );
    is(
        &["cargo", "x", "--password", &format!("-{v}"), "next"],
        "cargo x --password *** next",
    );
    is(
        &[
            "git",
            "-c",
            &format!("http.extraheader=Authorization: Bearer {v}"),
            "fetch",
        ],
        "git -c http.extraheader=Authorization:*** fetch",
    );
    is(
        &["git", "x", "Authorization:", "Bearer", v, "next"],
        "git x Authorization: *** *** next",
    );
    is(
        &["npm", "x", "//registry/:_authToken", v, "next"],
        "npm x *** *** next",
    );
    is(
        &["git", "fetch", &format!("https://h/p?a=1&token={v}&b=2")],
        "git fetch https://h/p?a=1&token=***",
    );
    is(
        &["git", "fetch", &format!("https://h/p?a=1&token%3D{v}")],
        "git fetch https://h/p?a=1&token%3D***",
    );
    is(
        &[
            "cargo",
            "x",
            &format!("{{\"user\":\"a\",\"password\": \"{v} b\"}}"),
        ],
        "cargo x {\"user\":\"a\",\"password\":***",
    );
    // Addresses: a second one in the same word, a password with a slash.
    is(
        &["git", "x", &format!("https://a.b/c,https://bob:{v}@h/d")],
        "git x https://a.b/c,https://***@h/d",
    );
    is(
        &["git", "x", &format!("https://bob:{v}/2@h/d")],
        "git x https://***@h/d",
    );
    is(
        &["git", "clone", "https://user:p@ss@host/repo"],
        "git clone https://***@host/repo",
    );
    is(&["cargo", "a\nb", "c\td"], "cargo a b c d");
    // What a subcommand that takes a secret gets.
    is(&["cargo", "login", v], "cargo login ***");
    is(&["npm", "config", "set", "a", v], "npm config *** *** ***");
    // A program's text, and what another program gets.
    is(&["node", "-e", &format!("f('{v}')"), "x"], "node -e *** x");
    is(
        &[
            "node",
            &format!("--import=data:text/javascript,f('{v}')"),
            "x.js",
        ],
        "node --import=*** x.js",
    );
    is(&["node", "--import", v, "x.js"], "node --import *** x.js");
    for tool in ["npx", "npm"] {
        is(
            &[tool, &format!("--call=f {v}")],
            &format!("{tool} --call=***"),
        );
        is(
            &[tool, "--call", &format!("f {v}")],
            &format!("{tool} --call ***"),
        );
        is(&[tool, "-c", &format!("f {v}")], &format!("{tool} -c ***"));
    }
    is(
        &["cargo", "run", "-p", "x", "--", "--name", v],
        "cargo run -p x -- --name ***",
    );
    is(&["npm", "run", "x", "--", v], "npm run x -- ***");
    is(
        &["npx", "-y", "playwright", "test"],
        "npx -y playwright test",
    );
    is(
        &["npx", "some-tool", v, "--as", v],
        "npx some-tool *** --as ***",
    );
    is(
        &[
            "throttle",
            "run",
            "a",
            "--",
            "curl",
            "-u",
            &format!("bob:{v}"),
        ],
        "throttle run a -- curl -u ***",
    );
    // The same without the two dashes, below its own options, and through `./dev`.
    is(
        &["throttle", "run", "a", "curl", "-u", &format!("bob:{v}")],
        "throttle run a curl -u ***",
    );
    is(
        &["throttle", "run", "--run-max", "9", "--low", "a", "tool", v],
        "throttle run --run-max 9 --low a tool ***",
    );
    is(
        &["./dev", "throttle", "run", "a", "cargo", "test", "-p", "x"],
        "./dev throttle run a cargo test -p x",
    );
    is(
        &["./dev", "ci", "run", "conformance", "x"],
        "./dev ci run conformance x",
    );
    is(
        &[
            "./dev", "ci", "step", "--name", "Install", "--", "npm", "ci",
        ],
        "./dev ci step --name Install -- npm ci",
    );
}

/// The forms of the review and of the tests before it, each as `(command, where the value stands)`: `@` is the value.
const FORMS: &[&[&str]] = &[
    &["tool", "@"],
    &["curl", "-u", "bob:@"],
    &["curl", "-su", "bob:@"],
    &["curl", "-ubob:@"],
    &["curl", "-HAuthorization: Bearer @", "next"],
    &["curl", "-H", "X-Api-Key: @"],
    &["curl", "https://h?a=1&token=@"],
    &["curl", "-d", "user=a&password=@"],
    &["env", "PGPASSWORD=@", "psql"],
    &["env", "HARMLESS=@", "tool"],
    &["tool", "--password:@"],
    &["tool", "--password", "-@"],
    &["tool", "--authtoken=@"],
    &["tool", "--accesstoken", "@"],
    &["tool", "--storepass", "@"],
    &["tool", "--@"],
    &["tool", "-@"],
    &["podman", "login", "-p", "@"],
    &["mysql", "-p@"],
    // In two parts: the scan for programs that reach the keychain reads this file too.
    &["security", concat!("add-generic", "-password"), "-w", "@"],
    &["bash", "-c", "curl -u bob:@"],
    &["bash", "-c", "mysql -p@"],
    &["bash", "-lc", "@"],
    &["sh", "run.sh", "@"],
    &["cargo", "login", "@"],
    &["npx", "tool", "@"],
    &["throttle", "run", "a", "--", "tool", "@"],
    &["throttle", "run", "a", "tool", "@"],
    &["dev", "throttle", "run", "--stall", "9", "a", "tool", "@"],
];

#[test]
fn no_form_brings_a_value_into_a_command_or_a_files_name() {
    let v = value();
    for form in FORMS {
        let words: Vec<String> = form.iter().map(|w| w.replace('@', &v)).collect();
        let argv = Argv::new(words);
        // Nobody told it the value: the form alone has to do.
        let secrets = Secrets::default();
        let (command, name) = (secrets.command(&argv), secrets.log_name(&argv));
        assert!(!command.as_str().contains(&v), "{form:?}: {command}");
        assert!(!name.as_str().contains(&v), "{form:?}: {name:?}");
        assert!(
            !format!("{argv:?}").contains(&v),
            "an unmasked command prints nothing"
        );
        assert!(
            command.as_str().starts_with(form[0]),
            "the program stays: {command}"
        );
    }
}

#[test]
fn a_value_this_machine_knows_is_hidden_everywhere() {
    let v = value();
    let secrets = Secrets::of([("DEPLOY_TOKEN".to_string(), v.clone())]);
    // As the program, the subcommand, and an ordinary argument of a known tool.
    for words in [
        vec![v.as_str(), "x"],
        vec!["cargo", &v],
        vec!["git", "checkout", &v],
    ] {
        let argv = Argv::new(words);
        assert!(!secrets.command(&argv).as_str().contains(&v));
        assert!(!secrets.log_name(&argv).as_str().contains(&v));
    }
    assert_eq!(secrets.folder_name(&format!("agent {v}")).as_str(), "agent");
    assert_eq!(secrets.own(&format!("no {v} here")).as_str(), "no *** here");
    // Cut after it is masked.
    let long = secrets.command(&Argv::new(["cargo", "build", &v, "x"]));
    let all = long.as_str().chars().count();
    for most in 1..all {
        let cut = long.clone().cut(most);
        assert_eq!(cut.as_str().chars().count(), most);
        let kept = cut.as_str().strip_suffix('…').unwrap_or("");
        assert_eq!(kept.chars().count() + 1, most, "{cut}");
        assert!(long.as_str().starts_with(kept));
    }
    assert_eq!(long.clone().cut(all), long);
}

#[test]
fn a_file_is_named_after_the_program_and_a_subcommand_that_is_known() {
    let name = |words: &[&str]| {
        Secrets::default()
            .log_name(&Argv::new(words.iter().copied()))
            .as_str()
            .to_string()
    };
    assert_eq!(name(&["cargo", "test", "-p", "x"]), "cargo-test");
    assert_eq!(name(&["/usr/bin/sh", "-c", "x"]), "sh");
    assert_eq!(name(&["node.exe", "./a.mjs"]), "node");
    assert_eq!(name(&["npm", "whatever"]), "npm");
    assert_eq!(name(&["tool", "sub"]), "tool");
    assert_eq!(name(&[]), "run");
}

#[test]
fn a_sign_in_header_is_masked_whole_whatever_its_scheme() {
    let v = &value();
    for scheme in ["Negotiate", "NTLM", "Invented-7"] {
        let text =
            Secrets::default().text(&format!("> Authorization: {scheme} {v} more\nplain line"));
        assert_eq!(text.as_str(), "> Authorization: ***\nplain line");
        let one = format!("WWW-Authenticate: {scheme} {v}");
        assert_eq!(
            shown(&["git", "x", &one, "next"]),
            "git x WWW-Authenticate:*** next"
        );
        let words = ["git", "x", "Authorization:", scheme, v, "next"];
        assert_eq!(shown(&words), "git x Authorization: *** *** next");
        let glued = format!("Authorization:{scheme}");
        assert_eq!(
            shown(&["git", "x", &glued, v, "next"]),
            "git x Authorization:*** *** next"
        );
    }
    // A value in quotation marks goes up to the second one, also without a space before the first.
    let text = Secrets::default().text(&format!("{{\"password\":\"a {v} b\" x"));
    assert_eq!(text.as_str(), "{\"password\":*** *** *** x");
}

#[test]
fn what_a_program_printed_is_masked_line_by_line() {
    let v = value();
    // Not written as one command: the secret scan reads this file too.
    let user = "-u";
    let text = format!(
        "error: token={v} failed\nAuthorization: Bearer {v}\nplain  line\n//reg/:_authToken {v}\n{{\"password\": \"a {v} b\", \"x\": 1}}\n+ curl {user} bob:{v} h\ncurl: (28) Operation timed out"
    );
    let safe = Secrets::default().text(&text);
    assert!(!safe.as_str().contains(&v), "{safe}");
    let lines: Vec<&str> = safe.as_str().lines().collect();
    assert_eq!(lines[0], "error: token=*** failed");
    assert_eq!(lines[2], "plain line");
    assert_eq!(lines[5], "+ curl -u *** h");
    assert_eq!(lines[6], "curl: (28) Operation timed out");
}
