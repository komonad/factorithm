//! A through belt can supply a row on one lane and collect from the other.
//! Neither overflow from the feed nor temporary starvation may put an input
//! on the product lane.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Filter {
    Splitter,
    Entrance,
}

#[derive(Clone, Copy)]
pub(crate) struct Shared<'a> {
    material: &'a str,
    product: &'a str,
    heading: u8,
    lane: Lane,
}

impl<'a> Shared<'a> {
    pub(crate) fn new(
        heading: u8,
        material: (&'a str, u8, f64),
        product: (&'a str, u8, f64),
    ) -> Option<Self> {
        // The second tuple field is the item's motion from the machine to
        // the belt. A perpendicular arm reaches the far side of the belt.
        Self::checked(
            heading,
            material,
            Lane::at(heading, material.1)?,
            product,
            |k| data().belt_rate(k),
        )
    }

    pub(crate) fn side_feed(
        heading: u8,
        material: (&'a str, u8, f64),
        product: (&'a str, u8, f64),
    ) -> Option<Self> {
        // A whole input belt can feed half a faster local belt.
        let rate = data().belts[crate::inserters::tiers().primary().key].speed * 480.;
        Self::checked(
            heading,
            material,
            Lane::deposited(heading, material.1)?,
            product,
            |_| rate,
        )
    }

    fn checked(
        heading: u8,
        material: (&'a str, u8, f64),
        supply: Lane,
        product: (&'a str, u8, f64),
        capacity: impl Fn(&str) -> f64,
    ) -> Option<Self> {
        let lane = Lane::at(heading, product.1)?;
        if lane == supply || material.0 == product.0 {
            return None;
        }
        for (item, _, rate) in [material, product] {
            if !rate.is_finite() || rate <= 0. || rate > 0.5 * capacity(item) + EPS {
                return None;
            }
        }
        Some(Self {
            material: material.0,
            product: product.0,
            heading,
            lane,
        })
    }

    /// The uncovered side of the entrance admits the far lane. An
    /// underground exit must clear the row and leave room to turn.
    pub(crate) fn separate(&self, b: &mut Board, p: P, filter: Filter) -> Option<P> {
        let d = self.heading;
        let side = (d + if self.lane == Lane::Left { 1 } else { 3 }) % 4;
        let neighbor = p.step(side, 1);
        let head = b.get(p.step(d, -1))?;
        if head.d != d || head.name != TURBO || !head.cargo.iter().any(|s| s == self.product) {
            return None;
        }
        let meter = match filter {
            Filter::Splitter => {
                let anchor = P(p.0.max(neighbor.0), p.1.max(neighbor.1));
                let priority = if self.lane == Lane::Left {
                    "left"
                } else {
                    "right"
                };
                b.add(
                    BeltTier::by_name(TURBO)?.splitter,
                    anchor,
                    d,
                    json!({
                        "output_priority":priority,
                        "filter":{"name":self.product,"quality":"normal","comparator":"="}
                    }),
                )
                .ok()?;
                b.tag(anchor, self.material);
                b.tag(anchor, self.product);
                p.step(d, 1)
            }
            Filter::Entrance => {
                if Lane::admitted(d, side, true) != Some(self.lane) {
                    return None;
                }
                let tier = BeltTier::by_name(TURBO)?;
                let free = |q| b.get(q).is_none() && !b.reserved.contains(&q);
                let span = (2..=tier.routing_reach()).find(|&n| {
                    let exit = p.step(side, n);
                    let turn = exit.step(side, 1);
                    free(exit)
                        && free(turn)
                        && free(turn.step(d, 1))
                        && (1..n).any(|i| b.get(p.step(side, i)).is_some())
                })?;
                let exit = p.step(side, span);
                b.underground(p, exit, side, tier.layer).ok()?;
                b.tag(p, self.product);
                b.tag(exit, self.product);
                let turn = exit.step(side, 1);
                b.belt(turn, d).ok()?;
                b.tag(turn, self.product);
                turn.step(d, 1)
            }
        };
        b.belt(meter, d).ok()?;
        b.tag(meter, self.product);
        Some(meter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_perpendicular_hand_places_on_the_lane_across_from_its_machine() {
        for d in DIRS {
            for side in [1, 3] {
                let feed = (d + side) % 4;
                let product = feed ^ 2;
                let shared = Shared::new(
                    d,
                    ("iron-plate", feed, 1.),
                    ("iron-gear-wheel", product, 1.),
                )
                .unwrap();
                assert_eq!(Some(shared.lane), Lane::admitted(d, feed, true));
                assert_ne!(Some(shared.lane), Lane::admitted(d, product, true));
            }
        }
    }

    #[test]
    fn a_side_feed_and_a_discharge_on_the_same_face_use_opposite_lanes() {
        let half = data().belts[crate::inserters::tiers().primary().key].speed * 240.;
        for d in DIRS {
            for delta in [1, 3] {
                let side = (d + delta) % 4;
                let raw = ("coal", side, half);
                let out = ("plastic-bar", side, half);
                assert!(Shared::side_feed(d, raw, out).is_some());
                assert!(Shared::side_feed(d, raw, (out.0, side ^ 2, half)).is_none());
                assert!(Shared::side_feed(d, raw, (out.0, side, half + 1.)).is_none());
                assert!(Shared::side_feed(d, (raw.0, side, half + 1.), out).is_none());
                assert!(Shared::side_feed(d, (raw.0, side, f64::NAN), out).is_none());
            }
        }
    }

    #[test]
    fn reject_overloaded_or_coincident_discharge_lanes() {
        let half = data().belt_rate("iron-plate") * 0.5;
        for d in DIRS {
            let feed = (d + 1) % 4;
            let pickup = feed ^ 2;
            let a = ("iron-plate", feed, half);
            let c = ("iron-gear-wheel", pickup, 1.);
            assert!(Shared::new(d, a, c).is_some());
            assert!(Shared::new(d, a, (c.0, feed, c.2)).is_none());
            assert!(Shared::new(d, (a.0, feed, half + 1.), c).is_none());
            assert!(Shared::new(d, a, (c.0, pickup, data().belt_rate(c.0))).is_none());
        }
    }
}
