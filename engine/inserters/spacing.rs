//! Ordered assignment of inserters to an exposed belt. Extending a run
//! of n hands adds 2n + 1 points and forms a pair when n is odd.
use super::LONG;
mod paired;
use crate::board::{rect, BeltTier, Board, Entity, P};
use crate::catalog::data;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug)]
struct Pad {
    at: P,
    cut: Option<(P, u8, i32)>,
}

impl Pad {
    fn stay(at: P) -> Self {
        Self { at, cut: None }
    }
    fn saving(&self) -> i32 {
        self.cut.map_or(0, |c| c.2)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    saved: i32,
    squares: i64,
    pairs: usize,
    balance: i64,
    movement: Reverse<i32>,
}

struct Step {
    score: Score,
    predecessor: usize,
    run: i64,
    pad: Pad,
}

fn assign(row: &[(usize, Vec<Pad>)]) -> Vec<Pad> {
    let center = row.first().unwrap().1[0].at + row.last().unwrap().1[0].at;
    let mut history = Vec::<Vec<Step>>::with_capacity(row.len());
    for (_, options) in row {
        let mut next = Vec::new();
        for &pad in options {
            let base = Score {
                saved: pad.saving(),
                squares: 1,
                pairs: 0,
                balance: 0,
                movement: Reverse(pad.at.distance(options[0].at)),
            };
            let Some(prev) = history.last() else {
                next.push(Step {
                    score: base,
                    predecessor: 0,
                    run: 1,
                    pad,
                });
                continue;
            };
            let mut best = BTreeMap::<i64, Step>::new();
            for (index, step) in prev.iter().enumerate() {
                if step.pad.at >= pad.at {
                    continue;
                }
                let previous = if step.pad.at.distance(pad.at) == 1 {
                    step.run
                } else {
                    0
                };
                let pair = previous % 2 == 1;
                let run = previous + 1;
                let score = Score {
                    saved: step.score.saved + base.saved,
                    squares: step.score.squares + 2 * previous + 1,
                    pairs: step.score.pairs + usize::from(pair),
                    balance: step.score.balance
                        + if pair {
                            i64::from((pad.at + step.pad.at).distance(center))
                        } else {
                            0
                        },
                    movement: Reverse(step.score.movement.0 + base.movement.0),
                };
                if best.get(&run).is_none_or(|s| s.score < score) {
                    best.insert(
                        run,
                        Step {
                            score,
                            predecessor: index,
                            run,
                            pad,
                        },
                    );
                }
            }
            next.extend(best.into_values());
        }
        history.push(next);
    }
    let mut index = history
        .last()
        .unwrap()
        .iter()
        .enumerate()
        .max_by_key(|(_, s)| s.score)
        .unwrap()
        .0;
    let mut result = Vec::new();
    for layer in history.iter().rev() {
        let step = &layer[index];
        index = step.predecessor;
        result.push(step.pad);
    }
    result.reverse();
    result
}

/// Rows supplied along their short edge have independent pivot domains
/// even before the feed belt and its power network are materialized.
pub(crate) fn adjacent(domains: &[Vec<P>]) -> Vec<P> {
    let pads = domains.iter().enumerate()
        .map(|(i, faces)| (i, faces.iter().copied().map(Pad::stay).collect()))
        .collect::<Vec<_>>();
    assign(&pads).into_iter().map(|pad| pad.at).collect()
}

fn reach(e: &Entity) -> i32 {
    if e.name == LONG {
        2
    } else {
        1
    }
}

#[derive(Clone)]
struct Limits {
    protected: BTreeSet<P>,
    contacts: BTreeMap<P, usize>,
    power: BTreeSet<P>,
    platform: bool,
    observed: BTreeSet<String>,
    streams: BTreeMap<P,usize>,
    products: BTreeMap<P,String>,
}

impl Limits {
    fn new(b: &Board, platform: bool) -> Self {
        let mut protected = BTreeSet::new();
        let mut contacts = BTreeMap::new();
        let mut power = BTreeSet::new();
        let mut observed = BTreeSet::new();
        for &[a, _, z, _] in &b.wires {
            for id in [a, z] {
                let e = &b.entities[id - 1];
                protected.extend(e.tiles());
                if e.name.ends_with("belt") {
                    observed.extend(e.cargo.iter().cloned());
                }
            }
        }
        for t in &b.tails {
            protected.extend(t.channel());
            protected.extend((-2..=0).map(|i| t.drop.step(t.forward, i)));
        }
        for t in b.tunnels.iter().filter(|t| t.layer != 3) {
            // The crossing retains a surface obstruction if a machine spans it.
            if !t
                .inside()
                .any(|q| b.get(q).is_some_and(|e| e.production_site()))
            {
                protected.extend(t.inside());
            }
        }
        for e in &b.entities {
            if let Some(point) = e.ejection() {
                *contacts.entry(point.tile).or_default() += 1;
                // A pickup occupying an automatic discharge tile also closes
                // that chute. Sliding it along the same belt would reopen it.
                if b.get(point.tile).is_some_and(|other| other.stroke().is_some()) {
                    protected.insert(point.tile);
                }
            }
            if e.name.ends_with("inserter") {
                for n in [-reach(e), reach(e)] {
                    *contacts.entry(e.pos.step(e.d, n)).or_default() += 1;
                }
            }
            let grade = e.attrs["quality"].as_str().unwrap_or("normal");
            if let Some(r) = crate::power::supply_radius(&e.name, grade) {
                let lo = r as i32;
                let hi = (2. * r) as i32 - lo;
                power.extend(rect(e.pos - P(lo, lo), e.pos + P(hi, hi)));
            }
        }
        Self {
            protected,
            contacts,
            power,
            platform,
            observed,
            streams:BTreeMap::new(),
            products:BTreeMap::new(),
        }
    }
}

fn incoming(b: &Board, p: P, d: u8) -> bool {
    b.get(p.step(d, -1)).is_some_and(|e| {
        e.d == d
            && e.attrs["type"] != "input"
            && (e.name.ends_with("belt")
                || e.name.ends_with("splitter")
                || e.name.ends_with("loader"))
    })
}

fn ends_at(b: &Board, p: P, d: u8, pickup: bool) -> bool {
    if pickup {
        b.get(p.step(d, 1)).is_none_or(|e| {
            !e.name.ends_with("belt")
                && !e.name.ends_with("splitter")
                && !e.name.ends_with("loader")
        })
    } else {
        !incoming(b, p, d)
    }
}

fn options(b: &Board, limits: &Limits, arm: &Entity) -> Vec<Pad> {
    domain(b, limits, arm, None)
}

fn same_service(a: &Entity, z: &Entity) -> bool {
    a.name == z.name && a.recipe == z.recipe
        && a.attrs["tags"]["factorithm_node"] == z.attrs["tags"]["factorithm_node"]
}

fn domain(b:&Board, limits:&Limits, arm:&Entity, face:Option<&BTreeSet<P>>)->Vec<Pad>{
    let p = arm.pos;
    let mut choices = vec![Pad::stay(p)];
    if limits.protected.contains(&p) || arm.attrs.get("control_behavior").is_some() {
        return choices;
    }
    let r = reach(arm);
    let pickup = b
        .get(p.step(arm.d, -r))
        .is_some_and(|e| e.production_site());
    let toward = if pickup { -r } else { r };
    let Some(machine) = b.get(p.step(arm.d, toward)) else {
        return choices;
    };
    let start = p.step(arm.d, -toward);
    let Some(belt) = b.get(start) else {
        return choices;
    };
    // A neighbor in the same assignment may vacate a contact. The strict
    // ordering of chosen pads still fixes the sequence of services.
    let neighbor = |q| {
        b.get(q)
            .is_some_and(|e|e.name.ends_with("inserter") && reach(e)==r
                && (e.d==arm.d || face.is_some_and(|sites|sites.contains(&q)) && e.d==arm.d^2))
    };
    let free = |q: P| {
        (!b.occ.contains_key(&q) || face.map_or_else(||neighbor(q),|sites|sites.contains(&q)))
            && !b.reserved.contains(&q)
            && !limits.protected.contains(&q)
            && !limits.contacts.contains_key(&q)
            && (limits.platform || !arm.electrical() || limits.power.contains(&q))
    };
    if !machine.production_site()
        || machine.attrs.get("control_behavior").is_some()
        || belt.attrs.get("control_behavior").is_some()
    {
        return choices;
    }
    if belt.production_site() {
        // The overlap of two work faces defines the complete set of direct contacts.
        for sign in [-1, 1] {
            for n in 1.. {
                let at = p.step((arm.d + 1) % 4, sign * n);
                if b.get(at.step(arm.d, toward))
                    .is_none_or(|e| e.pos != machine.pos)
                    || b.get(at.step(arm.d, -toward))
                        .is_none_or(|e| e.pos != belt.pos)
                {
                    break;
                }
                if free(at) {
                    choices.push(Pad::stay(at));
                }
            }
        }
        return choices;
    }
    let Some(tier) = BeltTier::by_name(&belt.name) else {
        return choices;
    };
    let d = belt.d;
    let mouth = belt.name == tier.underground;
    // Opposed pickups serve the same recipe. Opposed discharges occupy
    // different lanes. Their positions can be ordered separately on a
    // straight line with a known material stream.
    let contacts = |q: P| {
        let count = limits.contacts.get(&q).copied().unwrap_or_default();
        if count == 0 || face.is_none() || !limits.streams.contains_key(&q) {
            return count;
        }
        let opposite = [1, 2].iter().any(|&n| {
            let at = q.step(arm.d, -toward.signum() * n);
            let Some(other) = b.get(at) else { return false; };
            if other.d != arm.d ^ 2 || other.hand_reach() != Some(n)
                || other.attrs.get("control_behavior").is_some()
                || other.attrs["filters"] != arm.attrs["filters"]
                || limits.protected.contains(&at) { return false; }
            b.get(q.step(arm.d, -toward.signum() * 2 * n))
                .is_some_and(|peer| same_service(peer,machine))
        });
        count - usize::from(opposite)
    };
    // Moving a discharge off a mouth changes when competing stacks enter the lane.
    if mouth && !pickup
        || d % 2 == arm.d % 2
        || belt.cargo.is_empty() && !limits.streams.contains_key(&start)
        || belt
            .cargo
            .iter()
            .any(|k| limits.observed.contains(k) || data().spoil_ticks.contains_key(k))
        || contacts(start) != 1
    {
        return choices;
    }

    let accessible = |q| {
        !limits.protected.contains(&q)
            && b.get(q).is_some_and(|e| {
                (e.name == tier.ground || q == start && e.name == tier.underground)
                    && e.d == d
                    && e.cargo == belt.cargo
                    && (limits.streams.get(&start)==limits.streams.get(&q)
                        || !pickup && limits.products.contains_key(&start)
                            && limits.products.get(&q)==limits.products.get(&start))
                    && e.attrs.get("control_behavior").is_none()
            })
            && !incoming(b, q, (d + 1) % 4)
            && !incoming(b, q, (d + 3) % 4)
    };
    if !accessible(start) {
        return choices;
    }
    let end = !mouth && ends_at(b, start, d, pickup);
    for sign in [-1, 1] {
        // Only the surface side of a mouth is contiguous with its belt.
        if mouth && (sign > 0) != (belt.attrs["type"] == "output") {
            continue;
        }
        for n in 1.. {
            let at = p.step(d, sign * n);
            if b.get(at.step(arm.d, toward))
                .is_none_or(|e| e.pos != machine.pos)
            {
                break;
            }
            let q = at.step(arm.d, -toward);
            let count = contacts(q);
            if !accessible(q) || count > 1 || count == 1 && !neighbor(at) {
                break;
            }
            if !free(at) {
                continue;
            }
            let cut =
                (end && (sign < 0) == pickup).then_some((start, if pickup { d ^ 2 } else { d }, n));
            choices.push(Pad { at, cut });
        }
    }
    choices
}

/// Parallel banks can omit cargo annotations while the tracks are being
/// constructed. Equivalent contact sites must carry the same two lane sets.
pub(crate) fn parallel(b:&Board,unrestricted:bool,size:P,job:&crate::plan::Job)->Option<Board>{
    let mut limits=Limits::new(b,unrestricted);
    let mut classes=BTreeMap::new();
    let mut paths=crate::contacts::paths::Paths::new(b);
    let streams=paths.streams();
    for &[a,_,z,_] in &b.wires{
        for id in [a-1,z-1]{
            if BeltTier::component(&b.entities[id].name).is_some(){
                limits.observed.extend(streams[id].iter().flatten().map(|s|s.to_string()));
            }
        }
    }
    for (e,lanes) in b.entities.iter().zip(streams){
        if BeltTier::by_name(&e.name).is_none() || lanes.iter().all(Vec::is_empty)
            || lanes.iter().flatten().any(|s|limits.observed.contains(*s) || data().spoil_ticks.contains_key(*s)) {continue;}
        if let Some(&item)=lanes.iter().flatten().next(){
            if lanes.iter().flatten().all(|&s|s==item){
                limits.products.insert(e.pos,item.to_owned());
            }
        }
        let index=classes.len();
        let class=*classes.entry(lanes).or_insert(index);
        limits.streams.insert(e.pos,class);
    }
    loop {
        let mut proposal=b.clone();
        if paired::arrange(&mut proposal,&limits).is_empty(){return None;}
        if !unrestricted || job.platform(){return Some(proposal);}
        let conflicts=crate::power::displaced_sites(b,&proposal,size,job).ok()?;
        if conflicts.is_empty(){return Some(proposal);}
        let mut cover=BTreeMap::new();
        for clause in &conflicts{
            for &p in clause{*cover.entry(p).or_insert(0usize)+=1;}
        }
        let mut added=false;
        for clause in &conflicts{
            if clause.iter().any(|p|limits.protected.contains(p)){continue;}
            let p=*clause.iter().max_by_key(|p|cover[p])?;
            added |= limits.protected.insert(p);
        }
        if !added {return None;}
    }
}

/// Keep reach, machine, belt tier, insertion side and contact order invariant.
/// A private belt endpoint can move with its only consumer or producer.
pub(crate) fn space(b: &mut Board, platform: bool) {
    arrange(b, platform);
}

/// A bank has straight tracks of known content and no incoming branches.
/// Its local pins stay fixed until the last pickup on each track is known.
pub(crate) fn bank(b:&mut Board) {
    let mut limits=Limits::new(b,true);
    let mut classes=BTreeMap::new();
    for e in &b.entities {
        if !e.cargo.is_empty() && BeltTier::by_name(&e.name).is_some(){
            let index=classes.len();
            let class=*classes.entry(&e.cargo).or_insert(index);
            limits.streams.insert(e.pos,class);
        }
    }
    paired::arrange(b,&limits);
}

/// Set contacts on an isolated row before its power pads are allocated.
pub(crate) fn before_power(b: &mut Board) {
    arrange(b, true);
}

fn arrange(b: &mut Board, unrestricted: bool) {
    let mut rows = BTreeMap::<(u8, i32), Vec<usize>>::new();
    for (id, e) in b.entities.iter().enumerate() {
        if e.name.ends_with("inserter") {
            let line = if e.d % 2 == 0 { e.pos.1 } else { e.pos.0 };
            rows.entry((e.d, line)).or_default().push(id);
        }
    }
    let mut limits = Limits::new(b, unrestricted);
    let paired=paired::arrange(b,&limits);
    if !paired.is_empty(){
        limits=Limits::new(b,unrestricted);
        limits.protected.extend(paired);
    }
    let mut removed = BTreeSet::new();
    let mut moves=BTreeMap::new();
    for ids in rows.values_mut() {
        ids.sort_by_key(|&id| b.entities[id].pos);
        let row = ids
            .iter()
            .map(|&id| (id, options(b, &limits, &b.entities[id])))
            .collect::<Vec<_>>();
        if row.iter().all(|(_, pads)| pads.len() == 1) {
            continue;
        }
        let selected = assign(&row);
        for (pad, (id, _)) in selected.iter().zip(&row) {
            let old = b.entities[*id].pos;
            if pad.at != old {
                b.occ.remove(&old);
            }
        }
        for (pad, (id, _)) in selected.into_iter().zip(row) {
            let e = &mut b.entities[id];
            if e.pos == pad.at {
                continue;
            }
            moves.insert(e.pos,pad.at);
            e.pos = pad.at;
            let prior = b.occ.insert(e.pos, id);
            debug_assert!(prior.is_none());
            for n in [-reach(e), reach(e)] {
                *limits.contacts.entry(e.pos.step(e.d, n)).or_default() += 1;
            }
            if let Some((pos, d, n)) = pad.cut {
                for i in 0..n {
                    let tile = pos.step(d, i);
                    removed.insert(tile);
                    limits.protected.insert(tile);
                }
            }
        }
    }
    b.move_anchors(&moves);
    b.remove_unwired(&removed);
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BULK, E, N, POLE, S, STACK};
    use serde_json::json;

    fn line() -> Board {
        let mut b = Board::default();
        for x in [0, 3] {
            let id = b
                .add("assembling-machine-3", P(x, 0), N, json!({}))
                .unwrap();
            b.entities[id].recipe = "iron-gear-wheel".into();
            for (y, kind, item) in [(-2, BULK, "iron-plate"), (2, STACK, "iron-gear-wheel")] {
                b.add(kind, P(x, y), N, json!({})).unwrap();
                b.tag(P(x, y), item);
            }
        }
        for (y, range, item) in [(-3, -3..=3, "iron-plate"), (3, 0..=7, "iron-gear-wheel")] {
            for x in range {
                b.belt(P(x, y), E).unwrap();
                b.tag(P(x, y), item);
            }
        }
        b.add(POLE, P(6, 0), N, json!({})).unwrap();
        b
    }

    #[test]
    fn run_length_survives_tied_pair_counts() {
        let row = (0..8)
            .map(|i| {
                let mut choices = vec![Pad::stay(P(if i < 4 { i } else { i + 1 }, 2))];
                if i >= 4 {
                    choices.push(Pad::stay(P(i, 2)));
                }
                (i as usize, choices)
            })
            .collect::<Vec<_>>();
        let result = assign(&row);
        assert!(result
            .iter()
            .enumerate()
            .all(|(i, p)| p.at == P(i as i32, 2)));
    }

    #[test]
    fn moving_a_pair_onto_a_vacated_contact_keeps_both_machine_identities() {
        let mut b = Board::default();
        for x in [0, 3] {
            let i = b
                .add("assembling-machine-3", P(x, 0), N, json!({}))
                .unwrap();
            b.entities[i].recipe = "iron-gear-wheel".into();
        }
        for x in [-1, 0, 2, 3] {
            b.add(BULK, P(x, -2), N, json!({})).unwrap();
        }
        for x in -2..=5 {
            let p = P(x, -3);
            b.belt(p, E).unwrap();
            b.tag(p, "iron-plate");
        }
        let sources = [-1, 0, 2, 3].map(|x| b.occ[&P(x, -2)]);
        space(&mut b, true);
        assert_eq!(crate::regularity::from_board(&b)["arm_run_score"], 16);
        for (x, id) in sources.into_iter().enumerate() {
            let at = P(x as i32, -2);
            assert_eq!(b.occ[&at], id);
            assert_eq!(b.entities[id].pos, at);
            assert_eq!(
                b.get(at.step(S, 1)).unwrap().pos.0,
                if x < 2 { 0 } else { 3 }
            );
        }
    }

    #[test]
    fn platform_inserters_can_move_without_poles() {
        let mut b = line();
        b.remove_unwired(&BTreeSet::from([P(6, 0)]));
        let original = b.occ.clone();
        space(&mut b, false);
        assert_eq!(b.occ, original);
        space(&mut b, true);
        assert!(b.get(P(3, -3)).is_none() && b.get(P(0, 3)).is_none());
    }

    #[test]
    fn a_common_edge_pairs_both_faces_and_shortens_the_private_ends() {
        let mut b = line();
        let initial = b.entities.len();
        space(&mut b, false);
        assert_eq!(b.entities.len(), initial - 2);
        for y in [-2, 2] {
            for x in [1, 2] {
                let arm = b.get(P(x, y)).unwrap();
                assert!(arm.name.ends_with("inserter"));
                assert_eq!(arm.d, N);
                assert!(b.get(arm.pos.step(N, 1)).is_some());
                assert!(b.get(arm.pos.step(N, -1)).is_some());
            }
        }
        assert!(b.get(P(3, -3)).is_none() && b.get(P(0, 3)).is_none());
        let saved = b.occ.clone();
        space(&mut b, false);
        assert_eq!(b.occ, saved);
    }

    #[test]
    fn preserve_side_feeds_and_controlled_contacts() {
        let mut b = line();
        let id = b.occ[&P(3, -2)];
        b.entities[id].attrs["control_behavior"] = json!({});
        b.belt(P(0, 4), N).unwrap();
        b.tag(P(0, 4), "iron-gear-wheel");
        space(&mut b, false);
        assert_eq!(b.get(P(0, 2)).unwrap().name, STACK);
        assert_eq!(b.get(P(3, -2)).unwrap().name, BULK);
        assert_eq!(b.get(P(0, 3)).unwrap().d, E);
        assert_eq!(b.get(P(0, 4)).unwrap().d, N);
    }

    #[test]
    fn direct_contacts_keep_both_machine_identities() {
        let mut b = Board::default();
        for x in [1, 5] {
            for y in [1, 4] {
                let id = b
                    .add("assembling-machine-3", P(x, y), N, json!({}))
                    .unwrap();
                b.entities[id].recipe = "iron-gear-wheel".into();
            }
        }
        b.add(POLE, P(7, 7), N, json!({})).unwrap();
        let mut ends = Vec::new();
        for y in [1, 4] {
            b.add(BULK, P(3, y), E, json!({})).unwrap();
            ends.push([b.occ[&P(2, y)], b.occ[&P(4, y)]]);
        }
        space(&mut b, false);
        for (y, pair) in [2, 3].into_iter().zip(ends) {
            assert_eq!(b.get(P(3, y)).unwrap().name, BULK);
            assert_eq!([b.occ[&P(2, y)], b.occ[&P(4, y)]], pair);
        }
        assert_eq!(crate::regularity::from_board(&b)["arm_pairs"], 1);
    }

    #[test]
    fn a_machine_preserves_the_crossing_when_an_endpoint_retracts() {
        let mut b = line();
        b.underground(P(0, -5), P(0, 5), S, 1).unwrap();
        space(&mut b, false);
        assert!(b.get(P(0, 3)).is_none());
        assert_eq!(b.get(P(1, 2)).unwrap().name, STACK);
        b.check_belt_spans().unwrap();
    }

    #[test]
    fn discharges_keep_both_underground_contacts() {
        let mut b = Board::default();
        for x in [2, 7, 12] {
            let id = b.add("foundry", P(x, 2), N, json!({})).unwrap();
            b.entities[id].recipe = "tungsten-plate".into();
        }
        b.add(POLE, P(8, 9), N, json!({})).unwrap();
        b.underground(P(3, 6), P(8, 6), E, 1).unwrap();
        b.add("pipe", P(5, 6), N, json!({})).unwrap();
        for x in [2, 9, 10, 11, 12] {
            b.belt(P(x, 6), E).unwrap();
        }
        for x in [2, 3, 8, 9, 10, 11, 12] {
            b.tag(P(x, 6), "tungsten-plate");
        }
        for x in [3, 8, 12] {
            b.add(STACK, P(x, 5), N, json!({})).unwrap();
        }
        let limits = Limits::new(&b, false);
        for x in [3, 8] {
            assert_eq!(options(&b, &limits, b.get(P(x, 5)).unwrap()).len(), 1);
        }
        let original = b.occ.clone();
        space(&mut b, false);
        assert_eq!(b.occ, original);
        b.check_belt_spans().unwrap();
    }

    #[test]
    fn a_pickup_can_leave_a_mouth_only_on_its_surface_side() {
        let mut b = Board::default();
        let m = b
            .add("assembling-machine-3", P(4, 3), N, json!({}))
            .unwrap();
        b.entities[m].recipe = "iron-gear-wheel".into();
        b.add(POLE, P(8, 3), N, json!({})).unwrap();
        let arm = b.add(BULK, P(4, 5), S, json!({})).unwrap();
        b.underground(P(4, 6), P(8, 6), E, 1).unwrap();
        for x in [3, 5] {
            b.belt(P(x, 6), E).unwrap();
        }
        for x in [3, 4, 5, 8] {
            b.tag(P(x, 6), "iron-plate");
        }
        let choices = options(&b, &Limits::new(&b, false), &b.entities[arm]);
        assert_eq!(
            choices.iter().map(|p| p.at).collect::<Vec<_>>(),
            [P(4, 5), P(3, 5)]
        );
        assert!(choices.iter().all(|p| p.cut.is_none()));
        b.check_belt_spans().unwrap();
    }
}
