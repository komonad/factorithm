//! Mixed products have three distinct contracts. A sink with independent
//! disposal for every output can take the entire stream. A consumer may
//! draw a fraction or require a priority port with a path for the excess.
use crate::{
    board::{Board, BULK, E, N, P, S},
    catalog::Map,
    inserters::{hand_capacity, throughput},
    plan::{Answer, Job, EPS},
};
use serde_json::json;

pub(super) mod branches;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Arms,
    Priority,
    Filters,
    Reserve,
    Flow,
    Parallel,
}

impl Mode {
    pub fn mixed(self) -> bool {
        matches!(self, Self::Flow | Self::Parallel | Self::Filters | Self::Reserve)
    }

    pub fn select(job: &Job) -> Self {
        match job.floor.get("recovery_sort").and_then(|x| x.as_str()) {
            Some("arms") => Self::Arms,
            Some("parallel") if super::production::unstacked() => Self::Parallel,
            Some("reserve") if super::production::unstacked() => Self::Reserve,
            Some("mixed") if super::production::unstacked() => Self::Flow,
            Some("splitters") if job.floor.contains_key("recovery_columns") => Self::Filters,
            Some("splitters") => Self::Priority,
            _ if super::production::unstacked()
                && job.constraints.get("max_splitters").is_none_or(|v| v != 0) =>
            {
                Self::Flow
            }
            _ => Self::Arms,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Tap {
    Priority,
    Drain,
    Pickup,
    Group(i32),
    Split(branches::Path),
    Reclaim(i32),
}

/// A unique binding output can throttle its producer. This requires an
/// independent path for unused input whenever the product belt backs up.
pub(super) fn limiting_product<'a>(outputs:&'a crate::catalog::Rates,cycles:f64,demand:&crate::catalog::Rates)->Option<&'a String>{
    let mut limiting=None;
    if outputs.len()<2 || cycles<=EPS{return None;}
    for (item,quantity) in outputs {
        let required=demand.get(item).copied().unwrap_or_default();
        let supplied=quantity*cycles;
        if required>supplied+EPS{return None;}
        if required>EPS && (required-supplied).abs()<=EPS && limiting.replace(item).is_some(){
            return None;
        }
    }
    limiting
}

/// A hand waiting for a sparse item can miss arrivals during its round trip.
/// In the single-item limit the interval is a swing plus one interarrival.
/// The filtered belt calibration also limits service at high arrival rates.
fn capture(arrivals: f64, swing: f64, service: f64) -> f64 {
    (arrivals / (1. + arrivals * swing)).min(service)
}

/// Each filtered hand sees only the items that escape earlier hands.
/// Allow the same frontage as a selector, a priority split and its merger.
fn parallel(arrivals: f64, draw: f64, swing: f64, service: f64) -> Option<(i32, f64)> {
    let lane = super::production::lane_rate();
    if draw >= arrivals || draw > lane + EPS {
        return None;
    }
    let headroom = (draw / super::distribution::MIN_DRAW - draw).min((arrivals - draw) / 2.);
    let mut supply = arrivals;
    for hands in 1..=4 {
        supply -= capture(supply, swing, service);
        let taken = (arrivals - supply).min(lane);
        if taken + EPS >= draw + headroom {
            return Some((hands, taken));
        }
    }
    None
}

#[derive(Clone)]
struct Station {
    op: crate::plan::Process,
    hands: i32,
    output: String,
}

#[derive(Clone, Default)]
pub(super) struct Sorter(Vec<(String, Tap, std::sync::Arc<super::Role>)>,Map<Station>);

impl Sorter {
    pub fn without(&self, item:&str) -> Self {
        let mut remaining=self.clone();
        remaining.1.remove(item);
        remaining.0.retain(|(k,_,_)|k!=item);
        remaining
    }

    /// The shared pickups form a contiguous group in every row. Sorting
    /// them by the median consumer position avoids crossing two trunks
    /// whose sinks are both on the opposite side of the other trunk.
    pub fn ordered(rows: &[&Self], targets: &Map<i32>) -> Vec<Self> {
        let mut count = Map::<usize>::new();
        for row in rows {
            for (name, kind, _) in &row.0 {
                if matches!(kind, Tap::Pickup | Tap::Group(_)) {
                    *count.entry(name.clone()).or_default() += 1;
                }
            }
        }
        rows.iter().map(|&row| {
            let mut result = row.clone();
            result.0.sort_by_key(|(name, kind, _)| match kind {
                Tap::Priority => (0, 0),
                Tap::Drain => (1, 0),
                Tap::Reclaim(_) => (5, targets.get(name).copied().unwrap_or(i32::MAX)),
                Tap::Split(_) => (4,targets.get(name).copied().unwrap_or(i32::MAX)),
                _ if count[name] == rows.len() => (2, targets.get(name).copied().unwrap_or(i32::MAX)),
                _ => (3, targets.get(name).copied().unwrap_or(i32::MAX)),
            });
            result
        }).collect()
    }

    pub fn add(&mut self, mode: Mode, name: &str, arrivals: f64, draw: f64, drain: bool) {
        let swing = hand_capacity(BULK) as f64 / throughput(BULK, "direct");
        let single = throughput(BULK, "feed-filtered").min(throughput(BULK, "extract"));
        let mut capacity = capture(arrivals, swing, single);
        let tap = if mode == Mode::Priority {
            Tap::Priority
        } else if drain {
            Tap::Drain
        } else if mode == Mode::Filters {
            Tap::Priority
        } else if draw <= capacity * super::distribution::MIN_DRAW + EPS {
            Tap::Pickup
        } else if mode == Mode::Parallel {
            if let Some((hands, taken)) = parallel(arrivals, draw, swing, single) {
                capacity = taken;
                if hands == 1 { Tap::Pickup } else { Tap::Group(hands) }
            } else {
                Tap::Priority
            }
        } else {
            Tap::Priority
        };
        if matches!(tap, Tap::Drain | Tap::Priority) {
            capacity = arrivals;
        }
        let role = super::Role::Tap {
            item: name.into(),
            kind: match tap {
                Tap::Pickup => "pickup",
                Tap::Group(_) => "parallel",
                Tap::Drain => "filter",
                Tap::Priority => "priority",
                Tap::Split(_) | Tap::Reclaim(_) => unreachable!("split contacts are assigned after the residue is known"),
            },
            arrivals_s: arrivals,
            draw_s: draw,
            capture_s: capacity,
            hands: match tap { Tap::Pickup => 1, Tap::Group(n) => n, _ => 0 },
        };
        self.0
            .push((name.to_owned(), tap, std::sync::Arc::new(role)));
        self.0.sort_by_key(|(_, kind, _)| *kind);
    }

    /// A filter can merge the preceding priority spill at its second input.
    /// Put through-drains after priority taps to share that final merger.
    pub fn place(&self, b: &mut Board, mut p: P, d: u8, exits: &mut Map<P>) -> Answer<P> {
        let (out, through) = if d == N {
            ("left", "right")
        } else {
            ("right", "left")
        };
        let anchor = |p: P| p + P(0, i32::from(d == S));
        let mut spill = false;
        let merger = |b: &mut Board, p: P| -> Answer<P> {
            b.add(
                super::junction::SPLITTER,
                anchor(p),
                E,
                json!({"output_priority":through}),
            )?;
            b.belt(p.step(E, 1), E)?;
            Ok(p.step(E, 2))
        };
        for (k, kind, role) in &self.0 {
            if let Tap::Split(path) = *kind {
                if spill && path == branches::Path::Extract {
                    p = merger(b, p)?;
                }
                let (next,output,port)=branches::place(self,b,p,d,k,path,role,exits)?;
                if exits.insert(output.clone(),port).is_some(){
                    return Err(format!("同一分拣带存在重复出口 · {output}"));
                }
                p=next;
                spill=false;
                continue;
            }
            let pin = if matches!(kind, Tap::Pickup | Tap::Group(_) | Tap::Reclaim(_)) {
                if spill {
                    p = merger(b, p)?;
                    spill = false;
                }
                let count = if let Tap::Group(n) | Tap::Reclaim(n) = *kind { n } else { 1 };
                for i in 0..count {
                    b.belt(p, E)?;
                    let arm = p.step(d, 1);
                    b.add(BULK, arm, d ^ 2, json!({"use_filters":true, "filters":[
                        {"index":1,"name":k,"quality":"normal","comparator":"="}
                    ]}))?;
                    b.tag(arm, k);
                    if i + 1 < count {
                        let out = p.step(d, 2);
                        b.belt(out, E)?;
                        b.tag(out, k);
                    }
                    p = p.step(E, 1);
                }
                p.step(E, -1).step(d, 2)
            } else {
                let selector = anchor(p);
                let id = b.add(
                    super::junction::SPLITTER,
                    selector,
                    E,
                    json!({"output_priority":out,
                    "filter":{"name":k,"quality":"normal","comparator":"="}}),
                )?;
                // The outlet belt can become a tunnel or be absorbed into
                // a shared transfer. Keep the tap with its physical filter.
                b.entities[id].recovery = Some(role.clone());
                b.belt(p.step(E, 1), E)?;
                spill = *kind == Tap::Priority;
                let pin = if spill {
                    let priority = selector.step(d, 1).step(E, 1);
                    b.add(
                        super::junction::SPLITTER,
                        priority,
                        E,
                        json!({"output_priority":out}),
                    )?;
                    b.tag(priority, k);
                    p.step(E, 2).step(d, 2)
                } else {
                    b.belt(p.step(E, 1).step(d, 1), d)?;
                    p.step(E, 1).step(d, 2)
                };
                p = p.step(E, 2);
                pin
            };
            let id = b.belt(pin, d)?;
            if matches!(kind, Tap::Pickup | Tap::Group(_) | Tap::Reclaim(_)) {
                b.entities[id].recovery = Some(role.clone());
            }
            b.tag(pin, k);
            if exits.insert(k.clone(), pin).is_some() {
                return Err(format!("同一分拣带存在重复出口 · {k}"));
            }
        }
        if spill {
            p = merger(b, p)?;
        }
        Ok(p)
    }
}

/// Each bank can serve a different subset of secondary recipes. Its
/// unclaimed mixture must follow the physical taps assigned to that bank.
pub(super) struct Outlet {
    pub sorter: Option<Sorter>,
    pub residue: super::distribution::Blend,
}

impl Outlet {
    pub fn new(peak: crate::catalog::Rates, steady: crate::catalog::Rates, active: bool) -> Self {
        Self {
            sorter: active.then(Sorter::default),
            residue: super::distribution::Blend::new(&peak, &steady),
        }
    }

    pub fn divert(&mut self, mode: Mode, name: &str, draw: f64, drain: bool) {
        let peak = self.residue.peak[name];
        let full = mode.mixed() && self.sorter.is_some() && drain;
        if let Some(sorter) = &mut self.sorter {
            // A feed whose mean supply is almost completely committed
            // cannot rely on catching every sparse arrival during a swing.
            let method = if mode == Mode::Reserve {
                let mean = self.residue.available.get(name).copied().unwrap_or(peak);
                if draw + EPS >= mean * super::distribution::MIN_DRAW {
                    Mode::Filters
                } else {
                    Mode::Parallel
                }
            } else {
                mode
            };
            sorter.add(method, name, peak, draw, full);
        }
        if full {
            self.residue.peak.remove(name);
            self.residue.available.remove(name);
        } else if let Some(q) = self.residue.available.get_mut(name) {
            *q -= draw;
            if *q <= EPS {
                self.residue.available.remove(name);
            }
        }
    }
}

/// Two side loads feed opposite lanes of the outgoing mixed stream.
pub(super) fn join(b: &mut Board, a: P, z: P) -> Answer<P> {
    let center = P(a.0, (a.1 + z.1).div_euclid(2));
    for p in [a, z] {
        let d = if p.1 < center.1 { S } else { N };
        for i in 0..(p.1 - center.1).abs() {
            b.belt(p.step(d, i), d)?;
        }
    }
    b.belt(center, E)?;
    Ok(center.step(E, 1))
}

/// Independent filtered pickups can discharge on either side of the
/// through belt. The half-turn leaves the pickup tile and its filter intact.
pub(super) fn orient(cell: &crate::cell::Cell, pattern: u8) -> Option<crate::cell::Cell> {
    let mut c = cell.clone();
    let b = &mut c.board;
    let mut n = 0usize;
    let mut changed = false;
    for outlet in &mut c.outputs {
        let p = outlet.pin;
        let tip = b.get(p.p)?;
        if !matches!(
            tip.recovery.as_deref(),
            Some(super::Role::Tap { kind: "pickup", .. })
        ) {
            continue;
        }
        let skip = pattern != 0 && (n % 2) + 1 != usize::from(pattern);
        n += 1;
        if skip {
            continue;
        }
        let mut tip = tip.clone();
        let arm = p.p.step(p.d, -1);
        let turn = p.p.step(p.d, -2);
        let Some(mut hand) = b.get(arm).cloned() else {
            continue;
        };
        if hand.name != BULK
            || hand.d != (p.d ^ 2)
            || hand.attrs["use_filters"] != true
            || !b
                .get(turn)
                .is_some_and(|e| e.name.ends_with("transport-belt") && e.d % 2 != p.d % 2)
            || b.wires.iter().any(|&[a, _, z, _]| {
                [a, z]
                    .into_iter()
                    .any(|i| [arm, p.p].contains(&b.entities[i - 1].pos))
            })
        {
            continue;
        }
        let opposite = crate::board::Pin::new(turn.step(p.d, -2), p.d ^ 2);
        if [opposite.p, opposite.before(), opposite.next()]
            .into_iter()
            .any(|q| b.occ.contains_key(&q) || b.reserved.contains(&q))
            || c.inputs.iter().any(|f| f.pin.before() == opposite.next())
        {
            continue;
        }
        b.remove_unwired(&std::collections::BTreeSet::from([p.p, arm]));
        hand.pos = opposite.before();
        hand.d = p.d;
        tip.pos = opposite.p;
        tip.d = opposite.d;
        b.insert(hand).ok()?;
        b.insert(tip).ok()?;
        outlet.pin = opposite;
        changed = true;
    }
    if !changed {
        return None;
    }
    let (lo, hi) = b.bounds();
    c.origin = lo;
    c.size = hi - lo;
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Rates;

    #[test]
    fn alternate_faces_keep_the_filtered_pickup_on_the_same_stream() -> Answer<()> {
        use crate::board::Flow;
        let mut sorter = Sorter::default();
        sorter.add(Mode::Flow, "stone", 2., 0.05, false);
        sorter.add(Mode::Flow, "iron-plate", 2., 0.05, false);
        sorter.add(Mode::Flow, "steel-plate", 2., 2., true);
        let mut board = Board::default();
        let mut exits = Map::new();
        sorter.place(&mut board, P(0, 0), N, &mut exits)?;
        let (origin, hi) = board.bounds();
        let cell = crate::cell::Cell {
            outputs: ["stone", "iron-plate", "steel-plate"]
                .into_iter()
                .map(|k| Flow::new(k, if k == "steel-plate" { 2. } else { 0.05 }, exits[k], N))
                .collect(),
            board,
            origin,
            size: hi - origin,
            inputs: vec![],
            services: vec![],
            step: 0,
            count: 0,
            required: 0.,
        };
        for (mask, expected) in [(0, [S, S, N]), (1, [S, N, N]), (2, [N, S, N])] {
            let next = orient(&cell, mask).unwrap();
            assert_eq!(next.board.entities.len(), cell.board.entities.len());
            for ((source, target), d) in cell.outputs.iter().zip(&next.outputs).zip(expected) {
                assert_eq!(target.pin.d, d);
                assert_eq!(source.name, target.name);
                assert_eq!(source.rate, target.rate);
                if source.pin.d == d {
                    assert_eq!(source.pin.p, target.pin.p);
                } else {
                    assert_eq!(source.pin.p.step(N, -2), target.pin.p.step(S, -2));
                    assert!(next.board.get(source.pin.before()).is_none());
                    let hand = next.board.get(target.pin.before()).unwrap();
                    assert_eq!(hand.attrs["filters"][0]["name"], source.name);
                    assert_eq!(hand.d, N);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn critical_draw_uses_mean_supply_even_when_peak_flow_has_slack() {
        let rates = |q| Rates::from([("stone".into(), q), ("iron-plate".into(), q)]);
        let mut out = Outlet::new(rates(0.5), rates(0.3), true);
        out.divert(Mode::Reserve, "stone", 0.28, false);
        out.divert(Mode::Reserve, "iron-plate", 0.04, false);
        let sorter = out.sorter.unwrap();
        assert_eq!(sorter.0[0].1, Tap::Priority);
        assert_eq!(sorter.0[1].1, Tap::Pickup);
        assert_eq!(out.residue.peak["stone"], 0.5);
        assert!((out.residue.available["stone"] - 0.02).abs() < EPS);
    }

    #[test]
    fn guarantees_apply_to_individual_taps_on_both_sides() -> Answer<()> {
        let peak = Rates::from([
            ("iron-plate".into(), 2.),
            ("steel-plate".into(), 2.),
            ("stone".into(), 2.),
        ]);
        let mut out = Outlet::new(peak.clone(), peak, true);
        out.divert(Mode::Flow, "stone", 0.05, false);
        out.divert(Mode::Flow, "iron-plate", 1.98, false);
        out.divert(Mode::Flow, "steel-plate", 0.5, true);
        assert!(!out.residue.peak.contains_key("steel-plate"));
        assert!(!out.residue.available.contains_key("steel-plate"));
        assert!((out.residue.available["iron-plate"] - 0.02).abs() < EPS);
        assert!((out.residue.available["stone"] - 1.95).abs() < EPS);
        let sorter = out.sorter.unwrap();
        let parts = sorter
            .0
            .iter()
            .map(|(_, kind, _)| *kind)
            .collect::<Vec<_>>();
        assert_eq!(parts, [Tap::Priority, Tap::Drain, Tap::Pickup]);
        for d in [N, S] {
            let mut b = Board::default();
            let mut pins = Map::new();
            let tail = sorter.place(&mut b, P(0, 0), d, &mut pins)?;
            assert_eq!(tail, P(5, 0));
            assert_eq!(pins.len(), 3);
            assert_eq!(
                b.entities
                    .iter()
                    .filter(|e| e.name.ends_with("splitter"))
                    .count(),
                3
            );
            assert_eq!(b.entities.iter().filter(|e| e.name == BULK).count(), 1);
            b.rotate_cw();
            let report = super::super::manifest([&b], &Rates::new(), true);
            let rows = report["sorters"].as_array().unwrap();
            assert_eq!(rows.len(), 3);
            assert!(rows
                .iter()
                .all(|v| v["x"].is_number() && v["y"].is_number()));
        }
        Ok(())
    }

    #[test]
    fn a_priority_tap_without_a_drain_joins_the_overflow_before_an_arm() -> Answer<()> {
        let mut sorter = Sorter::default();
        sorter.add(Mode::Flow, "iron-plate", 2., 1.96, false);
        sorter.add(Mode::Flow, "steel-plate", 2., 0.05, false);
        let mut b = Board::default();
        let z = sorter.place(&mut b, P(0, 0), S, &mut Map::new())?;
        assert_eq!(z, P(5, 0));
        assert_eq!(b.get(P(2, 0)).unwrap().attrs["output_priority"], "left");
        assert_eq!(
            b.get(P(4, 1)).unwrap().attrs["filters"][0]["name"],
            "steel-plate"
        );
        Ok(())
    }

    #[test]
    fn merging_two_rows_uses_opposed_side_loads() -> Answer<()> {
        let mut b = Board::default();
        assert_eq!(join(&mut b, P(6, -5), P(6, 6))?, P(7, 0));
        assert_eq!(b.get(P(6, 0)).unwrap().d, E);
        assert_eq!(b.get(P(6, -1)).unwrap().d, S);
        assert_eq!(b.get(P(6, 1)).unwrap().d, N);
        Ok(())
    }
}

#[cfg(test)]
mod throttle_tests {
    use super::*;
    #[test]
    fn only_a_unique_binding_coproduct_can_close_the_recycler() {
        let pair=|a,b|crate::catalog::Rates::from([("a".into(),a),("b".into(),b)]);
        let supply=pair(1.,3.);
        let selected=|demand| limiting_product(&supply,4.,&demand).map(String::as_str);
        assert_eq!(selected(pair(2.,12.)),Some("b"));
        assert_eq!(selected(pair(4.,3.)),Some("a"));
        assert_eq!(selected(pair(4.,12.)),None);
        assert_eq!(selected(pair(4.,13.)),None);
        assert_eq!(selected(pair(3.,11.)),None);
    }
}
