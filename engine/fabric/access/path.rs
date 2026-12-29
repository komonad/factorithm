//! A directional A* prices the unfolded path. At the geometric length
//! bound a replacement must remove bends without adding buried pairs.
use super::*;
use std::{cmp::Reverse, collections::BinaryHeap};

// A perpendicular tunnel can cross a run. A collinear pair of the same
// tier must keep both mouths as well as the whole interval between them.
#[derive(Clone)]
pub(super) struct Bores {
    slots: BTreeMap<(P, u8, usize), P>,
    loose: BTreeSet<usize>,
    placed: BTreeSet<P>,
}

impl Bores {
    pub(super) fn index(b: &Board) -> Self {
        let mut slots = BTreeMap::new();
        let mut loose = BTreeSet::new();
        for t in &b.tunnels {
            if t.layer == 3 {
                continue;
            }
            for p in [t.a, t.b].into_iter().chain(t.inside()) {
                if slots.insert((p, t.d % 2, t.layer), t.a).is_some() {
                    loose.insert(t.layer);
                }
            }
        }
        for e in &b.entities {
            if let Some(k) = tier(&e.name).filter(|s| *s != e.name) {
                let layer = level(k).1;
                if !slots.contains_key(&(e.pos, e.d % 2, layer)) {
                    loose.insert(layer);
                }
            }
        }
        Self {
            slots,
            loose,
            placed: BTreeSet::new(),
        }
    }

    pub(super) fn exclude(&mut self, cuts:&BTreeSet<P>){
        self.placed.extend(cuts);
    }

    pub(super) fn reserve(&mut self, edit: &Edit) {
        self.placed.extend(&edit.used);
        for t in &edit.bores {
            for q in [t.a, t.b].into_iter().chain(t.inside()) {
                self.slots.insert((q, t.d % 2, t.layer), t.a);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    Shorter,
    FewerTurns,
    Surface,
    Clearance,
}

impl Segment {
    pub(super) fn plan(&self, b: &Board, set: &Contacts, size: P, bores: &Bores) -> Option<Edit> {
        self.search(b, set, size, bores, Goal::Shorter)
    }

    pub(super) fn smooth(&self, b: &Board, set: &Contacts, size: P, bores: &Bores) -> Option<Edit> {
        self.search(b, set, size, bores, Goal::FewerTurns)
    }

    pub(super) fn surface(
        &self,
        b: &Board,
        set: &Contacts,
        size: P,
        bores: &Bores,
    ) -> Option<Edit> {
        self.search(b, set, size, bores, Goal::Surface)
    }

    pub(super) fn avoid(&self,b:&Board,set:&Contacts,size:P,bores:&Bores)->Option<Edit>{
        self.search(b,set,size,bores,Goal::Clearance)
    }

    fn search(
        &self,
        b: &Board,
        set: &Contacts,
        size: P,
        bores: &Bores,
        policy: Goal,
    ) -> Option<Edit> {
        let surface = policy == Goal::Surface;
        let smooth = policy == Goal::FewerTurns;
        let begin = (self.start.next(), self.start.d);
        let goal = (self.end.p, self.end.d);
        let meter = b
            .get(goal.0)
            .is_some_and(|e| e.name == LOAD && e.attrs["type"] == "input");
        let mut best = BTreeMap::new();
        let mut queue = BinaryHeap::new();
        let source = (0, 0, 0, 0);
        best.insert(begin, (source, begin));
        queue.push(Reverse((
            begin.0.distance(goal.0),
            0,
            0,
            Reverse(0),
            source,
            begin,
        )));
        let pairs = if surface {
            0
        } else {
            (self.freed.len() as i32 - self.surfaces) / 2
        };
        let (_, layer, reach) = level(self.kind);
        if bores.loose.contains(&layer) {
            return None;
        }
        let rerouting=policy==Goal::Clearance;
        let extension=if rerouting {reach*2} else {0};
        let pairs=pairs+if rerouting {2}else{0};
        let bounds=if rerouting{Some(b.production_bounds()?)}else{None};
        let clear = |p: P| {
            p.0 > 0
                && p.0 < size.0 - 1
                && p.inside(size)
                && bounds.is_none_or(|(lo,hi)|(p-lo).inside(hi-lo))
                && !set.fixed.contains(&p)
                && !bores.placed.contains(&p)
                && (self.freed.contains(&p) || !b.occ.contains_key(&p))
                && (p == begin.0
                    || !DIRS.into_iter().any(|dir| {
                        let q = p.step(dir, -1);
                        !self.freed.contains(&q) && feeds(b, q, dir)
                    }))
        };
        while let Some(Reverse((_, _, _, _, score, node))) = queue.pop() {
            if score != best[&node].0 {
                continue;
            }
            let (p, d) = node;
            if node == goal {
                let mut used = BTreeSet::new();
                let mut ground = vec![];
                let mut bores = vec![];
                let mut lines = BTreeSet::new();
                let mut cur = goal;
                while cur != begin {
                    let prev = best[&cur].1;
                    if !used.insert(prev.0) {
                        return None;
                    }
                    if prev.0.distance(cur.0) == 1 {
                        ground.push((prev.0, cur.1))
                    } else {
                        let end = cur.0.step(cur.1, -1);
                        if !used.insert(end) {
                            return None;
                        }
                        let t = Tunnel {
                            a: prev.0,
                            b: end,
                            d: cur.1,
                            layer,
                        };
                        if [t.a, t.b]
                            .into_iter()
                            .chain(t.inside())
                            .any(|q| !lines.insert((q, t.d % 2)))
                        {
                            return None;
                        }
                        bores.push(t);
                    }
                    cur = prev;
                }
                return Some(Edit {
                    ground,
                    bores,
                    used,
                    length: score.0,
                });
            }
            if !clear(p) {
                continue;
            }
            let mut edge = |q: P, heading: u8, ground: bool| {
                let next = (q, heading);
                // Both lanes of the final surface belt must span a full tile.
                if q == goal.0 && (heading != goal.1 || meter && ground && d != heading) {
                    return;
                }
                let (length, turns, underground, count) = score;
                let next_score = (
                    length + p.distance(q),
                    turns + i32::from(d != heading),
                    underground + i32::from(!ground),
                    count + if ground { 1 } else { 2 },
                );
                let estimate = next_score.0
                    + if next == goal {
                        0
                    } else {
                        q.distance(self.end.before()) + 1
                    };
                if estimate > self.length + extension
                    || estimate == self.length && !smooth && !rerouting
                    || next_score.1 > self.turns + if rerouting { 6 } else { 0 }
                    || smooth && next_score.1 == self.turns
                    || next_score.2 > pairs
                    || !surface && next_score.3 > self.freed.len() as i32 + extension
                {
                    return;
                }
                if best.get(&next).is_some_and(|(v, _)| *v <= next_score) {
                    return;
                }
                best.insert(next, (next_score, node));
                queue.push(Reverse((
                    estimate,
                    next_score.1,
                    next_score.2,
                    Reverse(next_score.0),
                    next_score,
                    next,
                )));
            };
            for h in [d, (d + 1) % 4, (d + 3) % 4] {
                edge(p.step(h, 1), h, true)
            }
            if score.2 >= pairs {
                continue;
            }
            let mut covered = false;
            for n in 0..=reach {
                let q = p.step(d, n);
                if !q.inside(size)
                    || bores
                        .slots
                        .get(&(q, d % 2, layer))
                        .is_some_and(|owner| !self.freed.contains(owner))
                {
                    break;
                }
                if !self.freed.contains(&q) && b.occ.contains_key(&q) || bores.placed.contains(&q) {
                    covered = true;
                    continue;
                }
                if n >= 2 && covered && clear(q) {
                    edge(q.step(d, 1), d, false)
                }
            }
        }
        None
    }
}
