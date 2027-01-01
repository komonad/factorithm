//! A straight, single-commodity arm face can exchange its open and closed
//! ends. Follow the named tunnel pairs, leaving interleaved belts intact.
use super::*;
mod weaving;
use weaving::Weave;
#[cfg(test)]
mod tests;

#[derive(Clone)]
struct Face {
    line: Vec<P>,
    hands: Vec<usize>,
}

struct Index {
    tunnel: BTreeMap<P, usize>,
    protected: BTreeSet<P>,
    hands: BTreeMap<P, Vec<(usize, bool)>>,
}

impl Index {
    fn new(b: &Board) -> Self {
        let mut protected = BTreeSet::new();
        for &[a, _, z, _] in &b.wires {
            for id in [a, z] {
                protected.extend(b.entities[id - 1].tiles());
            }
        }
        for tail in &b.tails {
            protected.extend(tail.channel());
            protected.insert(tail.drop);
        }
        for &(p, _, _) in &b.ports {
            protected.insert(p);
        }
        let mut tunnel = BTreeMap::new();
        for (i, t) in b.tunnels.iter().enumerate().filter(|(_, t)| t.layer != 3) {
            tunnel.insert(t.a, i);
            tunnel.insert(t.b, i);
        }
        let mut hands = BTreeMap::<_, Vec<_>>::new();
        for (i, e) in b.entities.iter().enumerate() {
            if let Some(s) = e.stroke() {
                for (p, drop) in [(s.pickup.tile, false), (s.drop.tile, true)] {
                    hands.entry(p).or_default().push((i, drop));
                }
            }
            if e.name == "recycler" {
                protected.insert(e.recycler_drop());
            }
        }
        Self {
            tunnel,
            protected,
            hands,
        }
    }

    fn face(&self, base: &Draft, index: usize, output: bool) -> Option<Face> {
        let link = &base.links[index];
        let pin = if output { link.from } else { link.to };
        if pin.arrivals != 0 || link.item.contains('|') {
            return None;
        }
        let b = &base.b;
        let level = BeltTier::by_name(&b.get(pin.p)?.name)?;
        let travel = if output { pin.d ^ 2 } else { pin.d };
        let mut p = pin.p;
        let mut line = Vec::new();
        let mut hands = Vec::new();
        loop {
            let e = b.get(p)?;
            if e.d != pin.d
                || (e.name != level.ground && e.name != level.underground)
                || e.attrs.get("control_behavior").is_some()
                || self.protected.contains(&p)
                || b.reserved.contains(&p)
                || e.cargo.len() != 1
                || e.cargo[0] != link.item
                || DIRS
                    .into_iter()
                    .any(|h| h != pin.d && access::feeds(b, p.step(h, -1), h))
            {
                return None;
            }
            line.push(p);
            for &(id, drop) in self.hands.get(&p).into_iter().flatten() {
                let hand = &b.entities[id];
                if drop != output || hand.d % 2 == pin.d % 2 || self.protected.contains(&hand.pos) {
                    return None;
                }
                hands.push(id);
            }
            if e.name == level.underground
                && e.attrs["type"] == if output { "output" } else { "input" }
            {
                let id = self.tunnel.get(&p).copied()?;
                let span = &b.tunnels[id];
                if span.d != pin.d {
                    return None;
                }
                p = if output { span.a } else { span.b };
            } else {
                p = p.step(travel, 1);
                if b.get(p)
                    .is_none_or(|e| BeltTier::component(&e.name).is_none() && e.name != LOAD)
                {
                    break;
                }
            }
        }
        if hands.is_empty()
            || !p.inside(base.size)
            || p.0 == 0
            || p.0 >= base.size.0 - 1
            || base.links.iter().enumerate().any(|(j, l)| {
                j != index
                    && (line.contains(&l.from.p)
                        || line.contains(&l.to.p)
                        || l.from.next() == p
                        || l.to.before() == p)
            })
        {
            return None;
        }
        Some(Face { line, hands })
    }
}

impl Face {
    fn flip(&self, b: &mut Board) {
        turn_line(b, &self.line);
    }
}

pub(crate) fn turn_line(b:&mut Board, line:&[P]) {
        for &p in line {
            let e = &mut b.entities[b.occ[&p]];
            e.d ^= 2;
            if e.name.ends_with("underground-belt") {
                e.attrs["type"] = if e.attrs["type"] == "input" {
                    json!("output")
                } else {
                    json!("input")
                };
            }
        }
        for t in b
            .tunnels
            .iter_mut()
            .filter(|t| t.layer != 3 && line.contains(&t.a))
        {
            std::mem::swap(&mut t.a, &mut t.b);
            t.d ^= 2;
        }
}

fn choose_ends(
    base: &Draft,
    receiving: Option<Face>,
    sending: Option<Face>,
    i: usize,
) -> Option<(i32, Option<Face>, Option<Face>)> {
    let l = &base.links[i];
    if l.item.contains('|') || l.from.arrivals != 0 || l.to.arrivals != 0 {
        return None;
    }
    let mut best = None;
    let initial = l.from.next().distance(l.to.before());
    let mut cost = initial;
    for (send, take) in [(true, false), (false, true), (true, true)] {
        let mut from = l.from;
        let mut to = l.to;
        if send {
            let Some(line) = &sending else { continue };
            from = Pin::new(*line.line.last()?, from.d ^ 2);
        }
        if take {
            let Some(line) = &receiving else { continue };
            to = Pin::new(*line.line.last()?, to.d ^ 2);
        }
        let n = from.next().distance(to.before());
        if n < cost
            && from.p != to.p
            && base.b.get(from.next()).is_none()
            && base.b.get(to.before()).is_none()
            && !(send && base.b.reserved.contains(&from.next()))
        {
            best = Some((send, take));
            cost = n;
        }
    }
    let (send, take) = best?;
    Some((
        initial - cost,
        sending.filter(|_| send),
        receiving.filter(|_| take),
    ))
}

/// Orient single-product collection lines while the approaches are
/// still free. Stop at observed tiles and at any shared lane or port.
/// Pin ownership must change before any junction is assigned a lane.
pub(crate) fn orient_outputs(base: &mut Draft, longest: bool) -> usize {
    let index = Index::new(&base.b);
    let mut changes = base.links.iter().enumerate().filter_map(|(i,_)| {
        let sender = index.face(base,i,true)?;
        let (gain,Some(face),_) = choose_ends(base,None,Some(sender),i)? else {return None;};
        Some((Reverse(gain),i,face))
    }).collect::<Vec<_>>();
    changes.sort_by_key(|(gain,i,_)|(*gain,*i));
    let mut changed = 0;
    let mut used=BTreeSet::new();
    for (_,i,face) in changes {
        let from=Pin::new(*face.line.last().unwrap(),base.links[i].from.d^2);
        if face.line.iter().any(|q|used.contains(q)) || used.contains(&from.next()) {
            continue;
        }
        face.flip(&mut base.b);
        used.extend(face.line);
        used.insert(from.next());
        base.links[i].from=from;
        changed+=1;
        if longest {break;}
    }
    changed
}

pub(crate) struct Change {
    from: Pin,
    to: Pin,
    send: Option<Face>,
    take: Option<Face>,
    item: String,
}

#[derive(Default)]
pub(crate) struct Options {
    pub changes: Vec<Change>,
    pub weaves: Vec<Weave>,
}

pub(crate) fn choices(base: &Draft) -> Options {
    let index = Index::new(&base.b);
    let contacts = (0..base.links.len())
        .map(|i| (index.face(base, i, false), index.face(base, i, true)))
        .collect::<Vec<_>>();
    let weaves = if crate::inserters::tiers().secondary().is_some() {
        weaving::alternatives(base, &contacts)
    } else {
        Vec::new()
    };
    let mut choices = base
        .links
        .iter()
        .enumerate()
        .filter_map(|(i, link)| {
            let (a, z) = contacts[i].clone();
            let (gain, send, take) = choose_ends(base, a, z, i)?;
            Some((
                Reverse(gain),
                Change {
                    from: link.from,
                    to: link.to,
                    send,
                    take,
                    item: link.item.clone(),
                },
            ))
        })
        .collect::<Vec<_>>();
    choices.sort_by_key(|q| q.0);
    Options {
        changes: choices.into_iter().map(|q| q.1).collect(),
        weaves,
    }
}

pub(crate) fn apply(b: &mut Board, size: P, changes: Vec<Change>, prices: &crate::catalog::Rates) {
    for change in changes {
        let Change {
            from,
            to,
            send,
            take,
            item,
        } = change;
        let start = send
            .as_ref()
            .map_or(from, |s| Pin::new(*s.line.last().unwrap(), from.d ^ 2));
        let end = take
            .as_ref()
            .map_or(to, |s| Pin::new(*s.line.last().unwrap(), to.d ^ 2));
        if send.iter().chain(take.iter()).any(|s| {
            s.line.iter().any(|&p| {
                b.get(p)
                    .is_none_or(|e| e.cargo.len() != 1 || e.cargo[0] != item)
            })
        }) {
            continue;
        }
        if access::relocate(b, size, (from, to), (start, end), prices) {
            if let Some(s) = send {
                s.flip(b);
            }
            if let Some(s) = take {
                s.flip(b);
                if b.reserved.remove(&end.before()) {
                    b.reserved.insert(to.before());
                }
            }
        }
    }
}
