//! Search the last contested resources by branching on which route has to
//! vacate a tile. An alternative may displace another net. Reservations are
//! restored on backtracking, including the selected underground layer.
use super::*;

pub(super) struct Snapshot {
    paths: Vec<Route>,
    held: Vec<usize>,
    guards: Vec<usize>,
    nets: Vec<Net>,
}

impl Snapshot {
    pub fn new(g: &Grid, paths: &[Route], held: &[usize], nets: &[Net]) -> Self {
        Self {
            paths: paths.to_vec(),
            held: held.to_vec(),
            guards: g.guards.clone(),
            nets: nets.to_vec(),
        }
    }
    pub fn restore(
        self,
        g: &mut Grid,
        paths: &mut Vec<Route>,
        held: &mut Vec<usize>,
        nets: &mut Vec<Net>,
    ) {
        for path in paths.iter() {
            claim(g, path, -1);
        }
        for &p in held.iter() {
            g.slots[p].usage -= 1;
        }
        for path in &self.paths {
            claim(g, path, 1);
        }
        for &p in &self.held {
            g.slots[p].usage += 1;
        }
        g.guards = self.guards;
        *paths = self.paths;
        *held = self.held;
        *nets = self.nets;
    }
}

fn claim(g: &mut Grid, path: &Route, delta: i32) {
    for &p in &path.resources {
        g.slots[p].usage += delta;
    }
}

struct Search<'a> {
    nets: &'a [Net],
    domains: &'a [Option<&'a terminals::Domain>],
    forbidden: Vec<Vec<usize>>,
    bend: i32,
    remaining: usize,
}

impl Search<'_> {
    fn alternative(&self, g: &mut Grid, i: usize) -> Option<Route> {
        let blocked = &self.forbidden[i];
        let mut saved = Vec::new();
        for &p in blocked {
            saved.push(g.slots[p].history);
            g.slots[p].history = INF;
        }
        let path = match &self.nets[i] {
            Net::Belt(a, d, b, e) => {
                g.bend = self.bend;
                g.connect(*a, *d, *b, *e, self.domains[i])
            }
            Net::Pipe(sockets) => {
                g.bend = 0;
                g.pipes(sockets, i + 1)
            }
        };
        for (&p, old) in blocked.iter().zip(saved) {
            g.slots[p].history = old;
        }
        path.filter(|r| r.simple() && blocked.iter().all(|p| !r.resources.contains(p)))
    }

    fn visit(&mut self, g: &mut Grid, paths: &mut [Route], depth: usize) -> bool {
        let mut conflicts = Vec::new();
        for (i, path) in paths.iter().enumerate() {
            for &p in &path.resources {
                if g.slots[p].usage > 1 {
                    conflicts.push((p, i));
                }
            }
        }
        if conflicts.is_empty() {
            return g.slots.iter().all(|s| s.usage <= 1);
        }
        if depth == 0 || self.remaining == 0 {
            return false;
        }
        conflicts.sort_unstable();
        conflicts.dedup();
        let Some(group) = conflicts
            .chunk_by(|x, y| x.0 == y.0)
            .min_by_key(|s| (s.len(), Reverse(g.slots[s[0].0].usage), s[0].0))
        else {
            return false;
        };
        let mut branches = Vec::new();
        for &(p, i) in group {
            if self.remaining == 0 {
                break;
            }
            self.remaining -= 1;
            claim(g, &paths[i], -1);
            self.forbidden[i].push(p);
            let next = self.alternative(g, i);
            self.forbidden[i].pop();
            if let Some(path) = next {
                let extra = path
                    .resources
                    .iter()
                    .filter(|&&q| g.slots[q].usage != 0)
                    .count();
                if extra <= depth {
                    branches.push(((extra, path.edges.len(), i), path));
                }
            }
            claim(g, &paths[i], 1);
        }
        branches.sort_by_key(|v| v.0);
        for ((_, _, i), next) in branches {
            self.forbidden[i].push(group[0].0);
            claim(g, &paths[i], -1);
            claim(g, &next, 1);
            let prev = std::mem::replace(&mut paths[i], next);
            if self.visit(g, paths, depth - 1) {
                return true;
            }
            self.forbidden[i].pop();
            claim(g, &paths[i], -1);
            claim(g, &prev, 1);
            paths[i] = prev;
        }
        false
    }
}

pub(super) fn resolve(
    g: &mut Grid,
    nets: &[Net],
    domains: &[Option<&terminals::Domain>],
    routes: &mut [Route],
    bend: i32,
    budget: usize,
) -> bool {
    let old = (g.weight, g.bend);
    let mut search = Search {
        nets,
        domains,
        forbidden: vec![Vec::new(); nets.len()],
        bend,
        remaining: budget,
    };
    g.weight = (g.w + g.height).min(2048) as i32 * SURFACE_STEP;
    let result = search.visit(g, routes, 8);
    (g.weight, g.bend) = old;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state(g: &Grid) -> Vec<(i32, i32, bool)> {
        g.slots
            .iter()
            .map(|s| (s.usage, s.history, s.blocked))
            .collect()
    }
    fn crossing() -> (Grid, [Net; 2], Vec<Route>) {
        let mut g = Grid::new(13, 13, false);
        let nets = [
            Net::Belt(6 * 13 + 1, 1, 6 * 13 + 11, 1),
            Net::Belt(13 + 6, 2, 11 * 13 + 6, 2),
        ];
        let mut paths = Vec::new();
        for n in &nets {
            let Net::Belt(a, d, b, e) = *n else {
                unreachable!()
            };
            g.slots[a].blocked = true;
            g.slots[b].blocked = true;
            paths.push(g.connect(a, d, b, e, None).unwrap());
        }
        for p in &paths {
            claim(&mut g, p, 1);
        }
        assert!(g.slots.iter().any(|s| s.usage == 2));
        (g, nets, paths)
    }
    #[test]
    fn a_crossing_can_reroute_one_of_the_two_approaches() {
        let (mut g, nets, mut paths) = crossing();
        let mut held = Vec::new();
        let mut active = nets.to_vec();
        let before = state(&g);
        let snap = Snapshot::new(&g, &paths, &held, &active);
        assert!(resolve(&mut g, &nets, &[None, None], &mut paths, 9, 16));
        assert!(g.slots.iter().all(|s| s.usage <= 1));
        snap.restore(&mut g, &mut paths, &mut held, &mut active);
        assert_eq!(state(&g), before);
    }
    #[test]
    fn failed_branches_restore_the_entire_live_assignment() {
        let (mut g, nets, mut paths) = crossing();
        for s in &mut g.slots {
            if s.usage == 0 {
                s.blocked = true;
            }
        }
        let before = state(&g);
        let lines = paths
            .iter()
            .map(|r| r.resources.clone())
            .collect::<Vec<_>>();
        assert!(!resolve(&mut g, &nets, &[None, None], &mut paths, 9, 16));
        assert_eq!(state(&g), before);
        assert_eq!(
            lines,
            paths
                .iter()
                .map(|r| r.resources.clone())
                .collect::<Vec<_>>()
        );
    }
}
