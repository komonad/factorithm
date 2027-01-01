//! Each proposal refines one routed layout under the same equipment plan.
//! Reflow rebuilds dependent feeds and reroutes from the retained placement settings.

use super::{large, layout, prefers, screen, Draft, Graph, Job, Plan};
use crate::board::Board;
use crate::report::Candidate;
use crate::towers::DEFAULT_PRICE;
use serde_json::json;

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(crate) enum Refinement {
    Exchange {
        moves: super::exchange::Moves,
        fallback: Box<Refinement>,
    },
    Tighten {
        variant: usize,
    },
    Reroute {
        proposals: Vec<super::routes::Move>,
        index: usize,
    },
    Rows {
        counts: Vec<usize>,
    },
    Contract {
        gap: u64,
        trim: u64,
        price: f64,
    },
    Reflow {
        choices: Vec<Vec<serde_json::Value>>,
        index: usize,
    },
    Align,
    Slide {
        distance: u64,
    },
    Crop {
        crop: [u64; 4],
        trim: u64,
        price: f64,
    },
}

fn misaligned_rows(b: &Board) -> bool {
    let mut rows = std::collections::BTreeMap::<_, std::collections::BTreeSet<i32>>::new();
    for e in &b.entities {
        if e.recipe.is_empty() {
            continue;
        }
        let ys = rows.entry((&e.name, &e.recipe)).or_default();
        if ys.insert(e.pos.1)
            && ys
                .range(e.pos.1 - e.size.1 + 1..e.pos.1 + e.size.1)
                .any(|&y| y != e.pos.1)
        {
            return true;
        }
    }
    false
}

fn cheaper_edge(b: &Board) -> usize {
    let (lo, hi) = b.bounds();
    let mut north = 0;
    let mut south = 0;
    for e in &b.entities {
        if e.external() || e.size.1 < 2 {
            continue;
        }
        let top = e.pos.1 - e.size.1 / 2;
        if top == lo.1 {
            north += e.size.0;
        }
        if top + e.size.1 == hi.1 {
            south += e.size.0;
        }
    }
    if north <= south {
        1
    } else {
        3
    }
}

/// A strip count can fit the boundary while leaving a production group with
/// too few possible pads. Repartition before spending a routing trial on it.
pub(super) fn repack(plan: &Plan, graph: &Graph, draft: &Draft, trial: usize) -> Option<Draft> {
    let (base, placed, outline) = draft;
    let limit = base.max_interface?;
    let (_, coverage) = screen::headroom(base, plan, placed, outline);
    if coverage >= 1. - crate::plan::EPS {
        return None;
    }
    let mut job = base.clone();
    let gap = job.floor["gap"].as_u64()?;
    let aisle = job.floor["aisle"].as_u64()?;
    let trim = job.floor["trim"].as_u64()?;
    let trunk = job.floor["trunk"].as_u64()?;
    if gap <= 2 || aisle <= 1 {
        return None;
    }
    // One column carries the route itself. Price optional pads by the
    // remaining clearance and pool longer feeds in the narrower aisles.
    Refinement::Contract {
        gap: gap - 1,
        trim: trim / 2,
        price: DEFAULT_PRICE * (gap - 2) as f64 / (gap - 1) as f64,
    }
    .apply(&mut job);
    job.floor.insert("aisle".into(), json!(aisle - 1));
    job.floor
        .insert("trunk".into(), json!(trunk * aisle / (aisle - 1)));
    let reserve = job.design.get("reserve")?.as_f64()?;
    // Use the estimated shortfall on both sides of the route. Quantize the
    // soft target to percentage points before comparing discrete pad gains.
    let margin = (2. * (1. - coverage) * 100.).round() / 100.;
    job.allocation
        .insert("reserve_margin".into(), json!(reserve.min(margin)));
    let place = |settings: &Job| {
        let mut g = graph.clone();
        let p = layout(settings, plan, &mut g, trial).ok()?;
        Some((g, p))
    };
    let (mut g, mut p) = place(&job)?;
    if p.size.1 > limit {
        let mut crop: [i32; 4] = serde_json::from_value(job.floor["crop"].clone()).ok()?;
        crop[cheaper_edge(&outline.b)] += p.size.1 - limit;
        job.floor.insert("crop".into(), json!(crop));
        (g, p) = place(&job)?;
    }
    if !screen::feasible(&job, &p) || screen::headroom(&job, plan, &g, &p).1 < 1. - crate::plan::EPS
    {
        return None;
    }
    Some((job, g, p))
}

impl Refinement {
    pub(crate) fn enabled(base: &Job, plan: &Plan) -> bool {
        if !base.layout_search.is_empty() {
            return false;
        }
        super::routes::enabled(base, plan)
            || (large(base, plan) || crate::pack::tracks::eligible(base, plan))
                && [
                    "area",
                    "compact",
                    "interface_width",
                    "occupancy",
                    "machine_occupancy",
                    "used_fraction",
                ]
                .iter()
                .any(|k| prefers(base, k))
    }

    pub(crate) fn next(
        base: &Job,
        plan: &Plan,
        candidate: &Candidate,
        parent: Option<(u64, &Self)>,
        rows: impl FnOnce() -> Option<Self>,
    ) -> Option<Self> {
        if !Self::enabled(base, plan) {
            return None;
        }
        let replay = &candidate.replay;
        let floor = &replay["floor"];
        if matches!(floor["packing"].as_str(), Some("front" | "dense_front"))
            && super::area_only(base)
        {
            if base.beacons
                || base.platform()
                || base.recycle_overflow
                || floor.get("refit").is_some()
                || floor["spatial_inputs"] != true
            {
                return None;
            }
            let variant = floor["tighten"].as_u64().map_or(0, |i| i as usize + 1);
            return (variant < super::compaction::STEPS).then_some(Self::Tighten { variant });
        }
        if floor.get("rotations").is_some()
            || floor.get("sequence").is_some()
            || floor.get("assignment").is_some()
        {
            // Block indices belong to one specific decomposition.
            return None;
        }
        if floor["contacts"] == true {
            return None;
        }
        if super::routes::enabled(base, plan) {
            let proposals = super::routes::proposals(plan, candidate);
            return (!proposals.is_empty()).then_some(Self::Reroute {
                proposals,
                index: 0,
            });
        }
        if crate::pack::tracks::eligible(base, plan) && floor["row_counts"].is_array() {
            let counts = serde_json::from_value::<Vec<usize>>(floor["row_counts"].clone()).ok()?;
            return crate::pack::tracks::next_counts(plan, &counts)
                .map(|counts| Self::Rows { counts });
        }
        let gap = floor["gap"].as_u64()?;
        let trim = floor["trim"].as_u64()?;
        // Changing the pitch of horizontal rows cannot remove an overhanging strip.
        let oversized = base.max_interface.is_some_and(|cap| {
            candidate.metrics["interface_width"]
                .as_i64()
                .is_some_and(|n| n > i64::from(cap))
        });
        if !oversized && matches!(parent, Some((_, Self::Contract { .. }))) {
            if let Some(change) = rows() {
                return Some(change);
            }
        }
        match parent {
            // Once the short side fits, squeeze the other axis without
            // repartitioning the rows. A failed slide retries half the step.
            Some((_, Self::Crop { .. })) if !oversized && gap > 0 => {
                Some(Self::Slide { distance: gap })
            }
            Some((footprint, Self::Slide { distance }))
                if candidate.metrics[base.footprint_key()].as_u64()? < footprint =>
            {
                Some(Self::Slide {
                    distance: *distance,
                })
            }
            None if gap > 1 => {
                // Narrower channels increase the cost of routing around a reserved pad.
                let price = replay["allocation"]["price"]
                    .as_f64()
                    .unwrap_or(DEFAULT_PRICE);
                Some(Self::Contract {
                    gap: gap - 1,
                    trim: trim / 2,
                    price: price * (gap - 1) as f64 / gap as f64,
                })
            }
            Some((footprint, Self::Contract { .. } | Self::Reflow { .. }))
                if candidate.metrics[base.footprint_key()].as_u64()? < footprint =>
            {
                // Reclaim one more column and the edge with fewer tall footprints.
                // The lost perimeter also reduces the supply of beacon pads.
                let mut crop: [u64; 4] = serde_json::from_value(floor["crop"].clone()).ok()?;
                let edge = cheaper_edge(&candidate.b);
                crop[edge] += 1;
                Some(Self::Crop {
                    crop,
                    trim: trim + 1,
                    price: DEFAULT_PRICE * (gap + 1) as f64 / gap as f64,
                })
            }
            _ if floor["stitch"] == true
                && floor["align_rows"] != true
                && misaligned_rows(&candidate.b) =>
            {
                Some(Self::Align)
            }
            _ => None,
        }
    }

    pub(crate) fn sibling(&self) -> Option<Self> {
        if let Self::Exchange { fallback, .. } = self {
            return Some((**fallback).clone());
        }
        if let Self::Tighten { variant } = self {
            return (*variant + 1 < super::compaction::STEPS).then_some(Self::Tighten {
                variant: *variant + 1,
            });
        }
        if let Self::Reroute { proposals, index } = self {
            return (index + 1 < proposals.len()).then(|| Self::Reroute {
                proposals: proposals.clone(),
                index: index + 1,
            });
        }
        // Repacking changes strip membership. A translation along the
        // separation graph retains the incumbent's membership and order.
        if let Self::Contract { gap, .. } = self {
            return Some(Self::Slide { distance: gap + 1 });
        }
        if let Self::Slide { distance } = self {
            return (*distance > 1).then_some(Self::Slide {
                distance: distance / 2,
            });
        }
        let Self::Reflow { choices, index } = self else {
            return None;
        };
        (index + 1 < choices.len()).then(|| Self::Reflow {
            choices: choices.clone(),
            index: index + 1,
        })
    }

    pub(crate) fn apply(&self, proposal: &mut Job) {
        let (trim, price) = match self {
            Self::Exchange { moves, .. } => {
                proposal
                    .floor
                    .insert("refit".into(), json!({"moves":moves,"shrink":[1,0]}));
                return;
            }
            Self::Tighten { variant } => {
                proposal.floor.insert("tighten".into(), json!(variant));
                return;
            }
            Self::Reroute { proposals, index } => {
                proposals[*index].apply(proposal);
                return;
            }
            Self::Rows { counts } => {
                proposal.floor.insert("row_counts".into(), json!(counts));
                return;
            }
            Self::Contract { gap, trim, price } => {
                proposal.floor.insert("gap".into(), json!(gap));
                (trim, price)
            }
            Self::Slide { distance } => {
                let trim = proposal
                    .floor
                    .get("trim")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                proposal.floor.insert("trim".into(), json!(trim + distance));
                return;
            }
            Self::Align => {
                proposal.floor.insert("align_rows".into(), json!(true));
                return;
            }
            Self::Reflow { choices, index } => {
                let edits = proposal
                    .design
                    .entry("choices".to_owned())
                    .or_insert_with(|| json!([]));
                if let Some(edits) = edits.as_array_mut() {
                    edits.extend(choices[*index].iter().cloned());
                }
                if let Some(seed) = proposal.floor.get("seed").and_then(|v| v.as_u64()) {
                    proposal
                        .floor
                        .insert("seed".into(), json!((seed as u32).wrapping_add(1)));
                }
                if let Some(reserve) = proposal.design.get("reserve") {
                    for key in ["margin", "reserve_margin"] {
                        proposal
                            .allocation
                            .entry(key.to_owned())
                            .or_insert_with(|| reserve.clone());
                    }
                }
                let gap = proposal.floor["gap"].as_f64().unwrap_or(1.).max(1.);
                let cost = proposal
                    .allocation
                    .get("price")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(DEFAULT_PRICE);
                // Price a reserved pad in surface steps. Tighter corridors increase
                // detour costs, and reserve coverage adds optional competing pads.
                let reserve = proposal
                    .allocation
                    .get("margin")
                    .and_then(|v| v.as_f64())
                    .unwrap_or_default();
                let step = f64::from(crate::router::SURFACE_STEP);
                let price = cost * gap / (gap + 1.) / (1. + reserve);
                proposal
                    .allocation
                    .insert("price".into(), json!((price / step).round() * step));
                return;
            }
            Self::Crop { crop, trim, price } => {
                proposal.floor.insert("crop".into(), json!(crop));
                (trim, price)
            }
        };
        proposal.floor.insert("trim".into(), json!(trim));
        proposal.allocation.insert("price".into(), json!(price));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, P};

    #[test]
    fn exchange_replay_preserves_the_next_contraction() {
        let next = Refinement::Contract {
            gap: 2,
            trim: 3,
            price: 1.25,
        };
        let movement = Refinement::Exchange {
            moves: vec![(2, 1, 3), (1, -1, 0), (4, 0, -3)],
            fallback: Box::new(next.clone()),
        };
        let restored: Refinement = serde_json::from_value(json!(movement)).unwrap();
        assert_eq!(json!(restored.sibling().unwrap()), json!(next));
    }

    #[test]
    fn compare_boundary_footprints_at_both_edges() {
        let mut b = Board::default();
        b.belt(P(1, 0), E).unwrap();
        b.belt(P(1, 8), E).unwrap();
        b.beacon(P(4, 1)).unwrap();
        assert_eq!(cheaper_edge(&b), 3);
        b.beacon(P(4, 7)).unwrap();
        b.beacon(P(7, 7)).unwrap();
        assert_eq!(cheaper_edge(&b), 1);
    }

    #[test]
    fn contraction_preserves_explicit_layout_and_equipment_choices() {
        let mut job = Job::parse(
            r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],
            "floor":{"variant":9,"gap":6,"trim":4,"rows":3},
            "equipment":{"iron-gear-wheel":{"assembling-machine-3":[2]}}}"#,
        )
        .unwrap();
        let before = job.clone();
        Refinement::Contract {
            gap: 5,
            trim: 2,
            price: 200.,
        }
        .apply(&mut job);
        assert_eq!(job.floor["variant"], before.floor["variant"]);
        assert_eq!(job.floor["rows"], before.floor["rows"]);
        assert_eq!(job.floor["gap"], 5);
        assert_eq!(job.floor["trim"], 2);
        assert_eq!(job.allocation["price"], 200.);
        assert_eq!(job.equipment, before.equipment);
        assert_eq!(job.design, before.design);
        assert_eq!(before.floor["gap"], 6);
    }

    #[test]
    fn translation_retains_the_incumbent_strip_geometry_and_reservations() {
        let cfg = Job::parse(
            r#"{"spm":600,"floor":{"gap":5,"trim":3,"seed":42,"crop":[0,1,2,0]},
                "allocation":{"price":520}}"#,
        )
        .unwrap();
        let mut movement = Refinement::Contract {
            gap: 4,
            trim: 1,
            price: 416.,
        };
        for distance in [5, 2, 1] {
            movement = movement.sibling().unwrap();
            let mut proposal = cfg.clone();
            movement.apply(&mut proposal);
            assert_eq!(proposal.floor.remove("trim").unwrap(), 3 + distance);
            let mut floor = cfg.floor.clone();
            floor.remove("trim");
            assert_eq!(proposal.floor, floor);
            assert_eq!(proposal.allocation, cfg.allocation);
        }
        assert!(movement.sibling().is_none());
    }

    #[test]
    fn a_contracted_floor_above_its_interface_limit_trims_the_edge_first() {
        let base = Job::parse(
            r#"{"spm":14400,"objective":"area","constraints":{"max_interface_width":60}}"#,
        )
        .unwrap();
        let plan = crate::plan::for_layout(&base).unwrap();
        let mut b = Board::default();
        b.belt(P(0, 0), E).unwrap();
        b.beacon(P(5, 59)).unwrap();
        let mut candidate = Candidate {
            compaction_sites: None,
            dispatch: None,
            b,
            metrics: json!({"area":11000,"interface_width":61}),
            heating: serde_json::Value::Null,
            trial: 1,
            rounds: 1,
            loads: serde_json::Value::Null,
            replay: json!({"floor":{"gap":3,"trim":2,"crop":[0,0,3,0]}}),
        };
        let parent = Refinement::Contract {
            gap: 3,
            trim: 2,
            price: 100.,
        };
        let proposal = |c: &Candidate| {
            Refinement::next(&base, &plan, c, Some((12000, &parent)), || {
                Some(Refinement::Align)
            })
        };
        assert!(matches!(
            proposal(&candidate),
            Some(Refinement::Crop {
                crop: [0, 1, 3, 0],
                ..
            })
        ));
        let crop = proposal(&candidate).unwrap();
        candidate.metrics["interface_width"] = json!(60);
        assert!(matches!(proposal(&candidate), Some(Refinement::Align)));
        let slide =
            Refinement::next(&base, &plan, &candidate, Some((11000, &crop)), || None).unwrap();
        assert!(matches!(slide, Refinement::Slide { distance: 3 }));
        assert!(matches!(
            slide.sibling(),
            Some(Refinement::Slide { distance: 1 })
        ));
    }

    #[test]
    fn alternate_faces_are_independent_of_failed_branches() {
        let source = Job::parse(
            r#"{"spm":60,"design":{"choices":[["iron-plate","reserve",0.2]],"reserve":0.08},
            "floor":{"variant":4,"gap":3,"seed":9},"allocation":{"margin":0.04}}"#,
        )
        .unwrap();
        let a = Refinement::Reflow {
            choices: vec![
                vec![json!(["iron-gear-wheel", "seed", 1])],
                vec![json!(["iron-gear-wheel", "seed", 3])],
            ],
            index: 0,
        };
        let b = a.sibling().unwrap();
        assert!(b.sibling().is_none());
        let mut first = source.clone();
        let mut second = source.clone();
        a.apply(&mut first);
        b.apply(&mut second);
        assert_eq!(first.design["choices"][1][2], 1);
        assert_eq!(second.design["choices"][1][2], 3);
        assert_eq!(first.design["choices"][0], source.design["choices"][0]);
        assert_eq!(source.design["choices"].as_array().unwrap().len(), 1);
        assert_eq!(first.floor, second.floor);
        assert_eq!(first.floor["variant"], 4);
        assert_eq!(first.allocation["margin"], 0.04);
        assert_eq!(first.allocation["reserve_margin"], 0.08);
    }

    #[test]
    fn alignment_only_considers_overlapping_rows_of_the_same_recipe() {
        let mut b = Board::default();
        for p in [P(1, 1), P(6, 1), P(7, 4)] {
            let i = b.add("assembling-machine-3", p, E, json!({})).unwrap();
            b.entities[i].recipe = "iron-gear-wheel".into();
        }
        assert!(!misaligned_rows(&b));
        let i = b
            .add("assembling-machine-3", P(12, 2), E, json!({}))
            .unwrap();
        b.entities[i].recipe = "copper-cable".into();
        assert!(!misaligned_rows(&b));
        b.entities[i].recipe = "iron-gear-wheel".into();
        assert!(misaligned_rows(&b));
    }
}
