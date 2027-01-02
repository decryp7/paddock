//! The compiled sample. Every test gets it here, and it says first how it runs: what one compiler or one system does by itself, another may not
//! do, and then a wrong number would look like a fault of the library.

use crate::runtimes::{command, compile, text, Runtime};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A sample that suits the tests. Only [`Sample::build`] makes one.
pub struct Sample {
    /// What starts it: the program and its first arguments.
    start: Vec<PathBuf>,
    /// How many bytes an address has in it.
    word: u64,
}

impl Sample {
    /// Compiles the sample and asks it how it runs. That starts it once without the library. The error says what the tests can't rely on.
    pub fn build(runtime: Runtime, host: Option<&Path>, work: &Path, optimise: bool) -> Result<Sample, String> {
        let folder = work.join(if optimise { "optimised" } else { "unoptimised" });
        std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
        let program = folder.join("Sample.exe");
        compile(runtime, host, &program, optimise).map_err(|e| format!("the sample can't be compiled: {e}"))?;
        if host.is_some() {
            let config = r#"{"runtimeOptions":{"tfm":"net10.0","framework":{"name":"Microsoft.NETCore.App","version":"10.0.0"}}}"#;
            std::fs::write(folder.join("Sample.runtimeconfig.json"), config).map_err(|e| e.to_string())?;
        }
        let bits = match runtime {
            Runtime::Modern => None,
            #[cfg(windows)]
            Runtime::Framework64 => Some(64),
            #[cfg(windows)]
            Runtime::Framework32 => Some(32),
        };
        let mut sample = Sample {
            start: host.map(Path::to_path_buf).into_iter().chain([program]).collect(),
            word: 0,
        };
        let mut c = sample.command();
        c.arg("itself");
        sample.word = suits(&text(c)?, optimise, bits)? / 8;
        Ok(sample)
    }

    /// Starts it; what it should do comes behind.
    pub fn command(&self) -> Command {
        let mut c = command(&self.start[0]);
        c.args(&self.start[1..]);
        c
    }

    pub fn word(&self) -> u64 {
        self.word
    }
}

/// Compares what the sample says of itself with what the tests rely on, and gives its bits. `bits`: how many it has to have.
fn suits(said: &str, optimise: bool, bits: Option<u64>) -> Result<u64, String> {
    let line = |name: &str| {
        let mut all = said.lines().filter_map(|l| l.strip_prefix(name)?.strip_prefix(' '));
        match (all.next(), all.next()) {
            (Some(one), None) => Ok(one),
            _ => Err(format!("the sample should say once \"{name}\", and it says: {said}")),
        }
    };
    let optimising = line("optimising")?;
    if optimising != if optimise { "on" } else { "off" } {
        return Err(format!(
            "the sample was built with optimise = {optimise}, and it tells .NET \"optimising {optimising}\""
        ));
    }
    let clock = line("clock")?;
    if clock != "a second has 1000000000 ns, and its ticks come out right" {
        return Err(format!("the sample can't turn its clock into nanoseconds: \"{clock}\""));
    }
    let found = line("bits")?;
    match (found, bits) {
        ("64", None | Some(64)) => Ok(64),
        ("32", None | Some(32)) => Ok(32),
        _ => Err(format!("the sample runs with {found} bits, expected {bits:?}")),
    }
}

#[test]
fn a_sample_that_runs_otherwise_than_the_tests_rely_on_is_refused() {
    let good = "optimising on\nclock a second has 1000000000 ns, and its ticks come out right\nbits 64\ndone itself 64-bit 10.0.7\n";
    let of = |from: &str, to: &str| {
        let text = good.replace(from, to);
        assert!(text != good, "{from} stands in the text");
        text
    };
    assert_eq!(suits(good, true, None), Ok(64));
    assert_eq!(suits(good, true, Some(64)), Ok(64));
    assert_eq!(suits(&of("bits 64", "bits 32"), true, Some(32)), Ok(32));
    assert_eq!(suits(&of("optimising on", "optimising off"), false, None), Ok(64));
    for (text, optimise, bits, reason) in [
        // What the sample of run 15658 would have said.
        (good.to_string(), false, None, "\"optimising on\""),
        (of("optimising on", "optimising off"), true, None, "\"optimising off\""),
        // What the sample of run 15429 would have said: a tick there is 100 ns.
        (of("1000000000 ns", "10000000 ns"), true, None, "has 10000000 ns"),
        (of("come out right", "come out wrong"), true, None, "come out wrong"),
        (good.to_string(), true, Some(32), "64 bits"),
        (of("bits 64", "bits 16"), true, None, "16 bits"),
        (of("bits 64\n", ""), true, None, "once \"bits\""),
        (
            of("optimising on", "optimising on\noptimising on"),
            true,
            None,
            "once \"optimising\"",
        ),
        (String::new(), true, None, "once"),
    ] {
        let why = suits(&text, optimise, bits).expect_err(reason);
        assert!(why.contains(reason), "{reason}: {why}");
    }
}
