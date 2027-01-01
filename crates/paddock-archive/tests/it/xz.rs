//! What is packed as `.xz`: a single file ([`expand_xz`]) and a `.tar.xz`, also ones that say something else about themselves than is true.

use crate::common::{E, Probe, others, tar_bytes, write, xz};
use paddock_archive::{
    ArchiveError, Control, Limits, NoControl, Options, Result, expand_xz, extract,
};
use paddock_jobs::CancelReason;
use paddock_limits::Quantity;
use std::path::Path;

/// Where the block header of a file from [`xz`] says how large the dictionary is, and where its content begins.
const DICTIONARY: usize = 16;
const CONTENT: usize = 24;

/// Unpacks `packed` to `<folder>/tool`.
fn expand(folder: &Path, packed: &[u8], limits: &Limits, ctl: &dyn Control) -> Result<u64> {
    let archive = write(folder, "tool.xz", packed);
    expand_xz(&archive, &folder.join("tool"), limits, ctl)
}

fn file_limit(bytes: u64) -> Limits {
    Limits {
        max_file_bytes: bytes,
        ..Limits::default()
    }
}

/// Content that can't be packed to next to nothing.
fn noise(len: usize) -> Vec<u8> {
    let mut x = 1u32;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

/// `packed` with the byte `to` for the size of the dictionary, and the checksum that belongs to it.
fn with_dictionary(mut packed: Vec<u8>, to: u8) -> Vec<u8> {
    assert_eq!(packed[14..16], [0x21, 1], "one filter: LZMA2");
    packed[DICTIONARY] = to;
    let mut sum = flate2::Crc::new();
    sum.update(&packed[12..20]);
    packed[20..24].copy_from_slice(&sum.sum().to_le_bytes());
    packed
}

#[test]
fn a_single_file_is_unpacked_whole_and_replaces_the_old_one() {
    let d = tempfile::tempdir().unwrap();
    let content = noise(300_000);
    std::fs::write(d.path().join("tool"), "old").unwrap();
    let p = Probe::new(u32::MAX);
    let packed = xz(&content);
    let n = expand(d.path(), &packed, &Limits::default(), &p).unwrap();
    assert_eq!(n, content.len() as u64);
    assert!(std::fs::read(d.path().join("tool")).unwrap() == content);
    assert_eq!(others(d.path(), &["tool.xz"]), ["tool"]);
    let len = packed.len() as u64;
    assert_eq!(*p.phases.borrow(), [("unpack".to_string(), Some(len))]);
    let told = p.progress.borrow();
    assert!(told.windows(2).all(|w| w[0] < w[1]), "{told:?}");
    assert_eq!(told.last(), Some(&len));
}

/// Made with `xz --check=crc32 --x86 --lzma2=dict=64KiB` of XZ Utils 5.8.5 from the calls below.
const TWO_FILTERS: &str = "fd377a585a0000016922de3604c17580040400210108000000000000273fbb12e001ff006d5d00743b3c5d0ba29e7a50134854\
10e3529734d348de2f296e0e5cd3bc0c6c4d21beb4103bb5731c9d15a84e7b87b2b338b3f7c27b5f03da89a347bd7874c892bd2aeae3e4be4f387bd4c3447df968\
53d2f7ce74ef9995dd2d5ec45358e64953a142eb3ba285fffbce286f8ae81f00000000000b77edca00018d01800400008ce44bb63e300d8b020000000001595a";

#[test]
fn a_file_that_went_through_the_filter_for_programs_comes_back_as_it_was() {
    let d = tempfile::tempdir().unwrap();
    let packed: Vec<u8> = (0..TWO_FILTERS.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&TWO_FILTERS[i..i + 2], 16).unwrap())
        .collect();
    let calls: Vec<u8> = (0..64u32)
        .flat_map(|i| {
            let [a, b, c, e] = (1000 + 7 * i).to_le_bytes();
            [0xe8, a, b, c, e, 0x90, 0x90, 0x90]
        })
        .collect();
    expand(d.path(), &packed, &Limits::default(), &NoControl).unwrap();
    assert_eq!(std::fs::read(d.path().join("tool")).unwrap(), calls);
}

#[test]
fn the_smallest_limit_stops_it_while_it_is_written_and_the_old_file_stays() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("tool"), "old").unwrap();
    // The last bytes are damaged: whoever unpacks everything first says so, and not that it is too large.
    let mut packed = xz(&vec![0; 4 << 20]);
    let end = packed.len() - 1;
    packed[end] ^= 1;
    let total = Limits {
        max_total_bytes: 1 << 20,
        ..Limits::default()
    };
    let ratio = Limits {
        max_ratio: 50,
        ratio_floor_bytes: 1024,
        ..Limits::default()
    };
    for (limits, id, limit) in [
        (
            file_limit(1 << 20),
            "archive.file_bytes",
            Quantity::Bytes(1 << 20),
        ),
        (total, "archive.total_bytes", Quantity::Bytes(1 << 20)),
        (ratio, "archive.ratio", Quantity::Ratio(50)),
    ] {
        let p = Probe::new(u32::MAX);
        let e = expand(d.path(), &packed, &limits, &p).unwrap_err();
        assert!(
            matches!(&e, ArchiveError::Limit(l) if l.id.as_str() == id && l.limit == limit),
            "{id}: {e:?}"
        );
        assert!(
            p.checks.get() < 64,
            "{id}: it stops at once, {:?}",
            p.checks
        );
        assert_eq!(others(d.path(), &["tool.xz"]), ["tool"], "{id}");
        assert_eq!(std::fs::read(d.path().join("tool")).unwrap(), b"old");
    }
    // Exactly as large as allowed.
    let whole = xz(&vec![0; 1 << 20]);
    expand(d.path(), &whole, &file_limit(1 << 20), &NoControl).unwrap();
}

#[test]
fn a_tar_beyond_the_limit_is_stopped_before_its_damaged_end_is_read() {
    let d = tempfile::tempdir().unwrap();
    let mut packed = xz(&tar_bytes(&[E::File("zeros", &vec![0; 4 << 20])]));
    let end = packed.len() - 1;
    packed[end] ^= 1;
    let archive = write(d.path(), "a.tar.xz", &packed);
    let out = d.path().join("out");
    let opts = |limits| Options {
        limits,
        ..Options::default()
    };
    let e = extract(&archive, &out, &opts(file_limit(1 << 20)), &NoControl).unwrap_err();
    assert!(
        matches!(&e, ArchiveError::Limit(l) if l.id.as_str() == "archive.file_bytes"),
        "{e:?}"
    );
    // Everything fits, so it is read to its end: behind the last entry nothing is taken on trust.
    let e = extract(&archive, &out, &Options::default(), &NoControl).unwrap_err();
    assert!(matches!(e, ArchiveError::Corrupt(_)), "{e:?}");
    assert_eq!(others(d.path(), &["a.tar.xz"]), Vec::<String>::new());
}

/// A tar can hold a long name or a filling that no entry shows: the limit on everything that comes out still holds.
#[test]
fn what_stands_behind_the_last_entry_of_a_tar_counts_too() {
    let d = tempfile::tempdir().unwrap();
    let mut tar = tar_bytes(&[E::File("a", b"1")]);
    tar.resize(tar.len() + (4 << 20), 0);
    let archive = write(d.path(), "a.tar.xz", &xz(&tar));
    let opts = Options {
        limits: Limits {
            max_entries: 4,
            max_total_bytes: 1 << 20,
            ..Limits::default()
        },
        ..Options::default()
    };
    let e = extract(&archive, &d.path().join("out"), &opts, &NoControl).unwrap_err();
    assert!(
        matches!(&e, ArchiveError::Limit(l) if l.id.as_str() == "archive.total_bytes"),
        "{e:?}"
    );
    assert_eq!(others(d.path(), &["a.tar.xz"]), Vec::<String>::new());
}

#[test]
fn a_piece_that_holds_more_than_it_says_is_damaged() {
    let d = tempfile::tempdir().unwrap();
    let mut packed = xz(&vec![0; 1 << 20]);
    assert!(packed[CONTENT] >= 0xe0, "a packed piece");
    // It says one byte.
    packed[CONTENT] = 0xe0;
    packed[CONTENT + 1] = 0;
    packed[CONTENT + 2] = 0;
    let e = expand(d.path(), &packed, &Limits::default(), &NoControl).unwrap_err();
    assert!(matches!(e, ArchiveError::Corrupt(_)), "{e:?}");
    assert_eq!(others(d.path(), &["tool.xz"]), Vec::<String>::new());
}

#[test]
fn a_file_that_asks_for_too_much_memory_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let packed = xz(b"small");
    // 30 stands for 128 MiB, 31 for 192 MiB and 40 for 4 GiB.
    let allowed = with_dictionary(packed.clone(), 30);
    expand(d.path(), &allowed, &Limits::default(), &NoControl).unwrap();
    for size in [31, 40] {
        let asks = with_dictionary(packed.clone(), size);
        let e = expand(d.path(), &asks, &Limits::default(), &NoControl).unwrap_err();
        assert!(
            matches!(&e, ArchiveError::Unsupported(m) if m.contains("128 MiB")),
            "{size}: {e:?}"
        );
    }
}

#[test]
fn a_cancel_at_any_point_leaves_the_old_file_and_nothing_else() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("tool"), "old").unwrap();
    let packed = xz(&noise(400_000));
    let full = Probe::new(u32::MAX);
    expand_xz(
        &write(d.path(), "tool.xz", &packed),
        &d.path().join("full"),
        &Limits::default(),
        &full,
    )
    .unwrap();
    let n = full.checks.get();
    assert!(n > 5, "it is asked while writing: {n}");
    for at in 0..n {
        let e = expand(d.path(), &packed, &Limits::default(), &Probe::new(at)).unwrap_err();
        assert!(
            matches!(e, ArchiveError::Cancelled(CancelReason::User)),
            "{at}: {e:?}"
        );
        assert_eq!(others(d.path(), &["tool.xz", "full"]), ["tool"], "{at}");
        assert_eq!(std::fs::read(d.path().join("tool")).unwrap(), b"old");
    }
}

#[test]
fn a_file_that_is_cut_or_changed_anywhere_never_comes_out_wrong() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("tool"), "old").unwrap();
    let content = noise(200);
    let packed = xz(&content);
    for cut in 6..packed.len() {
        let e = expand(d.path(), &packed[..cut], &Limits::default(), &NoControl).unwrap_err();
        assert!(matches!(e, ArchiveError::Corrupt(_)), "{cut}: {e:?}");
        assert_eq!(others(d.path(), &["tool.xz"]), ["tool"], "{cut}");
        assert_eq!(std::fs::read(d.path().join("tool")).unwrap(), b"old");
    }
    for at in 0..packed.len() {
        let mut changed = packed.clone();
        changed[at] ^= 0x55;
        let done = expand(d.path(), &changed, &Limits::default(), &NoControl);
        assert!(done.is_err(), "{at}: {done:?}");
        assert_eq!(std::fs::read(d.path().join("tool")).unwrap(), b"old");
    }
}

#[test]
fn what_stands_behind_the_end_is_not_left_out_without_a_word() {
    let d = tempfile::tempdir().unwrap();
    let mut two = xz(b"first");
    two.extend(xz(b"second"));
    let e = expand(d.path(), &two, &Limits::default(), &NoControl).unwrap_err();
    assert!(e.to_string().contains("behind its end"), "{e}");
}

#[test]
fn a_file_of_another_kind_is_refused_whatever_its_name() {
    let d = tempfile::tempdir().unwrap();
    for other in [&b"MZ plain program"[..], &tar_bytes(&[E::File("a", b"1")])] {
        let e = expand(d.path(), other, &Limits::default(), &NoControl).unwrap_err();
        assert!(
            matches!(&e, ArchiveError::Unsupported(m) if m.contains("is not an .xz file")),
            "{e:?}"
        );
    }
    let gone = expand_xz(
        &d.path().join("gone.xz"),
        &d.path().join("tool"),
        &Limits::default(),
        &NoControl,
    );
    assert!(matches!(gone, Err(ArchiveError::Io { .. })), "{gone:?}");
    assert_eq!(others(d.path(), &["tool.xz"]), Vec::<String>::new());
}

#[test]
fn an_old_leftover_of_the_same_file_goes_and_a_new_one_stays() {
    let d = tempfile::tempdir().unwrap();
    let (old, new) = (".tool.paddock-expand-1-0", ".tool.paddock-expand-1-1");
    let ago = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 3600);
    let left = std::fs::File::create(d.path().join(old)).unwrap();
    left.set_modified(ago).unwrap();
    drop(left);
    write(d.path(), new, b"half");
    expand(d.path(), &xz(b"x"), &Limits::default(), &NoControl).unwrap();
    assert_eq!(others(d.path(), &["tool.xz"]), [new, "tool"]);
}
