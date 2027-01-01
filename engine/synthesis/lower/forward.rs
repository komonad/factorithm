//! Continue a mixed input past one row to supply another. The two materials
//! keep their own pickup lanes from the common inlet to the final consumer.
use super::*;

/// A pooled feed can combine several producer rows. An individual
/// feed needs one producer row capable of the full continuing load.
fn supplies(plan: &Plan, policy: &Policy, name: &str, rate: f64) -> bool {
    provider(plan, name).is_some_and(|step| {
        policy.pooled_buses || rows::select(plan, policy, step, name, rate).is_some()
    })
}

struct Tap {
    owner: usize,
    ports: [usize; 2],
    start: Pin,
    tail: Option<(Pin, f64)>,
    rows: usize,
}

struct Continuation<'a> {
    span: i32,
    src: &'a Tap,
    dst: &'a Tap,
    exit: Pin,
    cap: f64,
    names: &'a [String; 2],
}

fn tail(cell: &Cell, start: Pin) -> Option<(Pin, f64)> {
    let b = &cell.board;
    let mut p = start.p;
    let mut cap = cell
        .inputs
        .iter()
        .filter(|f| f.pin.p == start.p)
        .map(|f| data().belt_rate(&f.name))
        .fold(240f64, f64::min);
    let secondary = cap * crate::inserters::tiers().auxiliary_fraction();
    let mut seen = BTreeSet::new();
    let mut touched = false;
    while seen.insert(p) {
        let e = b.get(p)?;
        if !e.name.ends_with("belt") || e.d != start.d {
            return None;
        }
        if e.name.starts_with("express-") {
            cap = cap.min(secondary)
        }
        for q in p.neighbors() {
            if let Some(arm) = b.get(q).filter(|u| u.name.ends_with("inserter")) {
                if q.step(arm.d, -1) == p {
                    return None;
                }
                touched |= q.step(arm.d, 1) == p;
            }
        }
        if e.attrs["type"] == "input" {
            p = b.tunnels.iter().find(|t| t.a == p && t.d == e.d)?.b;
            continue;
        }
        let end = Pin::new(p, e.d);
        let next = b.get(end.next());
        if next.is_none_or(|z| z.attrs["type"] == "output") {
            return (touched && cell.outputs.iter().all(|o| o.pin.p != p)).then_some((end, cap));
        }
        p = end.next();
    }
    None
}

impl Builder {
    fn taps(&self, k: &str, plan: &Plan) -> BTreeMap<[String; 2], Vec<Tap>> {
        let mut pairs = BTreeMap::<[String; 2], Vec<Tap>>::new();
        for (owner, block) in self.g.blocks.iter().enumerate() {
            let cell = &block.cell;
            if block.kind != "row" || !cell.board.wires.is_empty() {
                continue;
            }
            for (i, one) in cell.inputs.iter().enumerate() {
                if one.name != k || block.full.contains(&i) {
                    continue;
                }
                for (j, two) in cell.inputs.iter().enumerate() {
                    if i == j
                        || two.name == k
                        || two.pin.p != one.pin.p
                        || two.pin.d != (one.pin.d + 2) % 4
                        || block.full.contains(&j)
                        || plan.inputs_s.contains_key(&two.name)
                        || !self
                            .pending
                            .get(&two.name)
                            .is_some_and(|v| v.contains(&Endpoint { owner, port: j }))
                    {
                        continue;
                    }
                    let Some(e) = cell.board.get(one.pin.p) else {
                        continue;
                    };
                    if !e.name.ends_with("transport-belt") || e.d % 2 == one.pin.d % 2 {
                        continue;
                    }
                    let ports = if one.name < two.name { [i, j] } else { [j, i] };
                    let names = ports.map(|p| cell.inputs[p].name.clone());
                    let start = Pin::new(one.pin.p, e.d);
                    pairs.entry(names).or_default().push(Tap {
                        owner,
                        ports,
                        start,
                        tail: tail(cell, start),
                        rows: block.details["pair_bus"][0]["rows"].as_u64().unwrap_or(1) as usize,
                    });
                }
            }
        }
        pairs
    }

    fn forward(&mut self, src: &Tap, dst: &Tap, tail: Pin, capacity: f64, keys: &[String; 2]) {
        let rates = dst
            .ports
            .map(|i| self.g.blocks[dst.owner].cell.inputs[i].rate);
        let amount = rates.iter().sum();
        let label = keys.join("|");
        let depth = self.g.blocks[dst.owner].details["pair_bus"][0]["rows"]
            .as_u64()
            .unwrap_or(1)
            + 1;
        let lead = &mut self.g.blocks[src.owner];
        let port = lead.cell.outputs.len();
        let needs = [0, 1].map(|i| {
            let input = &mut lead.cell.inputs[src.ports[i]];
            input.rate += rates[i];
            input.rate
        });
        lead.cell.board.reserved.remove(&tail.next());
        lead.outlet(&label, amount, tail);
        lead.details["pair_bus"] = json!([{"rows":depth,"items":keys,"requested_s":needs,"forwarded_s":rates,"capacity_s":capacity}]);
        let mut removed = dst.ports;
        removed.sort_unstable();
        let remap = |i: usize| i - removed.iter().filter(|&&r| r < i).count();
        let other = &mut self.g.blocks[dst.owner];
        for &p in removed.iter().rev() {
            other.cell.inputs.remove(p);
        }
        other.full = other.full.iter().copied().map(remap).collect();
        for entries in self.pending.values_mut() {
            entries.retain_mut(|z| {
                if z.owner != dst.owner {
                    return true;
                }
                if removed.contains(&z.port) {
                    return false;
                }
                z.port = remap(z.port);
                true
            });
        }
        for (_, z) in &mut self.g.edges {
            if z.owner == dst.owner {
                z.port = remap(z.port);
            }
        }
        let end = Endpoint {
            owner: dst.owner,
            port: other.cell.inputs.len(),
        };
        other.inlet(&label, amount, dst.start, true);
        self.g.edges.push((
            Endpoint {
                owner: src.owner,
                port,
            },
            end,
        ));
    }

    /// Reserve one lane per material over the entire path. A downstream
    /// request increases the load on every upstream segment. Rewriting from
    /// the tail towards the source propagates this demand exactly once.
    fn through_rows(
        &mut self,
        keys: &[String; 2],
        taps: &[Tap],
        plan: &Plan,
        policy: &Policy,
    ) -> bool {
        if taps.len() < 2 {
            return false;
        }
        let owner = |i: usize| taps[i].owner;
        let consumers = |i: usize| {
            self.g
                .edges
                .iter()
                .filter(|(a, _)| a.owner == owner(i))
                .map(|(_, z)| z.owner)
                .collect::<BTreeSet<_>>()
        };
        let adjacent = (0..taps.len()).map(consumers).collect::<Vec<_>>();
        let feasible = |order: &[usize]| {
            let mut total = [0.; 2];
            for &i in order.iter().rev() {
                let tap = &taps[i];
                let capacity = tap.tail.map_or(f64::INFINITY, |(_, q)| q * 0.5);
                for (lane, name) in keys.iter().enumerate() {
                    total[lane] += self.g.blocks[tap.owner].cell.inputs[tap.ports[lane]].rate;
                    if total[lane]
                        > policy.lane.min(capacity).min(data().belt_rate(name) / 2.) + EPS
                    {
                        return false;
                    }
                }
            }
            keys.iter()
                .zip(total)
                .all(|(k, rate)| supplies(plan, policy, k, rate))
        };
        let mut best = Vec::new();
        let mut merit = (0, 0, 0);
        for (id, tap) in taps.iter().enumerate().take(32) {
            if tap.tail.is_none() {
                continue;
            }
            let mut order = vec![id];
            let mut common = 0;
            let mut span = 0;
            while order.len() < policy.bus_rows {
                let i = *order.last().unwrap();
                let Some((exit, _)) = taps[i].tail else { break };
                let mut options = (0..taps.len())
                    .filter(|&j| {
                        let t = &taps[j];
                        order.len() + t.rows <= policy.bus_rows
                            && !order.iter().any(|&o| owner(o) == t.owner)
                            && self.g.blocks[t.owner]
                                .cell
                                .board
                                .get(t.start.before())
                                .is_none()
                    })
                    .collect::<Vec<_>>();
                options.sort_by_key(|&j| {
                    (
                        adjacent[i].is_disjoint(&adjacent[j]),
                        self.g.blocks[owner(i)].cell.step != self.g.blocks[owner(j)].cell.step,
                        self.g.blocks[owner(i)]
                            .cell
                            .size
                            .0
                            .abs_diff(self.g.blocks[owner(j)].cell.size.0),
                        j,
                    )
                });
                let Some(j) = options.into_iter().find(|&j| {
                    order.push(j);
                    let ok = feasible(&order);
                    order.pop();
                    ok
                }) else {
                    break;
                };
                order.push(j);
                common += usize::from(!adjacent[i].is_disjoint(&adjacent[j]));
                span += exit.p.distance(taps[i].start.p);
            }
            let score = (order.len(), common, span);
            if order.len() > 1 && score > merit {
                merit = score;
                best = order;
            }
        }
        for edge in best.windows(2).rev() {
            let src = &taps[edge[0]];
            let (exit, cap) = src.tail.unwrap();
            self.forward(src, &taps[edge[1]], exit, cap, keys);
        }
        !best.is_empty()
    }

    pub(super) fn pair_bus(&mut self, k: &str, plan: &Plan, policy: &Policy) {
        if !policy.pair_bus || !policy.side_ports || policy.bus_rows < 2 {
            return;
        }
        loop {
            let pairs = self.taps(k, plan);
            if policy.bus_rows > 2
                && pairs
                    .iter()
                    .any(|(names, taps)| self.through_rows(names, taps, plan, policy))
            {
                continue;
            }
            let mut pick: Option<Continuation> = None;
            for (names, taps) in &pairs {
                for src in taps {
                    let Some((exit, cap)) = src.tail else {
                        continue;
                    };
                    let span = src.start.p.distance(exit.p).min(40);
                    if pick.as_ref().is_some_and(|p| p.span >= span) {
                        continue;
                    }
                    for dst in taps {
                        if src.owner == dst.owner
                            || src.rows + dst.rows > policy.bus_rows
                            || self.g.blocks[dst.owner]
                                .cell
                                .board
                                .get(dst.start.before())
                                .is_some()
                        {
                            continue;
                        }
                        if (0..2).any(|i| {
                            let rate = [src, dst]
                                .iter()
                                .map(|t| self.g.blocks[t.owner].cell.inputs[t.ports[i]].rate)
                                .sum::<f64>();
                            let item = &names[i];
                            rate > policy.lane.min(cap * 0.5).min(data().belt_rate(item) * 0.5)
                                + EPS
                                || !supplies(plan, policy, item, rate)
                        }) {
                            continue;
                        }
                        pick = Some(Continuation {
                            span,
                            src,
                            dst,
                            exit,
                            cap,
                            names,
                        });
                        break;
                    }
                }
            }
            let Some(p) = pick else {
                break;
            };
            self.forward(p.src, p.dst, p.exit, p.cap, p.names);
        }
    }
}
