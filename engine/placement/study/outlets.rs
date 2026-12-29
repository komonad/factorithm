//! Rebuild a routed floor after replacing the last two feeds and the common
//! trunk of each selected product. Coordinates are relative to the preview.
use super::{json, Answer, Job, Value, P};
use crate::board::{Board, E, LOAD, TURBO, W};
use crate::{exchange, import, report};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
struct Run {
    job: Value,
    base: Value,
    changes: Vec<Patch>,
    #[serde(default)]
    exchange_passes: usize,
    #[serde(default)]
    pipe_passes: usize,
}

#[derive(Deserialize)]
struct Patch {
    item: String,
    old_row: i32,
    meter: [i32; 2],
    clear: Vec<[i32; 2]>,
    tracks: Vec<(i32, i32, u8, i32)>,
}

fn restore(base: &Value) -> Answer<(Value, Board)> {
    let raw = exchange::decode(
        base["blueprint"]
            .as_str()
            .ok_or("missing exchange string")?,
    )?;
    let mut b = import::read_board(&raw["blueprint"], None)?;
    import::annotate(&mut b);
    for r in base["pipes"].as_array().into_iter().flatten() {
        let (x,y,name):(i32,i32,String)=serde_json::from_value(r.clone()).map_err(|e|e.to_string())?;
        if !b.get(P(x,y)).is_some_and(|e|matches!(e.name.as_str(), "pipe"|"pipe-to-ground"|crate::board::FLUID) || e.name.ends_with("-valve")) {
            return Err("fluid probe has no pipe".into());
        }
        b.pipes.entry(name).or_default().push(P(x,y));
    }
    let origin = b.bounds().0;
    let marks = base["layout"]["entities"]
        .as_array()
        .ok_or("missing preview")?;
    if marks.len() != b.entities.len() {
        return Err("entity count differs".into());
    }
    for (e, m) in b.entities.iter_mut().zip(marks) {
        let (x, y) = e.center();
        if m[5] != e.name || m[0] != x - origin.0 as f64 || m[1] != y - origin.1 as f64 {
            return Err("preview and physical entities differ".into());
        }
        e.cargo = serde_json::from_value(m[10].clone()).map_err(|e| e.to_string())?;
        e.recipe = m[6].as_str().unwrap_or_default().to_owned();
    }
    for (p, k, _) in &mut b.ports {
        let e = &b.entities[b.occ[p]];
        if let [item] = e.cargo.as_slice() {
            k.clone_from(item);
        }
    }
    Ok((raw, b))
}

/// Both legs must enter at the same two fixed pins. All claimed tiles belong
/// to the merged tree and lead to its meter, including both underground ends.
fn trace(b: &Board, tiles: &BTreeSet<P>, meter: P, item: &str) -> Answer<BTreeSet<P>> {
    let mut pins = BTreeSet::new();
    for &p in tiles {
        for d in 0..=W {
            let prev = p.step(d, -1);
            if !tiles.contains(&prev) && crate::fabric::access::feeds(b, prev, d) {
                let e = b.get(prev).unwrap();
                if e.name != TURBO || e.cargo.as_slice() != [item] {
                    return Err(format!("unexpected feed at {prev:?}"));
                }
                pins.insert(prev);
            }
        }
    }
    if pins.len() != 2 {
        return Err("outlet needs two source belts".into());
    }
    let mut reached = BTreeSet::new();
    for &pin in &pins {
        let mut p = pin;
        let mut path = BTreeSet::new();
        while p != meter {
            let e = b.get(p).ok_or("missing path entity")?;
            let t = if e.attrs["type"] == "input" {
                b.tunnels.iter().find(|t| t.a == p)
            } else {
                None
            };
            let q = t.map_or_else(|| p.step(e.d, 1), |t| t.b);
            let next = b.get(q).ok_or("disconnected outlet")?;
            if !tiles.contains(&q)
                || !path.insert(q)
                || next.d == e.d ^ 2
                || (next.name != TURBO
                    && (next.d != e.d || (next.attrs["type"] == "output") != t.is_some()))
            {
                return Err(format!("invalid outlet path at {q:?}"));
            }
            reached.insert(q);
            p = q;
        }
    }
    if reached != *tiles {
        return Err("unused outlet segment".into());
    }
    Ok(pins)
}

fn apply(b: &mut Board, changes: &[Patch]) -> Answer<()> {
    let (lo, hi) = b.bounds();
    let pos = |[x, y]: [i32; 2]| lo + P(x, y);
    let mut clear = BTreeSet::new();
    let mut sources = vec![];
    for c in changes {
        let old = b
            .ports
            .iter()
            .find(|(p, k, out)| {
                *out && k == &c.item
                    && p.1 == lo.1 + c.old_row
                    && b.get(*p).is_some_and(|e| e.name == LOAD && e.d == E)
            })
            .ok_or("missing product port")?
            .0;
        if !clear.insert(old) || !c.clear.iter().any(|&v| pos(v) == old.step(E, -1)) {
            return Err("missing or repeated outlet".into());
        }
        for &v in &c.clear {
            let p = pos(v);
            if !clear.insert(p)
                || !b.get(p).is_some_and(|e| {
                    matches!(e.name.as_str(), TURBO | "turbo-underground-belt")
                        && e.cargo.as_slice() == [c.item.as_str()]
                        && e.attrs.get("control_behavior").is_none()
                })
            {
                return Err(format!("protected belt at {p:?}"));
            }
        }
        let old_tree = c.clear.iter().map(|&p| pos(p)).collect();
        sources.push(trace(b, &old_tree, old.step(E, -1), &c.item)?);
    }
    for e in &b.entities {
        if let Some(s) = e.stroke() {
            if [s.pickup.tile, s.drop.tile].into_iter().any(|p| clear.contains(&p))
            {
                return Err("inserter contact".into());
            }
        }
    }
    for &[a, _, z, _] in &b.wires {
        if [a, z]
            .into_iter()
            .any(|i| clear.contains(&b.entities[i - 1].pos))
        {
            return Err("wired endpoint".into());
        }
    }
    if b.tunnels
        .iter()
        .any(|t| clear.contains(&t.a) != clear.contains(&t.b))
    {
        return Err("partial tunnel".into());
    }
    b.tunnels.retain(|t| !clear.contains(&t.a));
    b.ports.retain(|(p, _, _)| !clear.contains(p));
    b.remove_unwired(&clear);
    for c in changes {
        let meter = pos(c.meter);
        let inside = |p: P| p.0 > lo.0 && p.0 <= meter.0 && p.1 >= lo.1 && p.1 < hi.1;
        if !inside(meter) || meter.0 >= hi.0 - 1 {
            return Err("invalid meter".into());
        }
        for &(x, y, d, r) in &c.tracks {
            let p = pos([x, y]);
            if d > W || !(0..=11).contains(&r) || !inside(p) || !inside(p.step(d, r)) {
                return Err("invalid path".into());
            }
            if r == 0 {
                b.belt(p, d)?;
            } else {
                let z = p.step(d, r);
                b.underground(p, z, d, 1)?;
                b.tag(z, &c.item);
            }
            b.tag(p, &c.item);
        }
        if !b.get(meter).is_some_and(|e| {
            e.d == E && e.attrs["type"] != "input" && e.cargo.as_slice() == [c.item.as_str()]
        }) {
            return Err("missing meter belt".into());
        }
        b.port(meter.step(E, 1), &c.item, true)?;
    }
    for (c, expected) in changes.iter().zip(sources) {
        let mut tree = BTreeSet::new();
        for &(x, y, d, r) in &c.tracks {
            let p = pos([x, y]);
            tree.extend([p, p.step(d, r)]);
        }
        if trace(b, &tree, pos(c.meter), &c.item)? != expected {
            return Err("outlet source changed".into());
        }
    }
    b.open_spans()?;
    b.check_belt_spans()?;
    if let Some(p) = crate::fabric::access::curved_meter(b) {
        return Err(format!("curved output meter {p:?}"));
    }
    Ok(())
}

pub fn outlets(input: &str) -> Answer<String> {
    let Run {
        job,
        mut base,
        changes,
        exchange_passes,
        pipe_passes,
    } = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let job = Job::parse(&job.to_string())?;
    let (mut doc, mut b) = restore(&base)?;
    if !changes.is_empty() {apply(&mut b, &changes)?;}
    let mut improved=false;
    if exchange_passes>0 {
        if let Some(belts)=job.inserters.scope(||crate::fabric::access::exchange(&b,exchange_passes.min(24))) {
            b=belts;
            improved=true;
        }
    }
    if pipe_passes>0 {
        if let Some(pipes)=crate::pipeline::shorten(&b,pipe_passes.min(12)) {
            b=pipes;
            improved=true;
        }
    }
    if !improved && changes.is_empty() && (pipe_passes>0||exchange_passes>0) {
        return Err("no shorter joint route".into());
    }
    let bp = &mut doc["blueprint"];
    bp["entities"] = Value::Array(
        b.entities
            .iter()
            .enumerate()
            .map(|(i, e)| e.serialized(i))
            .collect(),
    );
    bp["wires"] = json!(&b.wires);
    base["blueprint"] = json!(exchange::encode(&doc));
    base["layout"] = report::preview(&b);
    base["ports"] = json!(report::ports(&b));
    base["pipes"] = json!(report::fluid_probes(&b));
    base["generator_version"] = json!(crate::GENERATOR_VERSION);
    if let Some(obj)=base.as_object_mut(){
        obj.remove("measurement");
        obj.remove("construction_blueprint");
    }
    let mut metrics = report::body(&b, &job.build_prices, false);
    metrics["input_index"] = base["metrics"]["input_index"].clone();
    base["metrics"] = metrics;
    base["verified"] = json!(false);
    base["search"] = json!({"outlet_replacements":changes.len()});
    if exchange_passes>0 {base["search"]["exchange_passes"]=json!(exchange_passes.min(24));}
    if pipe_passes>0 {base["search"]["pipe_passes"]=json!(pipe_passes.min(12));}
    Ok(base.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{N, S};

    fn outlet() -> (Board, Patch) {
        let mut b = Board::default();
        b.belt(P(0, 1), E).unwrap();
        for (p, d) in [(P(2, 2), S), (P(2, 4), N), (P(2, 3), E), (P(3, 3), E)] {
            b.belt(p, d).unwrap();
            b.tag(p, "iron-plate");
        }
        b.port(P(4, 3), "iron-plate", true).unwrap();
        let c = Patch {
            item: "iron-plate".into(),
            old_row: 2,
            meter: [2, 2],
            clear: vec![[2, 2], [3, 2]],
            tracks: vec![(2, 2, E, 0)],
        };
        (b, c)
    }

    #[test]
    fn an_opposed_join_is_a_straight_meter() {
        let (mut b, c) = outlet();
        apply(&mut b, &[c]).unwrap();
        assert_eq!(b.ports, [(P(3, 3), "iron-plate".into(), true)]);
        assert!(b.get(P(4, 3)).is_none());
        assert_eq!(b.get(P(3, 3)).unwrap().name, LOAD);
    }

    #[test]
    fn disallows_dangling_or_reversed_branches() {
        let (mut b, mut c) = outlet();
        c.tracks.push((1, 4, N, 0));
        assert!(apply(&mut b, &[c]).is_err());
        let (mut b, mut c) = outlet();
        c.tracks[0].2 = N;
        assert!(apply(&mut b, &[c]).is_err());
    }

    #[test]
    fn protects_circuit_contacts() {
        let (mut b, c) = outlet();
        b.wires.push([1, 1, 4, 1]);
        assert!(apply(&mut b, &[c]).is_err());
        assert_eq!(b.wires, [[1, 1, 4, 1]]);
        assert_eq!(b.entities.len(), 6);
    }
}
