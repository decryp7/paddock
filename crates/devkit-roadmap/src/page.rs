//! The frame of a page that is one HTML file: its head with the security line, the shared look, and the three parts of its body. Every page of
//! ours is put together here, so that none can load or run anything it wasn't made with.
//!
//! The parts are [`Html`]. It is made of words that stand in the code and of texts that were escaped, so a raw text does not compile there.

/// The colours, the texts, the marks and the folds of every page.
const LOOK: &str = include_str!("page.css");

/// An attribute that [`Html::element`] can write. An address and what runs a script are none of them: [`Html::link`] checks an address, and
/// nothing here runs a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attribute {
    /// The name of a part for a reader of the screen.
    AriaLabel,
    /// The class of the look.
    Class,
    /// What the script of the page reads there.
    DataOf,
    /// The moment of a `time`, as a program reads it.
    DateTime,
    /// Where a link of the page jumps to.
    Id,
    /// The number of the first line of a list.
    Start,
    /// A look of this element alone.
    Style,
    /// Whether the keyboard stops there.
    TabIndex,
    /// What the pointer shows.
    Title,
}

impl Attribute {
    fn name(self) -> &'static str {
        match self {
            Attribute::AriaLabel => "aria-label",
            Attribute::Class => "class",
            Attribute::DataOf => "data-of",
            Attribute::DateTime => "datetime",
            Attribute::Id => "id",
            Attribute::Start => "start",
            Attribute::Style => "style",
            Attribute::TabIndex => "tabindex",
            Attribute::Title => "title",
        }
    }
}

/// A piece of a page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Html(String);

impl Html {
    /// Nothing, to put pieces into.
    pub fn new() -> Html {
        Html::default()
    }

    /// Words of the code, which may hold tags. A text from outside is no `&'static str`: it goes through [`Html::text`].
    pub fn fixed(words: &'static str) -> Html {
        Html(words.into())
    }

    /// `text` as it is read, whatever signs it holds.
    pub fn text(text: &str) -> Html {
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                c => out.push(c),
            }
        }
        Html(out)
    }

    /// `<name attributes>inner</name>`. The values of the attributes are texts.
    pub fn element(
        name: &'static str,
        attributes: &[(Attribute, &str)],
        inner: impl Into<Html>,
    ) -> Html {
        let mut out = format!("<{name}");
        for (attribute, value) in attributes {
            let (name, value) = (attribute.name(), Html::text(value).0);
            out.push_str(&format!(" {name}=\"{value}\""));
        }
        out.push_str(&format!(">{}</{name}>", inner.into().0));
        Html(out)
    }

    /// `inner` as a link to `address`. Only an address of the web makes a link; with any other `inner` stands there alone.
    pub fn link(address: &str, inner: impl Into<Html>) -> Html {
        if address.starts_with("https://") || address.starts_with("http://") {
            let (address, inner) = (Html::text(address).0, inner.into().0);
            Html(format!("<a href=\"{address}\">{inner}</a>"))
        } else {
            inner.into()
        }
    }

    /// Puts `more` behind it.
    pub fn push(&mut self, more: impl Into<Html>) {
        self.0.push_str(&more.into().0);
    }

    /// How often `mark` stands in it, words of the code with a tag. A text from outside can't add one: its signs are escaped.
    pub fn count(&self, mark: &'static str) -> usize {
        self.0.matches(mark).count()
    }

    /// How many bytes it takes in the file.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether nothing is in it.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<const N: usize> From<[Html; N]> for Html {
    fn from(pieces: [Html; N]) -> Html {
        pieces.into_iter().collect()
    }
}

impl FromIterator<Html> for Html {
    fn from_iter<I: IntoIterator<Item = Html>>(pieces: I) -> Html {
        Html(pieces.into_iter().map(|p| p.0).collect())
    }
}

/// The one script of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Script {
    /// Its text.
    pub text: &'static str,
    /// The SHA-256 of the text in Base64. The browser runs the script only when it matches, and no other script at all.
    pub sha256: &'static str,
}

/// What stands around a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// The first line, by which a file is known to be this page.
    pub mark: &'static str,
    /// The title of the window.
    pub title: &'static str,
    /// The look of this page alone, behind the shared one.
    pub look: &'static str,
    /// Its script, when it needs one.
    pub script: Option<Script>,
}

impl Frame {
    /// The whole file.
    pub fn page(&self, header: &Html, main: &Html, footer: &Html) -> String {
        let (mark, title, look) = (self.mark, self.title, self.look);
        let (header, main, footer) = (&header.0, &main.0, &footer.0);
        let (allowed, script) = match self.script {
            Some(s) => (
                format!("; script-src 'sha256-{}'", s.sha256),
                format!("<script>{}</script>\n", s.text),
            ),
            None => (String::new(), String::new()),
        };
        format!(
            "{mark}\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
             <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'{allowed}\">\n\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{title}</title>\n<style>\n{LOOK}{look}</style>\n\
             </head>\n<body>\n<header>\n{header}</header>\n<main>\n{main}</main>\n<footer>{footer}</footer>\n{script}</body>\n</html>\n"
        )
    }
}

/// A list, one line each.
pub fn list(lines: impl IntoIterator<Item = Html>) -> Html {
    let lines = lines
        .into_iter()
        .map(|l| Html::element("li", &[], l))
        .collect::<Html>();
    [Html::element("ul", &[], lines), Html::fixed("\n")].into()
}

/// Something that opens at a tap.
pub fn folded(head: impl AsRef<str>, inner: impl Into<Html>) -> Html {
    let head = Html::element("summary", &[], Html::text(head.as_ref()));
    [
        Html::element("details", &[], [head, inner.into()]),
        Html::fixed("\n"),
    ]
    .into()
}

/// `inner` as a link to the part of this page whose [`Attribute::Id`] is `id`.
pub fn jump(id: &str, inner: impl Into<Html>) -> Html {
    let (id, inner) = (Html::text(id).0, inner.into().0);
    Html(format!("<a href=\"#{id}\">{inner}</a>"))
}
