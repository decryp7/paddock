//! Fixture plugin of class `report` (the contract test, `tests/it/contract.rs`): one JSON object on standard output.

use paddock_cli::{CliError, Format, Report, finish};
use paddock_tool::contract::{plugin_check, var};
use serde_json::json;

fn main() {
    let get = |n: &str| std::env::var(n).ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let format = if get(var::JSON).as_deref() == Some("1") {
        Format::Json
    } else {
        Format::Text
    };
    let result = plugin_check("fixture-report", get)
        .map_err(CliError::from)
        .and_then(|()| match args.first().map(String::as_str) {
            Some("fail") => {
                Err(CliError::refused("the fixture refuses").with_hint("do not ask it"))
            }
            Some("noisy") => {
                println!("a note before the object");
                Ok(Report::new(json!({"noisy": true}), "noisy"))
            }
            _ => {
                let seen: Vec<_> = [var::CONTRACT, var::RUN_ID, var::JSON, var::ROOT, var::MASK]
                    .iter()
                    .map(|n| (n.to_string(), get(n).unwrap_or_default()))
                    .collect();
                Ok(Report::new(
                    json!({"args": args, "env": seen}),
                    "fixture ok",
                ))
            }
        });
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    std::process::exit(finish(format, result, &mut out, &mut err).code());
}
