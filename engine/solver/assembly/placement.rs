//! Pack a new incidence graph without inheriting a crop, lane order or
//! machine offsets. A partial assignment reserves both occupied cells and
//! approach tiles. A complete one still needs a terminal and routing solve.
use super::*;
use crate::board::E;
use crate::solver::floor::{wire, Floor, Move, Placement, Port, Proposal, Target};
use std::collections::BTreeSet;

mod raster;
mod service;
pub(crate) use service::supply_layouts;
mod perimeter;
pub(crate) use perimeter::unanchored;
use raster::{Grid,Mask};

#[derive(Clone)]
struct Layout {
    rows: Grid,
    picks: Vec<Option<Placement>>,
    score: i64,
}

struct Link {
    port: Port,
    peer: Target,
    weight: i32,
    incoming: bool,
}

struct Model<'a> {
    floor: &'a Floor,
    masks: Vec<Vec<Mask>>,
    links: Vec<Vec<Link>>,
    exits: Vec<usize>,
    flexible:bool,
}

pub(super) fn mix(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}

impl<'a> Model<'a> {
    fn new(floor: &'a Floor, flexible:bool) -> Self {
        let masks = floor
            .units
            .iter()
            .map(|u| u.shapes.iter().map(|s|if flexible{Mask::flexible(s)}else{Mask::new(s)}).collect())
            .collect();
        let mut links: Vec<Vec<_>> = floor.units.iter().map(|_| vec![]).collect();
        let mut exits = BTreeSet::new();
        for n in &floor.nets {
            let i = n.start.0;
            links[i].push(Link {
                port: n.start.1,
                peer: n.to,
                weight: n.weight,
                incoming: false,
            });
            match n.to {
                Target::Output => {
                    exits.insert(i);
                }
                Target::Peer(e) => links[e.0].push(Link {
                    port: e.1,
                    peer: Target::Peer(n.start),
                    weight: n.weight,
                    incoming: true,
                }),
                _ => {}
            }
        }
        Self {
            floor,
            masks,
            links,
            exits: exits.into_iter().collect(),
            flexible,
        }
    }

    fn extent(&self, i: usize) -> Option<(usize, P)> {
        // The east-facing case can terminate without a separate elbow.
        // A terminal in another direction still has an external route.
        let u = &self.floor.units[i];
        u.shapes
            .iter()
            .enumerate()
            .filter_map(|(k, s)| {
                let east = self.links[i]
                    .iter()
                    .filter(|n| matches!(n.peer, Target::Output))
                    .all(|l| s.at(l.port, P(0, 0)).d == E);
                east.then_some((k, self.masks[i][k].size))
            })
            .min_by_key(|&(k, size)| (size.1, size.0, k))
            .or_else(||self.flexible.then(||self.masks[i].iter().enumerate()
                .map(|(k,m)|(k,m.size)).min_by_key(|&(k,s)|(s.1,s.0,k))).flatten())
    }

    fn sizes(&self, job: &Job, bound: i64, round: usize,rect:bool) -> Vec<P> {
        let mut spans = Vec::new();
        let mut h = 0;
        let mut w = 0;
        let mut other = 0i64;
        let mut area = 0i64;
        for (i, _) in self.floor.units.iter().enumerate() {
            let Some((shape, size)) = self.extent(i) else {
                return vec![];
            };
            let mass = self.masks[i]
                .iter()
                .map(|m| i64::from(if rect{m.size.area()}else{m.body_area}))
                .min()
                .unwrap();
            if self.exits.contains(&i) {
                h += size.1;
                w=w.max(if rect {size.0} else {self.masks[i][shape].body_size.0});
                area += if rect{i64::from(size.area())}else{mass};
            } else {
                other += mass;
            }
        }
        if h <= 0 {
            return vec![];
        }
        for slack in 0..=self.exits.len() + 1 {
            let y = h + slack as i32;
            if job.max_interface.is_some_and(|n| y > n) {
                continue;
            }
            // The two estimates distinguish space below a short output bank
            // from the common space in front of the longest bank.
            let narrow = ((area + other + i64::from(y) - 1) / i64::from(y)) as i32;
            let front = w + ((other + i64::from(y) - 1) / i64::from(y)) as i32;
            let cap = (bound / i64::from(y)).min(crate::fabric::GRID_TILES/i64::from(y)-2) as i32;
            let lower = narrow.max(w + i32::from(rect));
            let upper = job
                .max_depth
                .unwrap_or(cap)
                .min(cap)
                .min(front + 2 * slack as i32 + 8);
            if upper < lower {
                continue;
            }
            for x in lower..=upper {
                let rank =
                    (x - front).abs() + slack as i32 + ((x as usize + round + slack) % 3) as i32;
                spans.push((rank, P(x + 2, y)));
            }
        }
        spans.sort_unstable();
        spans.into_iter().map(|(_, s)| s).collect()
    }

    fn anchor(&self, size: P, seed: u32, rect: bool) -> Option<Layout> {
        let mut state = Layout {
            picks: vec![None; self.links.len()],
            rows: Grid::new(size),
            score: 0,
        };
        let mut order = self.exits.clone();
        order.sort_by_key(|&i| mix(seed ^ (i as u32)));
        let mut slack = size.1;
        for &i in &order {
            slack -= self.extent(i)?.1 .1;
        }
        if slack < 0 {
            return None;
        }
        let mut y = 0;
        for &i in &order {
            let (k, extent) = self.extent(i)?;
            let shape = &self.floor.units[i].shapes[k];
            let mask = &self.masks[i][k];
            let z = mix(seed.wrapping_add(i as u32));
            let gap = (z % ((slack + 1) as u32)) as i32;
            y += gap;
            slack -= gap;
            let meter = self.links[i]
                .iter()
                .filter(|l| matches!(l.peer, Target::Output))
                .map(|l| shape.at(l.port, P(0, 0)).p.0)
                .max()?;
            let x = if rect {
                (size.0-4-meter).min(size.0-1-extent.0-mask.lo.0)
            } else {
                let clearance=((z>>8) % 3) as i32;
                (size.0-2-meter-clearance)
                    .min(size.0-1-shape.size.0)
                    .min(size.0-extent.0-mask.lo.0)
            };
            let at = P(x, y - mask.lo.1);
            if x<=0 || x+mask.lo.0<i32::from(rect) {
                return None;
            }
            mask.reserve(&mut state.rows, at, rect);
            state.picks[i] = Some(Placement { at, shape: k });
            y += extent.1;
        }
        Some(state)
    }

    fn cost(&self, i: usize, p: Placement, state: &Layout, size: P, seed: u32) -> i64 {
        let shape = &self.floor.units[i].shapes[p.shape];
        let mut score = i64::from(shape.local_cost.min(40));
        for link in &self.links[i] {
            let here = shape.at(link.port, p.at);
            if !matches!(link.port,Port::Pipe(_)) {
                let approach=if matches!(link.port,Port::In(_)){here.before()}else{here.next()};
                let edge=approach.0==0 || approach.0==size.0-1;
                // Only a compatible external endpoint can occupy the edge.
                // Internal nets need another approach or a changed junction.
                let exterior=match link.peer {
                    Target::Input=>approach.0==0 && here.d==E,
                    Target::Output=>approach.0==size.0-1 && here.d==E,
                    _=>false,
                };
                if edge && !exterior {
                    score+=i64::from(size.0+size.1)*8;
                } else if state.rows.used(approach) {
                    // Shared launch clearances also include legal meetings.
                    // Let the router resolve them after independent launches.
                    let aligned=if let Target::Peer(end)=link.peer {
                        state.picks[end.0].is_some_and(|o|{
                            let target=self.floor.units[end.0].shapes[o.shape].at(end.1,o.at);
                            (if link.incoming{target.next()}else{target.before()})==approach
                        })
                    }else{false};
                    if !aligned {score+=i64::from(size.0+size.1);}
                }
            }
            let dist = match link.peer {
                Target::Output => size.0 - here.p.0,
                Target::Input => here.p.0 + if here.d == E { 0 } else { 2 },
                Target::Source(q) => here.p.distance(q),
                Target::Peer(end) => {
                    if let Some(other) = state.picks[end.0] {
                        let target =
                            self.floor.units[end.0].shapes[other.shape].at(end.1, other.at);
                        let cost = if link.incoming {
                            wire(target, here)
                        } else {
                            wire(here, target)
                        };
                        (cost + 2 * here.p.distance(target.p)) / 3
                    } else {
                        let q = if link.incoming {
                            here.before()
                        } else {
                            here.next()
                        };
                        (2 - q.0.min(q.1).min(size.0 - 1 - q.0).min(size.1 - 1 - q.1)).max(0)
                    }
                }
            };
            let factor = mix(seed ^ ((link.port_number() as u32).wrapping_mul(123))) % 4;
            score += i64::from(link.weight.clamp(1, 6) + factor as i32) * i64::from(dist);
        }
        score
    }

    fn assignments(&self, size: P, seed: u32, width: usize, rect: bool) -> Vec<Proposal> {
        let Some(start) = self.anchor(size, seed, rect) else {
            return vec![];
        };
        self.fill(size,seed,width,rect,start,false)
    }

    fn fill(&self,size:P,seed:u32,width:usize,rect:bool,start:Layout,open:bool)->Vec<Proposal>{
        // Boundary loaders consume independent approaches before their
        // streams can be merged. Sample aisle widths as part of the domain,
        // including direct landings with no dedicated aisle.
        let launches = self
            .links
            .iter()
            .flatten()
            .filter(|l| matches!(l.peer, Target::Input))
            .count();
        let max_open = launches.isqrt().min((size.0 - 2) as usize);
        let reserve = if open && seed.is_multiple_of(2) || max_open == 0 || !rect && seed.is_multiple_of(4) {
            0
        } else {
            1 + ((seed >> 11) as usize % max_open)
        };
        let mut unplaced = (0..self.links.len())
            .filter(|&i| start.picks[i].is_none())
            .collect::<Vec<_>>();
        let mut beam = vec![start];
        while !unplaced.is_empty() {
            let ith = unplaced
                .iter()
                .enumerate()
                .max_by_key(|&(_, &i)| {
                    let mass = self.masks[i].iter().map(|m| m.size.area()).min().unwrap();
                    let joined = self.links[i]
                        .iter()
                        .filter(
                            |l| matches!(l.peer,Target::Peer(z) if beam[0].picks[z.0].is_some()),
                        )
                        .count();
                    mass + joined as i32 * 8 + (mix(seed ^ (i as u32)) % 23) as i32
                })
                .unwrap()
                .0;
            let i = unplaced.swap_remove(ith);
            let mut options = Vec::new();
            for (parent, state) in beam.iter().enumerate() {
                let mut bins = vec![None; 2 * width];
                for (k, mask) in self.masks[i].iter().enumerate() {
                    let shape=&self.floor.units[i].shapes[k];
                    let wet=!shape.wet.is_empty() || !shape.openings.is_empty();
                    mask.positions(&state.rows,rect,reserve as i32,|at|{
                        if wet && state.picks.iter().enumerate().any(|(j,v)|v.is_some_and(|other|{
                            let q=&self.masks[j][other.shape];
                            mask.footprint.mixes(&q.footprint,other.at-at)
                                || q.footprint.mixes(&mask.footprint,at-other.at)
                        })) {return;}
                            let p = Placement { at, shape: k };
                            let random =
                                mix(seed ^ ((k as u32) << 16) ^ ((at.0 as u32) << 8) ^ at.1 as u32);
                            let distance = self.cost(i, p, state, size, seed);
                            let rank = state.score
                                + distance
                                + i64::from((random >> 16) % (6 + seed % 23));
                            let bucket = (random as usize) % bins.len();
                            let item = (rank, parent, p);
                            if bins[bucket].is_none_or(|other| item < other) {
                                bins[bucket] = Some(item);
                            }
                    });
                }
                options.extend(bins.into_iter().flatten());
            }
            options.sort_unstable();
            let mut used = BTreeSet::new();
            let mut next = Vec::new();
            for (score, parent, p) in options {
                if !used.insert(p) && next.len() >= width / 2 {
                    continue;
                }
                let mut child = beam[parent].clone();
                self.masks[i][p.shape].reserve(&mut child.rows, p.at, rect);
                // With no preassigned output banks, a cheap pose can consume
                // the last position of another bank before it enters the beam.
                if open && unplaced.iter().any(|&u|
                    !self.masks[u].iter().any(|m|m.fits(&child.rows,reserve as i32))) {
                    continue;
                }
                child.picks[i] = Some(p);
                child.score = score;
                next.push(child);
                if next.len() >= width {
                    break;
                }
            }
            if next.is_empty() {
                return vec![];
            }
            beam = next;
        }
        beam.into_iter()
            .map(|s| {
                let changes = s
                    .picks
                    .into_iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let place = p.unwrap();
                        let unit = &self.floor.units[i];
                        Move {
                            id: unit.id,
                            code: unit.shapes[place.shape].code,
                            at: place.at,
                        }
                    })
                    .collect();
                Proposal {
                    size,
                    changes,
                    cost: s.score,
                    pads: vec![],
                }
            })
            .collect()
    }
}
impl Link {
    fn port_number(&self) -> usize {
        match self.port {
            Port::In(n) => n,
            Port::Out(n) => n + 1,
            Port::Pipe(n) => n + 2,
        }
    }
}

pub(crate) fn distribute(
    floor: &Floor,
    job: &Job,
    bound: i64,
    round: usize,
    limit: usize,
) -> Vec<Proposal> {
    if floor.units.is_empty() || bound<1 {
        return vec![];
    }
    let m = Model::new(floor,false);
    let open=(crate::fabric::lanes::flexible_feeds(job) || job.design.contains_key("assembly"))
        .then(||Model::new(floor,true));
    let flexible=open.as_ref().map(|f|f.sizes(job,bound,round,false)).unwrap_or_default();
    let rectangular = m.sizes(job,bound,round,true);
    let exact = m.sizes(job,bound,round,false);
    let mut out = Vec::new();
    let width=if floor.global_window(){14}else{(320/floor.units.len()).clamp(2,12)};
    for j in 0..limit {
        let defer=!flexible.is_empty() && (j%4>=2 || exact.is_empty() && rectangular.is_empty());
        let rect=!defer && j%3!=2 && !rectangular.is_empty();
        let sizes=if defer{&flexible}else if rect{&rectangular}else{&exact};
        let model=if defer{open.as_ref().unwrap()}else{&m};
        if sizes.is_empty(){continue;}
        let seed=mix(job.seed.wrapping_add(mix(round as u32)).wrapping_add(j as u32));
        let i = if j < 2 {
            j % sizes.len()
        } else {
            let sample=if j%2==0 {sizes.len().div_ceil(3)}else{sizes.len()};
            (seed as usize) % sample
        };
        let mut candidates = model.assignments(sizes[i], seed, width, rect);
        candidates.sort_by_key(|s| s.cost);
        out.extend(candidates.into_iter().take(4));
    }
    out
}
