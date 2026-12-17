//! `docs/gate-rows.toml` through its one accessor (ER-42; user decision 481a): the switch of remote gate rows and its bounds. A missing
//! file, an unknown key or a value of the wrong type is an error naming it, never a default that turns the rows on (ER-33).

use std::path::Path;

/// The register, repository-relative.
pub const GATE_ROWS: &str = "docs/gate-rows.toml";

/// The settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateConfig {
    /// Run the host-test rows of a push on an idle Linux runner.
    pub remote: bool,
    /// The phase the switch covers (1: the test rows).
    pub phase: u32,
    /// Seconds between a running gate job's asks whether a train, landing or nightly run goes first.
    pub yield_poll_s: u64,
    /// Age in days after which a `gate/*` ref is stale for the prune workflow's list.
    pub gate_ref_max_age_days: u64,
}

impl GateConfig {
    /// The settings in `text`.
    pub fn parse(text: &str) -> Result<GateConfig, String> {
        let bad = |m: String| format!("{GATE_ROWS} cannot be read: {m}");
        let t: toml::Table = text.parse().map_err(|e: toml::de::Error| bad(e.to_string()))?;
        if let Some(k) = t
            .keys()
            .find(|k| !["remote", "phase", "yield_poll_s", "gate_ref_max_age_days"].contains(&k.as_str()))
        {
            return Err(bad(format!("unknown key `{k}`")));
        }
        let int = |k: &str| -> Result<u64, String> {
            t.get(k)
                .and_then(toml::Value::as_integer)
                .and_then(|n| u64::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| bad(format!("`{k}` must be a positive integer")))
        };
        Ok(GateConfig {
            remote: t
                .get("remote")
                .and_then(toml::Value::as_bool)
                .ok_or_else(|| bad("`remote` must be true or false".into()))?,
            phase: u32::try_from(int("phase")?).map_err(|_| bad("`phase` is too large".into()))?,
            yield_poll_s: int("yield_poll_s")?,
            gate_ref_max_age_days: int("gate_ref_max_age_days")?,
        })
    }

    /// The settings of the checkout at `root`.
    pub fn read(root: &Path) -> Result<GateConfig, String> {
        let p = root.join(GATE_ROWS);
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{} cannot be read: {e}", p.display()))?;
        GateConfig::parse(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = "remote = true\nphase = 1\nyield_poll_s = 30\ngate_ref_max_age_days = 7\n";

    #[test]
    fn the_settings_are_read_and_a_bad_file_names_what_is_wrong() {
        let c = GateConfig::parse(OK).unwrap();
        assert!(c.remote && c.phase == 1 && c.yield_poll_s == 30 && c.gate_ref_max_age_days == 7);
        for (text, word) in [
            ("phase = 1\nyield_poll_s = 30\ngate_ref_max_age_days = 7\n".to_string(), "remote"),
            (OK.replace("true", "\"yes\""), "remote"),
            (OK.replace("30", "0"), "yield_poll_s"),
            (format!("{OK}extra = 1\n"), "extra"),
            ("remote = [".to_string(), "cannot be read"),
        ] {
            let e = GateConfig::parse(&text).unwrap_err();
            assert!(e.contains(word), "{e}");
        }
    }

    #[test]
    fn the_committed_file_is_read_through_the_accessor() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let c = GateConfig::read(&root).expect("docs/gate-rows.toml through the accessor");
        assert_eq!(c.phase, 1);
    }
}
