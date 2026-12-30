//! Whether an icon's drawing fills its place.

use crate::support::{drawing, icns, icns_of};
use paddock_bundle::icon::{self, Picture};
use paddock_testkit::{corpus, never_panics};

fn problems(file: &[u8]) -> Vec<String> {
    icon::problems(&Picture::png(file).unwrap())
}

#[test]
fn a_small_drawing_in_the_corner_of_a_white_square_is_red() {
    assert!(problems(&drawing(0..32)).is_empty());
    assert!(problems(&drawing(4..28)).is_empty(), "75 % in the middle");
    let corner = problems(&drawing(0..10));
    assert_eq!(corner.len(), 2, "{corner:?}");
    assert!(corner[0].contains("covers 31 %"), "{corner:?}");
    let aside = problems(&drawing(0..24));
    assert!(aside[0].contains("12 % away"), "{aside:?}");
    let empty = problems(&drawing(0..0));
    assert!(empty[0].contains("empty"), "{empty:?}");
}

/// The old kind with 16 by 16 points: every value the same, packed, and the opacity in an entry of its own.
fn old(value: u8, opacity: u8) -> Vec<u8> {
    // 256 times the same are 130 and 126 times.
    let colour = [255, value, 251, value];
    icns_of(&[(b"is32", &colour.repeat(3)), (b"s8mk", &[opacity; 256])])
}

#[test]
fn every_picture_of_the_file_is_read() {
    let of = |file: &[u8]| {
        let all = icon::icns(file).unwrap();
        let faults = |(kind, p): &(String, Picture)| (kind.clone(), icon::problems(p).len());
        all.iter().map(faults).collect::<Vec<_>>()
    };
    let (good, small) = (drawing(0..32), drawing(0..10));
    let two = icns_of(&[(b"TOC ", b"list"), (b"ic11", &good), (b"icp5", &small)]);
    assert_eq!(of(&two), [("ic11".into(), 0), ("icp5".into(), 2)]);
    assert_eq!(of(&old(20, 255)), [("is32".into(), 0)]);
    assert_eq!(
        of(&old(20, 0)),
        [("is32".into(), 2)],
        "nothing is seen of it"
    );
    assert_eq!(of(&old(250, 255)), [("is32".into(), 2)], "nearly white");
}

#[test]
fn a_picture_that_cannot_be_read_is_never_passed_over() {
    let good = drawing(0..32);
    let whole = icns(&good);
    let run = |head: u8| icns_of(&[(b"is32", &[head, 1]), (b"s8mk", &[255; 256])]);
    let same = |times: usize| [255, 1, 251, 1].repeat(times);
    let many = vec![(b"icp5", good.as_slice()); 65];
    for (what, file) in [
        ("empty", Vec::new()),
        ("no picture", icns_of(&[])),
        ("only a list", icns_of(&[(b"TOC ", b"list")])),
        (
            "an unknown kind",
            icns_of(&[(b"icp5", &good), (b"ic04", b"ARGB....")]),
        ),
        ("a damaged PNG", icns(&good[..60])),
        ("cut short", whole[..whole.len() - 1].to_vec()),
        ("another size than it says", {
            let mut other = whole.clone();
            other[7] ^= 1;
            other
        }),
        ("equal colours cut short", run(255)),
        ("plain colours cut short", run(5)),
        (
            "no opacity",
            icns_of(&[(b"icp5", &good), (b"is32", &same(3))]),
        ),
        (
            "too long",
            icns_of(&[(b"is32", &same(4)), (b"s8mk", &[255; 256])]),
        ),
        ("too many", icns_of(&many)),
    ] {
        assert!(icon::icns(&file).is_err(), "{what}");
    }
}

/// A gray PNG of `side` by `side` points, all with this value.
fn gray(side: u32, value: u8) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, side, side);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().unwrap();
    let points = vec![value; (side * side) as usize];
    writer.write_image_data(&points).unwrap();
    writer.finish().unwrap();
    file
}

#[test]
fn a_gray_picture_is_read_and_a_huge_one_is_not() {
    assert!(problems(&gray(32, 90)).is_empty());
    assert!(!problems(&gray(32, 255)).is_empty(), "white is empty");
    let why = Picture::png(&gray(2048, 90)).err().unwrap();
    assert!(why.contains("larger than an icon"), "{why}");
}

#[test]
fn the_readers_never_panic() {
    let good = drawing(0..32);
    let icns = |bytes: &[u8]| drop(icon::icns(bytes));
    assert!(never_panics(&corpus(&old(20, 255)), icns).is_empty());
    let png = |bytes: &[u8]| drop(Picture::png(bytes));
    assert!(never_panics(&corpus(&good), png).is_empty());
}
