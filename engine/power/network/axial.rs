//! Copper paths along rows and columns. A path can contain relays with
//! no exclusive receivers. They are part of the same placement as the
//! service poles and compete for the same footprint cells.
use super::{Cover, Draw, Pads, P};
use std::cmp::Reverse;
use std::collections::BTreeMap;

struct Graph<'a> {
    pads: &'a Pads,
    edges: &'a [Vec<usize>],
    allowed: Vec<bool>,
    weight: Vec<usize>,
    span: P,
    origin: P,
}

struct Components {
    edges:Vec<Vec<usize>>,
    lo:P,hi:P,
    group:Vec<usize>,
    sizes:Vec<usize>,
    parts:Vec<usize>,
}

pub(super) fn coverage(pads:&Pads)->(usize,usize,Vec<bool>){
    let c=Components::new(pads);
    let id=(0..c.sizes.len()).max_by_key(|&i|(c.parts[i],c.sizes[i])).unwrap();
    let allowed=c.group.into_iter().map(|g|g==id).collect();
    (c.sizes.len(),pads.rows.len()-c.parts[id],allowed)
}

impl Components {
    fn new(pads: &Pads) -> Self {
        let n = pads.sites.len();
        let mut edges = vec![vec![]; n];
        let mut ids = BTreeMap::new();
        let mut lo = pads.sites[0];
        let mut hi = lo;
        for (i, &p) in pads.sites.iter().enumerate() {
            ids.insert(p, i);
            lo = P(lo.0.min(p.0), lo.1.min(p.1));
            hi = P(hi.0.max(p.0), hi.1.max(p.1));
        }
        for (i, &p) in pads.sites.iter().enumerate() {
            for d in 1.. {
                if d * d > pads.range {
                    break;
                }
                for q in [p + P(d, 0), p + P(0, d)] {
                    if let Some(&j) = ids.get(&q) {
                        if !pads.overlaps[i].contains(&j) {
                            edges[i].push(j);
                            edges[j].push(i);
                        }
                    }
                }
            }
        }
        // Every connected cover lies in one component of the free-pad graph.
        let mut group = vec![usize::MAX; n];
        let mut sizes = vec![];
        let mut parts = vec![];
        for i in 0..n {
            if group[i] != usize::MAX {
                continue;
            }
            let id = sizes.len();
            let mut queue = vec![i];
            group[i] = id;
            let mut head = 0;
            while head < queue.len() {
                let v = queue[head];
                head += 1;
                for &u in &edges[v] {
                    if group[u] == usize::MAX {
                        queue.push(u);
                        group[u] = id;
                    }
                }
            }
            sizes.push(queue.len());
            parts.push(0);
        }
        let mut last = vec![0; sizes.len()];
        for (k, row) in pads.rows.iter().enumerate() {
            for &i in row {
                let g = group[i];
                if last[g] != k + 1 {
                    parts[g] += 1;
                    last[g] = k + 1;
                }
            }
        }
        Self{edges,lo,hi,group,sizes,parts}
    }
}

impl<'a> Graph<'a> {
    fn new(pads:&'a Pads, components:&'a Components, component:usize)->Self {
        let allowed: Vec<_> = components.group.iter().map(|&g| g == component).collect();
        let weight = pads
            .rows
            .iter()
            .map(|r| 24 + 256 / r.iter().filter(|&&i| allowed[i]).count())
            .collect();
        Self {
            pads,
            edges:&components.edges,
            allowed,
            weight,
            span: components.hi - components.lo + P(1, 1),
            origin: components.lo,
        }
    }

    /// A move through a running belt can consume an underground pair even
    /// when the destination is empty. Keep an outline that charges every
    /// such crossing on the path to a consumer, including intermediate hops.
    fn minimum_cuts(&self) -> Option<Self> {
        use std::collections::BinaryHeap;
        let costs=&self.pads.cost;
        if costs.iter().all(|&x|x==0) {return None;}
        let n=self.edges.len();
        let free=(0..n).map(|i| self.allowed[i] && costs[i]==0).collect::<Vec<_>>();
        let mut domains=vec![0;n];
        let mut root:Option<(usize,usize)>=None;
        for i in 0..n {
            if free[i] && domains[i]==0 {
                let size=self.component(&free,i,&mut domains,i+1);
                root=Some(root.unwrap_or_default().max((size,i+1)));
            }
        }
        let (_,start)=root?;
        let mut price=vec![(usize::MAX,usize::MAX);n];
        let mut parent=vec![n;n];
        let mut queue=BinaryHeap::new();
        for i in 0..n {
            if domains[i]==start {
                price[i]=(0,0);
                queue.push(Reverse(((0,0),i)));
            }
        }
        while let Some(Reverse((key,p)))=queue.pop() {
            if key!=price[p]{continue;}
            for &q in &self.edges[p] {
                let next=(key.0+costs[q],key.1+1);
                if self.allowed[q] && next<price[q] {
                    price[q]=next;
                    parent[q]=p;
                    queue.push(Reverse((next,q)));
                }
            }
        }
        let mut allowed=domains.iter().map(|&id|id==start).collect::<Vec<_>>();
        let mut pending=vec![];
        for row in &self.pads.rows {
            if row.iter().any(|&i|allowed[i]){continue;}
            let &p=row.iter().filter(|&&i|self.allowed[i]).min_by_key(|&&i|
                (price[i],Reverse(self.pads.covers[i].len()),i))?;
            if price[p].0==usize::MAX {return None;}
            let mut i=p;
            while !allowed[i] {
                allowed[i]=true;
                pending.push(i);
                i=parent[i];
            }
            while let Some(p)=pending.pop(){
                for &q in &self.edges[p]{
                    if free[q] && !allowed[q]{allowed[q]=true;pending.push(q);}
                }
            }
        }
        if allowed==self.allowed {return None;}
        let weight=self.pads.rows.iter().map(|row|
            24+256/row.iter().filter(|&&i|allowed[i]).count()).collect();
        Some(Self{pads:self.pads,edges:self.edges,allowed,weight,span:self.span,origin:self.origin})
    }

    fn axes(&self, c: &Cover) -> (Vec<usize>, Vec<usize>) {
        let mut xs = vec![0; self.span.0 as usize];
        let mut ys = vec![0; self.span.1 as usize];
        for &i in &c.sites {
            let P(x, y) = self.pads.sites[i] - self.origin;
            xs[x as usize] += 1;
            ys[y as usize] += 1;
        }
        (xs, ys)
    }

    /// Grow a connected tree. Each path is priced by its additional pads,
    /// alignment and the set of currently uncovered receivers at its end.
    fn grow(&self, c: &mut Cover, rng: &mut Draw, limit: usize) -> bool {
        let pads = self.pads;
        let n = pads.sites.len();
        let mut prev = vec![n; n];
        let mut dist = vec![0; n];
        let mut queue = Vec::with_capacity(n);
        let mut trail = Vec::new();
        let mut active = vec![false; n];
        let mut gain = vec![0usize; n];
        for (k, domain) in pads.rows.iter().enumerate() {
            if c.hits[k] == 0 {
                for &i in domain {
                    gain[i] += self.weight[k];
                }
            }
        }
        let (mut xs, mut ys) = self.axes(c);
        for &u in &c.sites {
            active[u] = true;
        }
        let axis = rng.next() % 65;
        let jitter = rng.next() % 80;
        let mut missing = c.hits.iter().filter(|&&m| m == 0).count();
        while missing != 0 {
            if c.sites.len() >= limit {
                return false;
            }
            prev.fill(n);
            queue.clear();
            for &i in &c.sites {
                prev[i] = i;
                dist[i] = 0;
                queue.push(i);
            }
            let mut choice = None;
            let mut head = 0;
            let mut max_hops = limit - c.sites.len();
            while head < queue.len() {
                let i = queue[head];
                head += 1;
                let d = dist[i] + 1;
                if d > max_hops {
                    break;
                }
                for &u in &self.edges[i] {
                    if !self.allowed[u] || prev[u] != n || c.blocked[u] != 0 {
                        continue;
                    }
                    prev[u] = i;
                    dist[u] = d;
                    queue.push(u);
                    if gain[u] == 0 {
                        continue;
                    }
                    let P(x, y) = pads.sites[u] - self.origin;
                    let shares = usize::from(xs[x as usize] > 0) + usize::from(ys[y as usize] > 0);
                    let degree = self.edges[u].len().min(8);
                    let benefit =
                        gain[u] * (110 + degree * 3 + shares * axis + rng.next() % (jitter + 1));
                    let score = (
                        benefit * 16 / (16 * d + 8 + pads.cost[u] * 12),
                        shares,
                        Reverse(d),
                        u,
                    );
                    if choice.is_none_or(|v| score > v) {
                        choice = Some(score);
                        max_hops = max_hops.min(d + 1);
                    }
                }
            }
            let Some((_, _, _, mut u)) = choice else {
                return false;
            };
            trail.clear();
            while !active[u] {
                trail.push(u);
                u = prev[u];
            }
            for &i in trail.iter().rev() {
                if c.blocked[i] != 0 {
                    break;
                }
                for &k in &pads.covers[i] {
                    if c.hits[k] == 0 {
                        missing -= 1;
                        for &v in &pads.rows[k] {
                            gain[v] -= self.weight[k];
                        }
                    }
                }
                c.add(pads, i);
                active[i] = true;
                let P(x, y) = pads.sites[i] - self.origin;
                xs[x as usize] += 1;
                ys[y as usize] += 1;
            }
        }
        true
    }
}

impl Graph<'_> {
    fn component(&self, chosen: &[bool], root: usize, group: &mut [usize], id: usize) -> usize {
        let mut queue = vec![root];
        group[root] = id;
        let mut head = 0;
        while head < queue.len() {
            let i = queue[head];
            head += 1;
            for &v in &self.edges[i] {
                if chosen[v] && group[v] == 0 {
                    group[v] = id;
                    queue.push(v);
                }
            }
        }
        queue.len()
    }
    fn trim(&self, c: &mut Cover, rng: &mut Draw) {
        let pads = self.pads;
        let mut picked = vec![false; self.edges.len()];
        for &i in &c.sites {
            picked[i] = true;
        }
        let mut order = c.sites.clone();
        rng.shuffle(&mut order);
        let mut group = vec![0; self.edges.len()];
        let (mut xs, mut ys) = self.axes(c);
        for old in order {
            let j = c.sites.iter().position(|&i| i == old).unwrap();
            c.remove(pads, j);
            picked[old] = false;
            let P(x, y) = pads.sites[old] - self.origin;
            xs[x as usize] -= 1;
            ys[y as usize] -= 1;
            for &i in &c.sites {
                group[i] = 0;
            }
            let mut n = 0;
            for &i in &c.sites {
                if group[i] == 0 {
                    n += 1;
                    self.component(&picked, i, &mut group, n);
                }
            }
            let missing = pads.covers[old]
                .iter()
                .copied()
                .filter(|&r| c.hits[r] == 0)
                .collect::<Vec<_>>();
            if missing.is_empty() && n <= 1 && !c.sites.is_empty() {
                continue;
            }
            let mut seen = vec![usize::MAX; n + 1];
            let mut options = vec![];
            if let Some(&k) = missing.first() {
                options.extend_from_slice(&pads.rows[k]);
            } else {
                // Every replacement for a bridge must touch the smallest
                // remaining component, even when it covers no unique load.
                let mut sizes = vec![0; n + 1];
                for &i in &c.sites {
                    sizes[group[i]] += 1;
                }
                let id = (1..=n).min_by_key(|&i| sizes[i]).unwrap_or(0);
                for &i in &c.sites {
                    if group[i] == id {
                        options.extend_from_slice(&self.edges[i]);
                    }
                }
                options.sort_unstable();
                options.dedup();
            }
            let best = options
                .into_iter()
                .filter_map(|i| {
                    if c.blocked[i] != 0
                        || !self.allowed[i]
                        || !missing
                            .iter()
                            .all(|k| pads.covers[i].binary_search(k).is_ok())
                    {
                        return None;
                    }
                    let mut joined = 0;
                    let mut links = 0;
                    let mut near = i32::MAX;
                    for &v in &self.edges[i] {
                        if !picked[v] {
                            continue;
                        }
                        if seen[group[v]] != i {
                            seen[group[v]] = i;
                            joined += 1;
                        }
                        links += 1;
                        near = near.min(pads.sites[i].square(pads.sites[v]));
                    }
                    if joined != n {
                        return None;
                    }
                    let P(x, y) = pads.sites[i] - self.origin;
                    let (a, b) = (xs[x as usize], ys[y as usize]);
                    Some((
                        Reverse(pads.cost[i]),
                        usize::from(a > 0) + usize::from(b > 0),
                        a + b,
                        links,
                        near.min(super::spacing::CLEAR),
                        rng.next(),
                        i,
                    ))
                })
                .max()
                .map_or(old, |v| v.6);
            c.add(pads, best);
            picked[best] = true;
            let P(x, y) = pads.sites[best] - self.origin;
            xs[x as usize] += 1;
            ys[y as usize] += 1;
        }
    }

    fn score(&self, c: &Cover) -> ((usize, [usize; 3]), usize, usize, Reverse<usize>) {
        let (xs, ys) = self.axes(c);
        let axes = xs.iter().chain(&ys).filter(|&&x| x > 0).count();
        let aligned = xs.iter().chain(&ys).map(|x| x * x).sum();
        let edits: usize = c.sites.iter().map(|&i| self.pads.cost[i]).sum();
        let n = c.sites.len();
        (
            self.pads.preference.rank([n, 0, axes]),
            n * 3 + axes * 2 + edits * 8,
            n,
            Reverse(aligned),
        )
    }

    fn solve(&self, mut feasible: impl FnMut(&[usize]) -> bool) -> Option<Vec<P>> {
        let pads = self.pads;
        let mut rng = Draw(0x5763_0283_c156_1db9);
        let base = Cover::new(pads, &pads.initial);
        let mut best =
            (base.sites.iter().all(|&i|self.allowed[i])
            && base.hits.iter().all(|&n|n>0)
            && super::Network::new(pads, &base).axial == 1
            && feasible(&base.sites)).then(|| (self.score(&base), base));
        let m = pads.initial.len();
        let work = m.saturating_mul(self.edges.iter().map(Vec::len).sum::<usize>().max(1));
        let attempts = (4_000_000 / work.max(1)).clamp(8, (m * 9).clamp(24, 140));
        for round in 0..attempts {
            let mut c = Cover::new(pads, &[]);
            if let Some((_, old)) = best.as_ref().filter(|_| round % 3 != 0) {
                let mut active = vec![false; pads.sites.len()];
                for &i in &old.sites {
                    active[i] = true;
                }
                let center = pads.sites[old.sites[rng.next() % old.sites.len()]];
                let mut order = old.sites.clone();
                order.sort_by_key(|&v| pads.sites[v].square(center));
                let remove = 1 + rng.next() % order.len().clamp(1, 12);
                for &u in order.iter().take(remove) {
                    active[u] = false;
                }
                let mut group = vec![0; active.len()];
                let mut largest = (0, 0);
                for &u in &order {
                    if active[u] && group[u] == 0 {
                        let n = self.component(&active, u, &mut group, u + 1);
                        largest = largest.max((n, u + 1));
                    }
                }
                if largest.0 != 0 {
                    for &u in &order {
                        if active[u] && group[u] == largest.1 {
                            c.add(pads, u);
                        }
                    }
                }
            }
            if c.sites.is_empty() {
                let k = if round % 2 == 0 {
                    rng.next() % pads.rows.len().min(5)
                } else {
                    rng.next() % pads.rows.len()
                };
                let Some(&root) = pads.rows[k]
                    .iter()
                    .filter(|&&i| self.allowed[i])
                    .max_by_key(|&&i| {
                        let links = self.edges[i].len();
                        links + pads.covers[i].len() + rng.next() % (1 + links * 2)
                    })
                else {
                    continue;
                };
                c.add(pads, root);
            }
            let limit = best
                .as_ref()
                .map_or(4 * m + 8, |(_, b)| b.sites.len() * 3 / 2 + 6);
            if !self.grow(&mut c, &mut rng, limit) {
                continue;
            }
            self.trim(&mut c, &mut rng);
            let score = self.score(&c);
            if best.as_ref().is_none_or(|(old, _)| score < *old) && feasible(&c.sites) {
                best = Some((score, c));
            }
        }
        let (_, c) = best?;
        let mut points = c.sites.iter().map(|&i| pads.sites[i]).collect::<Vec<_>>();
        points.sort_unstable();
        Some(points)
    }
}

pub(super) fn arrange(pads: &Pads, mut feasible: impl FnMut(&[usize]) -> bool) -> Option<Vec<P>> {
    if !pads.align || pads.rows.is_empty() {
        return None;
    }
    let parts=Components::new(pads);
    let mut groups=(0..parts.sizes.len()).filter(|&k|parts.parts[k]==pads.rows.len()).collect::<Vec<_>>();
    groups.sort_unstable_by_key(|&k|Reverse((parts.sizes[k],k)));
    // An admissible connected component can still fail as soon as footprints,
    // crossings and movable contacts have to coexist on the same board.
    groups.into_iter().find_map(|k|{
        let graph=Graph::new(pads,&parts,k);
        if let Some(sparse)=graph.minimum_cuts(){
            if let Some(cover)=sparse.solve(&mut feasible){return Some(cover);}
        }
        graph.solve(&mut feasible)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smaller_connected_cover_can_clear_the_crossings(){
        let pads=Pads{
            sites:vec![P(0,0),P(3,0),P(6,0),P(1,1),P(4,1)],
            rows:vec![vec![0,3],vec![2,4]],
            covers:vec![vec![0],vec![],vec![1],vec![0],vec![1]],
            overlaps:(0..5).map(|i|vec![i]).collect(),
            initial:vec![0,4],range:9,ranges:Vec::new(),cost:vec![0;5],align:true,preference:Default::default()
        };
        let mut tried_large=false;
        let result=arrange(&pads,|ids| {
            let blocked=ids.contains(&1);
            tried_large|=blocked;
            !blocked
        });
        assert!(tried_large);
        assert_eq!(result,Some(vec![P(1,1),P(4,1)]));
    }
}
