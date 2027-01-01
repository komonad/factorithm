//! Matched comparisons for a single tower at a time. A move preserves
//! the body envelope, grid connections, heat contacts and recipient set.
use super::*;

fn readout(b: &Board) -> Value {
    let mut m = json!({"regularity":crate::regularity::from_board(b)});
    let sites = b
        .entities
        .iter()
        .filter(|e| e.name == BEACON)
        .map(|e| e.pos)
        .collect();
    report::physical::beacon_order(&sites, &mut m);
    report::pattern::measure(b, &mut m);
    json!({
        "pattern_score":m["pattern_score"],
        "repeat_score":m["repeat_score"],
        "mirror_score":m["mirror_score"],
        "beacon_order":m["beacon_order"],
        "beacon_disorder":m["beacon_disorder"],
        "beacon_disorder_area":m["beacon_disorder_area"],
        "row_mismatch_tiles":m["row_mismatch_tiles"],
        "beacon_stagger":m["beacon_stagger"],
        "beacons_in_rows":m["regularity"]["in_run"],
        "beacon_irregularity":m["regularity"]["breaks"]
    })
}

fn comparisons(b: &mut Board) -> Vec<Value> {
    let bounds = b.body_bounds();
    let occupied = spans(b);
    let mut towers = b
        .entities
        .iter()
        .filter(|e| e.name == BEACON)
        .map(|e| e.pos)
        .collect::<BTreeSet<_>>();
    if towers.len() < 2 {
        return Vec::new();
    }
    let mut results = Vec::new();
    for beacon in choices(b, 1, false) {
        let id = beacon.id;
        let old = beacon.old;
        towers.remove(&old);
        for p in beacon.options {
            let P(x, y) = p - old;
            if x.abs() + y.abs() != 1
                || square(p, 3).any(|t| b.occ.get(&t).is_some_and(|&j| j != id))
            {
                continue;
            }
            if occupied
                .iter()
                .any(|span| span.is_disjoint(&towers) && !span.contains(&p))
            {
                continue;
            }
            apply_moves(b, &[(id, p)]);
            if b.body_bounds() == bounds {
                results.push(json!({"from":[old.0,old.1],"to":[p.0,p.1],"metrics":readout(b)}));
            }
            apply_moves(b, &[(id, old)]);
        }
        towers.insert(old);
    }
    results
}

/// Alternate anchors for the geometric inspection of an individual blueprint.
/// These comparisons do not run a production simulation.
pub fn beacon_choices(doc: &Value) -> Answer<Value> {
    let mut b = board(doc)?;
    let options = comparisons(&mut b);
    if options.is_empty() {
        return Ok(json!({"alternatives":[]}));
    }
    Ok(json!({"original":readout(&b),"alternatives":options}))
}
