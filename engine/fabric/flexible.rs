//! Settings and legal inserter positions for routes sharing tile resources.
use super::*;
use crate::plan::Job;

pub(super) struct Rules {
    pub share: bool,
    pub compact: bool,
    pub rounds: usize,
    pub turns: bool,
    pub express: f64,
    pub options: [usize; 10],
}

impl Rules {
    pub fn new(job: Option<&Job>, probe: bool) -> Self {
        let value = |k: &str| job.and_then(|j| j.allocation.get(k));
        let num = |k: &str, x: usize| {
            value(k)
                .and_then(|v| v.as_u64())
                .map_or(x, |v| v.min(100_000) as usize)
        };
        let flag = |k: &str, x: bool| usize::from(value(k).and_then(|v| v.as_bool()).unwrap_or(x));
        let rounds = job
            .and_then(|j| j.floor.get("rounds"))
            .and_then(|v| v.as_u64())
            .unwrap_or(150)
            .clamp(1, 100_000) as usize;
        Self {
            share: !probe
                && job.is_some_and(|j| {
                    !j.beacons
                        && !j.platform()
                        && !j.recycle_overflow
                        && matches!(
                            j.floor.get("packing").and_then(|v| v.as_str()),
                            Some("front" | "dense_front")
                        )
                }),
            compact: job
                .and_then(|j| j.design.get("compact"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            rounds: if probe { 7 } else { rounds },
            turns: flag("turns", true) != 0,
            express: value("express").and_then(|v| v.as_f64()).unwrap_or(72.),
            options: [
                if probe { 0 } else { num("polish", 105) },
                flag("lock", true),
                flag("branch", false),
                if probe { 1 } else { flag("legalize", true) },
                if probe { 0 } else { num("pipe_passes", 6) },
                if probe { 0 } else { num("bend_price", 50) },
                usize::from(probe),
                usize::from(!probe && num("previews", 1) != 0),
                num("early_bend", 9),
                if probe { 0 } else { num("archive", 24) },
            ],
        }
    }
}

/// A movable arm keeps its machine, direction, belt tier and material contact.
pub(crate) fn hand_pools(b: &Board) -> Vec<(Vec<P>, Vec<P>)> {
    let mut taken = BTreeSet::new();
    let mut result = Vec::new();
    for (used, slots) in &b.hands {
        let Some(&p) = used.first() else { continue };
        let Some(first) = b.get(p).filter(|e| e.name.ends_with("inserter")) else {
            continue;
        };
        let d = first.d;
        let sign = if b.get(p.step(d, 1)).is_some_and(|e| !e.recipe.is_empty()) {
            1
        } else {
            -1
        };
        let Some(&machine) = b.occ.get(&p.step(d, sign)) else {
            continue;
        };
        if b.entities[machine].recipe.is_empty() {
            continue;
        }
        let belt = |q: P| {
            b.get(q.step(d, -sign))
                .filter(|e| e.name.ends_with("belt"))
                .and_then(|e| e.name.split('-').next())
        };
        let Some(tier) = belt(p) else { continue };
        let contacts = slots
            .iter()
            .copied()
            .filter(|&q| {
                !b.reserved.contains(&q)
                    && !taken.contains(&q)
                    && (b.get(q).is_none() || used.contains(&q))
                    && b.occ.get(&q.step(d, sign)) == Some(&machine)
                    && belt(q) == Some(tier)
            })
            .collect::<Vec<_>>();
        if contacts.len() <= used.len()
            || !used.iter().all(|p| {
                contacts.contains(p)
                    && b.get(*p)
                        .is_some_and(|e| e.d == d && e.name.ends_with("inserter"))
            })
        {
            continue;
        }
        taken.extend(contacts.iter().copied());
        result.push((used.clone(), contacts));
    }
    result
}

pub(super) fn relocate(
    b: &mut Board,
    pools: &[(Vec<P>, Vec<P>)],
    mut mobile: BTreeMap<P, usize>,
) -> Answer<()> {
    for (old, slots) in pools {
        for &p in old {
            let pos = if b.get(p).is_none() {
                p
            } else {
                slots
                    .iter()
                    .copied()
                    .find(|q| !old.contains(q) && b.get(*q).is_none())
                    .ok_or_else(|| format!("机械臂 {p:?} 没有可用接触点"))?
            };
            let id = mobile.remove(&p).ok_or("机械臂接触点重复")?;
            b.entities[id].pos = pos;
            b.occ.insert(pos, id);
        }
    }
    Ok(())
}
