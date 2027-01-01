//! Place a direct-insertion graph before committing belt, pipe or beacon sites.
use super::*;
use crate::inserters::{self, LONG};

mod pads;
mod score;
mod search;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pose {
    pub(super) centers: Vec<P>,
    pub(super) transfers: Vec<Transfer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Transfer {
    pub(super) edge: usize,
    /// Direction of item travel, opposite to the entity direction.
    pub(super) direction: u8,
    /// The minimum set comes first. No other edge owns any of these pads.
    pub(super) pads: Vec<P>,
    pub(super) long: bool,
}

/// Minimum contact width in hands. The short-arm choices mirror hands::transfer.
pub(super) fn needed(item: &str, rate: f64, policy: &Policy, long: bool) -> Option<usize> {
    if !rate.is_finite() || rate <= 0. {
        return None;
    }
    let stack = data().stack(item);
    let cap = |kind| {
        let grip = inserters::hand_capacity(kind);
        if inserters::allowed(kind) {
            let effective = stack.min(grip) as f64 / grip as f64;
            inserters::speed(kind, "direct") * policy.hand_use * effective
        } else {
            0.
        }
    };
    let speed = if long {
        cap(LONG)
    } else {
        cap(BULK)
            .max(cap(STACK))
            .max(cap("fast-inserter"))
            .max(cap("inserter"))
    };
    (speed > EPS).then(|| ((rate / speed - EPS).ceil() as usize).max(1))
}

// Inclusive coordinates follow Board::tiles, including even-sided machines.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Body {
    lo: P,
    hi: P,
}

impl Body {
    fn new(lo: P, side: i32) -> Self {
        Self {
            lo,
            hi: lo + P(side - 1, side - 1),
        }
    }

    fn center(self) -> P {
        let P(x, y) = self.hi - self.lo;
        self.lo + P(x / 2 + x % 2, y / 2 + y % 2)
    }

    fn merge(self, other: Self) -> Self {
        let lo = P(self.lo.0.min(other.lo.0), self.lo.1.min(other.lo.1));
        let hi = P(self.hi.0.max(other.hi.0), self.hi.1.max(other.hi.1));
        Self { lo, hi }
    }

    fn contains(self, p: P) -> bool {
        self.lo.0 <= p.0 && p.0 <= self.hi.0 && self.lo.1 <= p.1 && p.1 <= self.hi.1
    }

    fn overlaps(self, b: Self) -> bool {
        self.hi.0 >= b.lo.0 && b.hi.0 >= self.lo.0 && self.hi.1 >= b.lo.1 && b.hi.1 >= self.lo.1
    }
}

/// All alternatives in a socket group carry the same fluid. One free tile
/// per group must survive in a common rotation.
struct Demand {
    side: i32,
    rotations: Vec<Vec<Vec<P>>>,
    free: usize,
    towers: usize,
}

impl Demand {
    fn new(plan: &Plan, unit: &upstream::Unit, output: bool, policy: &Policy) -> Option<Self> {
        let op = plan.processes.get(unit.step)?;
        let side = data().machines.get(&op.machine)?.size;
        if side <= 0 || dimensions(&op.machine, N) != P(side, side) {
            return None;
        }
        let mut rotations = Vec::new();
        if !unit.fluids.is_empty() {
            for (turn, mirror) in (0..4).flat_map(|d| [false, true].map(move |m| (d, m))) {
                if mirror && !data().machines[&op.machine].use_mirroring {
                    continue;
                }
                let ports =
                    crate::geometry::oriented_sockets(&op.machine, &op.recipe, turn, mirror)
                        .ok()?;
                let groups = unit
                    .fluids
                    .keys()
                    .map(|name| {
                        ports
                            .iter()
                            .filter(|s| s.inlet && s.fluid == *name)
                            .map(|s| P(s.dx, s.dy))
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
                if groups.iter().all(|s| !s.is_empty()) && !rotations.contains(&groups) {
                    rotations.push(groups);
                }
            }
            if rotations.is_empty() {
                return None;
            }
        }
        let pickups = unit
            .feed
            .iter()
            .map(|(name, q)| q / inserters::pickup_limit(data().stack(name)))
            .sum::<f64>();
        let drops = if output {
            unit.rate / inserters::drop_limit(&unit.item)
        } else {
            0.
        };
        let free = ((pickups - EPS).ceil() as usize)
            .saturating_add((drops - EPS).ceil() as usize)
            .min(4 * side as usize + 1);
        let towers = (0..=policy.towers)
            .find(|&n| op.capacity(n) + EPS >= unit.work * policy.margin)
            .unwrap_or(policy.towers);
        Some(Self {
            side,
            rotations,
            free,
            towers,
        })
    }
}

#[derive(Clone, Copy)]
struct Link {
    src: usize,
    dst: usize,
    short: Option<usize>,
    long: Option<usize>,
}

struct Graph {
    machines: Vec<Demand>,
    links: Vec<Link>,
    adjacent: Vec<Vec<usize>>,
    outputs: usize,
}

impl Graph {
    fn new(plan: &Plan, a: &upstream::Allocation, policy: &Policy) -> Option<Self> {
        let mut adjacent = vec![vec![]; a.units.len()];
        let machines = a
            .units
            .iter()
            .enumerate()
            .map(|(i, u)| Demand::new(plan, u, i < a.outputs, policy))
            .collect::<Option<Vec<_>>>()?;
        let mut links = Vec::with_capacity(a.edges.len());
        for (i, e) in a.edges.iter().enumerate() {
            if e.dst >= e.src || e.src >= machines.len() || !e.rate.is_finite() || e.rate <= 0. {
                return None;
            }
            let item = &a.units[e.src].item;
            let face = machines[e.src].side.min(machines[e.dst].side) as usize;
            let short = needed(item, e.rate, policy, false).filter(|&n| n <= face);
            let long = needed(item, e.rate, policy, true).filter(|&n| n <= 2 * face);
            if short.is_none() && long.is_none() {
                return None;
            }
            links.push(Link {
                src: e.src,
                dst: e.dst,
                short,
                long,
            });
            adjacent[e.src].push(i);
            adjacent[e.dst].push(i);
        }
        Some(Self {
            machines,
            links,
            adjacent,
            outputs: a.outputs,
        })
    }
}

pub(super) fn fixed(
    plan:&Plan, allocation:&upstream::Allocation, policy:&Policy, centers:&[P]
)->Option<Pose>{
    let graph=Graph::new(plan,allocation,policy)?;
    if graph.machines.len()!=centers.len(){return None}
    let mut rects=Vec::new();
    for (m,&p) in graph.machines.iter().zip(centers) {
        let half=m.side/2;
        let body=Body::new(p-P(half,half),m.side);
        if rects.iter().any(|&other|body.overlaps(other)){return None}
        rects.push(body);
    }
    graph.assign(&rects).map(|p|p.0)
}

pub(super) fn candidates(
    plan: &Plan,
    allocation: &upstream::Allocation,
    policy: &Policy,
    limit: usize,
) -> Vec<Pose> {
    if limit == 0
        || allocation.outputs == 0
        || allocation.outputs > allocation.units.len()
        || (!allocation.edges.is_empty() && !policy.direct)
    {
        return vec![];
    }
    let Some(g) = Graph::new(plan, allocation, policy) else {
        return vec![];
    };
    g.search(limit, policy.variant)
}
