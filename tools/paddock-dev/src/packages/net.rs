//! The network half of `./dev packages publish`: the port the publisher asks the registries and Gitea through (so a test drives it with
//! a fake), its curl adapter, the registry version reads, the package links and the release. Secrets travel in the curl config on
//! standard input, never in an argument, and every message passes through [`mask`].

use super::rules::{
    CARGO_INDEX, CrateInfo, GITEA_API, LINK_REPO, NPM_REGISTRY, NpmPackage, Published, REGISTRY_NAME, Row, index_path, index_versions,
    link_auth, link_url, mask,
};
use crate::curl_config;
use paddock_env::Vars;
use paddock_secrets::Secret;
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::Write;

/// One answer: the status and the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// The HTTP status.
    pub status: u16,
    /// The body as text.
    pub body: String,
}

/// Why there is no answer: a text without the credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoReply {
    /// Nothing was sent, and that stays so: no `curl`, no room for a file, an address that must not be asked.
    NotSent(String),
    /// The server gave none.
    None(String),
}

impl From<NoReply> for String {
    fn from(why: NoReply) -> String {
        let (NoReply::NotSent(why) | NoReply::None(why)) = why;
        why
    }
}

/// What the publisher asks of the network.
pub trait Net {
    /// A GET, within 15 s.
    fn get(&mut self, url: &str, authorization: Option<&Secret>) -> Result<Reply, NoReply>;
    /// A POST with an optional JSON body, within 15 s.
    fn post(&mut self, url: &str, authorization: Option<&Secret>, json: Option<&str>) -> Result<Reply, NoReply>;
    /// A PUT of `bytes` to an address that is its own permission.
    fn put(&mut self, url: &str, bytes: &[u8]) -> Result<Reply, NoReply> {
        let _ = bytes;
        Err(NoReply::NotSent(format!("this one sends no file to {url}")))
    }
}

/// The real adapter: one `curl` per request, with the URL, the header and the body on its standard input.
pub struct CurlNet;

impl CurlNet {
    /// The curl config of one request; every value goes through [`curl_config`].
    pub fn config(method: &str, url: &str, authorization: Option<&Secret>, json: Option<&str>) -> String {
        let mut out = curl_config::line("url", url);
        if let Some(a) = authorization {
            out.push_str(&curl_config::line("header", &format!("Authorization: {}", a.expose())));
        }
        if method != "GET" {
            out.push_str(&curl_config::line("request", method));
        }
        if let Some(body) = json {
            out.push_str(&curl_config::line("header", "Content-Type: application/json"));
            out.push_str(&curl_config::line("data-binary", body));
        }
        out.push_str(&curl_config::line("write-out", "\n%{http_code}"));
        out
    }

    fn call(method: &str, url: &str, authorization: Option<&Secret>, json: Option<&str>) -> Result<Reply, NoReply> {
        CurlNet::told(&CurlNet::config(method, url, authorization, json), url, authorization)
    }

    /// Runs curl with `config` on its standard input.
    fn told(config: &str, url: &str, authorization: Option<&Secret>) -> Result<Reply, NoReply> {
        use std::process::Stdio;
        crate::ci_server::check_url(url).map_err(NoReply::NotSent)?;
        let secret = authorization.map(Secret::expose).unwrap_or("");
        if url.contains(['\n', '\r']) || secret.contains(['\n', '\r']) {
            let why = "the URL or the credential has a line break, which cannot be sent";
            return Err(NoReply::NotSent(why.into()));
        }
        let mut child = paddock_proc::command("curl")
            .args(["-q", "-sS", "-K", "-"])
            .args(crate::download::SILENT_SERVER)
            .args(crate::download::CONNECTS_WITHIN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| NoReply::NotSent(format!("cannot start curl: {e}")))?;
        let told = child.stdin.take().map_or(Ok(()), |mut stdin| stdin.write_all(config.as_bytes()));
        let out = child.wait_with_output().map_err(|e| NoReply::None(format!("curl failed: {e}")))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let why = authorization.map_or(err.trim().to_string(), |a| mask(err.trim(), &[a]));
            return Err(NoReply::None(why));
        }
        // When curl failed, its own words said more.
        told.map_err(|e| NoReply::None(format!("curl did not read its settings: {e}")))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let no_status = || NoReply::None(format!("curl gave no status, but {text:?}"));
        let (body, code) = text.rsplit_once('\n').ok_or_else(no_status)?;
        // conformance: dropped-error — the answer itself stands in the error
        let status = code.trim().parse().map_err(|_| no_status())?;
        Ok(Reply {
            status,
            body: body.to_string(),
        })
    }
}

impl Net for CurlNet {
    fn get(&mut self, url: &str, authorization: Option<&Secret>) -> Result<Reply, NoReply> {
        CurlNet::call("GET", url, authorization, None)
    }
    fn post(&mut self, url: &str, authorization: Option<&Secret>, json: Option<&str>) -> Result<Reply, NoReply> {
        CurlNet::call("POST", url, authorization, json)
    }
    fn put(&mut self, url: &str, bytes: &[u8]) -> Result<Reply, NoReply> {
        // Curl's settings have its standard input, and a line of them is too short for a page.
        let mut file = tempfile::NamedTempFile::new().map_err(|e| NoReply::NotSent(format!("no file for the bytes: {e}")))?;
        file.write_all(bytes)
            .map_err(|e| NoReply::NotSent(format!("the bytes cannot be written down: {e}")))?;
        let upload = curl_config::line("upload-file", &file.path().display().to_string());
        CurlNet::told(&(CurlNet::config("PUT", url, None, None) + &upload), url, None)
    }
}

/// Versions each registry already has. A name the registry could not answer for is left out of the map (a warning says so, or, when
/// `required` (a real publish and the version check before a tag), the whole read fails).
pub fn registry_versions(
    net: &mut dyn Net,
    crates: &[CrateInfo],
    packages: &[NpmPackage],
    required: bool,
    warn: &mut dyn FnMut(&str),
) -> Result<Published, String> {
    let mut out = Published::new();
    let mut ask = |name: &str, url: String, parse: &dyn Fn(&str) -> Result<BTreeSet<String>, String>| -> Result<(), String> {
        let answer = net.get(&url, None).map_err(String::from).and_then(|r| match r.status {
            404 => Ok(BTreeSet::new()),
            200..=299 => parse(&r.body),
            s => Err(format!("HTTP {s}")),
        });
        match answer {
            Ok(v) => {
                out.insert(name.to_string(), v);
            }
            Err(e) if required => return Err(format!("cannot ask the registry about {name}: {e}")),
            Err(e) => warn(&format!(
                "warning: cannot ask the registry about {name} ({e}); assuming it is not published"
            )),
        }
        Ok(())
    };
    for c in crates {
        ask(&c.name, format!("{CARGO_INDEX}{}", index_path(&c.name)?), &index_versions)?;
    }
    for p in packages {
        let parse = |t: &str| -> Result<BTreeSet<String>, String> {
            let v: Value = serde_json::from_str(t).map_err(|e| e.to_string())?;
            Ok(v["versions"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default())
        };
        ask(&p.name, format!("{NPM_REGISTRY}{}", p.name.replace('/', "%2f")), &parse)?;
    }
    Ok(out)
}

/// One link result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linked {
    /// The package.
    pub name: String,
    /// Linked or already linked.
    pub ok: bool,
    /// `linked`, `already linked` or the reason.
    pub message: String,
}

/// Links each published package to the `paddock` repository. 201 and 204 are fine, and so is an answer that says the package is already
/// linked (the call is idempotent). Anything else, or a network error, is a warning: the packages are already in the registry, so a missing
/// link never fails the release.
pub fn link_packages(
    net: &mut dyn Net,
    rows: &[Row],
    vars: &dyn Vars,
    log: &mut dyn FnMut(&str),
    warn: &mut dyn FnMut(&str),
) -> Vec<Linked> {
    let auth = link_auth(vars);
    let secrets: Vec<Secret> = ["PACKAGE_AUTH", "PACKAGE_TOKEN", "GITEA_TOKEN"]
        .iter()
        .filter_map(|k| vars.get(k).and_then(|v| Secret::new(v.to_string_lossy().into_owned()).ok()))
        .collect();
    let secret_refs: Vec<&Secret> = secrets.iter().collect();
    let mut out = Vec::new();
    for r in rows {
        let label = format!("{} {}", if r.kind == "crate" { "crate" } else { "npm" }, r.name);
        let result: Result<(bool, String), String> = (|| {
            let a = auth.as_ref().ok_or("no PACKAGE_AUTH, PACKAGE_TOKEN or GITEA_TOKEN")?;
            let reply = net.post(&link_url(r.kind, &r.name, LINK_REPO)?, Some(a), None)?;
            let created = reply.status == 201 || reply.status == 204;
            let ok = created || ((400..500).contains(&reply.status) && reply.body.to_lowercase().contains("already"));
            let message = if ok {
                if reply.status < 300 {
                    "linked".to_string()
                } else {
                    "already linked".to_string()
                }
            } else {
                let body: String = mask(&reply.body, &secret_refs).chars().take(200).collect();
                format!("HTTP {} {body}", reply.status).trim().to_string()
            };
            Ok((ok, message))
        })();
        let (ok, message) = match result {
            Ok(v) => v,
            Err(e) => (false, mask(&e, &secret_refs)),
        };
        if ok {
            log(&format!("{label}: {message} to {LINK_REPO}"));
        } else {
            warn(&format!(
                "warning: {label} was published but not linked to {LINK_REPO} ({message}); link it under the package's settings"
            ));
        }
        out.push(Linked {
            name: r.name.clone(),
            ok,
            message,
        });
    }
    out
}

/// Creates the Gitea release of the tag (once: an existing one is left alone).
pub fn create_release(
    net: &mut dyn Net,
    version: &str,
    published: &[Row],
    vars: &dyn Vars,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let get = |k: &str| vars.get(k).and_then(|v| Secret::new(v.to_string_lossy().into_owned()).ok());
    let auth = match get("GITEA_TOKEN").or_else(|| get("PACKAGE_TOKEN")) {
        Some(t) => Secret::new(format!("token {}", t.expose())).ok(),
        None => get("PACKAGE_AUTH").and_then(|a| Secret::new(format!("Basic {}", a.expose())).ok()),
    };
    let tag = format!("v{version}");
    if net.get(&format!("{GITEA_API}/releases/tags/{tag}"), auth.as_ref())?.status < 300 {
        log(&format!("release {tag} already exists"));
        return Ok(());
    }
    let list = if published.is_empty() {
        "- nothing new".to_string()
    } else {
        published
            .iter()
            .map(|r| format!("- {} `{}` {}", if r.kind == "crate" { "crate" } else { "npm" }, r.name, r.version))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let body = serde_json::json!({
        "tag_name": tag,
        "name": tag,
        "body": format!("Published to the Gitea registries (cargo `{REGISTRY_NAME}`: {CARGO_INDEX}, npm: {NPM_REGISTRY}):\n\n{list}\n\nSee CHANGELOG.md."),
    });
    let reply = net.post(&format!("{GITEA_API}/releases"), auth.as_ref(), Some(&body.to_string()))?;
    if !(200..300).contains(&reply.status) {
        return Err(format!(
            "create release failed: {} (the token needs write:repository)",
            reply.status
        ));
    }
    log(&format!("created release {tag}"));
    Ok(())
}
