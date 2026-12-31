//! Reading a program for Windows. The files are made here, byte by byte, after Microsoft's "PE Format".

use paddock_bundle::exe::{Exe, missing, read};
use paddock_testkit::{corpus, never_panics};

/// Where the one section lies in memory and in the file.
const MEMORY: usize = 0x1000;
const FILE: usize = 0x200;
/// Where the load configuration lies in the section, and in it what says where Windows looks for libraries.
const CONFIG: usize = 0x700;
const LIBRARIES_FROM: usize = CONFIG + 78;

fn put(into: &mut Vec<u8>, at: usize, bytes: &[u8]) {
    into.resize(into.len().max(at + bytes.len()), 0);
    into[at..at + bytes.len()].copy_from_slice(bytes);
}

fn number(value: usize) -> [u8; 4] {
    u32::try_from(value).unwrap().to_le_bytes()
}

/// A block of a version resource, in Microsoft's form: sizes, kind, name, value, and what is in it.
fn block(name: &str, text: Option<&str>, value: &[u8], inner: &[Vec<u8>]) -> Vec<u8> {
    let wide = |text: &str| -> Vec<u8> {
        let letters = text.encode_utf16().chain([0]);
        letters.flat_map(u16::to_le_bytes).collect()
    };
    let value = text.map_or(value.to_vec(), wide);
    let count = if text.is_some() {
        value.len() / 2
    } else {
        value.len()
    };
    let mut made = vec![0, 0];
    made.extend(u16::try_from(count).unwrap().to_le_bytes());
    made.extend(u16::from(text.is_some()).to_le_bytes());
    made.extend(wide(name));
    for part in std::iter::once(&value).chain(inner) {
        made.resize(made.len().next_multiple_of(4), 0);
        made.extend(part);
    }
    let size = u16::try_from(made.len()).unwrap().to_le_bytes();
    made[..2].copy_from_slice(&size);
    made
}

/// A program that asks for `now` at its start and for `later` afterwards, and says `texts` in its version resource. With texts it has an icon too.
/// Its numbers are those of [`NUMBERS`], and it takes its libraries only from Windows' own folder.
pub fn program(now: &[&str], later: &[&str], texts: &[(&str, &str)]) -> Vec<u8> {
    numbered(now, later, texts, NUMBERS)
}

const SUBSYSTEM: usize = 0x58 + 68;

/// `program` of another kind: 3 opens a console window.
pub fn of_kind(mut program: Vec<u8>, kind: u8) -> Vec<u8> {
    put(&mut program, SUBSYSTEM, &[kind, 0]);
    program
}

/// The version 1.2.3 in Microsoft's two numbers.
pub const NUMBERS: [u32; 2] = [0x0001_0002, 0x0003_0000];

/// [`program`] with other numbers beside the texts.
pub fn numbered(
    now: &[&str],
    later: &[&str],
    texts: &[(&str, &str)],
    [ms, ls]: [u32; 2],
) -> Vec<u8> {
    let mut section = Vec::new();
    let mut parts = [0; 16];
    let mut names = 0x800;
    for (part, size, name, list, start) in [(1, 20, 12, now, 0x100), (13, 32, 4, later, 0x400)] {
        for (n, library) in list.iter().enumerate() {
            put(&mut section, start + n * size, &number(1));
            put(
                &mut section,
                start + n * size + name,
                &number(MEMORY + names),
            );
            put(&mut section, names, format!("{library}\0").as_bytes());
            names += library.len() + 1;
        }
        put(&mut section, start + list.len() * size, &[0; 32]);
        parts[part] = MEMORY + start;
    }
    // The load configuration: its size, and where Windows looks for libraries.
    put(&mut section, CONFIG, &number(0x140));
    put(&mut section, LIBRARIES_FROM, &[0, 8]);
    parts[10] = MEMORY + CONFIG;
    if !texts.is_empty() {
        let texts: Vec<_> = texts
            .iter()
            .map(|(k, v)| block(k, Some(v), &[], &[]))
            .collect();
        let table = block("040904b0", None, &[], &texts);
        let strings = block("StringFileInfo", None, &[], &[table]);
        let other = block(
            "VarFileInfo",
            None,
            &[],
            &[block("Translation", None, &[9, 4, 176, 4], &[])],
        );
        let mut fixed = [7; 52];
        for (n, number) in [0xFEEF_04BD, 0x0001_0000, ms, ls].iter().enumerate() {
            fixed[n * 4..][..4].copy_from_slice(&u32::to_le_bytes(*number));
        }
        let mut whole = block("VS_VERSION_INFO", None, &fixed, &[strings, other]);
        // The resources in Windows' own libraries are a few zeros longer than the block in them.
        whole.extend([0; 8]);
        // Kind, name and language, each a folder with one entry; the kind stands behind another one.
        let start = 0x1000;
        for (at, entries) in [
            (0, vec![(3, 0x40), (14, 0x40), (16, 0x30)]),
            (0x30, vec![(1, 0x50)]),
            (0x50, vec![(1033, 0)]),
        ] {
            put(
                &mut section,
                start + at + 14,
                &[u8::try_from(entries.len()).unwrap(), 0],
            );
            for (n, (id, to)) in entries.iter().enumerate() {
                let to = if *to == 0 { 0x70 } else { 0x8000_0000 + to };
                put(&mut section, start + at + 16 + n * 8, &number(*id));
                put(&mut section, start + at + 20 + n * 8, &number(to));
            }
        }
        put(&mut section, start + 0x70, &number(MEMORY + 0x1100));
        put(&mut section, start + 0x74, &number(whole.len()));
        put(&mut section, 0x1100, &whole);
        parts[2] = MEMORY + start;
    }
    let mut file = b"MZ".to_vec();
    put(&mut file, 0x3c, &number(0x40));
    put(&mut file, 0x40, b"PE\0\0");
    put(&mut file, 0x46, &[1, 0]);
    // `Subsystem`: a program with windows of its own.
    put(&mut file, SUBSYSTEM, &[2, 0]);
    // The size of the second head: 112 bytes and the 16 parts.
    put(&mut file, 0x54, &[240, 0]);
    put(&mut file, 0x58, &[0x0b, 0x02]);
    put(&mut file, 0x58 + 108, &number(16));
    for (n, place) in parts.iter().enumerate() {
        put(&mut file, 0x58 + 112 + n * 8, &number(*place));
    }
    put(&mut file, 0x58 + 240 + 12, &number(MEMORY));
    put(&mut file, 0x58 + 240 + 16, &number(section.len()));
    put(&mut file, 0x58 + 240 + 20, &number(FILE));
    put(&mut file, FILE, &section);
    file
}

const VERSION: [(&str, &str); 2] = [("ProductName", "Try App"), ("ProductVersion", "1.2.3")];

#[test]
fn a_program_says_its_libraries_and_its_version() {
    let made = program(&["KERNEL32.dll", "own.dll"], &["late.dll"], &VERSION);
    let said = read(&made).unwrap();
    assert_eq!(said.libraries, ["kernel32.dll", "own.dll", "late.dll"]);
    let texts: Vec<_> = said
        .version
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(texts, VERSION);
    assert_eq!(said.numbers, Some(semver::Version::new(1, 2, 3)));
    assert!(said.icon);
    let bare = Exe {
        only_system_libraries: true,
        console: Some(false),
        ..Exe::default()
    };
    assert_eq!(read(&program(&[], &[], &[])), Ok(bare));
}

/// A program that also takes its libraries from its own folder.
pub fn from_beside(mut program: Vec<u8>) -> Vec<u8> {
    put(&mut program, FILE + LIBRARIES_FROM, &[0, 0]);
    program
}

#[test]
fn a_program_says_where_windows_looks_for_its_libraries() {
    let good = program(&["kernel32.dll"], &[], &[]);
    let says = |file: &[u8]| read(file).unwrap().only_system_libraries;
    let with = |at: usize, bytes: &[u8]| {
        let mut other = good.clone();
        put(&mut other, at, bytes);
        other
    };
    assert!(says(&good));
    assert!(!says(&from_beside(good.clone())));
    // Its own folder too (0x200), which is 0x800 with one more place.
    assert!(!says(&with(FILE + LIBRARIES_FROM, &[0, 10])));
    // The configuration of an older linker ends before that number.
    assert!(!says(&with(FILE + CONFIG, &number(78))));
    let place = 0x58 + 112 + 10 * 8;
    assert!(!says(&with(place, &number(0))), "it has none");
    assert!(read(&with(place, &number(0x9_0000))).is_err());

    // The form for 32 bits: the parts begin 16 bytes earlier, and the number stands at 54.
    let mut small = with(0x58, &[0x0b, 0x01]);
    small.copy_within(0x58 + 108..0x58 + 240, 0x58 + 92);
    assert!(!says(&small));
    put(&mut small, FILE + CONFIG + 54, &[0, 8]);
    assert!(says(&small));
}

#[test]
fn a_program_says_whether_it_opens_a_console() {
    let says = |kind| {
        read(&of_kind(program(&[], &[], &[]), kind))
            .unwrap()
            .console
    };
    assert_eq!(
        [2, 3, 1, 0].map(says),
        [Some(false), Some(true), None, None]
    );
}

#[test]
fn a_version_block_longer_than_its_resource_is_damaged() {
    let mut made = program(&[], &[], &VERSION);
    put(&mut made, FILE + 0x1100, &[0xff, 0x7f]);
    let why = "its version resource is damaged";
    assert_eq!(read(&made), Err(why.to_owned()));
}

#[test]
fn a_library_that_windows_does_not_bring_is_red() {
    let wrong = |library: &str, files: &[&str]| {
        let exe = Exe {
            libraries: vec![library.into()],
            ..Exe::default()
        };
        missing(&exe, files.iter().copied())
    };
    for fine in [
        "kernel32.dll",
        "api-ms-win-crt-heap-l1-1-0.dll",
        "ucrtbase.dll",
    ] {
        assert!(wrong(fine, &[]).is_empty(), "{fine}");
    }
    assert!(wrong("own.dll", &["Own.dll"]).is_empty());
    for bad in ["vcruntime140.dll", "msvcp140.dll"] {
        assert!(wrong(bad, &[])[0].contains("C runtime"), "{bad}");
    }
    assert!(wrong("own.dll", &["lib/own.dll"])[0].contains("own.dll"));
}

/// One that isn't would be missing on the user's PC, and no check would say so. The C runtime of a developer's machine lies in the same
/// folder; it calls itself a part of Visual Studio.
#[cfg(windows)]
#[test]
fn every_library_of_the_list_is_a_part_of_windows() {
    let folder = std::path::Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32");
    // Every library that can't be read is named, not only the first.
    let product = |name: &str| {
        let bytes = std::fs::read(folder.join(format!("{name}.dll"))).map_err(|e| e.to_string())?;
        let mut version = read(&bytes)?.version;
        Ok::<_, String>(version.remove("ProductName").unwrap_or_default())
    };
    let others = paddock_bundle::exe::SYSTEM
        .map(|name| (name, product(name)))
        .into_iter()
        .filter(|(_, product)| !product.as_ref().is_ok_and(|p| p.contains("Windows")))
        .collect::<Vec<_>>();
    // A part of Windows since version 1703 that names the project it comes from:
    // <https://learn.microsoft.com/en-us/windows/win32/intl/international-components-for-unicode--icu->
    let icu = "International Components for Unicode";
    assert_eq!(others, [("icuuc", Ok(icu.to_owned()))]);
}

#[test]
fn a_damaged_program_is_not_known_to_be_good() {
    let good = program(&["kernel32.dll"], &["late.dll"], &VERSION);
    let with = |at: usize, bytes: &[u8]| {
        let mut other = good.clone();
        put(&mut other, at, bytes);
        other
    };
    for (what, file) in [
        ("empty", Vec::new()),
        ("text", b"no program".to_vec()),
        ("another head", with(0x40, b"NE")),
        ("too many sections", with(0x46, &[255, 255])),
        (
            "a list outside the file",
            with(0x58 + 112 + 8, &number(0x9_0000)),
        ),
        (
            "a name outside the file",
            with(FILE + 0x100 + 12, &number(0x9_0000)),
        ),
        ("neither 32 nor 64 bit", with(0x58, &[0x0c])),
        ("the old kind of list", with(FILE + 0x400, &number(0))),
        (
            "a list without an end",
            with(FILE + 0x100 + 20, &[1; 0x300]),
        ),
        (
            "a version outside the file",
            with(FILE + 0x1070, &number(0x9_0000)),
        ),
        ("a block without a size", with(FILE + 0x1100 + 92, &[0, 0])),
        ("cut short", good[..good.len() - 1].to_vec()),
    ] {
        assert!(read(&file).is_err(), "{what}");
    }
}

#[test]
fn the_reader_never_panics() {
    let good = program(&["kernel32.dll"], &["late.dll"], &VERSION);
    let parse = |bytes: &[u8]| drop(read(bytes));
    assert!(never_panics(&corpus(&good), parse).is_empty());
}
