//! Whether the drawing of an icon fills its place. An app once went out with its drawing small in the top left corner of a white square,
//! and the installed app showed an empty icon.

use std::io::Cursor;

/// The drawing covers at least this part of the width and of the height.
const COVERS: f64 = 0.7;
/// Its middle is at most this part of the width or height away from the icon's middle.
const OFF: f64 = 0.1;
/// A point whose colours are all at least this bright counts as empty.
const WHITE: u8 = 245;
/// The widest picture of an icon.
const WIDEST: u32 = 1024;
/// The most pictures in one file.
const PICTURES: usize = 64;

/// One picture of an icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    width: u32,
    height: u32,
    /// Red, green, blue and opacity of each point.
    points: Vec<[u8; 4]>,
}

impl Picture {
    /// Its width and height in points.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Reads a PNG file.
    ///
    /// # Errors
    /// It is damaged or wider or higher than an icon.
    pub fn png(bytes: &[u8]) -> Result<Picture, String> {
        let limits = png::Limits {
            bytes: 64 * 1024 * 1024,
        };
        let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), limits);
        decoder.set_transformations(
            png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
        );
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let (width, height) = reader.info().size();
        if width > WIDEST || height > WIDEST {
            return Err(format!("{width} by {height} is larger than an icon"));
        }
        let size = reader.output_buffer_size().ok_or("it is too large")?;
        let mut raw = vec![0; size];
        let info = reader.next_frame(&mut raw).map_err(|e| e.to_string())?;
        let raw = &raw[..info.buffer_size()];
        let points = match info.color_type {
            png::ColorType::Rgba => raw.as_chunks::<4>().0.to_vec(),
            png::ColorType::GrayscaleAlpha => {
                let gray = raw.as_chunks::<2>().0;
                gray.iter().map(|&[v, a]| [v, v, v, a]).collect()
            }
            other => return Err(format!("its colours are {other:?}")),
        };
        Ok(Picture {
            width,
            height,
            points,
        })
    }
}

/// What is wrong with a picture: nothing, or a sentence about each fault.
pub fn problems(picture: &Picture) -> Vec<String> {
    let drawn = |p: &[u8; 4]| p[3] > 0 && p[..3].iter().any(|colour| *colour < WHITE);
    let width = picture.width as usize;
    let places: Vec<(usize, usize)> = picture
        .points
        .iter()
        .enumerate()
        .filter(|(_, point)| drawn(point))
        .map(|(at, _)| (at % width, at / width))
        .collect();
    let across = places.iter().map(|place| place.0);
    let down = places.iter().map(|place| place.1);
    [
        ("width", fault(across, picture.width)),
        ("height", fault(down, picture.height)),
    ]
    .into_iter()
    .filter_map(|(side, fault)| Some(format!("the drawing {} of the {side}", fault?)))
    .collect()
}

/// What is wrong along one side.
fn fault(places: impl Iterator<Item = usize> + Clone, side: u32) -> Option<String> {
    let (Some(first), Some(last)) = (places.clone().min(), places.max()) else {
        return Some("is empty along all".into());
    };
    let side = f64::from(side);
    let covers = (last + 1 - first) as f64 / side;
    let off = ((first + last + 1) as f64 / 2.0 / side - 0.5).abs();
    if covers < COVERS {
        let least = COVERS * 100.0;
        return Some(format!("covers {:.0} %, not {least:.0} %,", covers * 100.0));
    }
    (off > OFF).then(|| format!("stands {:.0} % away from the middle", off * 100.0))
}

/// Reads every picture of an `.icns` file, each with the name of its kind.
///
/// # Errors
/// The file is damaged, or it holds a kind of picture that we don't know. It is never passed over: the system may show exactly that one.
pub fn icns(bytes: &[u8]) -> Result<Vec<(String, Picture)>, String> {
    let body = bytes
        .strip_prefix(b"icns")
        .and_then(|rest| rest.split_first_chunk::<4>())
        .filter(|(size, _)| u32::from_be_bytes(**size) as usize == bytes.len())
        .map(|(_, body)| body)
        .ok_or("it is no .icns file, or cut short")?;
    let mut entries = Vec::new();
    let mut rest = body;
    while !rest.is_empty() {
        let (kind, after) = rest.split_first_chunk::<4>().ok_or("it is cut short")?;
        let (size, after) = after.split_first_chunk::<4>().ok_or("it is cut short")?;
        let size = (u32::from_be_bytes(*size) as usize)
            .checked_sub(8)
            .filter(|size| *size <= after.len())
            .ok_or("it is cut short")?;
        if entries.len() == PICTURES {
            return Err(format!("it holds more than {PICTURES} entries"));
        }
        let (data, after) = after.split_at(size);
        entries.push((kind.escape_ascii().to_string(), data));
        rest = after;
    }
    let of = |wanted: &str| {
        entries
            .iter()
            .find(|(kind, _)| kind == wanted)
            .map(|(_, data)| *data)
    };
    let mut pictures = Vec::new();
    for (kind, data) in &entries {
        let picture = match (kind.as_str(), *data) {
            // A list of what is in the file, and the opacity, which is read with its colours.
            ("TOC " | "icnV" | "info" | "s8mk" | "l8mk", _) => continue,
            ("is32", data) => packed(16, data, of("s8mk")),
            ("il32", data) => packed(32, data, of("l8mk")),
            (_, data) if data.starts_with(b"\x89PNG") => Picture::png(data),
            _ => Err("we don't know this kind of picture".into()),
        };
        let picture = picture.map_err(|why| format!("{kind}: {why}"))?;
        pictures.push((kind.clone(), picture));
    }
    if pictures.is_empty() {
        return Err("it holds no picture".into());
    }
    Ok(pictures)
}

/// The two old kinds of picture: all red values, then all green, then all blue, each packed, and the opacity in an entry of its own.
fn packed(side: u32, data: &[u8], opacity: Option<&[u8]>) -> Result<Picture, String> {
    let points = (side * side) as usize;
    let mut colours = Vec::with_capacity(points * 3);
    let mut rest = data;
    // 0 to 127: so many bytes and one more stand here. 128 to 255: the next byte, 3 to 130 times.
    while colours.len() < points * 3 {
        let (&head, after) = rest.split_first().ok_or("it is cut short")?;
        let head = usize::from(head);
        rest = if head < 128 {
            let (plain, after) = after.split_at_checked(head + 1).ok_or("it is cut short")?;
            colours.extend_from_slice(plain);
            after
        } else {
            let (&again, after) = after.split_first().ok_or("it is cut short")?;
            colours.extend(std::iter::repeat_n(again, head - 125));
            after
        };
    }
    let opacity = opacity
        .filter(|mask| mask.len() == points)
        .ok_or("its opacity is missing")?;
    if colours.len() != points * 3 || !rest.is_empty() {
        return Err("it is longer than its size".into());
    }
    let (red, others) = colours.split_at(points);
    let (green, blue) = others.split_at(points);
    let point = |at: usize| [red[at], green[at], blue[at], opacity[at]];
    Ok(Picture {
        width: side,
        height: side,
        points: (0..points).map(point).collect(),
    })
}

/// One picture of an `.ico` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IcoPicture<'a> {
    /// What the file says about it, in the form that a program's resources have too: its size, colours and length.
    pub head: [u8; 12],
    /// The picture, a PNG file.
    pub data: &'a [u8],
}

/// The pictures of an `.ico` file, one for each size that Windows shows.
///
/// # Errors
/// It is damaged, or a picture in it is no PNG.
pub fn ico(bytes: &[u8]) -> Result<Vec<IcoPicture<'_>>, String> {
    let (count, body) = bytes
        .strip_prefix(&[0, 0, 1, 0])
        .and_then(|rest| rest.split_first_chunk::<2>())
        .ok_or("it is no .ico file")?;
    let count = usize::from(u16::from_le_bytes(*count));
    if !(1..=PICTURES).contains(&count) {
        return Err(format!("it holds {count} pictures, not 1 to {PICTURES}"));
    }
    let (list, _) = body.as_chunks::<16>();
    let list = list.get(..count).ok_or("it is cut short")?;
    let picture = |entry: &[u8; 16]| {
        let (words, _) = entry.as_chunks::<4>();
        let [.., size, start] = [words[2], words[3]].map(|word| u32::from_le_bytes(word) as usize);
        let end = start.checked_add(size).ok_or("it is cut short")?;
        let data = bytes.get(start..end).ok_or("it is cut short")?;
        if !data.starts_with(b"\x89PNG") {
            return Err("a picture in it is no PNG");
        }
        let mut head = [0; 12];
        head.copy_from_slice(&entry[..12]);
        Ok(IcoPicture { head, data })
    };
    let pictures = list.iter().map(picture).collect::<Result<_, _>>()?;
    Ok(pictures)
}
