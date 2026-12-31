//! The cores of a processor by their kinds, as every page lists them.

use dyno_core::metrics::CoreKind;

/// One logical core.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Core {
    /// Its place in what the engine tells.
    pub at: usize,
    /// "P1", "E3", or only its number.
    pub label: String,
}

/// The cores of one kind.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cores {
    pub title: &'static str,
    pub cores: Vec<Core>,
}

/// The kinds, the fast ones first. Without two kinds that are known of every core, all are only cores.
pub(crate) fn kinds(kinds: &[CoreKind], count: usize) -> Vec<Cores> {
    let two = kinds.len() == count && kinds.windows(2).any(|two| two[0] != two[1]);
    let of = |kind: Option<CoreKind>, title, sign| {
        let places = (0..count).filter(|at| kind.is_none_or(|kind| kinds[*at] == kind));
        let core = |(n, at)| Core {
            at,
            label: format!("{sign}{}", n + 1),
        };
        Cores {
            title,
            cores: places.enumerate().map(core).collect(),
        }
    };
    let mut all = if two {
        vec![
            of(Some(CoreKind::Performance), "Performance cores", "P"),
            of(Some(CoreKind::Efficiency), "Efficiency cores", "E"),
            of(Some(CoreKind::Unknown), "Other cores", ""),
        ]
    } else {
        vec![of(None, "Cores", "")]
    };
    all.retain(|k| !k.cores.is_empty());
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use CoreKind::{Efficiency as E, Performance as P, Unknown as U};

    fn listed(known: &[CoreKind], count: usize) -> String {
        let one = |k: Cores| {
            let cores: Vec<_> = k.cores.iter().map(|c| format!("{}={}", c.label, c.at)).collect();
            format!("{}: {}", k.title, cores.join(" "))
        };
        kinds(known, count).into_iter().map(one).collect::<Vec<_>>().join("; ")
    }

    #[test]
    fn the_cores_stand_by_their_kinds() {
        assert_eq!(
            listed(&[E, P, E, P], 4),
            "Performance cores: P1=1 P2=3; Efficiency cores: E1=0 E2=2"
        );
        assert_eq!(
            listed(&[P, U, E], 3),
            "Performance cores: P1=0; Efficiency cores: E1=2; Other cores: 1=1"
        );
        // One kind, no kinds, and kinds that don't fit the number of cores.
        for known in [&[P, P][..], &[], &[E, P, P]] {
            assert_eq!(listed(known, 2), "Cores: 1=0 2=1", "{known:?}");
        }
        assert_eq!(listed(&[], 0), "");
    }
}
