//! Who stands on which row, so that nothing lies over its neighbour.

/// Where a list of things stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rows {
    /// The row of each thing, in the order in which the things were given. The first row is the upper one.
    pub of: Vec<usize>,
    /// How many rows there are.
    pub count: usize,
    /// How many things share a row with something else, because there were no more rows.
    pub shared: usize,
}

/// Puts things, each from one place to another, on as few rows as there can be: each goes to the first row that is free again where it begins.
/// On a row two things are at least `apart` from each other. With more than `most` rows the rest shares the one that is free first.
pub fn pack(things: &[(f32, f32)], apart: f32, most: usize) -> Rows {
    let (apart, most) = (apart.max(0.0), most.max(1));
    let mut order: Vec<usize> = (0..things.len()).collect();
    let place = |n: usize| things[n];
    order.sort_by(|a, b| place(*a).0.total_cmp(&place(*b).0).then(place(*a).1.total_cmp(&place(*b).1)));
    let mut rows = Rows {
        of: vec![0; things.len()],
        ..Rows::default()
    };
    // Where each row is free again.
    let mut free: Vec<f32> = Vec::new();
    for n in order {
        let (from, to) = (place(n).0, place(n).1.max(place(n).0));
        let row = match free.iter().position(|end| end + apart <= from) {
            Some(row) => row,
            None if free.len() < most => {
                free.push(f32::NEG_INFINITY);
                free.len() - 1
            }
            None => {
                rows.shared += 1;
                (0..free.len()).min_by(|a, b| free[*a].total_cmp(&free[*b])).unwrap_or(0)
            }
        };
        rows.of[n] = row;
        free[row] = free[row].max(to);
    }
    rows.count = free.len();
    rows
}

/// Where a word goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Its row.
    pub row: usize,
    /// It ends at its place instead of beginning there, because it would leave the picture at the right.
    pub before: bool,
}

/// Puts words, each with its place and its width, on the first row where they touch no other, in the order given.
pub fn places(words: &[(f32, f32)], width: f32, apart: f32) -> Vec<Place> {
    let mut rows: Vec<Vec<(f32, f32)>> = Vec::new();
    let put = |(x, wide): &(f32, f32)| {
        let before = x + wide > width && x >= wide;
        let (from, to) = if before { (x - wide, *x) } else { (*x, x + wide) };
        let free = |row: &Vec<(f32, f32)>| row.iter().all(|(a, b)| to + apart <= *a || from >= b + apart);
        let row = rows.iter().position(free).unwrap_or_else(|| {
            rows.push(Vec::new());
            rows.len() - 1
        });
        rows[row].push((from, to));
        Place { row, before }
    };
    words.iter().map(put).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANY: usize = usize::MAX;

    /// Whether nothing on a row lies over something else.
    fn apart(things: &[(f32, f32)], rows: &Rows) -> bool {
        let pairs = (0..things.len()).flat_map(|a| (0..a).map(move |b| (a, b)));
        pairs
            .filter(|(a, b)| rows.of[*a] == rows.of[*b])
            .all(|(a, b)| things[a].1 <= things[b].0 || things[b].1 <= things[a].0)
    }

    #[test]
    fn each_thing_goes_to_the_first_row_that_is_free() {
        type Case = (&'static str, &'static [(f32, f32)], f32, usize, &'static [usize], usize, usize);
        let cases: [Case; 11] = [
            ("nothing", &[], 0.0, ANY, &[], 0, 0),
            (
                "one after the other",
                &[(0.0, 10.0), (20.0, 30.0), (40.0, 50.0)],
                0.0,
                ANY,
                &[0, 0, 0],
                1,
                0,
            ),
            (
                "the fourth begins when the second is over",
                &[(0.0, 50.0), (10.0, 20.0), (15.0, 60.0), (25.0, 30.0)],
                0.0,
                ANY,
                &[0, 1, 2, 1],
                3,
                0,
            ),
            (
                "in another order the same picture",
                &[(25.0, 30.0), (15.0, 60.0), (0.0, 50.0), (10.0, 20.0)],
                0.0,
                ANY,
                &[1, 2, 0, 1],
                3,
                0,
            ),
            ("too close", &[(0.0, 10.0), (11.0, 20.0)], 4.0, ANY, &[0, 1], 2, 0),
            ("just far enough", &[(0.0, 10.0), (14.0, 20.0)], 4.0, ANY, &[0, 0], 1, 0),
            ("back to back", &[(0.0, 10.0), (10.0, 20.0)], 0.0, ANY, &[0, 0], 1, 0),
            (
                "the end before the beginning is a point",
                &[(10.0, 5.0), (10.0, 20.0)],
                0.0,
                ANY,
                &[0, 0],
                1,
                0,
            ),
            ("two points at one place", &[(5.0, 5.0), (5.0, 5.0)], 1.0, ANY, &[0, 1], 2, 0),
            (
                "no more than two rows",
                &[(0.0, 100.0), (0.0, 50.0), (0.0, 80.0), (10.0, 20.0)],
                0.0,
                2,
                &[0, 0, 1, 1],
                2,
                2,
            ),
            ("no rows is one row", &[(0.0, 10.0), (5.0, 20.0)], 0.0, 0, &[0, 0], 1, 1),
        ];
        for (name, things, apart, most, of, count, shared) in cases {
            let want = Rows {
                of: of.to_vec(),
                count,
                shared,
            };
            assert_eq!(pack(things, apart, most), want, "{name}");
        }
    }

    #[test]
    fn nothing_lies_over_its_neighbour_and_no_row_is_wasted() {
        let mut seed = 7_u64;
        let mut chance = || {
            seed = seed * 16_807 % 2_147_483_647;
            seed as f32 / 2_147_483_647.0 * 1_000.0
        };
        for round in 0..50 {
            let things: Vec<(f32, f32)> = (0..40)
                .map(|_| {
                    let from = chance();
                    (from, from + chance() / 8.0)
                })
                .collect();
            let rows = pack(&things, 0.0, ANY);
            assert!(apart(&things, &rows), "round {round}");
            // No picture has fewer rows than things that stand at one place.
            let deep = |at: f32| things.iter().filter(|(from, to)| *from <= at && at < *to).count();
            assert_eq!(Some(rows.count), things.iter().map(|(from, _)| deep(*from)).max(), "round {round}");
        }
    }

    #[test]
    fn words_that_would_touch_go_to_the_next_row() {
        let at = |row, before| Place { row, before };
        type Case = (&'static str, &'static [(f32, f32)], f32, Vec<Place>);
        let cases: [Case; 4] = [
            (
                "the third has room behind the first",
                &[(0.0, 50.0), (10.0, 50.0), (54.0, 20.0)],
                1_000.0,
                vec![at(0, false), at(1, false), at(0, false)],
            ),
            (
                "at the right edge it ends at its place, and then lies over the other",
                &[(900.0, 60.0), (980.0, 60.0)],
                1_000.0,
                vec![at(0, false), at(1, true)],
            ),
            ("no room at the left either", &[(10.0, 60.0)], 50.0, vec![at(0, false)]),
            ("no words", &[], 1_000.0, vec![]),
        ];
        for (name, words, width, want) in cases {
            assert_eq!(places(words, width, 4.0), want, "{name}");
        }
    }
}
