//! The app folder for macOS: `Paddock Sample.app`.

use crate::manifest::{Category, Role, wrong};
use crate::stage::{BundleError, Content, Item, Source, unread};
use paddock_codesign::{Part, Signer};
use paddock_updater::packaging::{NOTE, Packaging};
use plist::{Dictionary, Value};
use sha2::{Digest as _, Sha256};
use std::path::Path;

/// The icon's name in the app.
pub(crate) const ICON: &str = "Contents/Resources/icon.icns";
/// Where the programs lie.
const PROGRAMS: &str = "Contents/MacOS";

/// The folder's name: `Paddock Sample.app`.
pub fn folder(source: &Source) -> String {
    format!("{}.app", source.package_name())
}

/// Every file of the app but the seal.
///
/// # Errors
/// A file that `bundle.toml` names is missing or says something that doesn't fit the app.
pub fn items(source: &Source) -> Result<Vec<Item>, BundleError> {
    let manifest = &source.manifest;
    let bytes = |to: String, bytes: Vec<u8>| Item {
        to,
        content: Content::Bytes(bytes),
    };
    let own = match &manifest.macos.info {
        Some(named) => dictionary(named, &source.read(named)?)?,
        None => Dictionary::new(),
    };
    let mut items = vec![
        bytes("Contents/Info.plist".into(), xml(info(source, own)?)?),
        bytes(ICON.into(), source.read(&manifest.macos.icon)?),
        bytes(
            format!("Contents/Resources/{NOTE}"),
            Packaging::App.note().into(),
        ),
    ];
    items.extend(manifest.programs().map(|name| Item {
        to: program(name),
        content: Content::Program(name.into()),
    }));
    for file in &manifest.files {
        let to = format!("Contents/Resources/{}", file.to);
        items.push(bytes(to, source.read(&file.from)?));
    }
    for named in &manifest.macos.launch_agents {
        let text = source.read(named)?;
        let label = agent(source, named, &dictionary(named, &text)?)?;
        let to = format!("Contents/Library/LaunchAgents/{label}.plist");
        items.push(bytes(to, text));
    }
    Ok(items)
}

/// The number of a helper: its SHA-256, once it is sealed.
pub(crate) fn number(helper: &[u8]) -> String {
    format!("{:x}", Sha256::digest(helper))
}

/// Seals the built `macos.helper` in the folder `programs` and gives its [`number`]. Nothing may change it after that, a new seal neither.
///
/// # Errors
/// `codesign` refused, or the program can't be read.
pub fn seal_helper(
    programs: &Path,
    name: &str,
    source: &Source,
    signer: &Signer,
) -> Result<String, BundleError> {
    let helper = programs.join(name);
    paddock_codesign::seal(&helper, &identifier(source, name), &[], signer)?;
    Ok(number(&std::fs::read(&helper).map_err(unread(&helper))?))
}

/// Seals `app` as `signer`, the programs in it first. The helper has its seal already ([`seal_helper`]).
///
/// # Errors
/// `codesign` refused.
pub fn seal(app: &Path, source: &Source, signer: &Signer) -> Result<(), BundleError> {
    // The app's own seal is that of its main program.
    let parts: Vec<Part> = source
        .manifest
        .side_programs
        .iter()
        .filter(|name| source.manifest.macos.helper.as_ref() != Some(name))
        .map(|name| Part {
            path: app.join(program(name)),
            identifier: identifier(source, name),
        })
        .collect();
    Ok(paddock_codesign::seal(
        app,
        &source.manifest.id,
        &parts,
        signer,
    )?)
}

/// Where a program lies in the app.
pub(crate) fn program(name: &str) -> String {
    format!("{PROGRAMS}/{name}")
}

/// The name that macOS knows a program by. It has a dot in it always: without one macOS shows a program only its own connections.
pub(crate) fn identifier(source: &Source, program: &str) -> String {
    let Source { manifest, .. } = source;
    if program == manifest.program {
        return manifest.id.clone();
    }
    format!("{}.{program}", manifest.id)
}

/// `Info.plist`, with the app's `own` entries.
fn info(source: &Source, own: Dictionary) -> Result<Dictionary, BundleError> {
    let Source {
        manifest, version, ..
    } = source;
    let category = match manifest.category {
        Category::DeveloperTools => "public.app-category.developer-tools",
        Category::Utilities => "public.app-category.utilities",
    };
    // The build's number takes digits only, so a version such as 1.3.0-rc.1 stands whole only in the one that people see.
    let number = format!("{}.{}.{}", version.major, version.minor, version.patch);
    let mut info = Dictionary::new();
    for (key, value) in [
        ("CFBundleName", manifest.name.clone()),
        ("CFBundleDisplayName", manifest.name.clone()),
        ("CFBundleIdentifier", manifest.id.clone()),
        ("CFBundleExecutable", manifest.program.clone()),
        ("CFBundleIconFile", "icon.icns".into()),
        ("CFBundlePackageType", "APPL".into()),
        ("CFBundleInfoDictionaryVersion", "6.0".into()),
        ("CFBundleShortVersionString", version.to_string()),
        ("CFBundleVersion", number),
        ("LSApplicationCategoryType", category.into()),
        (
            "LSMinimumSystemVersion",
            manifest.macos.least_system.to_string(),
        ),
        ("NSHumanReadableCopyright", manifest.publisher.clone()),
    ] {
        info.insert(key.into(), Value::String(value));
    }
    info.insert("NSHighResolutionCapable".into(), Value::Boolean(true));
    let texts = |all: &[String]| Value::Array(all.iter().cloned().map(Value::String).collect());
    let entry = |pairs: Vec<(&str, Value)>| {
        let pairs = pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value));
        Value::Dictionary(pairs.collect())
    };
    if !manifest.file_types.is_empty() {
        let kinds = manifest.file_types.iter().map(|kind| {
            let role = match kind.role {
                Role::Editor => "Editor",
                Role::Viewer => "Viewer",
            };
            entry(vec![
                ("CFBundleTypeName", Value::String(kind.name.clone())),
                ("CFBundleTypeExtensions", texts(&kind.extensions)),
                ("CFBundleTypeRole", Value::String(role.into())),
                // It is offered, and doesn't take the place of the program that opens them now.
                ("LSHandlerRank", Value::String("Alternate".into())),
            ])
        });
        info.insert(
            "CFBundleDocumentTypes".into(),
            Value::Array(kinds.collect()),
        );
    }
    if !manifest.links.is_empty() {
        let links = entry(vec![
            ("CFBundleURLName", Value::String(manifest.id.clone())),
            ("CFBundleURLSchemes", texts(&manifest.links)),
        ]);
        info.insert("CFBundleURLTypes".into(), Value::Array(vec![links]));
    }
    for (key, value) in own {
        if info.contains_key(&key) {
            let why = wrong("macos.info", &key, "bundle.toml says it already");
            return Err(BundleError::Refused(why));
        }
        info.insert(key, value);
    }
    Ok(info)
}

/// Checks what launchd is told about one of the app's programs, and returns the job's name.
fn agent(source: &Source, named: &str, agent: &Dictionary) -> Result<String, BundleError> {
    let text = |key: &str| agent.get(key).and_then(Value::as_string);
    let refused = |why: &str| Err(BundleError::Refused(format!("{named}: {why}")));
    let label = text("Label").unwrap_or_default();
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    if !label.starts_with(&format!("{}.", source.manifest.id)) || !label.chars().all(plain) {
        return refused("its Label has to begin with the app's id and a dot");
    }
    let starts = text("BundleProgram").unwrap_or_default();
    if !source
        .manifest
        .programs()
        .any(|name| program(name) == starts)
    {
        return refused(
            "its BundleProgram has to be a program of the app, such as Contents/MacOS/my-agent",
        );
    }
    let of = agent.get("AssociatedBundleIdentifiers");
    let id = source.manifest.id.as_str();
    let known = match of {
        Some(Value::Array(ids)) => ids.iter().any(|one| one.as_string() == Some(id)),
        Some(one) => one.as_string() == Some(id),
        None => false,
    };
    if !known {
        // Without it the system's settings show the job under the publisher's name instead of the app's.
        return refused("its AssociatedBundleIdentifiers have to name the app's id");
    }
    Ok(label.to_string())
}

/// Reads a property list.
fn dictionary(named: &str, bytes: &[u8]) -> Result<Dictionary, BundleError> {
    let refused = |why: String| BundleError::Refused(format!("{named} is no property list: {why}"));
    let value: Value = plist::from_bytes(bytes).map_err(|e| refused(e.to_string()))?;
    let what = || refused("it has no entries".into());
    value.into_dictionary().ok_or_else(what)
}

/// Writes a property list as text.
fn xml(entries: Dictionary) -> Result<Vec<u8>, BundleError> {
    let mut text = Vec::new();
    Value::Dictionary(entries)
        .to_writer_xml(&mut text)
        .map_err(|e| BundleError::Refused(format!("Info.plist can't be written: {e}")))?;
    Ok(text)
}
