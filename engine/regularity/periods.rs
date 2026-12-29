//! Consecutive centers and the two phases of an alternating row are
//! measured independently. A site contributes its longest run per axis.
use crate::board::P;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Periods {
    pub links: usize,
    pub sites: usize,
    pub centers: usize,
    pub longest: usize,
}

impl Periods {
    /// Extending an equally spaced row moves an endpoint. Splitting it
    /// exposes two endpoints. An isolated site has neither continuation.
    pub(super) fn breaks(&self, count: usize) -> usize {
        (count - self.sites) + (count - self.centers)
    }
}

pub(crate) fn periods(sites: &BTreeSet<P>) -> Periods {
    let mut report = Periods::default();
    if sites.len() < 3 {
        return report;
    }
    let mut reached = BTreeSet::new();
    let mut centers = BTreeSet::new();
    for vertical in [false, true] {
        let mut rows = BTreeMap::<i32, Vec<i32>>::new();
        let point = |P(x, y)| if vertical { P(y, x) } else { P(x, y) };
        for &p in sites {
            let P(x, y) = point(p);
            rows.entry(y).or_default().push(x);
        }
        for (y, row) in rows {
            if row.len() < 3 {
                continue;
            }
            let mut lengths = vec![0; row.len()];
            for stride in 1..=2 {
                for phase in 0..stride {
                    let mut first = phase;
                    while first + stride * 2 < row.len() {
                        let pitch = row[first + stride] - row[first];
                        let mut end = first + stride;
                        while end + stride < row.len() && row[end + stride] - row[end] == pitch {
                            end += stride;
                        }
                        let count = (end - first) / stride + 1;
                        if count >= 3 {
                            for i in (first..=end).step_by(stride) {
                                lengths[i] = lengths[i].max(count);
                                if i != first && i != end {
                                    centers.insert(point(P(row[i], y)));
                                }
                            }
                        }
                        first = end;
                    }
                }
            }
            for (&x, len) in row.iter().zip(lengths) {
                if len > 0 {
                    reached.insert(point(P(x, y)));
                    report.links += len - 1;
                    report.longest = report.longest.max(len);
                }
            }
        }
    }
    report.sites = reached.len();
    report.centers = centers.len();
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn row_spacing_is_independent_of_origin_orientation_and_units() {
        for step in [3, 6, 8, 13] {
            let sites = (0..7)
                .map(|i| P(-41, step * i - 30))
                .collect::<BTreeSet<_>>();
            assert_eq!(
                periods(&sites),
                Periods {
                    links: 42,
                    sites: 7,
                    centers: 5,
                    longest: 7
                }
            );
            let shifted = sites
                .into_iter()
                .map(|P(x, y)| P(y * 2 + 1, x * 2 + 1))
                .collect();
            assert_eq!(periods(&shifted).links, 42);
        }
    }
    #[test]
    fn longer_rows_keep_their_endpoints_and_gaps_split_them() {
        let cost = |xs: &[i32]| {
            let points = xs.iter().map(|&x| P(9, x)).collect();
            periods(&points).breaks(xs.len())
        };
        assert_eq!(cost(&[]), 0);
        assert_eq!(cost(&[0, 4, 8]), 2);
        assert_eq!(cost(&[0, 4, 8, 12, 16, 20, 24]), 2);
        assert_eq!(cost(&[0, 4, 8, 16, 20, 24]), 4);
        assert_eq!(cost(&[0, 4, 8, 12, 16, 20, 25]), 4);
        assert_eq!(cost(&[0, 4, 8, 11, 15, 21]), 8);
    }

    #[test]
    fn a_crossing_is_one_supported_site() {
        let cross = [P(0,0), P(-5,0), P(5,0), P(0,-7), P(0,7)].into_iter().collect();
        let report = periods(&cross);
        assert_eq!(report.centers, 1);
        assert_eq!(report.breaks(5), 4);
    }

    #[test]
    fn interleaved_phases_count_each_peer_once() {
        let mut sites = [0, 5, 16, 21, 32, 37, 48, 53]
            .map(|x| P(x, 1))
            .into_iter()
            .collect::<BTreeSet<_>>();
        assert_eq!(
            periods(&sites),
            Periods {
                links: 24,
                sites: 8,
                centers: 4,
                longest: 4
            }
        );
        sites.insert(P(53, 7));
        sites.insert(P(53, 13));
        assert_eq!(
            periods(&sites),
            Periods {
                links: 30,
                sites: 10,
                centers: 5,
                longest: 4
            }
        );
    }
}
