//! Solve contested arrivals as one set. A lane-preserving elbow accepts
//! the same items as a straight continuation. An opposing side-feed can
//! use the other lane only if that supply is known to be single-lane.
use super::*;
pub(super) mod junctions;

#[derive(Clone)]
struct Assignment {
    taken: BTreeSet<P>,
    choices: Vec<(usize, Pin)>,
    distance: i64,
}

fn incidence(survey: &Survey<'_>, m: &crate::router::Merge, allow_swap: bool) -> Vec<[Pin; 2]> {
    let items = m.inputs.map(|i| &survey.links[i]);
    let d = m.heading as u8;
    let mut result = Vec::new();
    let base = items.map(|l| l.to);
    for reverse in [false, true] {
        if reverse && !(allow_swap && m.swappable) {
            continue;
        }
        let ends = if reverse { [base[1], base[0]] } else { base };
        result.push(ends);
        for i in 0..2 {
            if let Some(Supply::Single(side)) = survey.producer(items[i]) {
                if Lane::deposited(d, ends[i].d) == Some(side) {
                    let mut inline = ends;
                    inline[i] = Pin::new(ends[i].p, d);
                    result.push(inline);
                }
            }
        }
    }
    result
}

pub(super) fn alternatives(draft: &Draft, allow_swap: bool, limit: usize) -> Vec<Draft> {
    let Some(survey) = Survey::new(draft) else {
        return vec![];
    };
    let mut merges = shareable(&draft.b, draft.size, &draft.links, 0);
    if merges.is_empty() {
        return vec![];
    }
    let incident = merges
        .iter()
        .flat_map(|m| m.inputs)
        .collect::<BTreeSet<_>>();
    let mut fixed = BTreeSet::new();
    for (i, l) in draft.links.iter().enumerate() {
        if l.from.next() != l.to.p && !incident.contains(&i) && l.to.arrivals == 0 {
            fixed.insert(l.to.before());
        }
    }
    let ports = draft
        .links
        .iter()
        .enumerate()
        .map(|(i, l)| (l.from.next(), i))
        .collect::<BTreeMap<_, _>>();
    let mut legal = merges
        .drain(..)
        .map(|m| {
            let mut poses = incidence(&survey, &m, allow_swap);
            poses.retain(|ends| {
                m.inputs.iter().zip(ends).all(|(&i, q)| {
                    let from = draft.links[i].from;
                    if from.next() == q.p {
                        return from.d == q.d;
                    }
                    let entry = q.before();
                    let free = survey.free(entry)
                        || draft
                            .b
                            .get(entry)
                            .is_some_and(|e| e.name.ends_with("inserter"));
                    free && !fixed.contains(&entry) && ports.get(&entry).is_none_or(|&k| k == i)
                })
            });
            (m, poses)
        })
        .collect::<Vec<_>>();
    legal.sort_by_key(|(_, p)| p.len());
    let mut beam = vec![Assignment {
        taken: BTreeSet::new(),
        choices: Vec::new(),
        distance: 0,
    }];
    for (m, poses) in legal {
        let mut next = Vec::new();
        for state in &beam {
            for ends in &poses {
                if ends.iter().any(|e| state.taken.contains(&e.before())) {
                    continue;
                }
                let mut step = state.clone();
                for (&i, &end) in m.inputs.iter().zip(ends) {
                    let l = &draft.links[i];
                    if l.to != end {
                        step.choices.push((i, end));
                    }
                    step.taken.insert(end.before());
                    step.distance += i64::from(crate::solver::floor::wire(l.from, end));
                }
                next.push(step);
            }
        }
        if next.is_empty() {
            continue;
        }
        next.sort_by_key(|s| s.distance);
        next.truncate(limit + 1);
        beam = next;
    }
    beam.into_iter()
        .filter(|r| !r.choices.is_empty())
        .take(limit)
        .map(|r| {
            let mut out = draft.clone();
            for (i, end) in r.choices {
                out.links[i].to = end;
            }
            out
        })
        .collect()
}
