//! A loader may slide along its interface. Keep the direction at the first
//! unchanged contact so a two-lane belt still feeds the same lanes.
use super::*;

struct Shift {
    port: P,
    slot: P,
    cleared: BTreeSet<P>,
    ground: Vec<P>,
    kind: &'static str,
}

fn upstream(b: &Board, p: P) -> Option<u8> {
    let mut dirs = DIRS.into_iter().filter(|&d| feeds(b, p.step(d, -1), d));
    let d = dirs.next()?;
    dirs.next().is_none().then_some(d)
}

fn bend(b: &Board, p: P, d: u8) -> bool {
    b.get(p).is_some_and(|e| e.name.ends_with("transport-belt"))
        && upstream(b, p).is_some_and(|incoming| incoming % 2 != d % 2)
}

pub(crate) fn curved_meter(b: &Board) -> Option<P> {
    b.ports.iter().find_map(|&(p, _, out)| {
        let e = b.get(p)?;
        let belt = p.step(e.d, -1);
        (out && e.name == LOAD && bend(b, belt, e.d)).then_some(belt)
    })
}

fn project(origin: P, p: P, d: u8) -> P {
    if d == E || d == W {
        P(origin.0, p.1)
    } else {
        P(p.0, origin.1)
    }
}

impl Shift {
    fn find(b: &Board, contacts: &Contacts, port: P, out: bool) -> Option<Self> {
        let loader = b.get(port)?;
        if loader.name != LOAD
            || contacts.fixed.contains(&port)
            || loader.attrs.get("control_behavior").is_some()
            || loader.attrs["type"] != if out { "input" } else { "output" }
        {
            return None;
        }
        if !out
            && b.ports.iter().any(|&(q, _, side)| {
                !side && q != port && b.get(q).is_some_and(|other| other.cargo == loader.cargo)
            })
        {
            return None;
        }
        let d = loader.d;
        let step = if out { -1 } else { 1 };
        let first = b.get(port.step(d, step))?;
        let kind = tier(&first.name)?;
        let mut cleared = BTreeSet::new();
        let mut p = port;
        let mut best = None;
        let mut saving = 0;
        loop {
            let travel = if out {
                if p == port {
                    d
                } else if let Some(v) = upstream(b, p) {
                    v
                } else {
                    break;
                }
            } else {
                b.get(p)?.d
            };
            let next = p.step(travel, step);
            let Some(e) = b.get(next) else { break };
            if out && !feeds(b, next, travel) || !out && !receive(b, next, travel) {
                break;
            }
            let slot = project(port, next, d);
            let dist = slot.distance(next);
            if travel == d
                && slot != port
                && dist > 0
                && !(out && dist == 1 && bend(b, next, d))
                && slot.step(d, step * dist) == next
                && cleared.len() + 1 > dist as usize + saving
            {
                let ground = (1..dist)
                    .map(|i| slot.step(d, step * i))
                    .collect::<Vec<_>>();
                if Self::clear(b, contacts, slot, &cleared, &ground, d) {
                    saving = cleared.len() + 1 - dist as usize;
                    best = Some(Self {
                        port,
                        slot,
                        cleared: cleared.clone(),
                        ground,
                        kind,
                    });
                }
            }
            if contacts.fixed.contains(&next) || e.name != kind || !cleared.insert(next) {
                break;
            }
            p = next;
        }
        best
    }

    fn clear(
        b: &Board,
        contacts: &Contacts,
        slot: P,
        cleared: &BTreeSet<P>,
        ground: &[P],
        d: u8,
    ) -> bool {
        if b.get(slot).is_some() || contacts.fixed.contains(&slot) {
            return false;
        }
        for p in std::iter::once(&slot).chain(ground) {
            if contacts.fixed.contains(p) || b.get(*p).is_some() && !cleared.contains(p) {
                return false;
            }
            for side in [(d + 1) % 4, (d + 3) % 4] {
                let q = p.step(side, -1);
                if !cleared.contains(&q) && feeds(b, q, side) {
                    return false;
                }
            }
        }
        // A valid underground crossing must retain a surface obstruction.
        !b.tunnels.iter().filter(|t| t.layer != 3).any(|t| {
            t.inside().any(|p| cleared.contains(&p))
                && !t
                    .inside()
                    .any(|p| ground.contains(&p) || b.get(p).is_some() && !cleared.contains(&p))
        })
    }

    fn apply(self, b: &mut Board, index: usize) -> usize {
        let saving = self.cleared.len() - self.ground.len();
        let mut cargo = BTreeSet::new();
        for &p in &self.cleared {
            cargo.extend(b.get(p).unwrap().cargo.iter().cloned());
        }
        let d = b.get(self.port).unwrap().d;
        move_port(b, index, self.slot);
        b.remove_unwired(&self.cleared);
        for p in self.ground {
            let id = b
                .add(self.kind, p, d, serde_json::json!({}))
                .expect("cleared straight path");
            b.entities[id].cargo.extend(cargo.iter().cloned());
        }
        saving
    }
}

fn move_port(b: &mut Board, index: usize, to: P) {
    let from = b.ports[index].0;
    let id = b.occ.remove(&from).unwrap();
    b.entities[id].pos = to;
    b.occ.insert(to, id);
    b.ports[index].0 = to;
    if let Some(rate) = b.feeder_load.remove(&from) {
        b.feeder_load.insert(to, rate);
    }
}

// All interfaces on a side must move together. A column can disappear only
// when its entire footprint consists of independent straight extensions.
fn trim(b: &mut Board, contacts: &Contacts, out: bool) -> usize {
    let (lo, hi) = b.bounds();
    let edge = if out { hi.0 - 1 } else { lo.0 };
    let inward = if out { W } else { E };
    let mut ports = Vec::new();
    for (i, &(p, _, side)) in b.ports.iter().enumerate() {
        if side != out {
            continue;
        }
        if p.0 != edge
            || contacts.fixed.contains(&p)
            || !b.get(p).is_some_and(|e| {
                e.name == LOAD && e.d == E && e.attrs.get("control_behavior").is_none()
            })
        {
            return 0;
        }
        ports.push((i, p));
    }
    if ports.is_empty()
        || (lo.1..hi.1)
            .filter(|&y| b.get(P(edge, y)).is_some())
            .count()
            != ports.len()
    {
        return 0;
    }
    let mut cleared = BTreeSet::new();
    let mut depth = 0;
    for n in 1..hi.0 - lo.0 - 1 {
        let x = P(edge, 0).step(inward, n).0;
        let clear = ports.iter().all(|&(_, p)| {
            let q = p.step(inward, n);
            // A loader directly on a side merge changes its lane timing. Keep
            // the first straight segment after that merge as a discharge buffer.
            let prev = q.step(W, 1);
            let merge = out
                && !b.get(prev).is_some_and(|e| {
                    e.name.ends_with("transport-belt") && upstream(b, prev) == Some(E)
                        || e.name.ends_with("underground-belt") && e.attrs["type"] == "output"
                });
            !merge
                && !contacts.fixed.contains(&q)
                && b.get(q).is_some_and(|e| {
                    e.name.ends_with("transport-belt")
                        && e.d == E
                        && if out {
                            upstream(b, q) == Some(E)
                        } else {
                            receive(b, q.step(E, 1), E)
                        }
                })
        });
        if !clear || (lo.1..hi.1).filter(|&y| b.get(P(x, y)).is_some()).count() != ports.len() {
            break;
        }
        depth = n;
        cleared.extend(ports.iter().map(|&(_, p)| p.step(inward, n)));
    }
    if depth == 0 || b.entities.len() == b.ports.len() + cleared.len() {
        return 0;
    }
    b.remove_unwired(&cleared);
    for (i, p) in ports {
        move_port(b, i, p.step(inward, depth));
    }
    cleared.len()
}

pub(crate) fn align(b: &mut Board) -> usize {
    if !b
        .ports
        .iter()
        .any(|&(p, _, _)| b.get(p).is_some_and(|e| e.name == LOAD))
    {
        return 0;
    }
    let contacts = Contacts::new(b);
    let mut saved = 0;
    for i in 0..b.ports.len() {
        let (port, _, out) = b.ports[i];
        if let Some(edit) = Shift::find(b, &contacts, port, out) {
            saved += edit.apply(b, i);
        }
    }
    saved
}

pub(crate) fn trim_edges(b: &mut Board) -> usize {
    let contacts = Contacts::new(b);
    trim(b, &contacts, false) + trim(b, &contacts, true)
}
