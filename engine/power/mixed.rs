//! Replace groups of service poles on a connected grid. Each proposed
//! station pays for its full footprint and must serve every displaced load.
use super::*;
use std::collections::VecDeque;

const MEDIUM: &str = "medium-electric-pole";

#[derive(Clone)]
pub(super) struct Site {
    pub(super) pos: P,
    pub(super) center: P,
    pub(super) radius: f64,
    pub(super) station: bool,
    pub(super) loads: Vec<usize>,
}

impl Site {
    fn new(pos: P, grid: &Grid, loads: &[&Entity]) -> Self {
        let size = grid.spec.size;
        let half = size % 2;
        let mut ids = vec![];
        for (id, e) in loads.iter().enumerate() {
            let (lo, hi) = grid.window(e);
            if (pos - lo).inside(hi - lo) {
                ids.push(id);
            }
        }
        Self {
            pos,
            center: P(2 * pos.0 + half, 2 * pos.1 + half),
            radius: grid.spec.reach,
            station: size == 2,
            loads: ids,
        }
    }
    fn reaches(&self, other: &Self) -> bool {
        self.center.square(other.center) as f64 <= (2. * self.radius.min(other.radius)).powi(2)
    }
}

fn connected(adj: &[Vec<usize>], keep: &[bool]) -> bool {
    let Some(root) = keep.iter().position(|v| *v) else {
        return false;
    };
    let mut seen = vec![false; keep.len()];
    let mut work = VecDeque::from([root]);
    seen[root] = true;
    while let Some(i) = work.pop_front() {
        for &j in &adj[i] {
            if keep[j] && !seen[j] {
                seen[j] = true;
                work.push_back(j);
            }
        }
    }
    seen == keep
}

fn replacement(
    old: &[Site],
    station: &Site,
    active: &[usize],
    links: &[Vec<usize>],
) -> Option<Vec<Site>> {
    let mut counts = active.to_vec();
    for &i in &station.loads {
        counts[i] += 1;
    }
    let mut keep = vec![true; old.len() + 1];
    let mut options = vec![];
    let mut nearby = vec![];
    for (id, p) in old.iter().enumerate() {
        let delta = p.center - station.center;
        let overlap = delta.0.abs() < if p.station { 4 } else { 3 }
            && delta.1.abs() < if p.station { 4 } else { 3 };
        if station.reaches(p) {
            nearby.push(id);
        }
        if p.station {
            if overlap {
                return None;
            }
            continue;
        }
        if overlap {
            keep[id] = false;
            for &l in &p.loads {
                counts[l] -= 1;
                if counts[l] == 0 {
                    return None;
                }
            }
        } else if station.reaches(p) && p.loads.iter().all(|&l| counts[l] > 1) {
            options.push((station.center.square(p.center), id));
        }
    }
    let mut removed = keep.iter().filter(|v| !**v).count();
    if removed + options.len() < 4 || nearby.is_empty() {
        return None;
    }
    let mut adj = links.to_vec();
    for &i in &nearby {
        adj[i].push(old.len());
    }
    adj.push(nearby);
    if !connected(&adj, &keep) {
        return None;
    }
    options.sort_unstable();
    for (_, i) in options {
        let node = &old[i];
        if node.loads.iter().any(|&l| counts[l] == 1) {
            continue;
        }
        keep[i] = false;
        if connected(&adj, &keep) {
            for &l in &node.loads {
                counts[l] -= 1;
            }
            removed += 1;
        } else {
            keep[i] = true;
        }
    }
    if removed < 4 {
        return None;
    }
    Some(
        old.iter()
            .chain([station])
            .zip(keep)
            .filter(|(_, v)| *v)
            .map(|(p, _)| p.clone())
            .collect(),
    )
}

fn wire(b: &mut Board, sites: &[Site], medium: &Grid, station: &Grid) -> Option<()> {
    let mut edges = vec![];
    let mut ids = vec![];
    for (i, p) in sites.iter().enumerate() {
        let grid = if p.station { station } else { medium };
        ids.push(grid.add_pole(b, p.pos).ok()?);
        for (j, q) in sites[..i].iter().enumerate() {
            if !p.reaches(q) {
                continue;
            }
            let skew =
                medium.align != "free" && p.center.0 != q.center.0 && p.center.1 != q.center.1;
            edges.push((skew, p.center.square(q.center), i, j));
        }
    }
    edges.sort_unstable();
    let mut degree = vec![0; sites.len()];
    let mut group = (0..sites.len()).collect::<Vec<_>>();
    for (_, _, i, j) in edges {
        let (a, z) = (group[i], group[j]);
        if a == z || degree[i] >= 5 || degree[j] >= 5 {
            continue;
        }
        for k in &mut group {
            if *k == z {
                *k = a;
            }
        }
        degree[i] += 1;
        degree[j] += 1;
        b.wire(ids[i], ids[j], 5);
    }
    group.iter().all(|&id| id == group[0]).then_some(())
}

/// Rebuild coverage after routing has exposed the remaining station sites.
/// The initial pole choice is local to the placement proposal and can
/// differ from an explicit equipment constraint on the job.
pub(crate) fn refine(result: &mut crate::report::Candidate, job: &Job, plan: &crate::plan::Plan) {
    if job.power.contains_key("pole")
        || strict(job)
        || job.platform()
        || data().heating.contains(&plan.surface)
        || data().lightning.contains_key(&plan.surface)
        || !data().allowed(POLE, &plan.surface)
        || !result.b.entities.iter().any(|e| e.name == MEDIUM)
    {
        return;
    }
    let mut routing = job.clone();
    routing.power.insert("pole".into(), json!(MEDIUM));
    let Some(b) = combine(&result.b, &routing) else {
        return;
    };
    let mut metrics = crate::report::estimate(&b, job, plan, &result.heating);
    let mut next = crate::report::Candidate {
        b,
        ..result.clone()
    };
    if let (Some(row), Some(values)) = (next.metrics.as_object_mut(), metrics.as_object_mut()) {
        row.append(values);
    }
    if ["area", "routing_tiles", "construction_missing"]
        .iter()
        .all(|&k| next.metrics[k].as_i64() <= result.metrics[k].as_i64())
        && crate::search::select_metrics(job, &[&result.metrics, &next.metrics]) == Ok(Some(1))
        && next.check(job, plan).is_ok()
    {
        *result = next;
    }
}

pub(crate) fn combine(b: &Board, job: &Job) -> Option<Board> {
    let medium = Grid::parse(job).ok()?;
    if medium.name != MEDIUM || medium.align == "strict" || !b.heat_clearance.is_empty() {
        return None;
    }
    let spec = grids().get(POLE)?.get(medium.quality)?;
    let station = Grid {
        name: POLE,
        spec,
        quality: medium.quality,
        align: medium.align,
    };
    let loads = b
        .entities
        .iter()
        .filter(|e| e.electrical())
        .collect::<Vec<_>>();
    let mut sites = Vec::new();
    for e in b.entities.iter().filter(|e| e.is_pole()) {
        if e.name != medium.name
            || e.attrs["quality"].as_str().unwrap_or("normal") != medium.quality
        {
            return None;
        }
        sites.push(Site::new(e.pos, &medium, &loads));
    }
    if !(4..=256).contains(&sites.len()) {
        return None;
    }
    let mut next = b.clone();
    next.wires.retain(|&[i, a, j, z]| {
        !(a == 5 && z == 5 && b.entities[i - 1].is_pole() && b.entities[j - 1].is_pole())
    });
    if next
        .wires
        .iter()
        .any(|w| [w[0], w[2]].iter().any(|&i| b.entities[i - 1].is_pole()))
    {
        return None;
    }
    next.remove_unwired(&sites.iter().map(|s| s.pos).collect());
    let (lo, hi) = b.production_bounds()?;
    let mut candidates = vec![];
    for p in rect(lo + P(1, 1), hi) {
        if square(p, 2).any(|q| next.occ.contains_key(&q) || next.reserved.contains(&q)) {
            continue;
        }
        let site = Site::new(p, &station, &loads);
        if !site.loads.is_empty() {
            candidates.push(site);
        }
    }
    let old = sites.iter().map(|s| s.pos).collect::<BTreeSet<_>>();
    let initial = sites.len();
    loop {
        let mut active = vec![0usize; loads.len()];
        let mut links = vec![vec![]; sites.len()];
        for (i, p) in sites.iter().enumerate() {
            for &l in &p.loads {
                active[l] += 1;
            }
            for (j, q) in sites[..i].iter().enumerate() {
                if p.reaches(q) {
                    links[i].push(j);
                    links[j].push(i);
                }
            }
        }
        if active.contains(&0) {
            return None;
        }
        let mut best = None;
        for candidate in &candidates {
            if let Some(group) = replacement(&sites, candidate, &active, &links) {
                if best
                    .as_ref()
                    .is_none_or(|b: &Vec<Site>| group.len() < b.len())
                {
                    best = Some(group);
                }
            }
        }
        let Some(winner) = best else {
            break;
        };
        sites = winner;
    }
    let install = |sites: &[Site]| {
        if sites.len() >= initial {
            return None;
        }
        let mut board = next.clone();
        wire(&mut board, sites, &medium, &station)?;
        if !board.entities.iter().any(|e| e.name == POWER) && !board.generates_power() && external_source(&board).is_none() {
            return None;
        }
        if board.check_belt_spans().is_err() {
            board.open_spans().ok()?;
        }
        board.check_belt_spans().ok()?;
        check_consumers(&board).ok()?;
        Some(board)
    };
    let mut options = candidates;
    for p in rect(lo, hi) {
        if !next.occ.contains_key(&p) && (old.contains(&p) || !next.reserved.contains(&p)) {
            options.push(Site::new(p, &medium, &loads));
        }
    }
    network::solve_mixed(
        &next,
        job,
        [&medium, &station],
        &options,
        loads.len(),
        &sites,
    )
    .and_then(|cover| install(&cover))
    .or_else(|| install(&sites))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connected_cover_can_replace_several_medium_pole_rows() -> Answer<()> {
        let job = Job::parse(r#"{"spm":60,"power":{"pole":"medium-electric-pole"}}"#)?;
        let grid = Grid::parse(&job)?;
        let mut b = Board::default();
        let mut nodes = Vec::new();
        for y in [3, 10] {
            for i in 0..8 {
                let p = P(4 + 6 * i, y);
                b.add(BULK, p.step(S, 1), N, json!({}))?;
                grid.put(&mut b, &mut nodes, p)?;
            }
        }
        grid.tree(&mut b, P(52, 16), &mut nodes)?;
        let reduced = combine(&b, &job).expect("a connected set of larger windows fits");
        let poles = reduced
            .entities
            .iter()
            .filter(|e| e.is_pole())
            .collect::<Vec<_>>();
        assert!(poles.len() < nodes.len());
        assert!(poles.iter().any(|p| p.name == POLE));
        assert_eq!(reduced.wires.len() + 1, poles.len());
        assert_eq!(
            reduced.occ.len(),
            reduced
                .entities
                .iter()
                .map(|e| e.tiles().count())
                .sum::<usize>()
        );
        assert!(external_source(&reduced).is_some());
        check_consumers(&reduced)
    }
}
