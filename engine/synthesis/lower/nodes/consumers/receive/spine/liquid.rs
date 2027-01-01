//! Two opposite fluid ports can each reach the same junction. The
//! global router sees one tap on the midline per branch, with the paired
//! underground spans and their fluid exclusion already reserved.
use super::*;

pub(super) fn join(b: &mut Board, offset: i32) -> Option<(String, BTreeSet<i32>)> {
    let reach = data().pipe_reach;
    let mut connections = Vec::new();
    for (p, d, k) in &b.faces {
        let P(x, y) = *p;
        if *d != N || !(3..=reach + 1).contains(&y) {
            continue;
        }
        let other = P(x, -y);
        if !b
            .faces
            .iter()
            .any(|(q, u, v)| *q == other && *u == S && v == k)
        {
            continue;
        }
        if [other, *p]
            .iter()
            .any(|p| b.get(*p).is_none_or(|e| e.name != "pipe"))
        {
            continue;
        }
        connections.push((y, x, k.clone()));
    }
    let mut groups = BTreeMap::<(i32, String), Vec<i32>>::new();
    for (y, x, k) in connections {
        groups.entry((y, k)).or_default().push(x);
    }
    let ((y, k), xs) = groups
        .into_iter()
        .max_by_key(|((y, _), xs)| xs.len() as i32 * y)?;
    if y - 1 + offset.abs() > reach || y - offset.abs() < 3 {
        return None;
    }
    let mut taps = BTreeSet::new();
    for x in xs {
        let center = P(x, offset);
        if (-1..=1)
            .any(|i| b.get(P(x, i + offset)).is_some() || b.reserved.contains(&P(x, i + offset)))
        {
            continue;
        }
        if center.neighbors().iter().any(|p| {
            b.pipes
                .iter()
                .any(|(other, ps)| other != &k && ps.contains(p))
        }) {
            continue;
        }
        if b.openings.get(&center).is_some_and(|other| other != &k) {
            continue;
        }
        b.pipe(center, &k).ok()?;
        for d in [N, S] {
            let source = P(x, 0).step(d, y);
            let end = center.step(d, 1);
            b.connect_socket(source, end, d ^ 2).ok()?;
            b.tag(end, &k);
            b.pipes.get_mut(&k)?.push(end);
            b.terminals.get_mut(&k)?.retain(|&p| p != source);
        }
        taps.insert(x);
    }
    (taps.len() >= 2).then_some((k, taps))
}
