//! Remove a branch between two service contacts. The new branch may attach
//! anywhere on either remaining tree. Other pressure domains stay isolated.
use super::{route::Field, *};
use std::cmp::Reverse;

struct Branch {
    ends: [P; 2],
    cells: Points,
    length: i32,
}

#[derive(Default)]
struct Fixtures {
    fixed: Points,
    ports: Vec<Port>,
    junctions: Points,
    switches: Vec<Switch>,
}

struct Switch {
    tap: P,
    fluid: String,
    choices: Vec<(P, u8)>,
}

fn anchors(b: &Board, lo: P, hi: P, g: &Graph) -> Option<Fixtures> {
    let mut fixed = b.heat_clearance.clone();
    fixed.extend(b.reserved.iter().copied());
    for &[a, _, z, _] in &b.wires {
        fixed.extend([b.entities[a - 1].pos, b.entities[z - 1].pos]);
    }
    for e in &b.entities {
        if e.name == FLUID {
            fixed.insert(e.pos);
            let d = if e.pos.0 == lo.0 { E } else { W };
            fixed.extend(
                e.pos
                    .neighbors()
                    .into_iter()
                    .filter(|&p| p != e.pos.step(d, 1)),
            );
        }
        if e.name == "pump" || e.name.ends_with("-valve") || e.name == "storage-tank" {
            fixed.extend(e.contact());
            fixed.insert(e.pos);
        }
        if e.name.ends_with("inserter") {
            let n = if e.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            fixed.extend([e.pos.step(e.d, n), e.pos.step(e.d, -n)]);
        }
        if matches!(e.name.as_str(), "pipe" | END)
            && (e.attrs["quality"].as_str().is_some_and(|q| q != "normal")
                || e.attrs.get("control_behavior").is_some())
        {
            fixed.insert(e.pos);
        }
    }
    for (y, (l, r)) in crate::report::hull::spans(b, lo, hi)
        .into_iter()
        .enumerate()
    {
        let row = lo.1 + y as i32;
        for x in (lo.0..l.min(hi.0)).chain(r.max(lo.0)..hi.0) {
            fixed.insert(P(x, row));
        }
    }
    // An empty face can start or end a replacement path only when a
    // surviving contact identifies its pressure domain unambiguously.
    let circuits = crate::geometry::circuits(&b.entities).ok()?;
    let mut socket_tiles = Points::new();
    for m in circuits.iter().flat_map(|c| &c.mouths) {
        if !socket_tiles.insert(m.tile) {
            fixed.insert(m.tile);
        }
    }
    let mut switches = Vec::new();
    for c in circuits.iter().filter(|c| c.shared) {
        let active = contacts(b, c);
        if active.len() != 1 {
            continue;
        }
        let tap = *active.first()?;
        if fixed.contains(&tap)
            || b.ports.iter().any(|v| v.0 == tap)
            || b.get(tap)
                .is_none_or(|e| e.cargo.len() != 1 || e.cargo[0] != c.fluid)
        {
            continue;
        }
        let choices = c
            .mouths
            .iter()
            .filter(|m| {
                b.get(m.tile).is_none()
                    && !fixed.contains(&m.tile)
                    && b.openings.get(&m.tile) == Some(&c.fluid)
            })
            .map(|m| (m.inside(), m.direction))
            .collect::<Vec<_>>();
        if !choices.is_empty() {
            switches.push(Switch {
                tap,
                fluid: c.fluid.clone(),
                choices,
            });
        }
    }
    fixed.extend(b.faces.iter().map(|x| x.0));
    let ports = g
        .ports
        .iter()
        .filter(|s| !fixed.contains(&s.inside.step(s.direction, 1)))
        .cloned()
        .collect();
    fixed.extend(socket_tiles);
    fixed.extend(b.openings.keys().copied());
    let junctions = fixed.clone();
    for t in b.tunnels.iter().filter(|t| t.layer == 3) {
        if fixed.contains(&t.a) || fixed.contains(&t.b) {
            fixed.extend([t.a, t.b]);
        }
    }
    Some(Fixtures {
        fixed,
        ports,
        junctions,
        switches,
    })
}

fn branches(g: &Graph, fixed: &Points) -> Vec<Branch> {
    let mut choices = Vec::new();
    let mut seen = Points::new();
    let endpoint = |p: &P| fixed.contains(p) || g.edges[p].len() != 2;
    for (&p, exits) in &g.edges {
        if !endpoint(&p) {
            continue;
        }
        for &next in exits {
            let (mut prev, mut q) = (p, next);
            let mut cells = Points::new();
            let mut length = 0;
            while !endpoint(&q) && seen.insert(q) {
                cells.insert(q);
                length += prev.distance(q);
                let ns = &g.edges[&q];
                (prev, q) = (q, if ns[0] == prev { ns[1] } else { ns[0] });
            }
            if length > 1 && q != p && endpoint(&q) {
                choices.push(Branch {
                    ends: [p, q],
                    cells,
                    length: length + prev.distance(q) - 1,
                });
            }
        }
    }
    choices.sort_by_key(|branch| Reverse(branch.length));
    choices
}

struct Split<'a> {
    branch: &'a Branch,
    left: Points,
    right: Points,
    name: String,
    nearest: (i32, P, P),
    ports: [Vec<(P, u8)>; 2],
}

impl<'a> Split<'a> {
    fn read(b: &Board, g: &Graph, branch: &'a Branch, fixtures: &Fixtures) -> Option<Self> {
        let [a, z] = branch.ends;
        if [a, z].into_iter().any(|p| !g.edges.contains_key(&p))
            || branch.cells.iter().any(|p| {
                g.edges
                    .get(p)
                    .is_none_or(|neighbours| neighbours.len() != 2)
            })
        {
            return None;
        }
        let clear = branch.cells.iter().copied().collect::<Vec<_>>();
        let mut left = g.flood(a, &clear);
        if left.contains(&z) {
            return None;
        }
        let mut right = g.flood(z, &clear);
        if left.len() > right.len() {
            std::mem::swap(&mut left, &mut right);
        }
        let points = g.flood(a, &[]);
        if points.len() != left.len() + right.len() + clear.len() {
            return None;
        }
        let mut fluids = BTreeSet::new();
        for p in points {
            fluids.extend(b.get(p)?.cargo.iter().map(String::as_str));
        }
        if fluids.len() != 1 {
            return None;
        }
        let name = fluids.pop_first()?.to_owned();
        let along = b.tunnels.iter().filter(|t| {
            t.layer == 3 && (branch.cells.contains(&t.a) || branch.cells.contains(&t.b))
        });
        let mut old = clear.len() as i32;
        for t in along {
            if !branch.cells.contains(&t.a) || !branch.cells.contains(&t.b) {
                return None;
            }
            old += t.a.distance(t.b) - 1;
        }
        if old != branch.length {
            return None;
        }
        let ports = [&left, &right].map(|part| {
            fixtures
                .ports
                .iter()
                .filter(|s| {
                    s.fluid == name
                        && part.contains(&s.tap)
                        && b.get(s.inside.step(s.direction, 1)).is_none()
                })
                .map(|s| (s.inside, s.direction))
                .collect::<Vec<_>>()
        });
        let a = left.iter().copied().chain(ports[0].iter().map(|x| x.0));
        let z = right.iter().copied().chain(ports[1].iter().map(|x| x.0));
        let nearest = a
            .flat_map(|p| z.clone().map(move |q| (p.distance(q), p, q)))
            .min()?;
        Some(Self {
            branch,
            left,
            right,
            name,
            nearest,
            ports,
        })
    }

    fn reconnect(
        &self,
        b: &Board,
        bounds: (P, P),
        fixed: &Points,
        clear: &Points,
        limit: i32,
    ) -> Option<Vec<route::Step>> {
        if self.nearest.0 > limit {
            return None;
        }
        let steps = Field::reconnect(
            b,
            bounds,
            [&self.left, &self.right],
            fixed,
            clear,
            limit,
            &self.ports,
        )?;
        (steps.iter().map(|s| s.length()).sum::<i32>() < limit).then_some(steps)
    }

    fn valid(&self, g: &Graph, old: &Graph, removed: &Points) -> bool {
        let next = g.flood(self.branch.ends[0], &[]);
        self.left.is_subset(&next)
            && self.right.is_subset(&next)
            && !next.iter().any(|p| {
                old.edges.contains_key(p)
                    && !self.left.contains(p)
                    && !self.right.contains(p)
                    && !removed.contains(p)
            })
            && g.bounds(&next).extent() <= LIMIT
    }
}

fn clear(b: &mut Board, cells: &Points) {
    b.tunnels.retain(|t| !cells.contains(&t.a));
    b.remove_unwired(cells);
    for ps in b.pipes.values_mut().chain(b.terminals.values_mut()) {
        ps.retain(|p| !cells.contains(p));
    }
}

fn apply(b: &mut Board, path: Vec<route::Step>, name: &str) -> Option<()> {
    for s in path {
        s.place(b, name).ok()?;
    }
    Some(())
}

/// A one-way component can exchange its only active mouth for another
/// one. Detach the complete leaf, including both ends of any bore, before
/// comparing new feeds. The surviving network never traverses the machine.
fn retap(
    b: &Board,
    g: &Graph,
    s: &Switch,
    fixtures: &Fixtures,
    bounds: (P, P),
) -> Option<(Board, Graph)> {
    let [first] = g.edges.get(&s.tap)?.as_slice() else {
        return None;
    };
    if g.bridges.contains(&s.tap) {
        return None;
    }
    let mut cells = Points::from([s.tap]);
    let (mut prev, mut root) = (s.tap, *first);
    while !fixtures.junctions.contains(&root) && g.edges[&root].len() == 2 {
        if !cells.insert(root) {
            return None;
        }
        let exits = &g.edges[&root];
        (prev, root) = (root, if exits[0] == prev { exits[1] } else { exits[0] });
    }
    if cells.contains(&root) {
        return None;
    }
    let mut length = cells.len() as i32;
    for t in b.tunnels.iter().filter(|t| t.layer == 3) {
        match (cells.contains(&t.a), cells.contains(&t.b)) {
            (true, true) => length += t.a.distance(t.b) - 1,
            (false, false) => {}
            _ => return None,
        }
    }
    if length <= 1 {
        return None;
    }
    let nodes = g.flood(root, &cells.iter().copied().collect::<Vec<_>>());
    let mut best = None;
    for &(inside, d) in &s.choices {
        let landing = inside.step(d, 1);
        if b.get(landing).is_some() || !nodes.iter().any(|p| p.distance(landing) < length) {
            continue;
        }
        let ports = [vec![(inside, d)], Vec::new()];
        let Some(path) = Field::reconnect(
            b,
            bounds,
            [&Points::new(), &nodes],
            &fixtures.fixed,
            &cells,
            length,
            &ports,
        ) else {
            continue;
        };
        let span = path.iter().map(|s| s.length()).sum::<i32>();
        let pieces = path
            .iter()
            .map(|s| 1 + usize::from(s.length() > 1))
            .sum::<usize>();
        if span >= length || pieces > cells.len() {
            continue;
        }
        let mut next = b.clone();
        clear(&mut next, &cells);
        next.faces.retain(|(p, _, _)| !cells.contains(p));
        if apply(&mut next, path, &s.fluid).is_none()
            || next.get(landing).is_none_or(|e| !faces(e, d ^ 2))
        {
            continue;
        }
        if !next.faces.iter().any(|v| v.0 == landing && v.1 == d) {
            next.faces.push((landing, d, s.fluid.clone()));
        }
        let Ok(check) = Graph::read(&next) else {
            continue;
        };
        let joined = check.flood(root, &[]);
        if !joined.contains(&landing)
            || !nodes.is_subset(&joined)
            || joined
                .iter()
                .any(|p| g.edges.contains_key(p) && !nodes.contains(p) && !cells.contains(p))
            || check.bounds(&joined).extent() > LIMIT
            || next.check_belt_spans().is_err()
        {
            continue;
        }
        let turns = elbows(&check);
        if turns > elbows(g) {
            continue;
        }
        let rank = (span, turns, pieces);
        if best.as_ref().is_none_or(|(old, _, _)| rank < *old) {
            best = Some((rank, next, check));
        }
    }
    best.map(|(_, b, g)| (b, g))
}

fn repair(
    b: &Board,
    g: &Graph,
    branch: &Branch,
    fixtures: &Fixtures,
    bounds: (P, P),
) -> Option<(Board, Graph)> {
    let line = Split::read(b, g, branch, fixtures)?;
    let bent = branch.cells.iter().any(|p| is_turn(&g.edges[p]));
    let path = line.reconnect(
        b,
        bounds,
        &fixtures.fixed,
        &branch.cells,
        branch.length + i32::from(bent),
    )?;
    let equal = path.iter().map(|s| s.length()).sum::<i32>() == branch.length;
    let mut draft = b.clone();
    clear(&mut draft, &branch.cells);
    apply(&mut draft, path, &line.name)?;
    let check = Graph::read(&draft).ok()?;
    if !line.valid(&check, g, &branch.cells) || equal && elbows(&check) >= elbows(g) {
        return None;
    }
    draft.check_belt_spans().ok()?;
    Some((draft, check))
}

fn through_track(
    line: &Split<'_>,
    b: &mut Board,
    bounds: (P, P),
    fixed: &Points,
    limit: i32,
) -> Option<Vec<route::Step>> {
    if line.nearest.0 > limit {
        return None;
    }
    let tracks = crate::heat::Crossings::space(b, fixed);
    let released = b
        .occ
        .keys()
        .copied()
        .filter(|&p| tracks.allows(p))
        .collect::<Points>();
    if released.is_empty() {
        return None;
    }
    let path = line.reconnect(b, bounds, fixed, &released, limit)?;
    let cuts = path.iter().flat_map(|step| step.surface()).collect();
    tracks.apply(b, &cuts).ok()?;
    Some(path)
}

fn is_turn(ns: &[P]) -> bool {
    ns.len() == 2 && ns[0].0 != ns[1].0 && ns[0].1 != ns[1].1
}

fn elbows(g: &Graph) -> usize {
    g.edges
        .iter()
        .filter(|(p, ns)| !g.bridges.contains(p) && is_turn(ns))
        .count()
}

// Reconnect the detour first on a board with both branches removed. The
// blocking branch may take a longer path if the two together improve.
fn exchange(b: &Board, g: &Graph, fixtures: &Fixtures, bounds: (P, P)) -> Option<(Board, Graph)> {
    let fixed = &fixtures.fixed;
    let choices = branches(g, fixed);
    let lines = choices
        .iter()
        .take(128)
        .filter_map(|part| Split::read(b, g, part, fixtures))
        .collect::<Vec<_>>();
    let mut pairs = vec![];
    for (i, a) in lines.iter().enumerate() {
        let (d, p, q) = a.nearest;
        let excess = a.branch.length + 1 - d;
        if excess < 2 {
            continue;
        }
        for (j, z) in lines.iter().enumerate() {
            if a.name == z.name {
                continue;
            }
            let distance = z
                .branch
                .cells
                .iter()
                .map(|t| p.distance(*t) + q.distance(*t) - d)
                .min()?;
            if distance <= 4 {
                pairs.push((Reverse(excess), distance, i, j));
            }
        }
    }
    pairs.sort_unstable();
    let original = elbows(g);
    let mut best = None;
    for (_, _, i, j) in pairs.into_iter().take(24) {
        let a = &lines[i];
        let z = &lines[j];
        let cells = a.branch.cells.union(&z.branch.cells).copied().collect();
        let Some(first) = a.reconnect(b, bounds, fixed, &cells, a.branch.length) else {
            continue;
        };
        let delta = a.branch.length - first.iter().map(|s| s.length()).sum::<i32>();
        let mut draft = b.clone();
        clear(&mut draft, &cells);
        if apply(&mut draft, first, &a.name).is_none() {
            continue;
        }
        let budget = z.branch.length + delta;
        let last = z
            .reconnect(&draft, bounds, fixed, &Points::new(), budget + 1)
            .or_else(|| through_track(z, &mut draft, bounds, fixed, budget + 1));
        let Some(last) = last else {
            continue;
        };
        let saving = budget - last.iter().map(|s| s.length()).sum::<i32>();
        if apply(&mut draft, last, &z.name).is_none() {
            continue;
        }
        let Ok(check) = Graph::read(&draft) else {
            continue;
        };
        let turns = elbows(&check);
        if turns > original || saving == 0 && turns == original {
            continue;
        }
        if !a.valid(&check, g, &cells)
            || !z.valid(&check, g, &cells)
            || draft.check_belt_spans().is_err()
        {
            continue;
        }
        let rank = (saving + 3 * (original - turns) as i32, saving);
        if best.as_ref().is_none_or(|(old, _, _)| *old < rank) {
            best = Some((rank, draft, check));
        }
    }
    best.map(|(_, board, graph)| (board, graph))
}
pub(crate) fn shorten(b: &Board, passes: usize) -> Option<Board> {
    reduce(b, passes, |_, _| true)
}

/// Price surface pipes and both mouths of each bore independently of the
/// length below ground. The final candidate still pays for any belt edits.
pub(crate) fn economical(b: &Board, passes: usize, job: &Job) -> Option<Board> {
    let [pipe, mouth] = ["pipe", END].map(|k| {
        let bill = [(format!("{k}@normal"), 1)].into_iter().collect();
        crate::report::cost(&bill, &job.build_prices).0
    });
    let price = |board: &Board| {
        let mut total = 0.;
        for e in &board.entities {
            match e.name.as_str() {
                "pipe" => total += pipe,
                END => total += mouth,
                _ => (),
            }
        }
        total
    };
    reduce(b, passes, |a, z| price(z) <= price(a) + crate::plan::EPS)
}

fn reduce(b: &Board, passes: usize, accept: impl Fn(&Board, &Board) -> bool) -> Option<Board> {
    let (lo, hi) = b.bounds();
    crate::fabric::check_grid(hi - lo).ok()?;
    let mut current = b.clone();
    let mut g = Graph::read(&current).ok()?;
    let fixtures = anchors(b, lo, hi, &g)?;
    let mut changed = false;
    for _ in 0..passes {
        let mut progress = false;
        for branch in branches(&g, &fixtures.fixed).into_iter().take(192) {
            if let Some((next, graph)) = repair(&current, &g, &branch, &fixtures, (lo, hi))
                .filter(|(next, _)| accept(&current, next))
            {
                current = next;
                g = graph;
                progress = true;
            }
        }
        for switch in &fixtures.switches {
            if let Some((next, graph)) = retap(&current, &g, switch, &fixtures, (lo, hi))
                .filter(|(next, _)| accept(&current, next))
            {
                current = next;
                g = graph;
                progress = true;
            }
        }
        if current.tunnels.iter().any(|t| t.layer == 3) {
            if let Some((next, graph)) = exchange(&current, &g, &fixtures, (lo, hi))
                .filter(|(next, _)| accept(&current, next))
            {
                current = next;
                g = graph;
                progress = true;
            }
        }
        if !progress {
            break;
        }
        changed = true;
    }
    if !current.ports.is_empty() {
        crate::import::check_edges(&current).ok()?;
    }
    changed.then_some(current)
}

/// A tentative route can cross the surface of a beacon. Its displaced
/// equipment still belongs to the placement problem until the receiver
/// and supply checks accept a substitute.
pub(crate) struct Bypass {
    pub board: Board,
    pub site: P,
    pub fluid: String,
    pub saved: i32,
}

fn blockers(b: &Board, path: &[route::Step]) -> Points {
    path.iter()
        .flat_map(|step| step.surface())
        .filter_map(|p| b.get(p).filter(|e| e.name == BEACON).map(|e| e.pos))
        .collect()
}

pub(crate) fn bypasses(b: &Board) -> Option<Vec<Bypass>> {
    let bounds = b.bounds();
    crate::fabric::check_grid(bounds.1 - bounds.0).ok()?;
    let g = Graph::read(b).ok()?;
    let fixtures = anchors(b, bounds.0, bounds.1, &g)?;
    let pads = b
        .entities
        .iter()
        .filter(|e| {
            e.name == BEACON
                && e.attrs.get("connections").is_none()
                && !e.tiles().any(|p| fixtures.fixed.contains(&p))
        })
        .flat_map(|e| e.tiles())
        .collect::<Points>();
    if pads.is_empty() {
        return None;
    }
    let mut offers = Vec::new();
    let reach = crate::catalog::data().pipe_reach;
    for part in branches(&g, &fixtures.fixed)
        .iter()
        .take_while(|a| a.length > reach)
        .take(24)
    {
        let Some(line) = Split::read(b, &g, part, &fixtures) else {
            continue;
        };
        let excess = part.length + 1 - line.nearest.0;
        if excess < reach {
            continue;
        }
        // The cheapest path with all fields released may displace several
        // towers. Reopen each implicated site alone before discarding it.
        let mut released = part.cells.union(&pads).copied().collect::<Points>();
        let mut singles = Points::new();
        let mut candidates = Vec::new();
        for _ in 0..4 {
            let Some(path) = line.reconnect(b, bounds, &fixtures.fixed, &released, part.length)
            else {
                break;
            };
            let sites = blockers(b, &path);
            if sites.is_empty() {
                break;
            }
            for &p in &sites {
                for q in b.get(p)?.tiles() {
                    released.remove(&q);
                }
            }
            if sites.len() == 1 {
                candidates.push((*sites.first()?, path));
            } else {
                singles.extend(sites);
            }
        }
        for site in singles {
            let mut edits = part.cells.clone();
            edits.extend(b.get(site)?.tiles());
            if let Some(path) = line.reconnect(b, bounds, &fixtures.fixed, &edits, part.length) {
                if blockers(b, &path).contains(&site) {
                    candidates.push((site, path));
                }
            }
        }
        for (site, path) in candidates {
            let saved = part.length - path.iter().map(|p| p.length()).sum::<i32>();
            if saved < reach {
                continue;
            }
            let mut board = b.clone();
            clear(&mut board, &part.cells);
            board.remove_unwired(&Points::from([site]));
            if apply(&mut board, path, &line.name).is_none() {
                continue;
            }
            let Ok(check) = Graph::read(&board) else {
                continue;
            };
            if !line.valid(&check, &g, &part.cells)
                || elbows(&check) > elbows(&g)
                || crate::fabric::check_fluids(&board, bounds.1).is_err()
                || !board.ports.is_empty() && crate::import::check_edges(&board).is_err()
            {
                continue;
            }
            offers.push(Bypass {
                board,
                site,
                fluid: line.name.clone(),
                saved,
            });
        }
    }
    offers.sort_by_key(|offer| Reverse(offer.saved));
    Some(offers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buried_return_cannot_reuse_the_surface_of_its_approach() -> Answer<()> {
        let mut b = Board::default();
        let a = P(4, 4);
        let z = P(4, 10);
        for p in [a, z] {
            b.pipe(p, "water")?;
        }
        for y in 5..=10 {
            for x in 0..9 {
                if x != z.0 || y < 9 {
                    b.reserved.insert(P(x, y));
                }
            }
        }
        let path = Field::reconnect(
            &b,
            (P(0, 0), P(9, 11)),
            [&Points::from([a]), &Points::from([z])],
            &Points::new(),
            &Points::new(),
            20,
            &[vec![], vec![]],
        )
        .ok_or("缺少从侧面接入的路径")?;
        for part in path {
            part.place(&mut b, "water")?;
        }
        assert!(Graph::read(&b)?.flood(a, &[]).contains(&z));
        assert!(b.tunnels.iter().any(|t| t.b == P(4, 9)));
        Ok(())
    }

    #[test]
    fn one_obstructing_field_can_be_quoted_without_mutating_the_board() -> Answer<()> {
        let mut b = Board::default();
        let [a, z] = [P(2, 2), P(25, 2)];
        b.reserved.extend([a, z]);
        for x in a.0..=z.0 {
            b.pipe(P(x, 14), "water")?;
            if (4..=11).contains(&x) || (16..=23).contains(&x) {
                b.add("steel-chest", P(x, 2), N, json!({}))?;
            }
        }
        for y in 2..14 {
            for x in [a.0, z.0] {
                b.pipe(P(x, y), "water")?;
            }
        }
        let site = P(13, 2);
        b.beacon(site)?;
        let original = b.clone();
        let options = bypasses(&b).ok_or("无候选")?;
        assert!(original == b);
        let proposal = options
            .iter()
            .find(|o| o.site == site)
            .ok_or("缺少跨越塔位的候选")?;
        assert_eq!(proposal.saved, 24);
        assert!(Graph::read(&proposal.board)?.flood(a, &[]).contains(&z));
        assert!(proposal.board.get(P(12, 14)).is_none());
        assert!(proposal.board.entities.iter().all(|e| e.name != BEACON));
        let pole = b.add("medium-electric-pole", P(0, 2), N, json!({}))?;
        b.wire(b.occ[&site], pole, 1);
        assert!(bypasses(&b).is_none_or(|offers| offers.is_empty()));
        Ok(())
    }

    #[test]
    fn a_pipe_budget_can_retain_a_surface_detour() -> Answer<()> {
        let mut b = Board::default();
        for x in 1..=13 {
            b.pipe(P(x, 12), "water")?;
        }
        for x in [1, 13] {
            b.reserved.insert(P(x, 2));
            for y in 2..12 {
                b.pipe(P(x, y), "water")?;
            }
        }
        b.add("steel-chest", P(7, 2), N, json!({}))?;
        let shortcut = shorten(&b, 1).ok_or("无地下管道候选")?;
        assert!(shortcut.tunnels.iter().any(|t| t.layer == 3));
        let mut job = Job::parse(r#"{"spm":60}"#)?;
        job.build_prices.insert(END.into(), 1000.);
        assert!(economical(&b, 1, &job).is_none());
        job.build_prices.insert(END.into(), 0.);
        assert!(economical(&b, 1, &job).is_some());
        Ok(())
    }

    #[test]
    fn a_short_header_can_yield_its_bore_to_a_longer_detour() -> Answer<()> {
        let mut b = Board::default();
        let oil = [P(0, 4), P(12, 4)];
        let water = [P(3, 4), P(9, 4)];
        for p in oil {
            b.pipe(p, "light-oil")?;
        }
        for y in 4..=10 {
            for x in [1, 11] {
                b.pipe(P(x, y), "light-oil")?;
            }
        }
        for x in 2..11 {
            b.pipe(P(x, 10), "light-oil")?;
        }
        for p in water {
            b.pipe(p, "water")?;
        }
        let mouths = [P(4, 4), P(8, 4)];
        b.underground(mouths[0], mouths[1], E, 3)?;
        for p in mouths {
            b.tag(p, "water");
            b.pipes.get_mut("water").unwrap().push(p);
        }
        b.belt(P(6, 4), N)?;
        let fixed = oil.into_iter().chain(water).collect::<Points>();
        let g = Graph::read(&b)?;
        let fixtures = Fixtures {
            fixed,
            ..Default::default()
        };
        let (draft, check) =
            exchange(&b, &g, &fixtures, (P(0, 0), P(13, 11))).expect("independent paths fit");
        assert!(check.flood(oil[0], &[]).contains(&oil[1]));
        let supply = check.flood(water[0], &[]);
        assert!(supply.contains(&water[1]));
        assert!(!supply.contains(&oil[0]));
        assert!(elbows(&check) < elbows(&g));
        assert!(draft
            .tunnels
            .iter()
            .any(|t| t.layer == 3 && t.a.distance(t.b) == 10));
        assert_eq!(draft.get(P(6, 4)).unwrap().name, TURBO);
        crate::fabric::check_fluids(&draft, P(13, 11))
    }
}
