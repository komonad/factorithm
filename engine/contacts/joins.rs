//! Invert the pickup/drop map. Each relation is relative to the consumer's
//! center and can be traversed in either direction during placement.
use super::*;
use crate::board::tiles;
use crate::inserters;
use crate::plan::EPS;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Pose {
    pub center: P,
    pub direction: u8,
    pub mirror: bool,
}

impl Pose {
    pub(crate) fn translated(self, delta: P) -> Self {
        Self {
            center: self.center + delta,
            ..self
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Link {
    pub source: Pose,
    /// Empty for automatic ejection. An arm owns one pivot for each swing.
    pub arm: Option<&'static str>,
    pub direction: u8,
    pub pivots: Vec<P>,
    pub count: usize,
}

pub(crate) fn overlap(a: P, size: P, b: P, other: P) -> bool {
    let lo = a - P(size.0 / 2, size.1 / 2);
    let delta = b - P(other.0 / 2, other.1 / 2) - lo;
    delta.0 < size.0 && delta.1 < size.1 && delta.0 > -other.0 && delta.1 > -other.1
}

fn contains(size: P, relative: P) -> bool {
    (relative + P(size.0 / 2, size.1 / 2)).inside(size)
}

/// Every target tile can accept the contact. Collision with the target
/// body rules out buried landings without a direction-specific face table.
pub(crate) fn ejections(source: &Machine, receiver: P) -> Vec<Pose> {
    let mut poses = vec![];
    for d in 0..4 {
        for mirror in [false, true] {
            let Some(point) = source.eject(P::default(), d, mirror) else {
                continue;
            };
            for q in tiles(P::default(), receiver) {
                let center = q - point.tile;
                if !overlap(center, source.size_at(d), P::default(), receiver) {
                    poses.push(Pose {
                        center,
                        direction: d,
                        mirror,
                    });
                }
            }
        }
    }
    poses
}

/// Capacity affects the minimum number of free pivots, never the location
/// of a pickup or drop. Choose the highest service among equivalent swings.
pub(crate) fn alternatives(
    source: &Machine,
    receiver: P,
    item: &str,
    rate: f64,
    duty: f64,
) -> Vec<Link> {
    if !rate.is_finite() || rate <= EPS {
        return vec![];
    }
    if source.vector_to_place_result.is_some() {
        return ejections(source, receiver)
            .into_iter()
            .map(|pose| Link {
                source: pose,
                arm: None,
                direction: pose.direction,
                pivots: vec![],
                count: 0,
            })
            .collect();
    }
    hand_links(source.size_at(0), receiver, item, rate, duty)
}

pub(crate) fn hand_links(size:P, receiver:P, item:&str, rate:f64, duty:f64)->Vec<Link> {
    let mut choices = BTreeMap::new();
    let db = data();
    for (name, proto) in &db.inserters {
        if !inserters::allowed(name) || proto.burner {
            continue;
        }
        let cap = inserters::hand_capacity(name);
        let service =
            inserters::speed(name, "direct") * duty * db.stack(item).min(cap) as f64 / cap as f64;
        if service <= EPS {
            continue;
        }
        let stroke = proto.stroke(P::default(), 0);
        let key = (stroke.pickup.tile, stroke.drop.tile);
        let count = ((rate / service - EPS).ceil() as usize).max(1);
        let score = (
            count,
            proto.wait_for_full_hand,
            std::cmp::Reverse((service * 1000.).round() as u64),
        );
        let slot = choices.entry(key).or_insert((score, name.as_str()));
        if score < slot.0 {
            *slot = (score, name.as_str());
        }
    }
    let mut links = vec![];
    for (_, ((count, _, _), name)) in choices {
        let hand = &db.inserters[name];
        for direction in 0..4 {
            let stroke = hand.stroke(P::default(), direction);
            let mut sites = BTreeMap::<P, Vec<P>>::new();
            for to in tiles(P::default(), receiver) {
                let pivot = to - stroke.drop.tile;
                if contains(receiver, pivot) {
                    continue;
                }
                let from = pivot + stroke.pickup.tile;
                for src in tiles(P::default(), size) {
                    let center = from - src;
                    if contains(size, pivot - center)
                        || overlap(center, size, P::default(), receiver)
                    {
                        continue;
                    }
                    sites.entry(center).or_default().push(pivot);
                }
            }
            for (center, pivots) in sites {
                if pivots.len() >= count {
                    links.push(Link {
                        source: Pose {
                            center,
                            ..Pose::default()
                        },
                        arm: Some(name),
                        direction,
                        pivots,
                        count,
                    });
                }
            }
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn inverse_contacts_cover_the_forward_map() {
        let db = data();
        let receiver = P(4, 4);
        let source = &db.machines["assembling-machine-3"];
        let actual = alternatives(source, receiver, "copper-cable", 1., 1.);
        let sites = actual
            .iter()
            .flat_map(|link| {
                link.pivots.iter().map(move |&p| {
                    let arm = &data().inserters[link.arm.unwrap()];
                    (link.source.center, p, link.direction, arm.reach().unwrap())
                })
            })
            .collect::<BTreeSet<_>>();
        let mut expected = BTreeSet::new();
        for center in tiles(P::default(), P(15, 15)) {
            if overlap(center, source.size_at(0), P::default(), receiver) {
                continue;
            }
            for pivot in tiles(P::default(), P(11, 11)) {
                if contains(receiver, pivot) || contains(source.size_at(0), pivot - center) {
                    continue;
                }
                for d in 0..4 {
                    for h in db.inserters.values() {
                        let stroke = h.stroke(pivot, d);
                        if contains(receiver, stroke.drop.tile)
                            && contains(source.size_at(0), stroke.pickup.tile - center)
                        {
                            expected.insert((center, pivot, d, h.reach().unwrap()));
                        }
                    }
                }
            }
        }
        assert_eq!(sites, expected);
    }

    #[test]
    fn reversible_outputs_touch_every_exposed_destination_tile() {
        let source = &data().machines["recycler"];
        for dest in data().machines.values() {
            let size = dest.size_at(0);
            let actual = ejections(source, size);
            let mut forward = BTreeSet::new();
            for center in tiles(P::default(), P(17, 17)) {
                for d in 0..4 {
                    for mirror in [false, true] {
                        if overlap(center, source.size_at(d), P::default(), size) {
                            continue;
                        }
                        if contains(size, source.eject(center, d, mirror).unwrap().tile) {
                            forward.insert(Pose {
                                center,
                                direction: d,
                                mirror,
                            });
                        }
                    }
                }
            }
            assert_eq!(actual.into_iter().collect::<BTreeSet<_>>(), forward);
        }
    }
}
