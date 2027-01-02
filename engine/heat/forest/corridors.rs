//! The cost of a thermal crossing is shared by all heat pipes above one
//! underground belt. Reassign their contact demands together so that a
//! complete material corridor can return to the heated surface.
use super::*;
use crate::heat::{bootstrap, boundary::buried_supply};

impl Grid {
    pub(super) fn components(&self, f: &Forest) -> usize {
        let mut visited = vec![false; f.depth.len()];
        let mut stack = Vec::new();
        let mut count = 0;
        for &root in &self.sockets {
            if visited[root] || f.depth[root] == 0 {
                continue;
            }
            count += 1;
            stack.push(root);
            visited[root] = true;
            while let Some(i) = stack.pop() {
                for &j in &self.tiles[i].edges {
                    if !visited[j] && f.depth[j] > 0 {
                        visited[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        count
    }

    /// The first refill and the first lift from an external fuel port
    /// have to thaw while the network still runs on its initial stock.
    fn refill(&self, b: &Board, size: P, f: &Forest) -> Vec<(Vec<usize>, usize)> {
        let contacts = |e: &Entity| {
            e.contact()
                .filter(|p| p.inside(size))
                .map(|p| p.index(size.0))
                .collect::<Vec<_>>()
        };
        let distance = |e: &Entity| {
            if data().heat_watts.get(&e.name).is_none_or(|&v| v <= 0.)
                || e.contact()
                    .any(|q| b.get(q).is_some_and(|t| t.name == TOWER))
            {
                return 0;
            }
            contacts(e)
                .iter()
                .map(|&i| f.depth[i])
                .filter(|&d| d != 0)
                .min()
                .unwrap_or(0)
        };
        let mut protected = bootstrap::chain(b, distance)
            .map(|c| c.devices)
            .unwrap_or_default();
        for arm in b.entities.iter().filter(|e| e.name == "burner-inserter") {
            let pickup = arm.pos.step(arm.d, 1);
            if let Some(feed) = buried_supply(b, pickup) {
                protected.extend([b.occ[&pickup], b.occ[&feed.step(E, 1)]]);
            }
        }
        protected
            .into_iter()
            .filter_map(|i| {
                let e = &b.entities[i];
                let max = distance(e);
                (max > 0).then(|| (contacts(e), max))
            })
            .collect()
    }

    pub(super) fn corridors(&mut self, b: &Board, size: P, best: &mut Forest) {
        let mut runs = Vec::new();
        for t in &b.tunnels {
            if t.layer == 3
                || b.filters_lanes(t)
                || t.inside().any(|p| {
                    self.tiles[p.index(size.0)].fixed
                        || b.get(p).is_some_and(|e| e.name != HEAT)
                        || crossings::sidefeed(b, p, t.d)
                })
            {
                continue;
            }
            let sites = t.inside().map(|p| p.index(size.0)).collect::<Vec<_>>();
            let crossings = sites.iter().filter(|&&i| best.depth[i] > 0).count();
            if crossings == 0 {
                continue;
            }
            let on_edge = t
                .inside()
                .all(|p| square(p, 3).any(|q| q.inside(size) && self.tiles[q.index(size.0)].fixed));
            runs.push((!on_edge, crossings, Reverse(sites.len()), sites));
        }
        if runs.is_empty() || best.cover.contains(&0) {
            return;
        }
        runs.sort_unstable();
        let guard = self.refill(b, size, best);
        let mut work = Growth::new(self.tiles.len());
        let mut groups = self.components(best);
        let mut pipes = best.score().1;
        let mut remaining = Vec::new();
        self.limit = best.score().2;
        for (_, _, _, sites) in runs {
            if sites.iter().all(|&i| best.depth[i] == 0) {
                continue;
            }
            let mut active = best.depth.iter().map(|&d| d > 0).collect::<Vec<_>>();
            let mut previous = Vec::new();
            for &i in &sites {
                previous.push(self.lower[i]);
                self.lower[i] = 0;
                active[i] = false;
            }
            let mut trial = self.connected(&active);
            let covered = self
                .tiles
                .iter()
                .enumerate()
                .all(|(i, t)| !t.fixed || trial.depth[i] > 0);
            if covered {
                remaining.clear();
                remaining.extend((0..trial.cover.len()).filter(|&g| trial.cover[g] == 0));
                if self
                    .extend(&mut trial, &remaining, 1, 8, &mut work)
                    .is_some()
                {
                    self.prune(&mut trial);
                    let (_, count, peak, _) = trial.score();
                    if count <= pipes
                        && peak <= self.limit
                        && !trial.cover.contains(&0)
                        && guard.iter().all(|(sites, limit)| {
                            sites
                                .iter()
                                .any(|&i| trial.depth[i] > 0 && trial.depth[i] <= *limit)
                        })
                    {
                        let next = self.components(&trial);
                        if next <= groups {
                            *best = trial;
                            pipes = count;
                            groups = next;
                            continue;
                        }
                    }
                }
            }
            for (i, lower) in sites.into_iter().zip(previous) {
                self.lower[i] = lower;
            }
        }
    }
}
