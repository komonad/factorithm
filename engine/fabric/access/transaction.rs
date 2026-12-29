//! A rejected batch splits into independent subsets. Recheck a subset
//! against the surviving geometry before committing its replacements.
use super::*;

pub(super) fn expense(b: &Board, prices: &Rates) -> f64 {
    let mut counts = BTreeMap::new();
    for e in &b.entities {
        if e.name.ends_with("belt") {
            *counts
                .entry((&e.name, e.attrs["quality"].as_str().unwrap_or("normal")))
                .or_insert(0usize) += 1;
        }
    }
    let bill = counts
        .into_iter()
        .map(|((k, q), n)| (format!("{k}@{q}"), n))
        .collect();
    crate::report::cost(&bill, prices).0
}

// Edits reserve disjoint sockets and underground intervals. Commit them
// together so wire indices need remapping only once for the entire board.
fn revise(b: &Board, edits: &[(Segment, Edit)], set: &Contacts, prices: &Rates) -> Option<Board> {
    let next=rebuild(b,edits,set)?;
    (expense(&next, prices) <= expense(b, prices) + 1e-6).then_some(next)
}

/// The owner of a pending obstruction installs it before checking spans.
pub(super) fn replace_runs(b:&Board,edits:&[(Segment,Edit)],set:&Contacts)->Option<Board>{
    let mut next=b.clone();
    let mut removed = BTreeSet::new();
    for (run, _) in edits {
        if Segment::trace(b, set, run.start)?.freed != run.freed {
            return None;
        }
        for &p in &run.freed {
            if !removed.insert(p) {
                return None;
            }
        }
    }
    next.tunnels.retain(|u| !removed.contains(&u.a));
    next.remove_unwired(&removed);
    for (run, edit) in edits {
        install(&mut next, run, edit)?;
    }
    Some(next)
}

pub(super) fn rebuild(b: &Board, edits: &[(Segment, Edit)], set: &Contacts) -> Option<Board> {
    let mut next=replace_runs(b,edits,set)?;
    // A crossing can lose its last obstruction when a neighboring path
    // retracts. A fixed contact or new side feed makes that edit unsafe.
    let mut open = false;
    for t in &next.tunnels {
        if t.layer == 3 || next.filters_lanes(t) || t.inside().any(|p| next.occ.contains_key(&p)) {
            continue;
        }
        if set.fixed.contains(&t.a) || set.fixed.contains(&t.b) {
            return None;
        }
        for p in t.inside() {
            if set.fixed.contains(&p) {
                return None;
            }
            for d in [(t.d + 1) % 4, (t.d + 3) % 4] {
                if feeds(&next, p.step(d, -1), d) {
                    return None;
                }
            }
        }
        open = true;
    }
    if open {
        next.open_spans().ok()?;
    }
    Some(next)
}

pub(super) fn commit(
    b: &mut Board,
    edits: &[(Segment, Edit)],
    set: &Contacts,
    prices: &Rates,
) -> usize {
    if edits.is_empty() {
        return 0;
    }
    if let Some(next) = revise(b, edits, set, prices) {
        *b = next;
        edits
            .iter()
            .map(|(run, edit)| (run.length - edit.length) as usize)
            .sum()
    } else if edits.len() > 1 {
        let (a, z) = edits.split_at(edits.len() / 2);
        commit(b, a, set, prices) + commit(b, z, set, prices)
    } else {
        0
    }
}

pub(super) fn install(b: &mut Board, run: &Segment, edit: &Edit) -> Option<()> {
    for &(p, d) in &edit.ground {
        let id = b.add(run.kind, p, d, serde_json::json!({})).ok()?;
        b.entities[id].cargo.extend(run.cargo.iter().cloned());
    }
    let (name, _, _) = level(run.kind);
    for t in &edit.bores {
        for (p, k) in [(t.a, "input"), (t.b, "output")] {
            let id = b.add(name, p, t.d, serde_json::json!({"type":k})).ok()?;
            b.entities[id].cargo.extend(run.cargo.iter().cloned());
        }
        b.tunnels.push(t.clone());
    }
    Some(())
}
