//! Plan from the external mouth through the straight part of the material
//! path. A state is the next tile to serve. Edges are surface steps or
//! complete underground spans of the installed tier.
use super::*;

#[derive(Default)]
pub(super) struct Contacts {
    fixed: BTreeSet<P>,
}

impl Contacts {
    pub(super) fn new(b: &Board) -> Self {
        let mut fixed = BTreeSet::new();
        for &[a, _, z, _] in &b.wires {
            fixed.extend([b.entities[a - 1].pos, b.entities[z - 1].pos]);
        }
        for e in &b.entities {
            if let Some(h) = e.stroke() {
                fixed.extend([h.pickup.tile, h.drop.tile]);
            }
            if let Some(point) = e.ejection() {
                fixed.insert(point.tile);
            }
            if !e.attrs["control_behavior"].is_null() {
                fixed.insert(e.pos);
            }
        }
        fixed.extend(b.faces.iter().map(|(p, _, _)| *p));
        Self { fixed }
    }
}

#[derive(Clone, Copy)]
struct Site {
    surface: bool,
    mouth: bool,
    obstacle: bool,
    barrier: bool,
    routed: bool,
    heat: Option<P>,
}

struct Run {
    origin: P,
    inward: u8,
    layer: usize,
    sites: Vec<Site>,
}

impl Run {
    fn point(&self, index: usize) -> P {
        self.origin.step(self.inward, index as i32)
    }

    fn side_contact(&self, b: &Board, p: P) -> bool {
        [N, S].into_iter().any(|d| {
            let q = p.step(d, 1);
            if self.layer == 3 {
                b.get(q).is_some_and(|e| {
                    crate::pipeline::faces(e, d ^ 2)
                        || e.size != P(1, 1)
                            && !matches!(e.name.as_str(), TOWER | BEACON)
                            && (b.openings.contains_key(&p) || e.recipe.is_empty())
                })
            } else {
                b.feeds_belt(q, d ^ 2)
            }
        })
    }

    // A buried interval can have occupied tiles on its surface. Only its
    // original endpoints and the in-line ground tiles belong to this path.
    fn push(&mut self, b: &Board, contacts: &Contacts, routed: bool) {
        let i = self.sites.len();
        let p = self.point(i);
        let occupant = b.get(p).filter(|_| !routed);
        let side = self.side_contact(b, p);
        let obstacle = i == 1 || occupant.is_some();
        let free = !obstacle
            && (!contacts.fixed.contains(&p) || i == 2 && !routed)
            && !b.reserved.contains(&p);
        let warm = i <= 2
            || routed
            || square(p, 3).any(|q| {
                b.get(q)
                    .is_some_and(|e| matches!(e.name.as_str(), HEAT | TOWER))
            });
        let heat = if !warm && free {
            [N, S].into_iter().map(|d| p.step(d, 1)).find(|q| {
                b.get(*q).is_none()
                    && !contacts.fixed.contains(q)
                    && !b.reserved.contains(q)
                    && !b.heat_clearance.contains(q)
                    && !b.openings.contains_key(q)
                    && q.neighbors().into_iter().any(|n| {
                        b.get(n).is_some_and(|e| {
                            e.name == HEAT
                                || e.name == TOWER
                                    && crate::geometry::heating_sockets()
                                        .any(|(x, y, _)| e.pos + P(x, y) == *q)
                        })
                    })
            })
        } else {
            None
        };
        let usable = free && (warm || heat.is_some());
        let barrier = b
            .tunnel_barriers
            .get(&p)
            .is_some_and(|bits| bits & (1 << self.layer) != 0)
            || occupant.is_some_and(|e| {
                e.d % 2 == E % 2
                    && (self.layer == 3 && e.name == "pipe-to-ground"
                        || BeltTier::by_layer(self.layer).is_some_and(|t| e.name == t.underground))
            });
        self.sites.push(Site {
            surface: i > 1 && usable && !side,
            mouth: usable && (!side || self.layer == 3),
            heat,
            obstacle,
            barrier,
            routed,
        });
    }

    fn scan(&mut self, b: &Board, contacts: &Contacts, start: P, regrade: bool) {
        while self.point(self.sites.len()) != start {
            self.push(b, contacts, false);
        }
        // A hand taking directly from the fixture keeps its pickup tile.
        if contacts.fixed.contains(&start.step(self.inward, -1)) {
            return;
        }
        let mut end = self.sites.len();
        while let Some(e) = b.get(self.point(self.sites.len())) {
            let p = self.point(self.sites.len());
            if contacts.fixed.contains(&p) || e.size != P(1, 1) {
                break;
            }
            // Before the first tap all cargo has already passed through
            // the same external tier. A faster in-line belt adds no flow.
            let tier = BeltTier::by_name(&e.name).filter(|t| {
                t.layer == self.layer
                    || regrade
                        && BeltTier::by_layer(self.layer).is_some_and(|side| {
                            data().belts[side.key].speed <= data().belts[t.key].speed
                        })
            });
            if self.layer == 3 && e.name == "pipe"
                || tier.is_some_and(|t| e.name == t.ground && e.d == E)
            {
                if self.side_contact(b, p) {
                    break;
                }
                self.push(b, contacts, true);
                end = end.max(3);
                continue;
            }
            if self.layer != 3 && tier.is_none() {
                break;
            }
            let Some(t) = b
                .tunnels
                .iter()
                .find(|t| t.layer == tier.map_or(3, |t| t.layer) && (t.a == p || t.b == p))
            else {
                break;
            };
            let far = if t.a == p { t.b } else { t.a };
            if far != p.step(self.inward, p.distance(far))
                || contacts.fixed.contains(&far)
                || self.layer != 3
                    && (t.d != E || self.side_contact(b, p) || self.side_contact(b, far))
            {
                break;
            }
            self.push(b, contacts, true);
            while self.point(self.sites.len()) != far {
                self.push(b, contacts, false);
            }
            self.push(b, contacts, true);
            end = self.sites.len();
        }
        // A surface suffix beyond the final crossing stays in place.
        self.sites.truncate(end);
    }

    fn solve(&self) -> Answer<Vec<usize>> {
        let reach = if self.layer == 3 {
            data().pipe_reach
        } else {
            BeltTier::by_layer(self.layer)
                .ok_or("地下带等级缺失")?
                .reach()
        } as usize;
        let n = self.sites.len();
        let mut best = vec![None; n + 1];
        best[n] = Some((0usize, 0usize, 0usize, 0usize, n));
        for i in (0..n).rev() {
            let here = self.sites[i];
            if here.surface {
                if let Some((pairs, pads, items, edits, _)) = best[i + 1] {
                    best[i] = Some((
                        pairs,
                        pads + usize::from(here.heat.is_some()),
                        items + 1,
                        edits + usize::from(!here.routed),
                        i + 1,
                    ));
                }
            }
            if !here.mouth {
                continue;
            }
            let mut crosses = false;
            for j in i + 1..n.min(i + reach + 1) {
                let at = self.sites[j];
                if j > i + 1 && at.mouth && (crosses || self.layer == 3) {
                    if let Some((pairs, pads, items, edits, _)) = best[j + 1] {
                        let cost = (
                            pairs + 1,
                            pads + usize::from(here.heat.is_some())
                                + usize::from(at.heat.is_some()),
                            items + 2,
                            edits + usize::from(!here.routed) + usize::from(!at.routed),
                            j + 1,
                        );
                        if best[i].is_none_or(|old| cost < old) {
                            best[i] = Some(cost);
                        }
                    }
                }
                if at.barrier {
                    break;
                }
                crosses |= at.obstacle;
            }
        }
        let mut steps = Vec::new();
        let mut i = 0;
        while i < n {
            let (_, _, _, _, next) = best[i].ok_or("物料接口没有可用的地下跨越路径")?;
            steps.push(next);
            i = next;
        }
        Ok(steps)
    }

    fn install(&self, b: &mut Board, cargo: &[String], steps: &[usize]) -> Answer<()> {
        let remove = self
            .sites
            .iter()
            .enumerate()
            .filter(|(_, s)| s.routed)
            .map(|(i, _)| self.point(i))
            .collect::<BTreeSet<_>>();
        b.remove_unwired(&remove);
        b.tunnels.retain(|t| !remove.contains(&t.a));
        for ps in b.pipes.values_mut().chain(b.terminals.values_mut()) {
            ps.retain(|p| !remove.contains(p));
        }
        let mut i = 0;
        for &next in steps {
            let a = self.point(i);
            let z = self.point(next - 1);
            if a == z {
                let (name, d) =
                    BeltTier::by_layer(self.layer).map_or(("pipe", N), |t| (t.ground, E));
                b.add(name, a, d, json!({}))?;
            } else {
                let (from, to) = if self.inward == E { (a, z) } else { (z, a) };
                b.installed_span(from, to, E, self.layer)?;
            }
            for j in [i, next - 1].into_iter().take(if a == z { 1 } else { 2 }) {
                let p = self.point(j);
                if let Some(q) = self.sites[j].heat {
                    if !square(p, 3).any(|v| {
                        b.get(v)
                            .is_some_and(|e| matches!(e.name.as_str(), HEAT | TOWER))
                    }) {
                        b.add(HEAT, q, N, json!({}))?;
                    }
                }
                for item in cargo {
                    b.tag(p, item);
                    if self.layer == 3 {
                        b.pipes.entry(item.clone()).or_default().push(p);
                        if a == z {
                            b.terminals.entry(item.clone()).or_default().push(p);
                        }
                    }
                }
            }
            i = next;
        }
        Ok(())
    }
}

pub(super) fn cross(
    b: &mut Board,
    plan: &Plan,
    contacts: &Contacts,
    p: P,
    out: bool,
    fluid: bool,
    extra: i32,
) -> Answer<()> {
    let inward = if out { W } else { E };
    let origin = p.step(inward, -extra - 1);
    let endpoint = origin.step(inward, -1);
    let fixture = b.get(p).ok_or("缺少物料口")?;
    let cargo = fixture.cargo.clone();
    let layer = if fluid {
        3
    } else if out {
        plan.belts.output.belt().layer
    } else {
        plan.belts.input.belt().layer
    };
    if !fixture.attrs["control_behavior"].is_null() {
        return Err("接入点带有独立的电路控制".into());
    }
    slide(b, p, endpoint)?;
    for regrade in [true, false] {
        let mut run = Run {
            origin,
            inward,
            layer,
            sites: Vec::new(),
        };
        run.scan(b, contacts, p.step(inward, 1), regrade);
        if let Ok(steps) = run.solve() {
            return run.install(b, &cargo, &steps);
        }
        if fluid {
            break;
        }
    }
    Err("进出料路径无法穿过热管外框".into())
}
