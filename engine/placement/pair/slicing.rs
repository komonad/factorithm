//! A slicing tree joins production districts on a shared horizontal or
//! vertical boundary. Moving a subtree preserves all of its internal seams.
use super::*;

#[derive(Clone, Copy, Default)]
struct Node {
    children: [usize; 2],
    parent: usize,
    vertical: bool,
    align: u8,
    angle: u8,
}

#[derive(Clone)]
struct Tree {
    nodes: Vec<Node>,
    n: usize,
}

#[derive(Clone, Copy)]
struct Link {
    a: usize,
    z: usize,
    weight: f64,
}

fn index(r: &mut Twister, n: usize) -> usize {
    ((u64::from(r.next()) * n as u64) >> 32) as usize
}

impl Tree {
    fn initial(n: usize, links: &[Link], r: &mut Twister) -> Self {
        let mut nodes = vec![Node::default(); 2 * n - 1];
        let mut active = (0..n).collect::<Vec<_>>();
        let mut sets = (0..n).map(|i| 1u64 << i).collect::<Vec<_>>();
        for parent in n..2 * n - 1 {
            let mut best = (f64::NEG_INFINITY, 0, 1);
            for (j, &b) in active.iter().enumerate() {
                for (i, &a) in active[..j].iter().enumerate() {
                    let gain = links
                        .iter()
                        .filter(|e| {
                            let has = |p: usize, id: usize| sets[p] & (1u64 << id) != 0;
                            has(a, e.a) && has(b, e.z) || has(a, e.z) && has(b, e.a)
                        })
                        .map(|e| e.weight)
                        .sum::<f64>();
                    let value = (gain + r.draw() * 1.5)
                        / f64::from((sets[a] | sets[b]).count_ones()).sqrt();
                    if value > best.0 {
                        best = (value, i, j);
                    }
                }
            }
            let b = active.remove(best.2);
            let a = active.remove(best.1);
            sets.push(sets[a] | sets[b]);
            nodes[a].parent = parent;
            nodes[b].parent = parent;
            nodes[parent] = Node {
                children: [a, b],
                parent,
                vertical: r.next() & 1 == 1,
                align: (r.next() % 3) as u8,
                angle: 0,
            };
            active.push(parent);
        }
        Self { nodes, n }
    }

    fn inside(&self, mut a: usize, p: usize) -> bool {
        while a != p && self.nodes[a].parent != a {
            a = self.nodes[a].parent;
        }
        a == p
    }

    fn swap(&mut self, a: usize, b: usize) -> bool {
        if self.inside(a, b) || self.inside(b, a) {
            return false;
        }
        let (x, y) = (self.nodes[a].parent, self.nodes[b].parent);
        let i = usize::from(self.nodes[x].children[0] != a);
        let j = usize::from(self.nodes[y].children[0] != b);
        self.nodes[x].children[i] = b;
        self.nodes[y].children[j] = a;
        self.nodes[a].parent = y;
        self.nodes[b].parent = x;
        true
    }

    fn mutate(&mut self, r: &mut Twister, links: &[Link], rotatable: &[usize]) -> bool {
        let n = self.n;
        let cut = n + index(r, n - 1);
        let span = 2 * n - 2;
        match r.next() % 15 {
            12..=14 if !rotatable.is_empty() => {
                let id = rotatable[index(r, rotatable.len())];
                self.nodes[id].angle = (self.nodes[id].angle + 1 + index(r, 3) as u8) % 4;
            }
            0 | 1 => self.nodes[cut].vertical ^= true,
            2 | 3 => self.nodes[cut].children.swap(0, 1),
            4 | 5 => self.nodes[cut].align = (self.nodes[cut].align + 1 + index(r, 2) as u8) % 3,
            6 | 7 => return self.swap(index(r, n), index(r, n)),
            8 if !links.is_empty() => {
                let link = links[index(r, links.len())];
                let (a, b) = if r.next() & 1 == 0 {
                    (link.a, link.z)
                } else {
                    (link.z, link.a)
                };
                let pair = self.nodes[self.nodes[a].parent].children;
                return self.swap(pair[usize::from(pair[0] == a)], b);
            }
            9 => {
                if self.nodes[cut].parent == cut {
                    return false;
                }
                let upper = self.nodes[self.nodes[cut].parent].children;
                let cousin = upper[usize::from(upper[0] == cut)];
                return self.swap(cousin, self.nodes[cut].children[index(r, 2)]);
            }
            _ => return self.swap(index(r, span), index(r, span)),
        }
        true
    }
}

struct Layout<'a> {
    ids: &'a [usize],
    links: Vec<Link>,
    size: Vec<P>,
    origin: Vec<P>,
    members: Vec<u64>,
    traversal: Vec<usize>,
    order: Vec<usize>,
    gap: P,
    poses: Vec<[Cell; 4]>,
}

impl Layout<'_> {
    fn measure(&mut self, t: &Tree, s: &mut Search<'_>) -> (P, f64) {
        for (i, &id) in self.ids.iter().enumerate() {
            let angle = t.nodes[i].angle;
            s.turns[id] = angle;
            let c = self.poses[i][angle as usize];
            s.cells[id] = c;
            self.size[i] = P(c.width, c.height);
        }
        self.traversal.clear();
        let root = t.nodes.len() - 1;
        self.traversal.push(root);
        let mut k = 0;
        while k < self.traversal.len() {
            let i = self.traversal[k];
            if i >= t.n {
                self.traversal.extend(t.nodes[i].children);
            }
            k += 1;
        }
        let mut irregular = 0.;
        for &i in self.traversal.iter().rev() {
            if i < t.n {
                continue;
            }
            let node = t.nodes[i];
            let [a, b] = node.children;
            self.members[i] = self.members[a] | self.members[b];
            let (x, y) = (self.size[a], self.size[b]);
            let (size, slack) = if node.vertical {
                (P(x.0.max(y.0), x.1 + y.1 + self.gap.1), (x.0 - y.0).abs())
            } else {
                (P(x.0 + y.0 + self.gap.0, x.1.max(y.1)), (x.1 - y.1).abs())
            };
            self.size[i] = size;
            irregular += f64::from(slack) * (if node.align == 1 { 1.5 } else { 1. });
        }
        let mut cursor = 0;
        while cursor < self.traversal.len() {
            let i = self.traversal[cursor];
            cursor += 1;
            if i < t.n {
                let id = self.ids[i];
                let x = self.origin[i];
                s.paths[id] = x;
                s.pos[id] = (x.0 - s.cells[id].left, x.1 - s.cells[id].top);
                continue;
            }
            let node = t.nodes[i];
            let mut head = self.origin[i];
            for j in node.children {
                let open = self.size[i] - self.size[j];
                let along = |n: i32| n * i32::from(node.align) / 2;
                self.origin[j] = head
                    + if node.vertical {
                        P(along(open.0), 0)
                    } else {
                        P(0, along(open.1))
                    };
                if node.vertical {
                    head.1 += self.size[j].1 + self.gap.1;
                } else {
                    head.0 += self.size[j].0 + self.gap.0;
                }
            }
        }
        // A depth-first order respects the cut even for two rectangles
        // with overlapping projections but different corner diagonals.
        self.order.clear();
        self.traversal.clear();
        self.traversal.push(root);
        while let Some(i) = self.traversal.pop() {
            if i < t.n {
                self.order.push(self.ids[i]);
                continue;
            }
            let [a, b] = t.nodes[i].children;
            self.traversal.extend([b, a]);
        }
        (self.size[root], irregular)
    }

    fn score(&mut self, t: &Tree, s: &mut Search<'_>) -> f64 {
        let (size, slack) = self.measure(t, s);
        let mut cost = s.cost(&self.order, size).0
            + slack * 1.6
            + f64::from(size.0) * f64::from(size.1) * 0.22;
        for link in &self.links {
            let (a, b) = (link.a, link.z);
            let (p, q) = (self.origin[a], self.origin[b]);
            let (x, y) = (self.size[a], self.size[b]);
            let dx = (q.0 - p.0 - x.0).max(p.0 - q.0 - y.0);
            let dy = (q.1 - p.1 - x.1).max(p.1 - q.1 - y.1);
            let gap = f64::from((dx.max(0) + dy.max(0) - 3).max(0));
            let mut i = t.nodes[a].parent;
            while self.members[i] & (1u64 << b) == 0 {
                i = t.nodes[i].parent;
            }
            let span = self.size[i];
            let excess = f64::from(span.0 + span.1) - f64::from(x.0 + x.1 + y.0 + y.1) * 0.5;
            cost += link.weight
                * (1.85 * gap
                    + 0.021 * gap * gap
                    + 0.35 * excess
                    + if dx >= 0 && dy >= 0 { 9. } else { 0. });
        }
        cost
    }
}

pub(super) fn solve(
    t: &Topology,
    s: &mut Search<'_>,
    r: &mut Twister,
    rotate: bool,
) -> (P, Vec<usize>) {
    let ids = &t.shelves;
    let n = ids.len();
    let mut map = vec![usize::MAX; t.g.blocks.len()];
    let mut sizes = vec![P::default(); 2 * n - 1];
    let mut members = vec![0u64; 2 * n - 1];
    for (i, &id) in ids.iter().enumerate() {
        map[id] = i;
        sizes[i] = P(s.cells[id].width, s.cells[id].height);
        members[i] = 1u64 << i;
    }
    let mut links = Vec::new();
    for path in &t.paths {
        let Origin::Local(a) = path.start else {
            continue;
        };
        let (i, j) = (map[a.owner], map[path.end.owner]);
        if i >= n || j >= n || i == j {
            continue;
        }
        let q = t.g.sink(path.end).rate;
        let weight = path.weight * (0.7 + q.min(10.).sqrt());
        links.push(Link { a: i, z: j, weight });
    }
    for pipe in &s.nets.pipes {
        if pipe.taps.len() > 4 {
            continue;
        }
        for (i, h) in pipe.taps.iter().enumerate() {
            for q in &pipe.taps[..i] {
                links.push(Link {
                    a: map[h.block],
                    z: map[q.block],
                    weight: 2.0 / pipe.taps.len() as f64,
                });
            }
        }
    }
    let mut rotatable = Vec::new();
    let mut poses = Vec::new();
    for (i, &id) in ids.iter().enumerate() {
        let b = &t.g.blocks[id];
        let c = s.cells[id];
        if rotate && super::super::adaptive::pose::turnable(b) && b.quarter_turns == 0 {
            rotatable.push(i);
        }
        let mut pose = [c; 4];
        let mut origin = b.cell.origin;
        let mut size = b.cell.size;
        for p in &mut pose[1..] {
            origin = P(-origin.1 - size.1, origin.0);
            size = P(size.1, size.0);
            *p = Cell {
                left: origin.0,
                top: origin.1,
                width: size.0,
                height: size.1,
            };
        }
        poses.push(pose);
    }
    let mut layout = Layout {
        poses,
        ids,
        links,
        size: sizes,
        origin: vec![P::default(); 2 * n - 1],
        members,
        traversal: Vec::with_capacity(n * 2),
        order: Vec::with_capacity(n),
        gap: P(s.padding.0.max(3), s.padding.1),
    };
    let mut state = Tree::initial(n, &layout.links, r);
    let mut test = state.clone();
    let mut winner = state.clone();
    let mut best = layout.score(&state, s);
    let mut current = best;
    let iterations = (s.settings.anneal / 2).clamp(9000, 22000);
    for k in 0..iterations {
        test.nodes.clone_from(&state.nodes);
        if !test.mutate(r, &layout.links, &rotatable) {
            continue;
        }
        let next = layout.score(&test, s);
        let temp = 680. * (-6.6 * k as f64 / iterations as f64).exp();
        if next <= current || r.draw() < ((current - next) / temp).exp() {
            std::mem::swap(&mut state, &mut test);
            current = next;
            if next < best {
                winner.nodes.clone_from(&state.nodes);
                best = next;
            }
        }
    }
    layout.gap = P((layout.gap.0 - 1).max(2), (layout.gap.1 - 1).max(2));
    let span = layout.measure(&winner, s).0;
    let span = compact(s, &layout.order, span, layout.gap);
    (span, layout.order)
}

// Release empty parts of district envelopes without changing the order
// on any shared scanline. Only the overlapping projections constrain a cut.
fn compact(s: &mut Search<'_>, order: &[usize], mut span: P, gap: P) -> P {
    let mut ids = order.to_vec();
    for vertical in [true, false, true, false] {
        let axis = |p: P| if vertical { p.1 } else { p.0 };
        let other = |p: P| if vertical { p.0 } else { p.1 };
        let size = |i: usize| P(s.cells[i].width, s.cells[i].height);
        let padding = |y: bool, a: usize, b: usize| {
            if y && s.settings.align && size(a).0.min(size(b).0) >= 20 {
                1
            } else if y {
                gap.1
            } else {
                gap.0
            }
        };
        ids.sort_by_key(|&id| axis(s.paths[id]));
        let mut latest = vec![0; s.paths.len()];
        let mut edges = vec![Vec::new(); s.paths.len()];
        let mut earliest = vec![0; s.paths.len()];
        let mut extent = 0;
        for (k, &i) in ids.iter().enumerate() {
            let start = other(s.paths[i]);
            let end = start + other(size(i));
            for &j in &ids[..k] {
                let a = other(s.paths[j]);
                let z = a + other(size(j));
                let cross = padding(!vertical, i, j);
                if a >= end + cross || start >= z + cross {
                    continue;
                }
                let min = axis(size(j)) + padding(vertical, i, j);
                debug_assert!(axis(s.paths[j]) + min <= axis(s.paths[i]));
                edges[i].push((j, min));
                earliest[i] = earliest[i].max(earliest[j] + min);
            }
            extent = extent.max(earliest[i] + axis(size(i)));
        }
        for &i in &ids {
            latest[i] = extent - axis(size(i));
        }
        for &i in ids.iter().rev() {
            for &(j, min) in &edges[i] {
                latest[j] = latest[j].min(latest[i] - min);
            }
        }
        let old = axis(span);
        debug_assert!(extent <= old);
        for &i in &ids {
            let start = edges[i]
                .iter()
                .map(|&(j, min)| axis(s.paths[j]) + min)
                .fold(earliest[i], i32::max);
            let target = (i64::from(axis(s.paths[i])) * i64::from(extent) / i64::from(old)) as i32;
            let selected = target.clamp(start, latest[i]);
            if vertical {
                s.paths[i].1 = selected;
            } else {
                s.paths[i].0 = selected;
            }
        }
        if vertical {
            span.1 = extent;
        } else {
            span.0 = extent;
        }
    }
    for &i in order {
        s.pos[i] = (
            s.paths[i].0 - s.cells[i].left,
            s.paths[i].1 - s.cells[i].top,
        );
    }
    span
}
