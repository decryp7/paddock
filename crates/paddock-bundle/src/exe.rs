//! What a program for Windows says about itself: the libraries it needs, and the texts of its version resource.
//!
//! The layout is Microsoft's "PE Format". Every number in the file is a claim: it is followed only inside the file, and only so often.

use paddock_setup::versioncheck::fixed_version;
use semver::Version;
use std::collections::BTreeMap;

/// The most libraries, sections, resources and texts that are read of each kind.
const MOST: usize = 1024;
/// The longest name of a library.
const MAX_NAME: usize = 260;
/// The kind of resource that holds the version.
const VERSION: usize = 16;
/// The kind that holds an icon.
const ICON: usize = 14;

/// What one program or library says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exe {
    /// The libraries it asks for, at its start or later, in small letters.
    pub libraries: Vec<String>,
    /// The texts of its version resource, such as `ProductVersion`. None when it has no such resource.
    pub version: BTreeMap<String, String>,
    /// The numbers beside them. `paddock-setup` takes these for the version, not the texts.
    pub numbers: Option<Version>,
    /// Whether Windows looks for the libraries named above only in its own folder, not beside the program.
    pub only_system_libraries: bool,
    /// Whether Windows opens a console window for it: no for a program with windows of its own, None when its head names neither kind.
    pub console: Option<bool>,
    /// Whether it has an icon. Without one Windows shows an empty window in its place.
    pub icon: bool,
}

/// Reads an `.exe` or `.dll`.
///
/// # Errors
/// It is none, or it is damaged. Then nothing is known about it.
pub fn read(bytes: &[u8]) -> Result<Exe, String> {
    let file = File::open(bytes).ok_or("it is no program for Windows, or its head is damaged")?;
    let mut libraries = file
        .libraries(1, 20, 12)
        .ok_or("its list of libraries is damaged")?;
    // These are loaded when they are first used: the program starts without them, and fails later.
    let later = file
        .libraries(13, 32, 4)
        .ok_or("its list of libraries for later is damaged")?;
    libraries.extend(later);
    let resources = file.resources().ok_or("its version resource is damaged")?;
    let only_system_libraries = file
        .only_system_libraries()
        .ok_or("what it says about its start is damaged")?;
    Ok(Exe {
        libraries,
        only_system_libraries,
        console: file.console,
        ..resources
    })
}

/// Libraries that every Windows has. One that isn't here is a finding; when it is a part of Windows, it is added. A test on Windows holds
/// each to being one.
///
/// The programs of GPUI need these, and Microsoft's pages say since when they are a part of Windows:
/// - `icuuc`: Windows 10, version 1703: <https://learn.microsoft.com/en-us/windows/win32/intl/international-components-for-unicode--icu->
/// - `uiautomationcore`: Windows XP:
///   <https://learn.microsoft.com/en-us/windows/win32/api/uiautomationcoreapi/nf-uiautomationcoreapi-uiahostproviderfromhwnd>
/// - `gdiplus`: Windows XP: <https://learn.microsoft.com/en-us/windows/win32/api/gdiplusinit/nf-gdiplusinit-gdiplusstartup>
///
/// Dyno asks which share a drive letter stands for:
/// - `mpr`: Windows 2000: <https://learn.microsoft.com/en-us/windows/win32/api/winnetwk/nf-winnetwk-wnetgetconnectionw>
pub const SYSTEM: [&str; 57] = [
    "advapi32",
    "avrt",
    "bcrypt",
    "bcryptprimitives",
    "cfgmgr32",
    "combase",
    "comctl32",
    "comdlg32",
    "crypt32",
    "cryptbase",
    "d2d1",
    "d3d11",
    "d3dcompiler_47",
    "dbghelp",
    "dcomp",
    "dnsapi",
    "dwmapi",
    "dwrite",
    "dxgi",
    "gdi32",
    "gdiplus",
    "icuuc",
    "imm32",
    "iphlpapi",
    "kernel32",
    "mpr",
    "msimg32",
    "msvcrt",
    "mswsock",
    "ncrypt",
    "netapi32",
    "ntdll",
    "ole32",
    "oleaut32",
    "opengl32",
    "pdh",
    "powrprof",
    "propsys",
    "psapi",
    "rpcrt4",
    "rstrtmgr",
    "secur32",
    "setupapi",
    "shcore",
    "shell32",
    "shlwapi",
    "ucrtbase",
    "uiautomationcore",
    "user32",
    "userenv",
    "uxtheme",
    "version",
    "winhttp",
    "winmm",
    "wintrust",
    "ws2_32",
    "wtsapi32",
];

/// The libraries of `exe` that are neither a part of Windows nor in the package, which holds `files`: a sentence about each.
pub fn missing<'a>(exe: &Exe, files: impl Iterator<Item = &'a str> + Clone) -> Vec<String> {
    let known = |library: &str| {
        let name = library.strip_suffix(".dll").unwrap_or(library);
        // The second kind is only there on some Windows, and a program asks for it only later.
        name.starts_with("api-ms-win-")
            || name.starts_with("ext-ms-")
            || SYSTEM.contains(&name)
            || files.clone().any(|file| file.eq_ignore_ascii_case(library))
    };
    let unknown = exe.libraries.iter().filter(|library| !known(library));
    unknown
        .map(|library| match library.as_str() {
            // `api-ms-win-crt` and `ucrtbase` are a part of Windows, these are not.
            c if c.starts_with("vcruntime") || c.starts_with("msvcp") => {
                format!("needs {c}, which many PCs don't have: build it with the C runtime inside (ADR 0032)")
            }
            other => format!("needs {other}, which is neither in the package nor known as a part of Windows"),
        })
        .collect()
}

/// A program's bytes and its sections.
struct File<'a> {
    bytes: &'a [u8],
    /// Where the table of the 16 parts begins, and how many there are.
    parts: (usize, usize),
    /// Whether it has the form for 32 bits.
    small: bool,
    sections: Vec<Section>,
    console: Option<bool>,
}

/// A part of the file and the place it gets in memory.
struct Section {
    memory: usize,
    size: usize,
    file: usize,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    let two = bytes.get(at..)?.first_chunk()?;
    Some(u16::from_le_bytes(*two).into())
}

fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    let four = bytes.get(at..)?.first_chunk()?;
    usize::try_from(u32::from_le_bytes(*four)).ok()
}

impl<'a> File<'a> {
    fn open(bytes: &'a [u8]) -> Option<File<'a>> {
        bytes.strip_prefix(b"MZ")?;
        let head = u32_at(bytes, 0x3c)?;
        bytes.get(head..)?.strip_prefix(b"PE\0\0")?;
        let count = u16_at(bytes, head + 6)?;
        let optional = head + 24;
        // The two forms have their tables at different places.
        let (table, small) = match u16_at(bytes, optional)? {
            0x10b => (optional + 96, true),
            0x20b => (optional + 112, false),
            _ => return None,
        };
        let parts = (table, u32_at(bytes, table - 4)?);
        let first = optional + u16_at(bytes, head + 20)?;
        let section = |n: usize| {
            let at = first + n * 40;
            Some(Section {
                memory: u32_at(bytes, at + 12)?,
                size: u32_at(bytes, at + 16)?,
                file: u32_at(bytes, at + 20)?,
            })
        };
        if count > MOST {
            return None;
        }
        let sections = (0..count).map(section).collect::<Option<_>>()?;
        // `Subsystem`, at the same place in both forms: <https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#windows-subsystem>
        let console = match u16_at(bytes, optional + 68)? {
            2 => Some(false),
            3 => Some(true),
            _ => None,
        };
        Some(File {
            bytes,
            parts,
            console,
            small,
            sections,
        })
    }

    /// What lies at `place` in memory, up to the end of its section.
    fn at(&self, place: usize) -> Option<&'a [u8]> {
        let inside = |s: &&Section| place.checked_sub(s.memory).is_some_and(|n| n < s.size);
        let section = self.sections.iter().find(inside)?;
        let start = section.file.checked_add(place - section.memory)?;
        let end = section.file.checked_add(section.size)?;
        self.bytes.get(start..end)
    }

    /// Where the part `number` lies in memory. `Some(None)`: the file has no such part.
    fn part(&self, number: usize) -> Option<Option<usize>> {
        let (table, count) = self.parts;
        if number >= count {
            return Some(None);
        }
        let place = u32_at(self.bytes, table + number * 8)?;
        Some((place != 0).then_some(place))
    }

    /// The names in a list of libraries, whose entries have `size` bytes and the name's place at `name`.
    fn libraries(&self, part: usize, size: usize, name: usize) -> Option<Vec<String>> {
        let Some(place) = self.part(part)? else {
            return Some(Vec::new());
        };
        let list = self.at(place)?;
        let mut found = Vec::new();
        for entry in list.chunks_exact(size).take(MOST) {
            // An entry of zeros ends the list.
            if entry.iter().all(|byte| *byte == 0) {
                return Some(found);
            }
            // The oldest linkers wrote another kind of number into the second list. They say so in its first field.
            if part == 13 && u32_at(entry, 0)? & 1 == 0 {
                return None;
            }
            let text = self.at(u32_at(entry, name)?)?;
            let end = text.iter().take(MAX_NAME).position(|byte| *byte == 0)?;
            let text = std::str::from_utf8(&text[..end]).ok()?;
            found.push(text.to_ascii_lowercase());
        }
        None
    }

    /// Whether the load configuration says so: `DependentLoadFlags` is `LOAD_LIBRARY_SEARCH_SYSTEM32`.
    fn only_system_libraries(&self) -> Option<bool> {
        let Some(place) = self.part(10)? else {
            return Some(false);
        };
        let config = self.at(place)?;
        let at = if self.small { 54 } else { 78 };
        // It begins with its size, and an older linker wrote a shorter one.
        if u32_at(config, 0)? < at + 2 {
            return Some(false);
        }
        Some(u16_at(config, at)? == 0x800)
    }

    /// What the resources say: the texts of the version and its numbers, and whether there is an icon.
    fn resources(&self) -> Option<Exe> {
        let mut said = Exe::default();
        let Some(place) = self.part(2)? else {
            return Some(said);
        };
        let all = self.at(place)?;
        // Three levels: the kind, the name, the language. The first of each is ours.
        let entries = |folder: usize| {
            let count = u16_at(all, folder + 12)? + u16_at(all, folder + 14)?;
            let entry = |n: usize| {
                let at = folder + 16 + n * 8;
                Some((u32_at(all, at)?, u32_at(all, at + 4)?))
            };
            (0..count.min(MOST)).map(entry).collect::<Option<Vec<_>>>()
        };
        const FOLDER: usize = 0x8000_0000;
        let kinds = entries(0)?;
        said.icon = kinds.iter().any(|(kind, _)| *kind == ICON);
        let Some((_, names)) = kinds.iter().find(|(kind, _)| *kind == VERSION) else {
            return Some(said);
        };
        let (_, languages) = *entries(names & !FOLDER)?.first()?;
        let (_, data) = *entries(languages & !FOLDER)?.first()?;
        let size = u32_at(all, data + 4)?;
        let resource = self.at(u32_at(all, data)?)?.get(..size)?;
        // The block says its own length. The resources in Windows' own libraries are a few zeros longer.
        let block = resource.get(..u16_at(resource, 0)?)?;
        blocks(block, 0, &mut said.version)?;
        let value = wide(block, 6)?.1.next_multiple_of(4);
        let numbers = block.get(value..value + u16_at(block, 2)?)?;
        said.numbers = fixed_version(numbers);
        Some(said)
    }
}

/// Reads one block of a version resource and those in it: its size, its value's size, its form, its name, the value, more blocks.
fn blocks(block: &[u8], depth: usize, texts: &mut BTreeMap<String, String>) -> Option<()> {
    let value_size = u16_at(block, 2)?;
    let is_text = u16_at(block, 4)? == 1;
    let (name, after) = wide(block, 6)?;
    let value = after.next_multiple_of(4);
    // `StringFileInfo` holds a table, and the table holds the texts.
    if depth == 3 {
        if is_text && value_size > 0 && texts.len() < MOST {
            let (text, _) = wide(block, value)?;
            texts.insert(name, text);
        }
        return Some(());
    }
    if depth == 1 && name != "StringFileInfo" {
        return Some(());
    }
    // Only the outermost block has a value of its own, in bytes.
    let mut at = value + if depth == 0 { value_size } else { 0 };
    loop {
        at = at.next_multiple_of(4);
        if at >= block.len() {
            return Some(());
        }
        let size = u16_at(block, at)?;
        // A block has at least its three numbers and the end of its name.
        if size < 8 {
            return None;
        }
        blocks(block.get(at..at + size)?, depth + 1, texts)?;
        at += size;
    }
}

/// The text at `at` in letters of two bytes, up to its zero, and the place after it.
fn wide(bytes: &[u8], at: usize) -> Option<(String, usize)> {
    let (letters, _) = bytes.get(at..)?.as_chunks::<2>();
    let letters: Vec<u16> = letters
        .iter()
        .map(|two| u16::from_le_bytes(*two))
        .take_while(|letter| *letter != 0)
        .collect();
    let end = at + 2 * letters.len() + 2;
    (end <= bytes.len()).then(|| (String::from_utf16_lossy(&letters), end))
}
