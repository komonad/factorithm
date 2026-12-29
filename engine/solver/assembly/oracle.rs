//! Finite reference model for straight service faces. Enumerate world
//! coordinates and test the pickup and drop against the machine tiles.
//! The emitter instead factors the same domain by reach and rail depth.
use super::*;
use crate::board::P;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
struct Rail {
    items: Vec<(bool, String)>,
    track: i32,
    base: i32,
    kind: String,
    arms: usize,
}

type Witness = Vec<Rail>;
type Witnesses = BTreeSet<Witness>;

fn signature(line: &[faces::Track], height: i32) -> Witness {
    let mut parts = Vec::new();
    for entry in line {
        let c = entry.contact;
        let y = |depth: i32| {
            if c.side == N {
                -depth
            } else {
                height - 1 + depth
            }
        };
        let mut items = entry
            .cargo
            .iter()
            .map(|x| (x.feed, x.item.clone()))
            .collect::<Vec<_>>();
        items.sort();
        parts.push(Rail {
            items,
            track: y(c.track),
            base: y(c.base),
            kind: c.hand.name.into(),
            arms: c.count,
        });
    }
    parts.sort();
    parts
}

fn legal(width: i32, set: &[Rail], candidate: &Rail) -> bool {
    let mut hands = candidate.arms;
    for r in set {
        if [r.base, r.track].contains(&candidate.track) || candidate.base == r.track {
            return false;
        }
        if r.base == candidate.base {
            hands += r.arms;
        }
    }
    hands <= width as usize
}

fn reference(op: &Process, machines: usize, size: P) -> Witnesses {
    let P(width,height)=size;
    let db = data();
    let mut obligations = Vec::new();
    for (kind, ports) in [(true, &op.inputs), (false, &op.outputs)] {
        for (item, &qty) in ports {
            if !db.is_fluid(item) {
                obligations.push((kind, item, qty * op.runs_s));
            }
        }
    }
    let n = obligations.len();
    if n == 0 {
        return Witnesses::default();
    }
    let mut options = vec![vec![]; n];
    for (name, spec) in &db.inserters {
        if !inserters::allowed(name) {
            continue;
        }
        let raw = spec.stroke(P(0, 0), N);
        let range = raw.pickup.tile.1.abs().max(raw.drop.tile.1.abs());
        for base in -range..height + range {
            if (0..height).contains(&base) {
                continue;
            }
            for d in [N, S] {
                let s = spec.stroke(P(0, base), d);
                let (a, z) = (s.pickup.tile, s.drop.tile);
                let inside = |p: P| p.inside(size);
                if inside(a) == inside(z) {
                    continue;
                }
                let feed = inside(z);
                let track = if feed { a.1 } else { z.1 };
                for mask in 1usize..(1usize << n) {
                    let m = mask.count_ones();
                    if m > 2 || m > 1 && !feed {
                        continue;
                    }
                    let mut items = Vec::new();
                    let mut time = 0.;
                    for (i, &(needs, k, q)) in obligations.iter().enumerate() {
                        if mask & (1 << i) == 0 {
                            continue;
                        }
                        let lanes = if feed && m == 1 { 2. } else { 1. };
                        let batch=inserters::hand_capacity(name).min(db.stack(k));
                        let speed = inserters::belt_service(name, k, feed, batch);
                        let mut limit=db.belt_rate(k)*lanes*0.5;
                        if !feed && db.game!="base" {
                            let layers=if name==crate::board::STACK {batch.min(inserters::stack_height())}else{1};
                            let side=inserters::belt(k);
                            limit=limit.min(db.belts[side.tier].speed*240.*layers as f64);
                        }
                        if needs != feed || q > limit + EPS || speed <= EPS {
                            break;
                        }
                        items.push((feed, k.to_owned()));
                        time += q / speed;
                    }
                    if items.len() != m as usize {
                        continue;
                    }
                    let Some(arms) =
                        (1..=width as usize).find(|&a| time / machines as f64 <= a as f64 + EPS)
                    else {
                        continue;
                    };
                    items.sort();
                    let r = Rail {
                        items,
                        track,
                        base,
                        kind: name.clone(),
                        arms,
                    };
                    options[mask.trailing_zeros() as usize].push((mask, r));
                }
            }
        }
    }
    fn walk(
        left: usize,
        choices: &[Vec<(usize, Rail)>],
        width: i32,
        chosen: &mut Witness,
        out: &mut Witnesses,
    ) {
        if left == 0 {
            let mut solution = chosen.clone();
            solution.sort();
            out.insert(solution);
            return;
        }
        for (bits, v) in &choices[left.trailing_zeros() as usize] {
            if bits & left != *bits || !legal(width, chosen, v) {
                continue;
            }
            chosen.push(v.clone());
            walk(left ^ bits, choices, width, chosen, out);
            chosen.pop();
        }
    }
    let mut out = Witnesses::default();
    walk((1 << n) - 1, &options, width, &mut Vec::new(), &mut out);
    out
}

fn difference<T:Ord+serde::Serialize>(generated: &BTreeSet<T>, expected: &BTreeSet<T>) -> Value {
    json!({"reference":expected.len(),"generated":generated.len(),
        "missing":expected.difference(generated).count(),"extra":generated.difference(expected).count(),
        "first_missing":expected.difference(generated).next(),
        "first_extra":generated.difference(expected).next()})
}

fn row(op: &Process, hands: &[Hand], n: usize) -> Value {
    let mut entry = json!({"recipe":op.recipe,"machine":op.machine,"count_at_zero_beacons":n,
        "runs_s":op.runs_s,"inputs":op.inputs,"outputs":op.outputs});
    let machine = &data().machines[&op.machine];
    let size = machine.size_at(N);
    if machine.vector_to_place_result.is_some() {
        entry["outside_face_model"] = json!("automatic_drop");
    } else {
        let mut line = faces::Domain::new(op, hands, n);
        let mut forms = Witnesses::default();
        let mut shared = Witnesses::default();
        let stats = line.enumerate(|ports| {
            let witness=signature(ports,size.1);
            if op.outputs.len()==1 && [N,S].into_iter().any(|d|faces::exposed(ports,d)){
                shared.insert(witness.clone());
            }
            forms.insert(witness);
        });
        entry["straight_faces"] = json!(stats);
        // The exact reference enumerates every subset of the solid ports.
        if line.work.len() <= 6 {
            let expected=reference(op,n,size);
            entry["crosscheck"] = difference(&forms,&expected);
            if op.outputs.len()==1 {
                // The other bank lies beyond the outermost rail. Determine
                // which rail is external using signed world coordinates.
                let eligible=expected.into_iter().filter(|rails| {
                    rails.iter().filter(|rail|!rail.items[0].0).any(|out| {
                        rails.iter().all(|r|r.track>=out.track && r.base>out.track) && out.track<0
                        || rails.iter().all(|r|r.track<=out.track && r.base<out.track) && out.track>=size.1
                    })
                }).collect();
                entry["shared_crosscheck"]=difference(&shared,&eligible);
            }
        } else {
            entry["reference_limit"] = json!(6);
        }
    }
    entry
}

/// Compare a sweep from each source tile with the inverse relations used
/// to place a consumer. Equal strokes share one geometric witness, even
/// when several inserter technologies provide that service.
fn transfers(a:&Process,b:&Process,item:&str,placements:&BTreeMap<(u8,u8,P),exchange::Exchange>)->Value {
    let db=data();
    let source=&db.machines[&a.machine];
    let target=&db.machines[&b.machine];
    let mut expected=BTreeSet::new();
    let mut actual=BTreeSet::new();
    let mut chute_ref=BTreeSet::new();
    let mut chute_actual=BTreeSet::new();
    let xy=|P(x,y)|[x,y];
    for (&(s,t,p),entry) in placements {
        for &(q,d,h) in &entry.options {
            expected.insert((s,t,xy(p),xy(q),d,h.reach));
        }
        for (mirror,&on) in entry.mirrors.iter().enumerate(){
            if on {chute_ref.insert((s,t,xy(p),mirror!=0));}
        }
    }
    let orientations=|m:&crate::catalog::Machine| if m.vector_to_place_result.is_some() || m.size_at(N)!=m.size_at(1) {4}else{1};
    let compatible=a.outputs.keys().all(|k|b.inputs.contains_key(k));
    for t in 0..orientations(target){
        let size=target.size_at(t);
        if compatible {
            for drop in crate::contacts::joins::ejections(source,size) {
                chute_actual.insert((drop.direction,t,xy(P::default()-drop.center),drop.mirror));
            }
        }
        for s in 0..orientations(source){
            for link in crate::contacts::joins::hand_links(source.size_at(s),size,item,1e-4,1.) {
                let offset=P::default()-link.source.center;
                let reach=db.inserters[link.arm.unwrap()].reach().unwrap();
                for p in link.pivots {
                    actual.insert((s,t,xy(offset),xy(p+offset),link.direction,reach));
                }
            }
        }
    }
    json!({"pivots":difference(&actual,&expected),"automatic":difference(&chute_actual,&chute_ref)})
}

pub(super) fn inspect(plan: &Plan) -> Value {
    let hands = hands();
    let mut cut_positions = 0;
    let mut processes = Vec::new();
    let mut edges = Vec::new();
    for (i, op) in plan.processes.iter().enumerate() {
        let n = count(op, 0);
        cut_positions += n - 1;
        processes.push(row(op, &hands, n));
        for (j, consumer) in plan.processes.iter().enumerate() {
            if i == j {
                continue;
            }
            for (item, &q) in &consumer.inputs {
                if data().is_fluid(item) || !op.outputs.contains_key(item) {
                    continue;
                }
                let placements = exchange::domain(op, consumer, &hands);
                let need = q * consumer.runs_s / count(consumer, 0) as f64;
                let long_only = placements
                    .values()
                    .filter(|a| {
                        !a.automatic
                            && !a.options.is_empty()
                            && a.options.iter().all(|(_, _,h)| h.reach > 1)
                    })
                    .count();
                edges.push(json!({"from":op.recipe,"to":consumer.recipe,"item":item,
                    "crosscheck":transfers(op,consumer,item,&placements),
                    "rate_per_consumer":need,"relative_placements":placements.len(),
                    "chute":placements.values().filter(|a|a.automatic).count(),
                    "hands":placements.values().filter(|a|!a.options.is_empty()).count(),
                    "long_only":long_only,"enough_for_one":placements.values().filter(|s|s.capacity()+EPS>=need).count()}));
            }
        }
    }
    let mut result = json!({"processes":processes,"exchanges":edges,"cut_positions":cut_positions});
    if cut_positions <= 16384 {
        result["ordered_partitions_at_zero_beacons"] =
            json!((num_bigint::BigUint::from(1u8) << cut_positions).to_string());
    }
    let space=Catalog::new(plan);
    result["common_output"] = json!(space);
    result["common_output"]["disjoint_sets"]=json!(space.groups());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn face_domains_match_tile_enumeration() -> Answer<()> {
        for job in [
            include_str!("../../../examples/early-trio.json"),
            include_str!("../../../examples/green-circuits.json"),
            include_str!("../../../examples/fulgora-arrival.json"),
        ] {
            let stats: Value = serde_json::from_str(&super::super::space(job)?).unwrap();
            let mut audited = 0;
            for row in stats["processes"].as_array().unwrap() {
                if row["crosscheck"].is_object() {
                    let s = &row["crosscheck"];
                    assert_eq!(s["missing"], 0, "{row}");
                    assert_eq!(s["extra"], 0, "{row}");
                    if let Some(row)=row.get("shared_crosscheck") {
                        assert_eq!(row["missing"],0,"{row}");
                        assert_eq!(row["extra"],0,"{row}");
                    }
                    audited += 1;
                }
            }
            assert!(audited > 0);
            for pair in stats["exchanges"].as_array().unwrap(){
                for kind in ["pivots","automatic"]{
                    let diff=&pair["crosscheck"][kind];
                    assert_eq!(diff["missing"],0,"{pair}");
                    assert_eq!(diff["extra"],0,"{pair}");
                }
            }
        }
        Ok(())
    }
}
