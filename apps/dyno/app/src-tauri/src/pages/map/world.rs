//! The countries of the world as the map draws them.

use std::sync::LazyLock;

/// Longitude and latitude in degrees.
pub(super) type Degrees = (f64, f64);

/// One country or territory.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Country {
    /// ISO 3166-1, two letters.
    pub code: &'static str,
    /// Where its dot stands and where lines end.
    pub middle: Degrees,
    /// Empty when it is too small for an outline.
    pub rings: Vec<Vec<Degrees>>,
}

/// All of them. The file is a part of the program and a test reads it, so a fault in it is one in the program.
pub(super) static WORLD: LazyLock<Vec<Country>> =
    LazyLock::new(|| read(include_str!("world.txt")).unwrap_or_else(|line| panic!("world.txt: line {line} can't be read")));

/// The country with this code.
pub(super) fn country(code: &str) -> Option<&'static Country> {
    WORLD.iter().find(|c| c.code == code)
}

/// What the head of the file describes, or the number of the first line that is something else.
fn read(text: &'static str) -> Result<Vec<Country>, usize> {
    let lines = text.lines().enumerate().filter(|(_, line)| !line.starts_with('#'));
    lines.map(|(i, line)| country_in(line).ok_or(i + 1)).collect()
}

fn country_in(line: &'static str) -> Option<Country> {
    let mut parts = line.split('|');
    let (code, middle) = parts.next()?.split_once(' ')?;
    let [middle] = pairs(middle)?[..] else { return None };
    let rings = parts.map(ring).collect::<Option<_>>()?;
    Some(Country { code, middle, rings })
}

fn ring(text: &str) -> Option<Vec<Degrees>> {
    let (mut lon, mut lat) = (0.0, 0.0);
    let step = |(x, y): Degrees| {
        lon += x;
        lat += y;
        (lon / 10.0, lat / 10.0)
    };
    let points: Vec<_> = pairs(text)?.into_iter().map(step).collect();
    (points.len() > 2).then_some(points)
}

fn pairs(text: &str) -> Option<Vec<Degrees>> {
    // conformance: dropped-error — `None` is "this can't be read", and `read` names the line
    let numbers: Vec<f64> = text.split(' ').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let (pairs, rest) = numbers.as_chunks::<2>();
    rest.is_empty().then(|| pairs.iter().map(|[x, y]| (*x, *y)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_that_is_no_country_is_named() {
        assert_eq!(read("# head\nSG 103.8 1.35").unwrap()[0].middle, (103.8, 1.35));
        for bad in ["# head\nSG 103.8", "# head\nSG 103.8 x", "# head\nSG 1 2|1 2 3 4", "# head\n"] {
            let ends = read(bad).map(|c| c.len());
            assert_eq!(ends, if bad.ends_with("d\n") { Ok(0) } else { Err(2) }, "{bad}");
        }
        assert_eq!(
            read("AA 1 2|10 20 5 0 0 -5").unwrap()[0].rings,
            [[(1.0, 2.0), (1.5, 2.0), (1.5, 1.5)]]
        );
    }
}
