//! Physical domains independent of the graph builder. Coordinates are
//! relative to a shape's north-west tile; the interface is outside the body.
use crate::board::{Pin, P};
use crate::solver::finite::{Model, BLOCKED, WIDTH};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Port {
    In(usize),
    Out(usize),
    Pipe(usize),
}

#[derive(Clone, Copy)]
pub(crate) struct End(pub usize, pub Port);

#[derive(Clone, Copy)]
pub(crate) enum Target {
    Peer(End),
    Input,
    Output,
    Source(P),
}

#[derive(Clone)]
pub(crate) struct Net {
    pub start: End,
    pub to: Target,
    pub weight: i32,
}

#[derive(Default,Clone)]
pub(crate) struct Shape {
    pub code: u8,
    pub local_cost: i32,
    pub west: i32,
    pub size: P,
    pub body: Vec<P>,
    pub clear: Vec<P>,
    pub inputs: Vec<Pin>,
    /// Raw material ordinal and fraction of an external belt for each input.
    pub intake: Vec<Option<(usize,f64)>>,
    pub pickup_rows:Vec<Vec<P>>,
    pub outputs: Vec<Pin>,
    pub pipes: Vec<P>,
    pub wet: Vec<(P, usize)>,
    pub openings: Vec<(P, usize)>,
    pub beacon_load: Vec<(P, i32, usize)>,
    pub beacons: Vec<P>,
}

impl Shape {
    /// A movable merge or a pin with several arrival headings can use a
    /// different approach. Each pin releases one claim. A second reservation
    /// for another device at that tile remains in force.
    pub(super) fn fixed_clearances(&self)->Vec<P>{
        let mut clear=self.clear.clone();
        for pin in &self.inputs {
            if pin.arrivals!=0 || self.inputs.iter().any(|other|other.p==pin.p && other.d==pin.d^2) {
                if let Some(i)=clear.iter().position(|&q|q==pin.before()){
                    clear.swap_remove(i);
                }
            }
        }
        clear
    }

    pub(crate) fn at(&self, port: Port, origin: P) -> Pin {
        let pin = match port {
            Port::In(i) => self.inputs[i],
            Port::Out(i) => self.outputs[i],
            Port::Pipe(i) => Pin::new(self.pipes[i], 0),
        };
        pin.shift(origin)
    }
}

#[derive(Clone)]
pub(crate) struct Unit {
    pub id: usize,
    pub at: P,
    pub shapes: Vec<Shape>,
}

#[derive(Clone)]
pub(crate) struct Floor {
    pub size: P,
    pub units: Vec<Unit>,
    pub nets: Vec<Net>,
}

impl Floor {
    /// The contact router reassigns conditional arrivals after repositioning.
    /// Retain the original masks as a separate set of conservative proposals.
    pub(crate) fn with_movable_inlets(&self,job:&crate::plan::Job)->Option<Self>{
        if self.size!=P::default() || !(job.design.contains_key("assembly") ||
            crate::fabric::lanes::flexible_feeds(job)) {return None;}
        let mut alternate=self.clone();
        let mut changed=false;
        for unit in &mut alternate.units {
            for s in &mut unit.shapes {
                let fixed=s.fixed_clearances();
                if fixed.len()!=s.clear.len() {
                    changed=true;
                    s.clear=fixed;
                }
            }
        }
        changed.then_some(alternate)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Placement {
    pub at: P,
    pub shape: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Move {
    pub id: usize,
    pub code: u8,
    pub at: P,
}

#[derive(Clone, Debug)]
pub(crate) struct Proposal {
    pub size: P,
    pub changes: Vec<Move>,
    pub cost: i64,
    pub pads: Vec<P>,
}

pub(crate) struct Region {
    pub size: P,
    pub domains: Vec<Vec<Placement>>,
    pub problem: Model,
    pub pads: Vec<Vec<P>>,
}

#[derive(Clone, Copy)]
pub(crate) struct Prices {
    pub belt: i32,
    pub pipe: i32,
    pub movement: i32,
}

pub(crate) fn wire(a: Pin, b: Pin) -> i32 {
    let d = b.p - a.p;
    let forward = |face| {
        let f = P::default().step(face, 1);
        f.0 * d.0 + f.1 * d.1
    };
    let turn = if a.d != b.d {
        2
    } else if forward((a.d + 1) % 4) != 0 {
        4
    } else {
        0
    };
    a.p.distance(b.p) + turn + 7 * i32::from(forward(a.d) <= 0) + 5 * i32::from(forward(b.d) <= 0)
}

// Occupancy and clearances are independent: two launch clearances can be
// the same tile, but a body must not cover a reserved approach.
pub(super) struct Footprint {
    size: P,
    tiles: Vec<u8>,
    low: P,
    high: P,
    contacts: BTreeMap<P, usize>,
    wet: Vec<(P, usize)>,
}
impl Footprint {
    pub(super) fn new(shape: &Shape) -> Self {
        Self::with_clearances(shape,&shape.clear)
    }

    pub(super) fn with_clearances(shape:&Shape,clear:&[P])->Self{
        let mut low = P::default();
        let mut high = shape.size;
        for p in clear {
            low = P(low.0.min(p.0), low.1.min(p.1));
            high = P(high.0.max(p.0 + 1), high.1.max(p.1 + 1));
        }
        let size = high - low;
        let mut tiles = vec![0; size.area() as usize];
        for &p in clear {
            tiles[(p - low).index(size.0)] = 1;
        }
        for &p in &shape.body {
            tiles[(p - low).index(size.0)] = 2;
        }
        let mut contacts = BTreeMap::new();
        let mut add = |p, id| {
            let index = contacts.entry(p).or_insert(id);
            if *index != id {
                *index = usize::MAX;
            }
        };
        for &(p, id) in &shape.wet {
            for next in p.neighbors() {
                add(next, id);
            }
        }
        for &(p, id) in &shape.openings {
            add(p, id);
        }
        Self {
            size,
            wet: shape.wet.clone(),
            contacts,
            tiles,
            low,
            high,
        }
    }

    pub(super) fn fits(&self, p: P, size: P) -> bool {
        let lo = p + self.low;
        let hi = p + self.high;
        lo.0 >= 1 && lo.1 >= 0 && hi.0 < size.0 && hi.1 <= size.1
    }

    /// The machine stays inside the build area. Only the approach tile of
    /// an input/output may coincide with an unassigned interface loader.
    pub(super) fn fits_boundary(&self,p:P,shape:&Shape,size:P)->bool {
        let end=p+shape.size;
        p.0>=1 && p.1>=0 && end.0<size.0 && end.1<=size.1
            && (p+self.low).inside(size)
            && (p+self.high-P(1,1)).inside(size)
    }

    pub(super) fn raster(&self)->(P,P,&[u8]) {
        (self.low,self.size,&self.tiles)
    }

    pub(super) fn mixes(&self, other: &Self, delta: P) -> bool {
        !self.contacts.is_empty()
            && other
                .wet
                .iter()
                .any(|&(p, id)| self.contacts.get(&(p + delta)).is_some_and(|&k| k != id))
    }

    pub(super) fn overlaps(&self, other: &Self, delta: P) -> bool {
        self.clashes(other, delta, false)
    }

    // Rigid neighbours can have a producer already aligned with the next
    // pickup. Only their approach tiles may coincide with the other body.
    fn clashes(&self, other: &Self, delta: P, rigid: bool) -> bool {
        if self.mixes(other, delta) || other.mixes(self, P::default() - delta) {
            return true;
        }
        let shift = delta + other.low - self.low;
        let l = shift.0.max(0);
        let r = (shift.0 + other.size.0).min(self.size.0);
        if l >= r {
            return false;
        }
        for y in shift.1.max(0)..(shift.1 + other.size.1).min(self.size.1) {
            let i = P(l, y).index(self.size.0);
            let j = P(l - shift.0, y - shift.1).index(other.size.0);
            for k in 0..(r - l) as usize {
                if self.tiles[i + k] + other.tiles[j + k] >= 3 + u8::from(rigid) {
                    return true;
                }
            }
        }
        false
    }
}

#[derive(Clone, Copy)]
struct Pair {
    start: Port,
    end: Port,
    weight: i32,
    reversed: bool,
}

impl Floor {
    pub(super) fn pin(&self, i: usize, pick: Placement, port: Port) -> Pin {
        self.units[i].shapes[pick.shape].at(port, pick.at)
    }

    pub fn compile(
        &self,
        size: P,
        domains: Vec<Vec<Placement>>,
        prices: Prices,
        heat: &[(P, i32)],
    ) -> Option<Region> {
        self.compile_from(size,domains,prices,heat,None)
    }

    pub(super) fn compile_from(
        &self,size:P,mut domains:Vec<Vec<Placement>>,prices:Prices,heat:&[(P,i32)],
        reference:Option<&[Placement]>
    )->Option<Region>{
        if self.units.len() != domains.len() || self.units.is_empty() {
            return None;
        }
        let mut fixed = vec![Vec::new(); self.units.len()];
        let mut pairs = BTreeMap::<(usize, usize), Vec<Pair>>::new();
        for &Net {
            start: End(i, port),
            to,
            weight,
        } in &self.nets
        {
            if let Target::Peer(End(j, end)) = to {
                if i != j {
                    pairs.entry((i.min(j), i.max(j))).or_default().push(Pair {
                        start: port,
                        end,
                        weight,
                        reversed: i > j,
                    });
                }
            } else {
                fixed[i].push((port, to, weight));
            }
        }
        let footprints = self
            .units
            .iter()
            .map(|u| u.shapes.iter().map(Footprint::new).collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let mut ranges = Vec::new();
        let mut problem = Model::default();
        for (i, d) in domains.iter_mut().enumerate() {
            d.retain(|c| {
                let m=&footprints[i][c.shape];
                if reference.is_some() && self.size==P::default() {
                    m.fits_boundary(c.at,&self.units[i].shapes[c.shape],size)
                }else{m.fits(c.at,size)}
            });
            if d.is_empty() {
                return None;
            }
            let mut seen = BTreeSet::new();
            d.retain(|c| seen.insert(*c));
            d.truncate(WIDTH);
            let mut lo = size;
            let mut hi = P::default();
            let costs = d
                .iter()
                .map(|&pick| {
                    let mask = &footprints[i][pick.shape];
                    let (a, b) = (pick.at + mask.low, pick.at + mask.high);
                    lo = P(lo.0.min(a.0), lo.1.min(a.1));
                    hi = P(hi.0.max(b.0), hi.1.max(b.1));
                    let mut cost = if let Some(prev)=reference {
                        prices.movement * (pick.at.distance(prev[i].at) + i32::from(pick.shape!=prev[i].shape))
                    }else if self.size == P::default() {
                        0
                    } else {
                        prices.movement
                            * (pick.at.distance(self.units[i].at) + i32::from(pick.shape != 0))
                    };
                    cost += self.units[i].shapes[pick.shape].local_cost;
                    for &(p, w) in heat {
                        let relative = p - a;
                        if relative.inside(mask.size)
                            && mask.tiles[relative.index(mask.size.0)] != 0
                        {
                            cost += w;
                        }
                    }
                    for &(port, to, weight) in &fixed[i] {
                        let pin = self.pin(i, pick, port);
                        let pipe = matches!(port, Port::Pipe(_));
                        let distance = match to {
                            Target::Peer(_) => unreachable!(),
                            Target::Input => {
                                pin.p.0
                                    + if pipe || pin.d == 1 {
                                        0
                                    } else if pin.d == 3 {
                                        8
                                    } else {
                                        3
                                    }
                            }
                            Target::Output => {
                                size.0 - 1 - pin.p.0
                                    + if pipe || pin.d == 1 {
                                        0
                                    } else if pin.d == 3 {
                                        8
                                    } else {
                                        3
                                    }
                            }
                            Target::Source(p) => pin.p.distance(p),
                        };
                        cost = cost.saturating_add(distance.saturating_mul(
                            weight * (if pipe { prices.pipe } else { prices.belt }),
                        ));
                    }
                    cost.min(BLOCKED - 1)
                })
                .collect();
            ranges.push((lo, hi));
            problem.variable(costs);
        }
        for (i, a) in domains.iter().enumerate() {
            for (j, b) in domains.iter().enumerate().skip(i + 1) {
                let ((x, y), (l, h)) = (ranges[i], ranges[j]);
                let intersect = x.0 <= h.0 && y.0 >= l.0 && x.1 <= h.1 && y.1 >= l.1;
                let relations = pairs.get(&(i, j)).map_or(&[][..], Vec::as_slice);
                if !intersect && relations.is_empty() {
                    continue;
                }
                let mut costs = Vec::with_capacity(a.len() * b.len());
                for &p in a {
                    for &q in b {
                        let locked = self.size != P::default()
                            && p.shape == 0
                            && q.shape == 0
                            && p.at - self.units[i].at == q.at - self.units[j].at;
                        if intersect
                            && footprints[i][p.shape].clashes(
                                &footprints[j][q.shape],
                                q.at - p.at,
                                locked,
                            )
                        {
                            costs.push(BLOCKED);
                            continue;
                        }
                        let mut cost = 0i32;
                        for pair in relations {
                            let ((from, src), (to, dst)) = if pair.reversed {
                                ((j, q), (i, p))
                            } else {
                                ((i, p), (j, q))
                            };
                            let start = self.pin(from, src, pair.start);
                            let end = self.pin(to, dst, pair.end);
                            let price = if matches!(pair.start, Port::Pipe(_)) {
                                start.p.distance(end.p) * prices.pipe
                            } else {
                                wire(start, end) * prices.belt
                            };
                            cost = cost.saturating_add(pair.weight.saturating_mul(price));
                        }
                        costs.push(cost.min(BLOCKED - 1));
                    }
                }
                problem.pair(i, j, costs);
            }
        }
        Some(Region {
            size,
            domains,
            problem,
            pads: Vec::new(),
        })
    }

    pub fn decode(&self, r: &Region, values: &[usize], cost: i64) -> Proposal {
        let mut changes = Vec::new();
        for (i, (&k, v)) in values.iter().zip(&r.domains).enumerate() {
            let chosen = v[k];
            let u = &self.units[i];
            if self.size == P::default() || chosen.shape != 0 || u.at != chosen.at {
                changes.push(Move {
                    id: u.id,
                    at: chosen.at,
                    code: u.shapes[chosen.shape].code,
                });
            }
        }
        let pads = r
            .pads
            .iter()
            .zip(values.iter().skip(r.domains.len()))
            .map(|(v, &k)| v[k])
            .collect();
        Proposal {
            pads,
            size: r.size,
            changes,
            cost,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn terminal(k: usize) -> Footprint {
        Footprint::new(&Shape {
            size: P(1, 1),
            body: vec![P(0, 0)],
            wet: vec![(P(0, 0), k)],
            ..Shape::default()
        })
    }

    #[test]
    fn contacts_depend_on_both_pose_and_material() {
        let a = terminal(0);
        let b = terminal(1);
        for p in P::default().neighbors() {
            assert!(a.overlaps(&b, p));
            assert!(!a.overlaps(&a, p));
        }
        assert!(!a.overlaps(&b, P(1, 1)));
        assert!(a.overlaps(&a, P(0, 0)));
        assert!(a.clashes(&a, P(0, 0), true));
        assert!(a.clashes(&b, P(1, 0), true));
        let launch = Footprint::new(&Shape {
            size: P(1, 1),
            clear: vec![P(1, 0)],
            ..Shape::default()
        });
        assert!(launch.overlaps(&a, P(1, 0)));
        assert!(!launch.clashes(&a, P(1, 0), true));
        let socket = Footprint::new(&Shape {
            size: P(2, 1),
            openings: vec![(P(2, 0), 0)],
            ..Shape::default()
        });
        assert!(!socket.overlaps(&a, P(2, 0)));
        assert!(socket.overlaps(&b, P(2, 0)));
        assert!(b.overlaps(&socket, P(-2, 0)));
    }
}
