//! Derive row offsets from service faces and the free interval between
//! the startup belt and the paired product headers.

use super::*;
use crate::board::dimensions;
use std::cmp::Reverse;

fn machine(op: &Process) -> i32 {
    dimensions(&op.machine, N).0
}

// The arm occupies one tile between the machine edge and its belt.
pub(super) fn contact(op: &Process) -> i32 {
    machine(op) / 2 + 2
}

#[derive(Clone)]
pub(super) struct Layout {
    pub f: Frame,
    pub inner: i32,
    pub refine: i32,
    pub makeup: i32,
    pub donor: [i32; 2],
    pub first_heat: i32,
    pub start: i32,
    pub product_pitch: i32,
    pub furnace_pitch: i32,
    pub furnace_offset: i32,
    pub feed_offset: i32,
    pub tap_offset: i32,
    pub trunk: i32,
    pub mounts: Vec<P>,
}

impl Layout {
    pub fn feeder(&self, s: i32, side: i32) -> Pin {
        let row = self.refine + side * self.feed_offset;
        let x = self.makeup - self.tap_offset;
        Pin::new(self.f.at(x, s, row), E)
    }
}

fn output_pair(c: &Cycle<'_>, f: &mut Frame, pitch: i32) -> Answer<Board> {
    // A one-sided cooler frees the discharge end for the two side feeds.
    // Verify each row on its own, including asymmetric beacon coverage.
    if f.inlet_cooling {
        f.last = f.first + pitch * f.count;
        let mut pair = Board::default();
        if strip::fold::product(&mut pair, c, f, 0, 1).is_ok()
            && [c.cooling, c.product].iter().all(|op| {
                let mut by_row = std::collections::BTreeMap::<i32, f64>::new();
                for e in pair
                    .entities
                    .iter()
                    .filter(|e| e.recipe == op.recipe && e.name == op.machine)
                {
                    *by_row.entry(e.pos.1).or_default() +=
                        op.capacity(reach(&pair, e.pos, e.size.0));
                }
                by_row.len() == 2
                    && by_row
                        .values()
                        .all(|&available| available + EPS >= op.runs_s * 0.5)
            })
        {
            return Ok(pair);
        }
    }
    f.inlet_cooling = false;
    f.last = f.first + pitch * (f.count + 1);
    let mut pair = Board::default();
    strip::fold::product(&mut pair, c, f, 0, 1)?;
    Ok(pair)
}

// Distinct drops protect both lanes. Prefer spans long enough to admit
// an underground crossing, then minimize the combined donor footprint.
fn stagger(span: i32) -> i32 {
    let hand = span / 2;
    (1..=span)
        .filter(|&gap| gap != 2 * hand)
        .min_by_key(|&gap| {
            let mut contacts = [-hand, hand, gap - hand, gap + hand];
            contacts.sort_unstable();
            let short = contacts.windows(2).filter(|w| w[1] - w[0] < 3).count();
            (short, gap)
        })
        .unwrap_or(span)
}

/// An opposing product bank supplies its own outer and inner clearance.
/// The fuel line shares the near return corridor with the tower taps.
fn template_pair(c: &Cycle<'_>, template: &Frame) -> (Frame, i32) {
    let p = c.product;
    let mut f = template.clone();
    let product_pitch = machine(p) + 1;
    if !f.spread_headers {
        f.inlet_cooling = c.job.discharge != "straight";
    }
    f.spread_headers = true;
    let loss = if f.inlet_cooling || f.buffered {
        p.capacity(5) - p.capacity(4)
    } else {
        0.
    };
    let pairs = ((p.runs_s * 0.5 + loss - EPS) / (2. * p.capacity(5))).ceil() as i32;
    f.count = 2 * pairs.max(1);
    f.first = 0;
    f.mid = 0;
    (f, product_pitch)
}

// A return tee may share the beacon row. An inset beacon covers
// both middle pickup positions, leaving the edges of the machine face.
pub(super) fn shared_edge(c: &Cycle<'_>, pitch: i32) -> Option<i32> {
    let arm = crate::inserters::pickup();
    let db = data();
    let mut duty = 0.;
    let mut materials = 0;
    for (k, amount) in &c.product.inputs {
        if db.is_fluid(k) {
            continue;
        }
        materials += 1;
        let batch = crate::inserters::hand_capacity(arm).min(db.stack(k));
        let speed = crate::inserters::belt_service(arm, k, true, batch);
        if speed <= EPS {
            return None;
        }
        duty += amount * c.product.capacity(5) / speed;
    }
    if materials != 2 || duty > 1. + EPS || arm == STACK {
        return None;
    }
    let clearance = dimensions(BEACON, N).0 / 2 + 1;
    let reach = BeltTier::by_layer(1)?.routing_reach();
    (clearance..=machine(c.product) / 2).find(|&edge| pitch + edge * 2 <= reach)
}

pub(super) fn profiles(c: &Cycle<'_>, template: &Frame) -> Vec<Frame> {
    let first = contact(c.product) + 2;
    let mut choices = vec![];
    for inlet_only in [true, false] {
        if inlet_only && c.job.discharge == "straight" {
            continue;
        }
        let mut profile = template.clone();
        profile.spread_headers = true;
        profile.inlet_cooling = inlet_only;
        let (base, pitch) = template_pair(c, &profile);
        let shared = shared_edge(c, pitch);
        let headers = |limit| {
            let mut domain = Vec::new();
            for depth in first..=limit {
                for shift in -1i32..=1 {
                    if depth == limit && shift != 0 {
                        continue;
                    }
                    domain.push((depth, shift, None));
                    if shared.is_some() {
                        domain.push((depth, shift, shared));
                    }
                }
            }
            domain
        };
        let inside_choices = headers(base.inner_header);
        for (outside, dx, outer) in headers(base.outer_header) {
            for &(inside, dy, inner) in &inside_choices {
                let mut test = base.clone();
                test.header_shift = [dy, dx];
                test.outer_header = outside;
                test.inner_header = inside;
                test.feed_edge = [inner, outer];
                let Ok(mut plate) = output_pair(c, &mut test, pitch) else {
                    continue;
                };
                if test.inlet_cooling != inlet_only {
                    continue;
                }
                let (lo, hi) = plate.bounds();
                if (dx == 0
                    && dy == 0
                    && inside == base.inner_header
                    && outside == base.outer_header
                    && inner.is_none()
                    && outer.is_none())
                    || crate::heat::prepare(&mut plate, 0)
                {
                    // A straight inner feed can clear the makeup regulator
                    // when the near aisle includes the full tank footprint.
                    let feed = inner_offset(lo) - contact(c.product);
                    let regulator = contact(c.makeup) + dimensions("storage-tank", N).1;
                    let height = required_height(c, inner_offset(lo) + hi.1);
                    let excess = c
                        .job
                        .max_interface
                        .map_or(0, |limit| (height - limit).max(0));
                    if !c.job.best_effort && excess > 0 {
                        continue;
                    }
                    choices.push((
                        (
                            excess,
                            height,
                            (regulator - feed).max(0),
                            !inlet_only,
                            test.feed_edge.iter().filter(|e| e.is_none()).count(),
                            Reverse(inside),
                            dx.abs() + dy.abs(),
                        ),
                        test,
                    ));
                }
            }
        }
    }
    choices.sort_by_key(|(score, f)| (*score, Reverse(f.header_shift[0])));
    choices.into_iter().map(|(_, f)| f).collect()
}
fn required_height(c: &Cycle<'_>, mid: i32) -> i32 {
    2 * mid - 1 + 2 * i32::from(crate::heat::perimeter::preferred(c.job))
}

fn inner_offset(low: P) -> i32 {
    dimensions(TOWER, N).1 / 2 + 2 - low.1
}

fn section(c: &Cycle<'_>, template: &Frame) -> Answer<Layout> {
    let (mut f, product_pitch) = template_pair(c, template);
    let slice = output_pair(c, &mut f, product_pitch)?;
    let (low, high) = slice.bounds();
    let inner = inner_offset(low);
    f.mid = inner + high.1;
    let beacon = dimensions(BEACON, N);
    let furnace_pitch = machine(c.smelt) + 1;
    let furnace_offset = beacon.1 / 2 + 1 + contact(c.smelt);
    let feed_offset = furnace_offset + contact(c.smelt);
    let refine = inner - contact(c.product) + feed_offset;
    let tap_offset = reach_radius(machine(c.refining)) + 1;
    let mut b = Board::default();
    start::reserve(&mut b, f.mid, c.job)?;
    let start = b
        .entities
        .iter()
        .filter(|e| e.name == TURBO && e.pos.1 == f.mid && e.d == E)
        .map(|e| e.pos.0 + 1)
        .max()
        .ok_or("启动单元缺少燃料出口")?;

    let sockets = crate::geometry::fluid_sockets(&c.makeup.machine, &c.makeup.recipe, E)?;
    let out = sockets
        .iter()
        .find(|s| !s.inlet && s.fluid == c.back && s.direction == E)
        .ok_or("补液口与回流方向不匹配")?;
    let lead = sockets
        .iter()
        .filter(|s| s.inlet && s.primary && s.direction == W)
        .map(|s| 1 - s.dx)
        .max()
        .unwrap_or(contact(c.makeup));
    let (inlet, _) = supply::top_up(&mut Board::default(), P(0, 0), 1, c.back)?;
    let offset = out.dx - inlet.0;

    // Opposing donors have distinct drops. Leave one exposed reader
    // between their final drop and the first staggered pair of heaters.
    let span = machine(c.fuel);
    let first = start + span / 2;
    let gap = if f.inlet_cooling { stagger(span) } else { span };
    let donor = [first + gap, first];
    let tower = dimensions(TOWER, N).0 / 2;
    let first_heat = donor[0] + span / 2 + 1 + tower;
    let makeup = first_heat + 1 + tower + 1 + lead;
    f.supply = makeup + offset;
    Ok(Layout {
        f,
        inner,
        refine,
        makeup,
        donor,
        first_heat,
        start,
        product_pitch,
        furnace_pitch,
        furnace_offset,
        feed_offset,
        tap_offset,
        trunk: 0,
        mounts: Vec::new(),
    })
}

// Reserve the next tile at each live socket. A beacon may cross a buried
// span, but it cannot cover either mouth or the start of an inlet belt.
fn open(b: &Board, tap: Pin, center: P) -> bool {
    let size = dimensions(BEACON, N);
    tiles(center, size).all(|p| {
        !b.occ.contains_key(&p)
            && p != tap.before()
            && !b.faces.iter().any(|(q, d, _)| q.step(*d, 1) == p)
    })
}

fn covers(op: &Process, center: P, sites: &[P]) -> usize {
    let r = reach_radius(machine(op));
    sites
        .iter()
        .filter(|p| (center.0 - p.0).abs().max((center.1 - p.1).abs()) <= r)
        .count()
}

// Sliding the shared beacons changes the available rate at each furnace.
// Check the two rows separately before committing a common input tap.
fn margin(c: &Cycle<'_>, l: &Layout, sites: &[P]) -> Option<i32> {
    let row = l.f.mid + l.refine;
    let hits = covers(c.refining, P(l.makeup, row), sites);
    if c.refining.capacity(hits) + EPS < c.refining.runs_s {
        return None;
    }
    let maker = P(l.makeup, l.f.mid + contact(c.makeup));
    if c.makeup.capacity(covers(c.makeup, maker, sites)) + EPS < c.makeup.runs_s {
        return None;
    }
    let need = c.smelt.runs_s / 2. * 1.05;
    let mut least = f64::INFINITY;
    for side in [-1, 1] {
        let mut available = 0.;
        for j in 0..l.f.furnaces {
            let p = P(
                l.f.supply + l.furnace_pitch * j,
                row + side * l.furnace_offset,
            );
            available += c.smelt.capacity(covers(c.smelt, p, sites));
        }
        if available + EPS < need {
            return None;
        }
        least = least.min(available);
    }
    Some((least * 1000.).round() as i32)
}

pub(super) fn layouts(c: &Cycle<'_>, template: &Frame) -> Answer<Vec<Layout>> {
    let core = section(c, template)?;
    if !c.job.best_effort
        && c.job
            .max_interface
            .is_some_and(|h| h < required_height(c, core.f.mid))
    {
        return Err("接口侧无法放入对向供料单元".into());
    }
    let width = dimensions(BEACON, N).0;
    let radius = reach_radius(machine(c.refining));
    let mut options = Vec::new();
    for extra in 0..=width / 2 {
        let mut l = core.clone();
        l.makeup += extra;
        l.f.supply += extra;
        for n in 2..=template.furnaces {
            l.f.furnaces = n;
            l.trunk = l.f.supply + n * l.furnace_pitch;
            l.f.first = l.trunk + width + contact(c.cooling) - 1;
            l.f.last = l.f.first + l.product_pitch * (l.f.count + i32::from(!l.f.inlet_cooling));
            let mut board = Board::default();
            let test = bank(&mut board, c, &l, 1, 0);
            let Ok(tap) = test else {
                continue;
            };
            let row = l.f.mid + l.refine;
            let start = options.len();
            for spacing in (width + 1..=radius).rev() {
                let span = radius / spacing * spacing;
                let axes = (-span..=span).step_by(spacing as usize);
                let mut ring = Vec::new();
                for x in axes.clone() {
                    for y in axes.clone() {
                        if x.abs().max(y.abs()) != span {
                            continue;
                        }
                        let center = P(l.makeup + x, row + y);
                        if open(&board, tap, center) {
                            ring.push(center);
                        }
                    }
                }
                ring.sort_by_key(|p| (p.1 == row, p.0, p.1));
                let left = ring
                    .iter()
                    .filter(|p| (p.1 - row).abs() < width)
                    .map(|p| p.0 + width + 1)
                    .max()
                    .unwrap_or(l.f.supply)
                    .max(l.f.supply);
                let right = l.trunk - width / 2 - 2;
                for step in width..=l.furnace_pitch {
                    for phase in 0..step {
                        let mut sites = ring.clone();
                        sites.extend(
                            (left + phase..=right)
                                .step_by(step as usize)
                                .map(|x| P(x, row))
                                .filter(|&p| open(&board, tap, p)),
                        );
                        let Some(reserve) = margin(c, &l, &sites) else {
                            continue;
                        };
                        let mut rack = l.clone();
                        rack.mounts = sites.iter().map(|p| P(p.0, p.1 - l.f.mid)).collect();
                        let score = (
                            l.f.size().area(),
                            Reverse(reserve),
                            Reverse(span),
                            sites.len(),
                        );
                        options.push((score, rack));
                    }
                }
            }
            if options.len() > start {
                break;
            }
        }
    }
    options.sort_by_key(|(score, _)| *score);
    let mut seen = BTreeSet::new();
    let choices = options
        .into_iter()
        .map(|(_, l)| l)
        .filter(|l| seen.insert((l.f.supply, l.mounts.clone())))
        .collect::<Vec<_>>();
    if choices.is_empty() {
        return Err("共用插件塔的冶炼排缺少可通行且满足产能的布局".into());
    }
    Ok(choices)
}
