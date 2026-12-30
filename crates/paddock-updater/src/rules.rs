//! Whether an update may take the place of the installed app: one function, [`decide`], for every kind of package and every system.
//!
//! It gets facts and touches nothing. Whoever installs finds the facts out itself: the installed version from the system, the name inside the
//! package from the package. None of them is taken from the program that asks for the update.

use crate::packaging::Packaging;
use crate::signature::{Product, Signed};
use semver::Version;

/// Whether `announced` is newer than `installed`: by the three numbers alone, on every system. The version of a program for Windows holds
/// nothing else, so `1.2.0-rc.1` and `1.2.0` are the same version here, and nobody is offered one in the place of the other.
pub fn is_newer(announced: &Version, installed: &Version) -> bool {
    let numbers = |v: &Version| (v.major, v.minor, v.patch);
    numbers(announced) > numbers(installed)
}

/// The app that is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App<'a> {
    /// The name that its packages carry.
    pub product: &'a Product,
    /// How it was packaged.
    pub packaging: Packaging,
    /// The name that the system knows it by: `paddock-sample` for `dpkg`, `net.example.sample` for macOS.
    pub known_as: &'a str,
    /// Its version.
    pub installed: Version,
}

/// What a package says about itself, once it was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inside {
    /// The name that the system will know it by.
    pub known_as: String,
    /// Its version, written as such a package writes it ([`Packaging::version`]).
    pub version: String,
}

/// The update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update<'a> {
    /// What the update key signed.
    pub signed: &'a Signed,
    /// The version that was announced to the user.
    pub announced: &'a Version,
    /// What the package says about itself. `None` for the kinds that can't be asked without starting them.
    pub inside: Option<&'a Inside>,
}

/// Why an update doesn't fit.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Misfit {
    /// Signed as another version than the one announced.
    #[error(
        "the signature was made for version {signed}, but the release information announces {announced}"
    )]
    OtherVersion {
        /// The version in the signature.
        signed: Version,
        /// The version that the user was shown.
        announced: Version,
    },
    /// Signed as a package of another app.
    #[error(
        "the signature was made for the package {file}, which is not one of {product} {version}"
    )]
    OtherProduct {
        /// The file's name in the signature, cut to a length that can be shown.
        file: String,
        /// The app.
        product: String,
        /// The announced version.
        version: Version,
    },
    /// A package of this app, but of another kind.
    #[error(
        "the signature was made for a package of the kind {signed:?}, but this app was installed as {app:?}"
    )]
    OtherPackaging {
        /// The kind in the signature.
        signed: Packaging,
        /// The kind of the installed app.
        app: Packaging,
    },
    /// The package doesn't say its name and version, and one of this kind has to.
    #[error("the package doesn't say what is in it")]
    SaysNothing,
    /// The package holds something else than its signature says.
    #[error("the package calls itself {} {}, and it has to be {known_as} {version}", .inside.known_as, .inside.version)]
    OtherInside {
        /// What it says about itself.
        inside: Inside,
        /// The name of the installed app.
        known_as: String,
        /// The announced version, as such a package writes it.
        version: String,
    },
    /// The same version, or an older one.
    #[error("version {announced} is not newer than the installed version")]
    NotNewer {
        /// The announced version.
        announced: Version,
    },
}

/// Whether `update` may take the place of `app`.
///
/// # Errors
/// It may not, and why. The first reason in this order: version signed, app signed, kind of package, what is inside, newer or not.
pub fn decide(app: &App, update: &Update) -> Result<(), Misfit> {
    let announced = update.announced;
    let signed = signed_for(update.signed, app.product, announced)?;
    if signed != app.packaging {
        return Err(Misfit::OtherPackaging {
            signed,
            app: app.packaging,
        });
    }
    match (update.inside, app.packaging) {
        (Some(inside), kind) => {
            let version = kind.version(announced);
            if inside.known_as != app.known_as || inside.version != version {
                return Err(Misfit::OtherInside {
                    inside: inside.clone(),
                    known_as: app.known_as.into(),
                    version,
                });
            }
        }
        (None, Packaging::AppImage | Packaging::Setup) => {}
        (None, Packaging::App | Packaging::Deb | Packaging::Rpm) => {
            return Err(Misfit::SaysNothing);
        }
    }
    if !is_newer(announced, &app.installed) {
        return Err(Misfit::NotNewer {
            announced: announced.clone(),
        });
    }
    Ok(())
}

/// The kind of package that was signed, when it is one of `product` in the version `announced`.
///
/// # Errors
/// It is one of another version or of another app.
pub fn signed_for(
    signed: &Signed,
    product: &Product,
    announced: &Version,
) -> Result<Packaging, Misfit> {
    if signed.version() != announced {
        return Err(Misfit::OtherVersion {
            signed: signed.version().clone(),
            announced: announced.clone(),
        });
    }
    kind_of(signed.file(), product, announced).ok_or_else(|| Misfit::OtherProduct {
        file: signed.file().chars().take(80).collect(),
        product: product.as_str().into(),
        version: announced.clone(),
    })
}

/// The kind of package that has this file name, when it is one of `product` in this version: `Dyno.app.tar.gz` (without a version),
/// `Dyno_1.1.0_x64-setup.exe`, `Dyno_1.1.0_amd64.deb`, `Dyno_1.1.0_amd64.AppImage` or `Debrief-1.0.1-1.x86_64.rpm`. The version follows the
/// name directly, so `Dyno` never takes a package of `Dyno_Pro`.
fn kind_of(file: &str, product: &Product, version: &Version) -> Option<Packaging> {
    let rest = file.strip_prefix(product.as_str())?;
    if rest == ".app.tar.gz" {
        return Some(Packaging::App);
    }
    let after = |separator: char| {
        rest.strip_prefix(separator)?
            .strip_prefix(&version.to_string())?
            .strip_prefix(separator)
    };
    let (processor, kind) = match (after('_'), after('-')) {
        (Some(end), _) => [
            ("-setup.exe", Packaging::Setup),
            (".deb", Packaging::Deb),
            (".AppImage", Packaging::AppImage),
        ]
        .into_iter()
        .find_map(|(ending, kind)| Some((end.strip_suffix(ending)?, kind)))?,
        // `1.x86_64`: the package's own number stands before the processor.
        (None, Some(end)) => (end.strip_suffix(".rpm")?.split_once('.')?.1, Packaging::Rpm),
        (None, None) => return None,
    };
    let word = !processor.is_empty()
        && processor
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    word.then_some(kind)
}
