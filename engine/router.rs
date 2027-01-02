//! Negotiated congestion routing for directed belts and branched fluid trees.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
mod model;
pub(crate) mod terminals;
pub(crate) mod fixed;
pub(crate) use model::{Costs, Hardware, Obstacles, Request, Solution};
mod approach;
mod proximity;
mod resolve;
mod memo;
pub(crate) use memo::{batch, solve};
pub(crate) mod reach;
pub(crate) mod corridor;
mod exchange;
mod trunk;
pub(crate) use approach::Probe;
pub(crate) use trunk::Merge;
const INF: i32 = 100_000_000;
pub(crate) const SURFACE_STEP: i32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edge {
    pub from: usize,
    pub to: usize,
    pub kind: usize,
}
#[derive(Default, Clone)]
struct Route {
    edges: Vec<Edge>,
    resources: Vec<usize>,
    bends: usize,
    choice: Option<(usize,usize)>,
    cost:i32,
    origin:usize,
}
#[derive(Clone, Hash, PartialEq, Eq)]
pub(crate) enum Net {
    Belt(usize, usize, usize, usize),
    Pipe(Vec<usize>),
}

#[derive(Default, Clone, Copy)]
struct Slot {
    history: i32,
    usage: i32,
    hull_cost:u8,
    blocked: bool,
    reserved: bool,
    belt_end: bool,
}

type Priority = Reverse<(i32, i32, usize)>;
type Bucket = BinaryHeap<Reverse<(i32, u32)>>;

/// A* orders states by (estimated total, negative cost so far, state).
/// Two bitmaps select the least nonempty integer cost in the common range.
/// The overflow heap preserves the same order for large prices and detours.
struct Frontier {
    rows: u64,
    columns: [u64; 64],
    buckets: Vec<Bucket>,
    spare: Vec<Bucket>,
    overflow: BinaryHeap<Priority>,
}

impl Frontier {
    fn new(cells: usize) -> Self {
        // A tile has at most four directional states. Larger grids keep
        // their full-width state IDs in the overflow heap.
        let count = if cells <= u32::MAX as usize / 4 {
            cells.clamp(64, 64 * 64)
        } else {
            0
        };
        Self {
            rows: 0,
            columns: [0; 64],
            buckets: vec![BinaryHeap::new(); count],
            spare: Vec::new(),
            overflow: BinaryHeap::new(),
        }
    }

    #[inline]
    fn first(&self) -> usize {
        let row = self.rows.trailing_zeros() as usize;
        row * 64 + self.columns[row].trailing_zeros() as usize
    }

    #[inline]
    fn remove_first(&mut self, index: usize) {
        // A price can be popular in one query and absent in the next.
        // Retain at most 128 bytes per idle bucket and 128 KiB of shared spares.
        if self.buckets[index].capacity() > 16 {
            let empty = std::mem::take(&mut self.buckets[index]);
            if empty.capacity() <= 256 && self.spare.len() < 64 {
                self.spare.push(empty);
            }
        }
        let bits = &mut self.columns[index / 64];
        *bits &= *bits - 1;
        if *bits == 0 {
            self.rows &= self.rows - 1;
        }
    }

    fn clear(&mut self) {
        self.overflow.clear();
        while self.rows != 0 {
            let index = self.first();
            self.buckets[index].clear();
            self.remove_first(index);
        }
    }

    #[inline]
    fn push(&mut self, entry: Priority) {
        let Reverse((score, neg, state)) = entry;
        let index = score as usize;
        let Some(bucket) = self.buckets.get_mut(index) else {
            self.overflow.push(entry);
            return;
        };
        if bucket.is_empty() {
            if bucket.capacity() == 0 {
                if let Some(empty) = self.spare.pop() {
                    *bucket = empty;
                }
            }
            self.columns[index / 64] |= 1 << (index % 64);
            self.rows |= 1 << (index / 64);
        }
        bucket.push(Reverse((neg, state as u32)));
    }

    #[inline]
    fn pop(&mut self) -> Option<Priority> {
        if self.rows == 0
            || self
                .overflow
                .peek()
                .is_some_and(|Reverse((f, _, _))| *f < 0)
        {
            return self.overflow.pop();
        }
        let index = self.first();
        let bucket = &mut self.buckets[index];
        let Reverse((neg, state)) = bucket.pop().unwrap();
        if bucket.is_empty() {
            self.remove_first(index);
        }
        Some(Reverse((index as i32, neg, state as usize)))
    }
}

struct Grid {
    w: usize,
    n: usize,
    height: usize,
    coords: Vec<[i32; 2]>,
    expansion: Vec<i32>,
    slots: Vec<Slot>,
    weight: i32,
    fixed: Vec<usize>,
    socket: Vec<u8>,
    through: Vec<u8>,
    isolate: bool,
    headers: std::collections::BTreeMap<usize, std::sync::Arc<[usize]>>,
    wet: Vec<usize>,
    wet_cache: Vec<(u32, i32)>,
    epoch: u32,
    tree: Vec<bool>,
    local: Vec<bool>,
    dist: Vec<i32>,
    back: Vec<(usize, usize)>,
    queue: Frontier,
    touched: Vec<usize>,
    compact: bool,
    polish: i32,
    hardware: i32,
    bend: i32,
    guards: Vec<usize>,
    departures:Vec<u8>,
    driver: usize,
    branch: bool,
    bounds: Vec<i32>,
    fringe: Vec<usize>,
}

impl Route {
    /// Count both mouths and the span between them. Belt pins already
    /// belong to the production cells and never enter the route's edge list.
    fn estimate(&self, grid: &Grid) -> [usize; 4] {
        let mut length = self.edges.len();
        let mut tunnels = 0;
        for e in &self.edges {
            if !matches!(e.kind, 0..=3 | 8) {
                tunnels += 1;
                length += grid.distance(e.from, e.to) as usize;
            }
        }
        let conflicts = self
            .resources
            .iter()
            .filter(|&&i| grid.slots[i].usage > 1)
            .count();
        [length, tunnels, self.bends, conflicts]
    }
    fn count_bends(&mut self, start: usize, finish: usize) {
        let mut heading = start;
        self.bends = 0;
        for edge in &self.edges {
            let next = if edge.kind < 4 {
                edge.kind
            } else {
                (edge.kind - 4) % 9
            };
            self.bends += usize::from(next != heading);
            heading = next;
        }
        self.bends += usize::from(heading != finish % 4);
    }
    fn simple(&self) -> bool {
        let mut used = HashSet::with_capacity(self.resources.len());
        self.resources.iter().all(|p| used.insert(*p))
    }
}

/// Search previously negotiated paths for a compatible set. A physical resource
/// occupied by two routes forces at least one of its owners to change paths.
struct Archive {
    paths: Vec<Vec<Route>>,
    limit: usize,
}

/// A rejected branch restores all occupancy and bindings. The search budget
/// counts attempted substitutions across the entire search tree.
struct RerouteState {
    dirty: Vec<usize>,
    fixed: Vec<bool>,
    bound: Vec<bool>,
    remaining: usize,
}

impl Archive {
    fn remember(&mut self, routes: &[Route]) {
        for (pool, route) in self.paths.iter_mut().zip(routes) {
            if pool.iter().rev().any(|path| path.edges == route.edges && path.choice==route.choice) || !route.simple() {
                continue;
            }
            if pool.len() == self.limit {
                pool.remove(0);
            }
            pool.push(route.clone());
        }
    }

    fn combine(
        &self,
        grid: &mut Grid,
        routes: &mut [Route],
        hands: &[usize],
        budget: usize,
    ) -> bool {
        let mut fixed = vec![false; grid.slots.len()];
        for &p in hands {
            fixed[p] = true;
        }
        let dirty = grid
            .slots
            .iter()
            .enumerate()
            .filter_map(|(p, s)| (s.usage > 1).then_some(p))
            .collect();
        let mut state = RerouteState {
            dirty,
            fixed,
            bound: vec![false; routes.len()],
            remaining: budget,
        };
        self.branch(&mut grid.slots, routes, &mut state, 0)
    }

    fn branch(
        &self,
        slots: &mut [Slot],
        routes: &mut [Route],
        state: &mut RerouteState,
        depth: usize,
    ) -> bool {
        let Some(key) = state
            .dirty
            .iter()
            .rev()
            .copied()
            .find(|&p| slots[p].usage > 1)
        else {
            return true;
        };
        if state.remaining == 0 || depth >= 48 {
            return false;
        }
        let mut options = Vec::new();
        for (i, path) in routes.iter().enumerate() {
            if state.bound[i] || !path.resources.contains(&key) {
                continue;
            }
            for &p in &path.resources {
                slots[p].usage -= 1;
            }
            for (j, candidate) in self.paths[i].iter().enumerate().rev() {
                let mut cost = 0;
                for &p in &candidate.resources {
                    if p == key || state.fixed[p] {
                        cost = usize::MAX;
                        break;
                    }
                    cost += usize::from(slots[p].usage > 0);
                }
                if cost < usize::MAX {
                    options.push((cost, candidate.edges.len(), i, j));
                }
            }
            for &p in &path.resources {
                slots[p].usage += 1;
            }
        }
        options.sort_unstable();
        let mark = state.dirty.len();
        for (_, _, i, j) in options {
            if state.remaining == 0 {
                break;
            }
            state.remaining -= 1;
            let old = std::mem::replace(&mut routes[i], self.paths[i][j].clone());
            for &p in &old.resources {
                slots[p].usage -= 1;
            }
            state.bound[i] = true;
            for &p in &routes[i].resources {
                state.fixed[p] = true;
                slots[p].usage += 1;
                if slots[p].usage > 1 {
                    state.dirty.push(p);
                }
            }
            if self.branch(slots, routes, state, depth + 1) {
                return true;
            }
            state.dirty.truncate(mark);
            for &p in &routes[i].resources {
                slots[p].usage -= 1;
                state.fixed[p] = false;
            }
            state.bound[i] = false;
            for &p in &old.resources {
                slots[p].usage += 1;
            }
            routes[i] = old;
        }
        false
    }
}

impl Grid {
    fn new(w: usize, h: usize, compact: bool) -> Self {
        let n = w * h;
        Self {
            w,
            n,
            height: h,
            coords: (0..h)
                .flat_map(|y| (0..w).map(move |x| [x as i32, y as i32]))
                .collect(),
            expansion: Vec::new(),
            slots: vec![Slot::default(); n * 9],
            weight: 0,
            fixed: vec![0; n],
            socket: vec![4; n],
            through: vec![4; n],
            isolate: false,
            headers: Default::default(),
            wet: vec![0; n],
            wet_cache: vec![(0, 0); n],
            epoch: 0,
            tree: vec![false; n],
            local: vec![false; n * 5],
            dist: vec![INF; 4 * n],
            back: vec![(0, 0); 4 * n],
            queue: Frontier::new(n),
            touched: vec![],
            compact,
            polish: 0,
            hardware: 0,
            bend: 0,
            guards: vec![0; n],
            departures:vec![0;n],
            driver: 0,
            branch: false,
            bounds: vec![INF; n],
            fringe: vec![],
        }
    }

    #[inline]
    fn step(&self, p: usize, d: usize) -> Option<usize> {
        match d {
            0 if p >= self.w => Some(p - self.w),
            1 if (self.coords[p][0] as usize) + 1 < self.w => Some(p + 1),
            2 if p + self.w < self.n => Some(p + self.w),
            3 if self.coords[p][0] != 0 => Some(p - 1),
            _ => None,
        }
    }
    /// A tunnel advances by a fixed offset until the grid boundary. The
    /// number of legal steps bounds every signed addition on that ray.
    #[inline]
    fn ray(&self, p: usize, d: usize) -> (i32, isize) {
        let [x, y] = self.coords[p];
        match d {
            0 => (y, -(self.w as isize)),
            1 => (self.w as i32 - 1 - x, 1),
            2 => (self.height as i32 - 1 - y, self.w as isize),
            _ => (x, -1),
        }
    }

    #[inline]
    fn distance(&self, a: usize, b: usize) -> i32 {
        let [ax, ay] = self.coords[a];
        let [bx, by] = self.coords[b];
        (ax - bx).abs() + (ay - by).abs()
    }
    #[inline]
    fn price(&self, p: usize) -> i32 {
        let s = self.slots[p];
        if s.blocked
            || (self.weight == INF && s.usage > 0)
            || (p < 5 * self.n && self.local[p])
            || (p < self.n && self.guards[p] != 0 && self.guards[p] != self.driver)
        {
            INF
        } else {
            s.history + s.usage * self.weight + i32::from(s.hull_cost)
        }
    }
    /// A path pays for each additional row or column when it leaves
    /// the current outline. Moving along that row and returning to the
    /// floor do not pay again. A tunnel pays across its entire span.
    fn outline(&mut self,[left,top,right,bottom]:[i32;4],price:i32) {
        let w=i64::from(right-left);
        let h=i64::from(bottom-top);
        self.expansion=self.coords.iter().map(|&[x,y]|{
            let dx=i64::from((left-x).max(x+1-right).max(0));
            let dy=i64::from((top-y).max(y+1-bottom).max(0));
            ((dx*h+dy*w+dx*dy)*i64::from(price)).min(i64::from(INF/8)) as i32
        }).collect();
    }

    #[inline]
    fn opening(&self,from:usize,to:usize)->i32{
        if self.expansion.is_empty(){return 0}
        (self.expansion[to]-self.expansion[from]).max(0)
    }

    fn extent(&self,route:&Route)->i32{
        if self.expansion.is_empty(){return 0}
        route.resources.iter().filter_map(|&p|self.expansion.get(p)).copied().max().unwrap_or(0)
    }

    fn reset(&mut self) {
        for i in self.touched.drain(..) {
            self.dist[i] = INF;
        }
        self.queue.clear();
    }
    #[inline]
    fn push(&mut self, k: usize, prev: usize, kind: usize, v: i32, h: i32) {
        if v < self.dist[k] {
            if self.dist[k] == INF {
                self.touched.push(k);
            }
            self.dist[k] = v;
            self.back[k] = (prev, kind);
            self.queue.push(Reverse((v + h, -v, k)));
        }
    }
    fn belt(&mut self, start: usize, d: usize, finish: usize, end_d: usize) -> Option<Route> {
        self.belt_until(start, d, finish, end_d, i32::MAX)
    }
    fn belt_until(
        &mut self,
        start: usize,
        d: usize,
        finish: usize,
        end_d: usize,
        limit: i32,
    ) -> Option<Route> {
        self.belt_from(start,d,finish,end_d,limit,&[])
    }

    fn belt_from(&mut self,start:usize,d:usize,finish:usize,end_d:usize,limit:i32,launches:&[usize])->Option<Route>{
        self.driver = start + 1;
        let flex = end_d & 4 != 0;
        // Bits 4..7 restrict flexible endpoints to lane-compatible headings.
        let arrivals = end_d >> 4;
        let tiers = crate::inserters::tiers();
        let auxiliary = tiers.secondary();
        let express = end_d & 8 != 0 && auxiliary.is_some();
        let reach = [tiers.primary().reach(), auxiliary.map_or(0, |t| t.reach())];
        let end_d = end_d % 4;
        let goal = if flex {
            finish
        } else {
            self.step(finish, end_d ^ 2)?
        };
        let departures=self.departures[start];
        let step_cost = if self.hardware > 0 {
            ((self.hardware + 12) / 12).min(SURFACE_STEP)
        } else {
            8
        };
        self.reset();
        // Each admissible heading has independent predecessor state. Only
        // the chosen path claims a first tile during congestion negotiation.
        for &source in if launches.is_empty() { std::slice::from_ref(&start) } else { launches } {
            for dir in 0..4{
                if (departures==0 && dir!=d) || (departures!=0 && departures & (1<<dir)==0) {continue;}
                if dir!=d && self.step(source,dir)==Some(finish){continue;}
                let root=4*source+dir;
                self.push(root,root,0,0,0);
            }
        }
        let mut route = Route::default();
        while let Some(Reverse((estimate, neg, i))) = self.queue.pop() {
            if estimate > limit {
                return None;
            }
            let v = -neg;
            if self.dist[i] != v {
                continue;
            }
            let (p, dir) = (i / 4, i % 4);
            if (!flex && p == goal && dir == end_d)
                || (flex
                    && dir != (end_d ^ 2)
                    && (arrivals == 0 || arrivals & (1 << dir) != 0)
                    && self.step(p, dir) == Some(finish))
            {
                let mut cur = i;
                while self.back[cur].0 != cur {
                    let (prev, kind) = self.back[cur];
                    let from = self.step(prev / 4, prev % 4).unwrap();
                    route.edges.push(Edge {
                        from,
                        to: cur / 4,
                        kind,
                    });
                    cur = prev;
                }
                route.edges.reverse();
                route.origin=cur/4;
                route.cost=v;
                route.count_bends(cur%4, end_d);
                for e in &route.edges {
                    self.resources(*e, &mut route.resources);
                }
                return Some(route);
            }
            let Some(q) = self.step(p, dir) else { continue };
            let price = self.price(q)+self.opening(p,q);
            if price >= INF {
                continue;
            }
            let h = self.distance(q, goal) * step_cost;
            for turn in [0, 1, 3] {
                let nd = (dir + turn) % 4;
                if q == goal && nd != end_d {
                    continue;
                }
                let cost = if self.hardware > 0 {
                    11 + (1 + self.bend) * i32::from(turn != 0)
                } else if turn == 0 {
                    SURFACE_STEP
                } else {
                    16 + self.bend
                };
                let exit =
                    if flex && h == step_cost && self.step(q, nd) == Some(finish) && nd != end_d {
                        self.bend
                    } else {
                        0
                    };
                self.push(q * 4 + nd, i, nd, v + price + cost + exit, h);
            }
            if q == goal {
                continue;
            }
            let (max_len, step) = self.ray(q, dir);
            for (blue, &span) in reach.iter().enumerate().take(1 + usize::from(express)) {
                let layer = (1 + dir % 2 + 6 * blue) * self.n;
                let mut penalty = self.price(layer + q);
                let mut r = q;
                let mut occupied = false;
                let mut fixed = false;
                let mut crosses_end = false;
                for len in 1..=max_len.min(span) {
                    // A tunnel in the fixed-layout pass needs a surface obstruction
                    // strictly between its mouths. Movable crossings are audited again
                    // after all simultaneous path exchanges.
                    if len > 1 {
                        let tile = self.slots[r];
                        fixed |= tile.blocked && !tile.reserved;
                        occupied |= fixed || tile.usage > 0;
                        crosses_end |= tile.belt_end;
                    }
                    r = r.wrapping_add_signed(step);
                    let usage = self.price(layer + r);
                    if usage >= INF || penalty >= INF {
                        break;
                    }
                    penalty += usage;
                    if len < 2
                        || (self.hardware > 0 && !occupied)
                        || (crosses_end && !fixed)
                        || (r == goal && dir != end_d)
                    {
                        continue;
                    }
                    let end_price = self.price(r);
                    if end_price >= INF {
                        continue;
                    }
                    let edge = if self.hardware > 0 {
                        self.hardware + len + 1
                    } else if self.polish > 0 {
                        self.polish + SURFACE_STEP * (len + 1)
                    } else if self.compact {
                        32 + 5 * len
                    } else {
                        69 + 6 * len
                    };
                    let extra = if self.hardware > 0 {
                        self.bend * (5 - len).max(0) / 4
                    } else {
                        12 * blue as i32
                    };
                    let base = v + price + edge + penalty + end_price + extra + self.opening(q,r);
                    if base >= self.dist[r * 4 + dir] && self.bend >= 0 {
                        continue;
                    }
                    let h = self.distance(r, goal) * step_cost;
                    let exit = if flex
                        && h == step_cost
                        && self.step(r, dir) == Some(finish)
                        && dir != end_d
                    {
                        self.bend
                    } else {
                        0
                    };
                    self.push(r * 4 + dir, i, 4 + dir + 9 * blue, base + exit, h);
                }
            }
        }
        None
    }
    // Freeze occupied surfaces and protected tower sites, then shorten each net
    // in the remaining free space. No route may acquire a new contested site.
    fn tidy(&mut self, nets: &[Net], routes: &mut [Route], protected: &[usize], tax: i32, shell:Option<&[u8]>) {
        let mut field=Vec::new();
        self.weight = INF;
        self.polish = tax;
        for slot in &mut self.slots {
            slot.history = 0;
        }
        for &p in protected {
            self.slots[p].history = INF;
        }
        let width = self.w;
        let score = |route: &Route| {
            let pairs = route.edges.iter().filter(|e| e.kind >= 4).count();
            let len = route
                .edges
                .iter()
                .map(|e| {
                    1 + (e.from % width).abs_diff(e.to % width)
                        + (e.from / width).abs_diff(e.to / width)
                })
                .sum::<usize>();
            (pairs, len)
        };
        let mut order: Vec<_> = routes
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                matches!(nets[*i], Net::Belt(..)) && (shell.is_some() || r.edges.iter().any(|e| e.kind >= 4))
            })
            .map(|(i, r)| (score(r), i))
            .collect();
        order.sort_unstable_by(|a, b| b.cmp(a));
        for ((pairs, length), i) in order {
            let Net::Belt(a, b, c, d) = nets[i] else {
                continue;
            };
            for &p in &routes[i].resources {
                self.slots[p].usage -= 1;
            }
            if let Some(hull)=shell{self.price_separation(&mut field,hull);}
            if let Some(path) = self.belt(a, b, c, d) {
                let (q, n) = score(&path);
                let tighter=q==pairs && n==length &&
                    proximity::exposure(&path,&field)<proximity::exposure(&routes[i],&field);
                let before=self.extent(&routes[i]);
                let after=self.extent(&path);
                let saves_space=after<before &&
                    i64::from(before-after)>=(n.saturating_sub(length) as i64)*i64::from(SURFACE_STEP)+q.saturating_sub(pairs) as i64*i64::from(tax);
                if (saves_space || after<=before && ((q < pairs && n <= length + length / 10 + 2) || (q == pairs && n < length) || tighter))
                    && path.resources.iter().copied().collect::<HashSet<_>>().len()
                        == path.resources.len()
                {
                    routes[i] = path;
                }
            }
            for &p in &routes[i].resources {
                self.slots[p].usage += 1;
            }
        }
        if let Some(hull)=shell{self.reset_separation(hull);}
    }
    fn headers(&mut self, request:&Request, through:bool) {
        if through {
            for &(p,d) in &request.through {self.through[p]=d;}
        }
        for taps in &request.headers {
            let group=std::sync::Arc::<[usize]>::from_iter(taps.iter().copied()
                .filter(|&p|through || self.fixed[p]!=0));
            if group.len()<2 {continue;}
            for &p in group.iter() {self.headers.insert(p,group.clone());}
        }
    }
    fn alternate(&self, terms:&[usize])->bool {
        terms.iter().any(|p|self.headers.get(p)
            .is_some_and(|group|group.iter().any(|&i|self.through[i]<4)))
    }

    // Rebuild one fluid tree at a time with every other routed resource locked.
    // Different roots expose different branch points for the next terminal.
    fn polish_pipes(
        &mut self,
        nets: &[Net],
        routes: &mut [Route],
        protected: &[usize],
        rounds: usize,
        shell:Option<&[u8]>,
    ) {
        let mut field=Vec::new();
        self.weight = INF;
        for slot in &mut self.slots {
            slot.history = 0;
        }
        for &p in protected {
            self.slots[p].history = INF;
        }
        let width = self.w;
        let bend = self.bend as usize;
        let score = |r: &Route| {
            let mut units = 0;
            let mut length = 0;
            let mut pairs = 0;
            for e in &r.edges {
                let underground = usize::from(e.kind >= 9);
                units += 1 + underground;
                pairs += underground;
                length += 1
                    + (e.from % width).abs_diff(e.to % width)
                    + (e.from / width).abs_diff(e.to / width);
            }
            (
                length + 4 * units + 3 * pairs + bend * r.bends / 3,
                units,
                length,
            )
        };
        let mut order: Vec<usize> = nets
            .iter()
            .enumerate()
            .filter_map(|(k, v)| {
                if matches!(v, Net::Pipe(_)) {
                    Some(k)
                } else {
                    None
                }
            })
            .collect();
        order.sort_by_key(|&i| Reverse(score(&routes[i])));
        for r in 0..rounds {
            for &i in &order {
                let Net::Pipe(terms) = &nets[i] else { continue };
                for &p in &routes[i].resources {
                    self.slots[p].usage -= 1;
                }
                if let Some(hull)=shell{self.price_separation(&mut field,hull);}
                for &branch in &[false, true] {
                    self.branch = branch;
                    let mut points = terms.clone();
                    if r % 2 == 1 {
                        points.reverse();
                    }
                    let shift = (r / 2 * 17) % points.len();
                    points.rotate_left(shift);
                    if let Some(next) = self.pipes(&points, i + 1) {
                        let a = score(&routes[i]);
                        let b = score(&next);
                        let value=|v:(usize,usize,usize),path:&Route|
                            (v.0*SURFACE_STEP as usize+proximity::exposure(path,&field),v.1,v.2);
                        if value(b,&next)<value(a,&routes[i])
                            && self.extent(&next)<=self.extent(&routes[i])
                            && b.2 <= a.2 + a.2 / 25 + 2
                            && b.1 <= a.1
                            && next.resources.iter().all(|&p| self.slots[p].usage == 0)
                            && next.resources.iter().copied().collect::<HashSet<_>>().len()
                                == next.resources.len()
                        {
                            routes[i] = next;
                        }
                    }
                }
                for &p in &routes[i].resources {
                    self.slots[p].usage += 1;
                }
            }
            order.reverse();
        }
        if let Some(hull)=shell{self.reset_separation(hull);}
    }
    /// The hardware exchange may move several complete routes at once.
    /// Keep fixed reservations and non-belt resources outside its budget.
    fn exchange_menu(&mut self, nets: &[Net], routes: &mut [Route], config: Hardware, protected: &[usize]) {
        let bill=|routes:&[Route],g:&Grid| {
            let mut totals=[0usize; 3];
            for (n,r) in nets.iter().zip(routes) {
                if let Net::Belt(..)=n{
                    let [length,pairs,_,_]=r.estimate(g);
                    totals[0]+=length;
                    totals[1]+=pairs;
                    totals[2]+=r.bends;
                }
            }
            totals
        };
        let before=bill(routes,self);
        let original=routes.to_vec();
        let state=(self.hardware,self.bend,self.polish,self.weight);
        let slots=self.slots.clone();
        for &p in protected {self.slots[p].history=INF;}
        self.minimize_hardware(nets, routes, config.price, config.passes, config.extra_pairs, config.exchanges);
        (self.hardware, self.bend, self.polish, self.weight)=state;
        let after=bill(routes,self);
        if after[0] > before[0] || after[1] > before[1] + config.extra_pairs
            || after[2] > before[2] || after==before || self.slots.iter().any(|s|s.usage>1) {
            self.slots=slots;
            routes.clone_from_slice(&original);
        } else {
            for (s,prev) in self.slots.iter_mut().zip(slots) {s.history=prev.history;}
        }
    }

    // Keep machine faces, power, pipes and all other live routes fixed during each exchange.
    // Each frontier is sampled with all other nets temporarily fixed. The multiple-choice
    // knapsack shares one tunnel budget between the nets. Exclusion cuts keep replacements
    // from claiming the same new resource, even when the contested tile is below ground.
    fn minimize_hardware(
        &mut self,
        nets: &[Net],
        routes: &mut [Route],
        tax: i32,
        rounds: usize,
        cap: usize,
        exchanges: usize,
    ) {
        self.weight = INF;
        let w = self.w;
        let bend = self.bend;
        let score = |r: &Route| {
            let mut pairs = 0;
            let mut length = 0;
            for e in &r.edges {
                length +=
                    (1 + (e.from % w).abs_diff(e.to % w) + (e.from / w).abs_diff(e.to / w)) as i32;
                pairs += usize::from(e.kind >= 4);
            }
            let turns = r.bends;
            let short = r
                .edges
                .iter()
                .filter(|e| e.kind >= 4)
                .map(|e| {
                    5_i32
                        .saturating_sub(
                            ((e.from % w).abs_diff(e.to % w) + (e.from / w).abs_diff(e.to / w))
                                as i32,
                        )
                        .max(0)
                })
                .sum::<i32>();
            (
                SURFACE_STEP * (r.edges.len() - pairs) as i32
                    + tax * pairs as i32
                    + length
                    + bend * turns as i32
                    + bend * short / 4,
                pairs,
            )
        };
        for (r, n) in routes.iter_mut().zip(nets) {
            if let Net::Belt(a, d, _, end) = *n {
                let start=r.edges.first().and_then(|e|(0..4).find(|&v| self.step(a,v)==Some(e.from))).unwrap_or(d);
                r.count_bends(start, end);
            }
        }
        let limit = routes.iter().map(|r| score(r).1).sum::<usize>() + cap;
        for round in 0..rounds {
            let mut menus = Vec::new();
            for (i, old) in routes.iter().enumerate() {
                let (base, pairs) = score(old);
                let mut menu = vec![(base, pairs, None)];
                if let Net::Belt(a, b, c, d) = nets[i] {
                    if old.edges.len() >= 2 || pairs > 0 {
                        for &p in &old.resources {
                            self.slots[p].usage -= 1;
                        }
                        let mut prices = vec![tax, tax.max(132), (tax - 20).max(20)];
                        for step in [28, 54, 76, 101] {
                            if step > tax {
                                prices.push(step + (round % 3) as i32 * 4);
                            }
                        }
                        prices.sort_unstable();
                        prices.dedup();
                        for t in prices {
                            self.hardware = t;
                            if let Some(path) = self.belt(a, b, c, d) {
                                let (cost, k) = score(&path);
                                if menu.iter().any(|&(v, n, _)| v <= cost && n <= k) {
                                    continue;
                                }
                                let mut visited = HashSet::with_capacity(path.resources.len());
                                if path.resources.iter().all(|p| visited.insert(*p)) {
                                    menu.push((cost, k, Some(path)));
                                }
                            }
                        }
                        for &p in &old.resources {
                            self.slots[p].usage += 1;
                        }
                    }
                }
                menus.push(menu);
            }
            let max_pairs = menus
                .iter()
                .map(|m| m.iter().map(|q| q.1).max().unwrap())
                .sum();
            let n = limit.min(max_pairs) + 1;
            let mut choices = vec![vec![0usize; n]; routes.len()];
            let mut selected = vec![0; routes.len()];
            loop {
                let mut prev = vec![INF; n];
                prev[0] = 0;
                for (i, menu) in menus.iter().enumerate() {
                    let mut next = vec![INF; n];
                    for (j, (v, k, _)) in menu.iter().enumerate() {
                        if *k >= n {
                            continue;
                        }
                        for (a, &cost) in prev[..n - k].iter().enumerate() {
                            if cost + v < next[a + k] {
                                next[a + k] = cost + v;
                                choices[i][a + k] = j;
                            }
                        }
                    }
                    prev = next;
                }
                let mut left = prev.iter().enumerate().min_by_key(|&(_, v)| v).unwrap().0;
                let mut claimed = vec![usize::MAX; self.slots.len()];
                let mut rejected = vec![false; routes.len()];
                for i in (0..routes.len()).rev() {
                    let j = choices[i][left];
                    selected[i] = j;
                    left -= menus[i][j].1;
                    if let Some(path) = &menus[i][j].2 {
                        let gain = |idx: usize| menus[idx][0].0 - menus[idx][selected[idx]].0;
                        for &p in &path.resources {
                            let other = claimed[p];
                            if other != usize::MAX && !rejected[other] {
                                if gain(i) > gain(other) {
                                    rejected[other] = true;
                                } else {
                                    rejected[i] = true;
                                    break;
                                }
                            }
                            claimed[p] = i;
                        }
                    }
                }
                if !rejected.iter().any(|x| *x) {
                    break;
                }
                for (i, &lost) in rejected.iter().enumerate() {
                    if lost {
                        menus[i].remove(selected[i]);
                    }
                }
            }
            let before = routes.iter().map(|r| score(r).0).sum::<i32>();
            let mut changed = false;
            for (i, &j) in selected.iter().enumerate() {
                if let Some(new) = menus[i][j].2.take() {
                    for &p in &routes[i].resources {
                        self.slots[p].usage -= 1;
                    }
                    for &p in &new.resources {
                        self.slots[p].usage += 1;
                    }
                    routes[i] = new;
                    changed = true;
                }
            }
            debug_assert!(routes.iter().map(|r| score(r).0).sum::<i32>() <= before);
            if !changed {
                break;
            }
        }
        // A candidate shortcut may displace a few complete routes. Commit only
        // if all displaced endpoints reconnect within the shared tunnel budget.
        if exchanges == 0 {
            return;
        }
        self.hardware = tax;
        let mut owner = vec![usize::MAX; self.slots.len()];
        let mut pairs = routes.iter().map(|r| score(r).1).sum::<usize>();
        for (i, r) in routes.iter().enumerate() {
            for &p in &r.resources {
                owner[p] = i;
            }
        }
        for pass in 0..exchanges {
            let mut order: Vec<_> = (0..nets.len()).collect();
            order.sort_by_key(|&i| Reverse((routes[i].bends, score(&routes[i]).0)));
            for i in order {
                let Net::Belt(a, b, c, d) = nets[i] else {
                    continue;
                };
                let old = &routes[i];
                if old.edges.len() < 3 {
                    continue;
                }
                self.weight = [12, 5, 22, 3][pass % 4];
                for &p in &old.resources {
                    self.slots[p].usage -= 1;
                }
                let path = self.belt(a, b, c, d);
                self.weight = INF;
                for &p in &old.resources {
                    self.slots[p].usage += 1;
                }
                let Some(path) = path else {
                    continue;
                };
                if !path.simple() || score(&path).0 >= score(old).0
                    || path.resources.iter().any(|&p|self.slots[p].usage>0 && owner[p]==usize::MAX) {
                    continue;
                }
                let mut hit: Vec<usize> = path
                    .resources
                    .iter()
                    .map(|&p| owner[p])
                    .filter(|&j| j != i && j != usize::MAX)
                    .collect();
                hit.sort_unstable();
                hit.dedup();
                if hit.len() > 3 {
                    continue;
                }
                hit.sort_by_key(|&j| Reverse(score(&routes[j]).0));
                if pass % 2 == 1 {
                    hit.reverse();
                }
                let mut active = vec![i];
                active.extend(hit);
                let mut new = vec![path];
                let mut previous = 0;
                let mut balance = pairs;
                for &j in &active {
                    let (v, n) = score(&routes[j]);
                    previous += v;
                    balance -= n;
                    for &p in &routes[j].resources {
                        self.slots[p].usage -= 1;
                    }
                }
                for &p in &new[0].resources {
                    self.slots[p].usage += 1;
                }
                for &j in &active[1..] {
                    let Net::Belt(a, b, c, d) = nets[j] else {
                        break;
                    };
                    let Some(replacement) = self.belt(a, b, c, d) else {
                        break;
                    };
                    if !replacement.simple() {
                        break;
                    }
                    for &p in &replacement.resources {
                        self.slots[p].usage += 1;
                    }
                    new.push(replacement);
                }
                let after = new.iter().map(|r| score(r).0).sum::<i32>();
                balance += new.iter().map(|r| score(r).1).sum::<usize>();
                if new.len() == active.len() && after < previous && balance <= limit {
                    pairs = balance;
                    for &j in &active {
                        for &p in &routes[j].resources {
                            owner[p] = usize::MAX;
                        }
                    }
                    for (j, route) in active.into_iter().zip(new) {
                        for &p in &route.resources {
                            owner[p] = j;
                        }
                        routes[j] = route;
                    }
                } else {
                    for route in new {
                        for p in route.resources {
                            self.slots[p].usage -= 1;
                        }
                    }
                    for j in active {
                        for &p in &routes[j].resources {
                            self.slots[p].usage += 1;
                        }
                    }
                }
            }
        }
    }
    // A normal pipe owns the four tile seams. A ground fitting connects only axially.
    #[inline]
    fn seam(&self, p: usize, q: usize) -> usize {
        p.min(q) + self.n * (if p.abs_diff(q) == 1 { 5 } else { 6 })
    }
    // A single path query has a fixed tree, local footprint and congestion map.
    // All incoming directions share the same price for a surface connection.
    #[inline]
    fn wet_price(&mut self, p: usize, net: usize) -> i32 {
        let state = self.wet_cache[p];
        if state.0 == self.epoch {
            return state.1;
        }
        let price = self.wet_cost(p, net);
        self.wet_cache[p] = (self.epoch, price);
        price
    }
    #[inline]
    fn wet_cost(&self, p: usize, net: usize) -> i32 {
        if self.tree[p] {
            return 0;
        }
        if self.local[p] || (self.wet[p] != 0 && self.wet[p] != net) {
            return INF;
        }
        let mut v = if self.fixed[p] == net {
            0
        } else {
            self.price(p)
        };
        if v >= INF {
            return INF;
        }
        for d in 0..4 {
            if let Some(q) = self.step(p, d) {
                if self.fixed[q] != 0 && self.fixed[q] != net {
                    return INF;
                }
                v += self.price(self.seam(p, q));
            }
        }
        v
    }
    // Incrementally maintain the distance to the union of all attachment sites.
    fn extend_bounds(&mut self, points: &[usize]) {
        self.fringe.clear();
        for &p in points {
            self.fringe.push(p);
            self.bounds[p] = 0;
        }
        let mut i = 0;
        while i < self.fringe.len() {
            let u = self.fringe[i];
            let v = self.bounds[u] + 1;
            for d in 0..4 {
                if let Some(p) = self.step(u, d) {
                    if v < self.bounds[p] {
                        self.bounds[p] = v;
                        self.fringe.push(p);
                    }
                }
            }
            i += 1;
        }
    }
    fn heuristic(&self, p: usize, goal: usize) -> i32 {
        if self.tree[p] {
            0
        } else if self.branch {
            self.bounds[p] * 7
        } else {
            self.distance(p, goal) * 8
        }
    }
    // Preserve unopposed branches when the last few bottlenecks are in a
    // fluid tree. A jump needs a live surface socket at each open end.
    fn reconnect(
        &mut self,
        terms: &[usize],
        net: usize,
        prior: &Route,
        radius: i32,
    ) -> Option<Route> {
        if self.alternate(terms) {
            // A splice represents only surface junctions. Rebuild this tree
            // with full face directions when a terminal crosses a fluid box.
            return None;
        }
        // A direct underground endpoint has one surface direction. The
        // component splice below assumes a free junction at every terminal.
        if prior
            .edges
            .iter()
            .any(|e| e.kind >= 9 && self.fixed[e.from] != 0)
        {
            return None;
        }
        let mut marks = HashSet::new();
        let mut hot = Vec::new();
        for &p in &prior.resources {
            if self.slots[p].usage > 0 || !marks.insert(p) {
                hot.push(p % self.n);
            }
        }
        if hot.is_empty() {
            return None;
        }
        let mut normal = vec![false; self.n];
        for &p in terms {
            normal[p] = true;
        }
        let mut edges = Vec::new();
        let mut cells = Vec::new();
        for &e in &prior.edges {
            if e.kind != 8 {
                continue;
            }
            cells.clear();
            self.resources(e, &mut cells);
            if !normal[e.from]
                && cells.iter().all(|&p| self.slots[p].usage == 0)
                && hot.iter().all(|&q| self.distance(e.from, q) > radius)
            {
                normal[e.from] = true;
                edges.push(e);
            }
        }
        marks.clear();
        for &e in &prior.edges {
            if e.kind < 9 {
                continue;
            }
            let d = e.kind - 9;
            let a = self.step(e.from, d ^ 2)?;
            let z = self.step(e.to, d)?;
            if !normal[a] || !normal[z] || normal[e.from] || normal[e.to] {
                continue;
            }
            cells.clear();
            self.resources(e, &mut cells);
            if cells
                .iter()
                .any(|&p| self.slots[p].usage > 0 || marks.contains(&p))
                || hot
                    .iter()
                    .any(|&q| self.distance(e.from, q).min(self.distance(e.to, q)) <= radius)
            {
                continue;
            }
            marks.extend(cells.iter().copied());
            edges.push(e);
        }
        let mut last = 0;
        // Connecting any outside terminal component to the root consumes
        // at least one component, bounding the number of shortest path runs.
        for _ in 0..=terms.len() {
            let mut graph = vec![0usize; self.n];
            let mut portals = std::collections::HashMap::<usize, Vec<usize>>::new();
            for &p in terms {
                if let Some(taps) = self.headers.get(&p).filter(|t| t[0] == p) {
                    for &q in &taps[1..] {
                        portals.entry(p).or_default().push(q);
                        portals.entry(q).or_default().push(p);
                    }
                }
            }
            let mut resources = Vec::new();
            for &e in &edges {
                self.resources(e, &mut resources);
                if e.kind == 8 {
                    normal[e.from] = true;
                } else {
                    let a = self.step(e.from, (e.kind - 9) ^ 2)?;
                    let z = self.step(e.to, e.kind - 9)?;
                    portals.entry(a).or_default().push(z);
                    portals.entry(z).or_default().push(a);
                }
            }
            let mut tree = Vec::new();
            let mut others = Vec::new();
            let mut count = 0;
            for &p in terms {
                if graph[p] != 0 {
                    continue;
                }
                count += 1;
                let queue = if count == 1 { &mut tree } else { &mut others };
                let mut idx = queue.len();
                queue.push(p);
                graph[p] = count;
                while idx < queue.len() {
                    let q = queue[idx];
                    idx += 1;
                    let near = (0..4).filter_map(|d| self.step(q, d));
                    for v in near.chain(portals.get(&q).into_iter().flatten().copied()) {
                        if normal[v] && graph[v] == 0 {
                            graph[v] = count;
                            queue.push(v);
                        }
                    }
                }
            }
            if count == 1 {
                edges.retain(|e| {
                    let socket = if e.kind == 8 {
                        e.from
                    } else {
                        self.step(e.from, (e.kind - 9) ^ 2).unwrap()
                    };
                    graph[socket] == 1
                });
                resources.clear();
                for &e in &edges {
                    self.resources(e, &mut resources);
                }
                resources.sort_unstable();
                let cut = resources.partition_point(|&k| k < 5 * self.n);
                let mut seams = resources.split_off(cut);
                seams.dedup();
                resources.extend(seams);
                let answer = Route {
                    edges,
                    resources,
                    bends: prior.bends,
                    ..Default::default()
                };
                return answer.simple().then_some(answer);
            }
            if last != 0 && count >= last {
                return None;
            }
            last = count;
            for &p in &tree {
                self.tree[p] = true;
            }
            for &p in &resources {
                if p < 5 * self.n {
                    self.local[p] = true;
                }
            }
            let link = self.pipe_search(&others, None, net);
            for &p in &tree {
                self.tree[p] = false;
            }
            for &p in &resources {
                if p < 5 * self.n {
                    self.local[p] = false;
                }
            }
            let (path, _) = link?;
            edges.extend(path);
        }
        None
    }

    // A path with a surface pipe on one of its tunnel mouths has two
    // incompatible edges. Every feasible path omits at least one of them.
    fn pipe_collision(&self, path: &[Edge]) -> Option<[(usize, usize); 2]> {
        let mut owner = std::collections::HashMap::new();
        let mut cells = Vec::new();
        for &edge in path {
            let id = (edge.from.min(edge.to), edge.from.max(edge.to));
            cells.clear();
            self.resources(edge, &mut cells);
            for &p in &cells {
                if p >= 5 * self.n {
                    continue;
                }
                if let Some(other) = owner.insert(p, id) {
                    return Some(if id.0 == id.1 {
                        [other, id]
                    } else {
                        [id, other]
                    });
                }
            }
        }
        None
    }

    fn pipe_search(
        &mut self,
        starts: &[usize],
        goal: Option<usize>,
        net: usize,
    ) -> Option<(Vec<Edge>, usize)> {
        let initial = self.pipe_path(starts, goal, net, &[])?;
        if self.weight != INF {
            return Some(initial);
        }
        let Some(pair) = self.pipe_collision(&initial.0) else {
            return Some(initial);
        };
        let mut pending = std::collections::VecDeque::from(pair.map(|edge| vec![edge]));
        for _ in 0..12 {
            let Some(bans) = pending.pop_front() else {
                break;
            };
            let Some(trial) = self.pipe_path(starts, goal, net, &bans) else {
                continue;
            };
            let Some(conflict) = self.pipe_collision(&trial.0) else {
                return Some(trial);
            };
            for edge in conflict {
                let mut more = bans.clone();
                more.push(edge);
                pending.push_back(more);
            }
        }
        None
    }

    fn pipe_path(
        &mut self,
        starts: &[usize],
        goal: Option<usize>,
        net: usize,
        bans: &[(usize, usize)],
    ) -> Option<(Vec<Edge>, usize)> {
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.wet_cache.fill((0, 0));
            self.epoch = 1;
        }
        let pipe_reach = crate::catalog::data().pipe_reach;
        // Use heading states during finishing. Congestion negotiation can use
        // one state per tile because its fluid cost is direction independent.
        let stride = if self.bend > 0 { 4 } else { 1 };
        self.reset();
        for &start in starts {
            let origin = start * stride;
            self.push(origin, origin, 0, 0, 0);
        }
        while let Some(Reverse((_, neg, key))) = self.queue.pop() {
            let v = -neg;
            if self.dist[key] != v {
                continue;
            }
            let i = key / stride;
            if self.tree[i] {
                let mut cur = key;
                let mut path = Vec::new();
                let mut bends = 0;
                let mut axis = None;
                while self.back[cur].0 != cur {
                    let (prev, kind) = self.back[cur];
                    let here = cur / stride;
                    let there = prev / stride;
                    let horizontal = here / self.w == there / self.w;
                    bends += usize::from(axis.is_some_and(|a| a != horizontal));
                    axis = Some(horizontal);
                    if !self.tree[here] && self.fixed[here] == 0 {
                        path.push(Edge {
                            from: here,
                            to: here,
                            kind: 8,
                        });
                    }
                    if kind >= 9 {
                        let d = (kind - 9) % 4;
                        path.push(Edge {
                            from: if kind >= 13 {
                                there
                            } else {
                                self.step(there, d).unwrap()
                            },
                            to: self.step(here, d ^ 2).unwrap(),
                            kind: 9 + d,
                        });
                    }
                    cur = prev;
                }
                return Some((path, bends));
            }
            for d in 0..4 {
                // The search may leave a machine only through the face of
                // this particular box. Interior states consume no pipe tile.
                if self.through[i] < 4 && self.through[i] as usize != d { continue; }
                let Some(a) = self.step(i, d) else { continue };
                let h = goal.map_or(0, |q| self.heuristic(a, q));
                let heading = d % stride;
                let turn =
                    self.bend * i32::from(self.back[key].0 != key && key % stride != heading);
                if v + SURFACE_STEP + turn < self.dist[a * stride + heading]
                    && !bans.contains(&(a, a))
                    && (self.through[a] >= 4 || self.through[a] as usize == d ^ 2)
                {
                    let wet = self.wet_price(a, net)+self.opening(i,a);
                    self.push(
                        a * stride + heading,
                        key,
                        8,
                        v + SURFACE_STEP + turn + wet,
                        h,
                    );
                }
                // The launch tile may be the terminal itself if its only
                // surface connection faces the machine. A branch needs
                // an ordinary pipe to retain its other connections.
                let on_port = self.back[key].0 == key
                    && goal.is_some()
                    && self.socket[i] as usize == d
                    && starts.iter().all(|&p| p == i || self.through[p] < 4)
                    && (0..4)
                        .filter_map(|q| self.step(i, q))
                        .all(|p| !self.tree[p] && !self.local[p] && self.fixed[p] == 0);
                for direct in [false, true] {
                    if direct && !on_port {
                        break;
                    }
                    let a = if direct { i } else { a };
                    let inlet = if direct { 0 } else { self.price(a) };
                    if inlet >= INF {
                        continue;
                    }
                    let layer = (3 + d % 2) * self.n;
                    let mut cost = self.price(layer + a);
                    let mut r = a;
                    let (max_len, step) = self.ray(a, d);
                    for len in 1..=pipe_reach.min(max_len - 1) {
                        r = r.wrapping_add_signed(step);
                        let price = self.price(layer + r);
                        if price >= INF || cost >= INF {
                            break;
                        }
                        cost += price;
                        let outlet = self.price(r);
                        // Adjacent mouths isolate their two lateral faces.
                        // Two surface pipes otherwise dominate this pair.
                        if outlet >= INF
                            || len == 1
                                && (!self.isolate
                                    || self.wet_price(a, net) < INF
                                        && self.wet_price(r, net) < INF)
                        {
                            continue;
                        }
                        let s = r.wrapping_add_signed(step);
                        if self.through[s] < 4 && self.through[s] as usize != d ^ 2 { continue; }
                        if bans.contains(&(s, s)) || bans.contains(&(a.min(r), a.max(r))) {
                            continue;
                        }
                        let short = (5 - len).max(0) * self.bend / 4;
                        let base = v + 31 + 5 * len + turn + short + cost + inlet + outlet + self.opening(i,s);
                        if base >= self.dist[s * stride + heading] {
                            continue;
                        }
                        let price = self.wet_price(s, net);
                        if price >= INF {
                            continue;
                        }
                        let h = goal.map_or(0, |q| self.heuristic(s, q));
                        let kind = if direct { 13 + d } else { 9 + d };
                        self.push(s * stride + heading, key, kind, base + price, h);
                    }
                }
            }
        }
        None
    }

    fn pipes(&mut self, terms: &[usize], net: usize) -> Option<Route> {
        let mut route = Route::default();
        self.driver = 0;
        let mut pending = terms.to_vec();
        let mut root = if self.branch {
            self.bounds.fill(INF);
            let id = terms
                .iter()
                .enumerate()
                .min_by_key(|(_, p)| terms.iter().map(|&v| self.distance(**p, v)).sum::<i32>())
                .unwrap()
                .0;
            pending.remove(id)
        } else {
            pending.remove(0)
        };
        if self.socket[root] < 4 {
            if let Some(i) = pending.iter().position(|&p| self.socket[p] >= 4) {
                std::mem::swap(&mut root, &mut pending[i]);
            }
        }
        let mut tree = if let Some(taps) = self.headers.get(&root) {
            taps.to_vec()
        } else {
            vec![root]
        };
        for &p in &tree {
            self.tree[p] = true;
        }
        if tree.len() > 1 {
            pending.retain(|&p| !self.tree[p]);
        }
        let mut known = 0;
        let mut ok = true;
        while !pending.is_empty() {
            if self.branch {
                self.extend_bounds(&tree[known..]);
                known = tree.len();
            }
            let mut best = (i32::MAX, 0, 0);
            for (i, &p) in pending.iter().enumerate() {
                let extra = self.headers.get(&p).filter(|t| t[0] == p)
                    .into_iter().flat_map(|g| g.iter().copied()).filter(|&q| self.through[q] < 4);
                for site in std::iter::once(p).chain(extra) {
                    for &q in &tree {
                        best = best.min((self.distance(site, q), i, q));
                    }
                }
            }
            let start = pending.swap_remove(best.1);
            if self.tree[start] {
                continue;
            }
            let taps = self.headers.get(&start).cloned();
            let starts = taps.as_deref().unwrap_or(std::slice::from_ref(&start));
            let Some((path, bends)) = self.pipe_search(starts, Some(best.2), net) else {
                ok = false;
                break;
            };
            route.bends += bends;
            for &p in starts {
                if path.iter().any(|e| e.kind >= 9 && e.from == p) { continue; }
                self.tree[p] = true;
                tree.push(p);
            }
            if starts.len() > 1 {
                pending.retain(|&p| !self.tree[p]);
            }
            for edge in path {
                if edge.kind == 8 {
                    self.tree[edge.from] = true;
                    tree.push(edge.from);
                }
                let len = route.resources.len();
                self.resources(edge, &mut route.resources);
                for &k in &route.resources[len..] {
                    if k < self.n * 5 {
                        self.local[k] = true;
                    }
                }
                route.edges.push(edge);
            }
        }
        for p in tree {
            self.tree[p] = false;
        }
        for &k in &route.resources {
            if k < 5 * self.n {
                self.local[k] = false;
            }
        }
        route.resources.sort_unstable();
        let cut = route.resources.partition_point(|&v| v < 5 * self.n);
        let mut seams = route.resources.split_off(cut);
        seams.dedup();
        route.resources.extend(seams);
        if ok {
            Some(route)
        } else {
            None
        }
    }
    fn resources(&self, edge: Edge, out: &mut Vec<usize>) {
        let Edge { from, to, kind } = edge;
        out.push(from);
        if kind == 8 {
            for d in 0..4 {
                if let Some(q) = self.step(from, d) {
                    out.push(self.seam(from, q));
                }
            }
        } else if kind >= 4 {
            out.push(to);
            let (layer, d) = if kind >= 13 {
                (7, kind - 13)
            } else if kind >= 9 {
                (3, kind - 9)
            } else {
                (1, kind - 4)
            };
            let offset = (layer + d % 2) * self.n;
            let mut p = from;
            loop {
                out.push(p + offset);
                if p == to {
                    break;
                }
                p = self.step(p, d).unwrap();
            }
        }
    }
}

fn negotiate(request: &Request) -> Solution {
    // A pair of adjacent mouths has no lateral branch point. Keep the
    // congestion history for junctions separate from the isolation pass.
    let original = negotiate_faces(request, false);
    let pipe = |&i: &usize| matches!(request.nets.get(i), Some(Net::Pipe(_)));
    let obstructed = match &original {
        Solution::Missing(i) => pipe(i),
        Solution::Conflict { nets, .. } => nets.iter().any(pipe),
        _ => false,
    };
    if obstructed {
        let next = negotiate_faces(request, true);
        if matches!(next, Solution::Routed { .. } | Solution::Preview { .. }) {
            return next;
        }
    }
    original
}

fn negotiate_faces(request: &Request, isolate: bool) -> Solution {
    let fixed = negotiate_grid(request, false, isolate);
    if request.through.is_empty()
        || matches!(fixed, Solution::Routed { .. } | Solution::Preview { .. })
    {
        return fixed;
    }
    match negotiate_grid(request, true, isolate) {
        ok @ (Solution::Routed { .. } | Solution::Preview { .. }) => ok,
        _ => fixed,
    }
}

fn negotiate_grid(request: &Request, through: bool, isolate: bool) -> Solution {
    trace_grid(request,through,isolate,None)
}

type Observer<'a>=dyn FnMut(usize,&[Route],&[Slot])+'a;
fn trace_grid(request: &Request, through: bool, isolate: bool,mut observe:Option<&mut Observer<'_>>) -> Solution {
    let (w,h,rounds,seed)=(request.w,request.h,request.rounds,request.seed);
    let Costs{polish:tax,lock,branch,legalize,pipe_passes:polish_pipes,bend,preview,relax,early_bend,archive:limit,hardware}=request.costs;
    let merges=&request.merges;
    let mut installed=Vec::new();
    let mut g=Grid::new(w,h,request.compact);
    g.isolate = isolate;
    if let Some((bounds,rate))=request.outline {g.outline(bounds,rate);}
    for (slot,&cost) in g.slots[..w*h].iter_mut().zip(&request.hull) {
        slot.hull_cost=cost;
    }
    for &(p,d) in &request.sockets {g.socket[p]=d;}
    for p in request.blocked.iter() {g.slots[p].blocked=true;}
    let mut protected=Vec::new();
    for &(p,penalty) in &request.prices {
        g.slots[p].history=penalty;
        protected.push(p);
    }
    for &(p,mask) in &request.departures {g.departures[p]=mask;}
    let mut nets=request.nets.clone();
    let mut domains=vec![None;nets.len()];
    for v in &request.domains { domains[v.net]=Some(v); }
    for (i,n) in nets.iter().enumerate(){
        if let Net::Pipe(terminals)=n {
            for &p in terminals {g.fixed[p]=i+1;}
        }
    }
    g.headers(request,through);
    let mut hands=request.hands.clone();
    for &(p,k) in &request.wet {g.wet[p]=k;}
    g.branch=branch;
    if lock {
        for (i, n) in nets.iter().enumerate() {
            if let Net::Belt(a, b, c, d) = *n {
                if domains[i].is_some() {continue;}
                if g.step(a, b) == Some(c) {
                    continue;
                }
                for p in [
                    if g.departures[a]==0 {g.step(a,b)}else{None},
                    if d & 4 == 0 {
                        g.step(c, (d % 4) ^ 2)
                    } else {
                        None
                    },
                ]
                .into_iter()
                .flatten()
                {
                    if g.guards[p] != 0 && g.guards[p] != a + 1 {
                        return Solution::Missing(i);
                    }
                    g.guards[p] = a + 1;
                }
            }
        }
    }
    let mut held: Vec<usize> = Vec::new();
    let mut routes = vec![Route::default(); nets.len()];
    let patience=request.patience;
    for &(id,end) in &request.reservations {
        g.slots[id].reserved=true;
        g.slots[id].belt_end=end;
    }
    let mut archive = Archive {
        paths: vec![Vec::new(); nets.len()],
        limit,
    };
    g.seed_lanes(merges, &mut nets);
    let mut best_nets = Vec::new();
    let adjustments: Vec<_> = protected.iter().map(|&p| (p, g.slots[p].history)).collect();
    let mut order: Vec<usize> = (0..nets.len()).collect();
    let mut best = usize::MAX;
    let mut last_gain = 0;
    let mut snapshot=None;
    let mut conflicts = Vec::new();
    let mut random = seed as u64 + 1664525;
    let mut misses = HashSet::new();
    crate::progress::phase(crate::progress::Phase::Route, "连接管带");
    for round in 0..rounds {
        crate::progress::step("布线协商", round + 1, rounds);
        // A near-complete negotiation can require both relaxations of
        // the initial pad prices before a crowded terminal can move.
        let await_relaxation=relax && request.cohesive && best<=6 && round<=2*rounds/3;
        let stalled = patience > 0 && !await_relaxation
            && round + 1 >= 24
            && round - last_gain >= patience * if best <= 6 { 2 } else { 1 };
        // Initial site prices guide the first paths. Release part of that
        // preference as the negotiation stalls, retaining congestion history.
        if relax && round > 0 && (round == rounds / 3 || round == rounds * 2 / 3) {
            for &(p, initial) in &adjustments {
                g.slots[p].history -= initial / 3;
            }
        }
        g.weight = if round == 0 {
            0
        } else {
            20 + round.min(20) as i32 * 6
        };
        if round > 0 {
            for j in 1..order.len() {
                random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
                order.swap(j, (random >> 32) as usize % (j + 1));
            }
        }
        for &i in &order {
            if round > 0 && !misses.contains(&i) && round % 12 != 0 {
                continue;
            }
            for &p in &routes[i].resources {
                g.slots[p].usage -= 1;
            }
            let path = match &nets[i] {
                Net::Belt(a, b, c, d) => {
                    g.bend = early_bend;
                    g.connect(*a, *b, *c, *d, domains[i])
                }
                Net::Pipe(ps) => {
                    g.bend = 0;
                    g.pipes(ps, i + 1)
                }
            };
            let Some(path) = path else {
                // A different tree root can make a previously connected fluid tree
                // unreachable for this pass. Keep its last path in the negotiation.
                if round > 0 && !routes[i].resources.is_empty() {
                    for &p in &routes[i].resources {
                        g.slots[p].usage += 1;
                    }
                    continue;
                }
                return Solution::Missing(i);
            };
            for &p in &path.resources {
                g.slots[p].usage += 1;
            }
            routes[i] = path;
        }
        for p in held.drain(..) {
            g.slots[p].usage -= 1;
        }
        for (count, slots) in &mut hands {
            slots.sort_by_key(|&p| (g.slots[p].usage, g.slots[p].history));
            for &p in slots.iter().take(*count) {
                g.slots[p].usage += 1;
                held.push(p);
            }
        }
        // A protected tower may cost more than an occupied tile. A hard pass
        // keeps only replacements that remove contention without introducing it.
        if legalize && round >= 5 && (round % 6 == 5 || round + 1 == rounds || stalled) {
            g.weight = INF;
            for &i in &order {
                if !routes[i].resources.iter().any(|&p| g.slots[p].usage > 1) {
                    continue;
                }
                for &p in &routes[i].resources {
                    g.slots[p].usage -= 1;
                }
                let path = match &nets[i] {
                    Net::Belt(a, b, c, d) => {
                        g.bend = early_bend;
                        g.connect(*a, *b, *c, *d, domains[i])
                    }
                    Net::Pipe(ps) => {
                        g.bend = 0;
                        let attempt = g.pipes(ps, i + 1);
                        if limit > 0 && attempt.as_ref().is_none_or(|q| !q.simple()) {
                            g.reconnect(ps, i + 1, &routes[i], ((round / 6) % 4) as i32)
                        } else {
                            attempt
                        }
                    }
                };
                if let Some(candidate) = path {
                    if candidate.resources.iter().all(|&p| g.slots[p].usage == 0)
                        && candidate
                            .resources
                            .iter()
                            .copied()
                            .collect::<HashSet<_>>()
                            .len()
                            == candidate.resources.len()
                    {
                        routes[i] = candidate;
                    }
                }
                for &p in &routes[i].resources {
                    g.slots[p].usage += 1;
                }
            }
        }
        if !preview && (round % 6 == 5 || stalled) {
            g.flip_lanes(merges, &mut nets, &mut routes, &mut archive, false);
        }
        misses.clear();
        let mut count = 0;
        for s in &mut g.slots {
            if s.usage > 1 {
                count += 1;
                s.history += (s.usage - 1) * (12 + (round / 4).min(20) as i32);
            }
        }
        if limit > 0 && count > 0 && !preview {
            archive.remember(&routes);
            if count <= 20 && (round % 12 == 11 || round + 1 == rounds || stalled) {
                let budget = if round + 1 == rounds || stalled {
                    6000
                } else {
                    160
                };
                if archive.combine(&mut g, &mut routes, &held, budget) {
                    assert!(g.slots.iter().all(|slot| slot.usage <= 1));
                    count = 0;
                }
            }
        }
        if count>0 && request.cohesive && !preview && limit>0 {
            let last=round+1==rounds || (stalled && count>=best);
            if !last && count<best && count<=6{
                snapshot=Some(resolve::Snapshot::new(&g,&routes,&held,&nets));
            }
            if last && count.min(best)<=6 {
                if count>best {
                    if let Some(prior)=snapshot.take(){
                        prior.restore(&mut g,&mut routes,&mut held,&mut nets);
                        count=best;
                    }
                }
                if resolve::resolve(&mut g,&nets,&domains,&mut routes,early_bend,limit*2){
                    count=0;
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        if !preview && (round == 0 || count < best || round + 1 == rounds || round % 6 == 5) {
            crate::progress::congestion(count, best.min(count));
        }
        if count>0 {
            if let Some(record)=observe.as_mut(){record(round+1,&routes,&g.slots);}
        }
        if preview && (count == 0 || round + 1 == rounds) {
            let used: Vec<_> = g.slots[..g.n]
                .iter()
                .enumerate()
                .filter_map(|(p, s)| (s.usage > 0).then_some(p))
                .collect();
            let hot: Vec<_> = g
                .slots
                .iter()
                .enumerate()
                .filter_map(|(p, s)| (s.usage > 1).then_some(p % g.n))
                .collect();
            let estimates = routes.iter().enumerate().map(|(i,r)| {
                let mut stats=r.estimate(&g);
                if let (Some(domain),Some((k,_)))=(domains[i],r.choice) {
                    let active=domain.options[k].length;
                    stats[0]=(stats[0]+active).saturating_sub(domain.original);
                }
                stats
            }).collect::<Vec<_>>();
            let launches=routes.iter().filter_map(|r|r.edges.first())
                .filter(|e|e.from%g.w==1 && matches!(e.kind,5|14))
                .map(|e|[e.from,e.to]).collect::<Vec<_>>();
            return Solution::Preview { occupied:used, hot, estimates, launches };
        }
        if count == 0 {
            let choices=g.commit_terminals(&request.domains,&mut routes,&mut nets);
            g.bend = bend;
            if tax > 0 {
                g.tidy(&nets, &mut routes, &protected, tax,request.cohesive.then_some(&request.hull));
            }
            if polish_pipes > 0 {
                g.polish_pipes(&nets, &mut routes, &protected, polish_pipes,request.cohesive.then_some(&request.hull));
            }
            if let Some(cfg) = hardware {
                g.exchange_menu(&nets, &mut routes, cfg, &protected);
            }
            if tax > 0
                && !crate::inserters::allowed(crate::board::STACK)
                && crate::inserters::allowed(crate::inserters::LONG)
            {
                g.shorten_detours(&nets, &mut routes, &protected);
                g.flip_lanes(merges, &mut nets, &mut routes, &mut archive, true);
                g.merge_trunks(&nets, &mut routes, merges, &mut installed);
            }
            return Solution::Routed {
                rounds: round+1,
                paths: routes.into_iter().map(|r|r.edges).collect(),
                merges: installed,
                choices,
            };
        }
        if count < best {
            last_gain = round;
            best_nets = routes
                .iter()
                .enumerate()
                .filter_map(|(i, r)| {
                    r.resources
                        .iter()
                        .any(|&p| g.slots[p].usage > 1)
                        .then_some(i)
                })
                .collect();
            best = count;
            conflicts = g
                .slots
                .iter()
                .enumerate()
                .filter_map(|(i, s)| if s.usage > 1 { Some(i) } else { None })
                .collect();
        } else if stalled {
            break;
        }
        for (i, r) in routes.iter().enumerate() {
            if r.resources.iter().any(|&p| g.slots[p].usage > 1) {
                misses.insert(i);
            }
        }
    }
    Solution::Conflict { count: best, nets: best_nets, resources: conflicts }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_departures_match_the_union_of_individual_searches() {
        for blocked in 0..64{
            let mut g=Grid::new(8,6,false);
            let (a,z)=(2*8+2,3*8+6);
            g.slots[a].blocked=true;
            g.slots[z].blocked=true;
            for (i,p) in [a-8,a+1,a+8,a-1,z-1,z-8].into_iter().enumerate(){
                g.slots[p].blocked=blocked&(1<<i)!=0;
            }
            let individual=(0..4).map(|d|g.belt(a,d,z,1).is_some()).collect::<Vec<_>>();
            for mask in 1u8..16 {
                let d=mask.trailing_zeros() as usize;
                g.departures[a]=mask;
                let combined=g.belt(a,d,z,1);
                assert_eq!(combined.is_some(),(0..4).any(|i|mask&(1<<i)!=0 && individual[i]));
                if let Some(path)=combined{
                    let first=path.edges[0].from;
                    assert!((0..4).any(|i|mask&(1<<i)!=0 && g.step(a,i)==Some(first)));
                }
            }
        }
    }

    #[test]
    fn integer_frontier_preserves_ties_and_overflow_across_resets() {
        for cells in [1, 65, 4096, 20000, u32::MAX as usize / 4 + 1] {
            let mut queue = Frontier::new(cells);
            let mut sorted = BinaryHeap::new();
            let mut seed = 81013_u64;
            for n in 0..2048 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let costs = [
                    -1,
                    0,
                    1,
                    63,
                    64,
                    65,
                    4094,
                    4095,
                    4096,
                    INF,
                    (seed >> 52) as i32,
                ];
                let key = Reverse((
                    costs[n % costs.len()],
                    -(n as i32 % 7),
                    (seed >> 32) as usize,
                ));
                queue.push(key);
                sorted.push(key);
                if n % 3 == 0 {
                    assert_eq!(queue.pop(), sorted.pop());
                }
                if n % 761 == 0 {
                    queue.clear();
                    sorted.clear();
                    assert_eq!(queue.pop(), None);
                }
            }
            while let Some(item) = sorted.pop() {
                assert_eq!(queue.pop(), Some(item));
            }
            assert_eq!(queue.pop(), None);
        }
    }

    #[test]
    fn an_outward_excursion_pays_for_the_extra_row_once() {
        let mut g=Grid::new(12,10,false);
        g.outline([1,2,11,7],10);
        let at=|x:usize,y:usize|y*12+x;
        assert_eq!(g.opening(at(3,6),at(3,7)),100);
        assert_eq!(g.opening(at(3,7),at(8,7)),0);
        assert_eq!(g.opening(at(8,7),at(8,6)),0);
        assert_eq!(g.opening(at(5,4),at(5,0)),200);
        assert_eq!(g.opening(at(1,4),at(0,4)),50);
    }

    #[test]
    fn preview_charges_buried_tiles_once_and_keeps_pin_tiles_outside() {
        let mut g = Grid::new(13, 3, false);
        let (a, z) = (13 + 1, 13 + 11);
        g.slots[z].blocked = true;
        let surface = g.belt(a, 1, z, 1).unwrap();
        assert_eq!(surface.estimate(&g), [9, 0, 0, 0]);
        for i in 0..3 {
            g.slots[i * 13 + 6].blocked = true;
        }
        let tunnel = g.belt(a, 1, z, 1).unwrap();
        assert_eq!(tunnel.estimate(&g), [9, 1, 0, 0]);
        g.slots[tunnel.resources[0]].usage = 2;
        assert_eq!(tunnel.estimate(&g), [9, 1, 0, 1]);
    }

    #[test]
    fn lane_mask_rejects_an_open_approach_on_the_wrong_side() {
        let mut g = Grid::new(9, 7, false);
        let start = 3 * 9 + 1;
        let finish = 3 * 9 + 7;
        g.slots[finish].blocked = true;
        let east = 1;
        let south = 2;
        let allowed = east | 4 | (16 << east) | (16 << south);
        let path = g.belt(start, east, finish, allowed).unwrap();
        assert_eq!(path.edges.last().unwrap().to, finish - 1);
        g.slots[finish - 1].blocked = true;
        let path = g.belt(start, east, finish, allowed).unwrap();
        assert_eq!(path.edges.last().unwrap().to, finish - 9);
        g.slots[finish - 9].blocked = true;
        assert!(g.belt(start, east, finish, allowed).is_none());
        assert!(g.belt(start, east, finish, east | 4).is_some());
    }

    #[test]
    fn tunnel_steps_end_at_the_grid_boundary() {
        for (w, h) in [(1, 1), (1, 12), (5, 3), (16, 9)] {
            let g = Grid::new(w, h, false);
            for start in 0..g.n {
                for dir in 0..4 {
                    let (limit, delta) = g.ray(start, dir);
                    let mut cell = start;
                    for distance in 1..=limit {
                        let next = cell.wrapping_add_signed(delta);
                        assert_eq!(g.step(cell, dir), Some(next));
                        assert_eq!(g.distance(start, next), distance);
                        cell = next;
                    }
                    assert_eq!(g.step(cell, dir), None);
                }
            }
        }
    }

    #[test]
    fn a_fluid_path_reprices_cells_when_the_network_changes() {
        let mut g = Grid::new(3, 1, false);
        g.fixed[0] = 1;
        g.fixed[2] = 1;
        g.tree[2] = true;
        assert!(g.pipe_path(&[0], Some(2), 1, &[]).is_some());
        g.wet[1] = 2;
        assert!(g.pipe_path(&[0], Some(2), 1, &[]).is_none());
        g.wet[1] = 0;
        g.epoch = u32::MAX;
        assert!(g.pipe_path(&[0], Some(2), 1, &[]).is_some());
        g.slots[1].blocked = true;
        assert!(g.pipe_path(&[0], Some(2), 1, &[]).is_none());
    }

    fn occupying(p: usize) -> Route {
        Route {
            resources: vec![p],
            ..Route::default()
        }
    }

    #[test]
    fn last_substitution_can_resolve_a_conflict() {
        let mut g = Grid::new(4, 3, true);
        let mut routes = [occupying(1), occupying(1)];
        g.slots[1].usage = 2;
        let pool = Archive {
            paths: vec![vec![occupying(3)], vec![]],
            limit: 1,
        };
        assert!(!pool.combine(&mut g, &mut routes, &[3], 1));
        assert!(pool.combine(&mut g, &mut routes, &[], 1));
        assert_eq!(routes[0].resources, [3]);
        assert_eq!((g.slots[1].usage, g.slots[3].usage), (1, 1));
    }

    #[test]
    fn rejected_branch_restores_routes_and_usage() {
        let mut g = Grid::new(4, 3, true);
        let mut routes = [occupying(1), occupying(1), occupying(3)];
        g.slots[1].usage = 2;
        g.slots[3].usage = 1;
        let pool = Archive {
            paths: vec![vec![occupying(3)], vec![], vec![occupying(4)]],
            limit: 1,
        };
        assert!(!pool.combine(&mut g, &mut routes, &[], 1));
        assert_eq!(routes[0].resources, [1]);
        assert_eq!((g.slots[1].usage, g.slots[3].usage), (2, 1));
        assert!(pool.combine(&mut g, &mut routes, &[], 2));
        assert_eq!(routes[2].resources, [4]);
    }

    #[test]
    fn isolated_mouths_are_an_alternate_for_the_complete_negotiation() {
        let mut request = Request {
            w: 6,
            h: 3,
            rounds: 1,
            nets: vec![Net::Pipe(vec![7, 10])],
            wet: vec![(8, 2), (9, 2)],
            costs: Costs {
                polish: 0,
                pipe_passes: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        for p in [0, 5, 6, 7, 10, 11].into_iter().chain(12..18) {
            request.blocked.insert(p);
        }
        let surface = negotiate_faces(&request, false);
        let isolated = negotiate_faces(&request, true);
        assert!(matches!(&surface, Solution::Routed { paths, .. }
            if paths[0].iter().all(|e| e.kind == 8)));
        assert!(matches!(&isolated, Solution::Routed { paths, .. }
            if paths[0].iter().any(|e| e.kind >= 9)));
        assert_eq!(negotiate(&request), surface);
        for p in 1..5 {
            request.blocked.insert(p);
        }
        assert!(matches!(negotiate_faces(&request, false), Solution::Missing(0)));
        assert_eq!(negotiate(&request), isolated);
    }

    #[test]
    fn pipe_path_can_detour_around_its_own_mouth() {
        let mut g = Grid::new(6, 6, true);
        g.weight = INF;
        let field = ["~#~.#A", "#...~.", "#....#", ".#.~~.", "#.B.#.", "~###~#"];
        for (p, cell) in field.concat().bytes().enumerate() {
            g.slots[p].blocked = matches!(cell, b'#' | b'A' | b'B');
            if cell == b'~' {
                g.wet[p] = 2;
            }
            if matches!(cell, b'A' | b'B') {
                g.fixed[p] = 1;
            }
        }
        g.tree[26] = true;
        let initial = g.pipe_path(&[5], Some(26), 1, &[]).unwrap().0;
        assert!(g.pipe_collision(&initial).is_some());
        let fixed = g.pipe_search(&[5], Some(26), 1).unwrap().0;
        assert!(g.pipe_collision(&fixed).is_none());
        assert!(fixed.iter().any(|e| e.kind >= 9));
        g.slots[13].blocked = true;
        assert!(g.pipe_search(&[5], Some(26), 1).is_none());
    }

    #[test]
    fn fluid_seams_are_shared_but_parallel_tunnels_conflict() {
        let g = Grid::new(8, 6, true);
        let pipe = |p| Edge {
            from: p,
            to: p,
            kind: 8,
        };
        assert!(g.pipe_collision(&[pipe(9), pipe(10)]).is_none());
        let horizontal = Edge {
            from: 9,
            to: 13,
            kind: 10,
        };
        let vertical = Edge {
            from: 3,
            to: 27,
            kind: 11,
        };
        assert!(g.pipe_collision(&[horizontal, vertical]).is_none());
        let overlap = Edge {
            from: 14,
            to: 10,
            kind: 12,
        };
        assert!(g.pipe_collision(&[horizontal, overlap]).is_some());
    }
}
