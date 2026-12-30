//! Reading what `codesign --display -vvv` prints. The texts are recorded (macOS 27.3, 30 December 2026), without the hashes.

use paddock_codesign::{Maker, Seal, read};
use paddock_testkit::{corpus, never_panics};

const LINKER: &str = "Executable=/tmp/app
Identifier=paddock_sample
Format=Mach-O thin (arm64)
CodeDirectory v=20400 size=613127 flags=0x20002(adhoc,linker-signed) hashes=19157+0 location=embedded
Signature=adhoc
Info.plist=not bound
TeamIdentifier=not set
Sealed Resources=none
Internal requirements=none
";

const APPLE: &str = "Executable=/System/Applications/Calculator.app/Contents/MacOS/Calculator
Identifier=com.apple.calculator
Format=app bundle with Mach-O universal (arm64e arm64e.x1)
CodeDirectory v=20400 size=3661 flags=0x0(none) hashes=104+7 location=embedded
Signature size=4202
Authority=macOS Software Signing
Authority=Apple Root CA
Info.plist entries=35
TeamIdentifier=not set
Sealed Resources version=2 rules=2 files=0
Internal requirements count=1 size=68
";

#[test]
fn a_seal_says_who_made_it_and_what_it_covers() {
    let linker = Seal {
        identifier: "paddock_sample".into(),
        maker: Maker::Linker,
        hardened: false,
        covers_files: false,
    };
    assert_eq!(read(LINKER).unwrap(), linker);
    let apple = Seal {
        identifier: "com.apple.calculator".into(),
        maker: Maker::Identity { team: None },
        hardened: false,
        covers_files: true,
    };
    assert_eq!(read(APPLE).unwrap(), apple);
    let ours = APPLE
        .replace("0x0(none)", "0x10000(runtime)")
        .replace("=not set", "=ABCDE12345");
    let ours = read(&ours).unwrap();
    let team = Some("ABCDE12345".to_string());
    assert_eq!(
        (ours.maker, ours.hardened),
        (Maker::Identity { team }, true)
    );
}

#[test]
fn a_missing_line_is_never_guessed() {
    for line in ["Identifier=", "CodeDirectory ", "Sealed Resources"] {
        let rest: Vec<&str> = LINKER.lines().filter(|l| !l.starts_with(line)).collect();
        assert!(read(&rest.join("\n")).is_err(), "without {line}");
    }
    let nobody: Vec<&str> = APPLE
        .lines()
        .filter(|l| !l.starts_with("Authority="))
        .collect();
    assert!(
        read(&nobody.join("\n")).is_err(),
        "neither a maker nor adhoc"
    );
}

#[test]
fn the_reader_never_panics() {
    let parse = |bytes: &[u8]| drop(read(&String::from_utf8_lossy(bytes)));
    assert!(never_panics(&corpus(APPLE.as_bytes()), parse).is_empty());
}
