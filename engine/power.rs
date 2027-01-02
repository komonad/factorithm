//! Electrical coverage uses tile intersections. Wire length is a separate
//! Euclidean constraint on pole centers. Explicit copper edges survive
//! blueprint revival independently of the pole's automatic connection count.

use crate::board::*;
use crate::catalog::{data, Map};
use crate::fabric::Link;
use crate::plan::{Answer, Job};
use serde::Deserialize;
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

pub(crate) mod clearance;
#[path = "power/compact.rs"]
mod compact;
pub(crate) use compact::Mobility;
pub(crate) mod guard;
mod lattice;
mod network;
pub(crate) mod mixed;
#[cfg(not(target_arch="wasm32"))]
pub(crate) use network::census;
pub(crate) mod ports;
mod relay;
mod thermal;

/// Circuit endpoints and their physical wire lengths belong to the board.
pub(crate) fn without_service_grid(b:&Board)->Option<Board>{
    let mut draft = b.clone();
    draft.wires.retain(|&[i, a, j, z]| {
        !(b.entities[i - 1].is_pole() && b.entities[j - 1].is_pole() && a == 5 && z == 5)
    });
    let service = |e: &Entity| e.is_pole() || e.name == POWER;
    if draft
        .wires
        .iter()
        .any(|&[a, _, z, _]| service(&b.entities[a - 1]) || service(&b.entities[z - 1]))
    {
        return None;
    }
    draft.remove_unwired(
        &b.entities
            .iter()
            .filter(|e| service(e))
            .map(|e| e.pos)
            .collect(),
    );
    Some(draft)
}

pub(crate) fn supply_moves(b:&Board, job:&Job, surface:&str) -> Option<Board> {
    let (lo,hi)=b.bounds();
    let mut next=Board::default();
    next.append(b, P::default()-lo).ok()?;
    install(&mut next,hi-lo,job,surface).ok()?;
    if next.check_belt_spans().is_err(){next.open_spans().ok()?;}
    let next=network::improve(&next,job,surface).unwrap_or(next);
    next.check_belt_spans().ok()?;
    if !next.ports.is_empty(){crate::import::check_edges(&next).ok()?;}
    Some(next)
}

pub(crate) fn cover_moves(b:&Board, job:&Job, surface:&str) -> Option<Board> {
    let next=network::improve(b,job,surface)?;
    let served=supplied_tiles(&next,job).ok()?;
    next.entities.iter().filter(|e|e.electrical()).all(|e|e.tiles().any(|q|served.contains(&q))).then_some(next)
}

pub(crate) fn refine(result: &mut crate::report::Candidate, job: &Job, plan: &crate::plan::Plan) {
    let Some(b) = network::improve(&result.b, job, &plan.surface) else {
        return;
    };
    let mut physical = crate::report::estimate(&b, job, plan, &result.heating);
    let mut next = crate::report::Candidate {
        b,
        ..result.clone()
    };
    if let (Some(row), Some(values)) = (next.metrics.as_object_mut(), physical.as_object_mut()) {
        row.append(values);
    }
    if next.metrics["manhattan_hull"].as_i64() <= result.metrics["manhattan_hull"].as_i64()
        && next.metrics["area"].as_u64() <= result.metrics["area"].as_u64()
        && (next.check(job, plan).is_ok() || result.check(job, plan).is_err())
    {
        *result = next;
    }
}

#[derive(Deserialize)]
struct Spec {
    supply: f64,
    reach: f64,
    size: i32,
}

fn grids() -> &'static Map<Map<Spec>> {
    static GRIDS: OnceLock<Map<Map<Spec>>> = OnceLock::new();
    GRIDS.get_or_init(|| serde_json::from_str(include_str!("../resources/poles.json")).unwrap())
}

pub(crate) fn wire_reach(e: &Entity) -> Option<f64> {
    let quality = e.attrs["quality"].as_str().unwrap_or("normal");
    Some(grids().get(&e.name)?.get(quality)?.reach)
}

pub(crate) fn supply_radius(name: &str, quality: &str) -> Option<f64> {
    Some(grids().get(name)?.get(quality)?.supply)
}

pub(crate) fn service(b: &Board) -> Option<Value> {
    let sources: Vec<_> = b
        .entities
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let quality = e.attrs["quality"].as_str().unwrap_or("normal");
            let spec = grids().get(&e.name)?.get(quality)?;
            Some((i, spec.supply, spec.reach))
        })
        .collect();
    if sources.is_empty() {
        return None;
    }
    let loads: Vec<_> = b
        .entities
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.electrical().then_some(i))
        .collect();
    Some(json!({"sources":sources, "loads":loads}))
}

pub(crate) fn station(b:&mut Board, job:&Job,p:P)->Answer<()>{
    let grid=Grid::parse(job)?;
    grid.put(b,&mut Vec::new(),p)
}

pub(crate) fn reach(job: &Job) -> Answer<(i32, i32, f64)> {
    let g = Grid::parse(job)?;
    let a = g.spec.supply as i32;
    Ok((a, (2. * g.spec.supply) as i32 - a, g.spec.reach))
}

/// The validation source is a 2×2 consumer of pole coverage. A site outside
/// the blueprint must intersect the installed grid without adding a new pole.
fn outlet((lo, hi): (P, P), p: P, spec: &Spec) -> Option<P> {
    let size = hi - lo;
    if size.0 < 2 || size.1 < 2 {
        return None;
    }
    let x = p.0.clamp(lo.0 + 1, hi.0 - 1);
    let y = p.1.clamp(lo.1 + 1, hi.1 - 1);
    let start = p - P(spec.supply as i32, spec.supply as i32);
    let side = (2. * spec.supply) as i32;
    [
        P(x, lo.1 - 1),
        P(x, hi.1 + 1),
        P(lo.0 - 1, y),
        P(hi.0 + 1, y),
    ]
    .into_iter()
    .filter(|&q| square(q, 2).any(|tile| (tile - start).inside(P(side, side))))
    .min_by_key(|&q| (q.square(p), q))
}

pub(crate) fn external_source(b: &Board) -> Option<P> {
    let bounds = b.bounds();
    b.entities
        .iter()
        .filter_map(|e| {
            let quality = e.attrs["quality"].as_str().unwrap_or("normal");
            let spec = grids().get(&e.name)?.get(quality)?;
            outlet(bounds, e.pos, spec)
        })
        .min()
}

/// Test ports can sit one tile beyond the ordinary construction ports.
/// Use a vacant exterior site between fixtures if the extra column would
/// put the source out of reach of every installed pole.
#[cfg(any(not(target_arch = "wasm32"), test))]
pub(crate) fn validation_source(b: &Board, surface: &str) -> Option<P> {
    let radius = data().lightning.get(surface);
    let rods = b.entities.iter().filter(|e| e.name == "lightning-rod")
        .map(Entity::center).collect::<Vec<_>>();
    // The external accumulator is a physical 2×2 entity. A lightning
    // strike can remove it even if every construction tile is protected.
    let covered = |p: P| radius.is_none_or(|&r| rods.iter().any(|&(x, y)| {
        (x - f64::from(p.0)).hypot(y - f64::from(p.1)) <= r
    }));
    if let Some(p) = external_source(b).filter(|&p| covered(p)) {
        return Some(p);
    }
    let (lo,hi)=b.occ.iter().filter(|&(_, &i)| !b.entities[i].external())
        .map(|(&p,_)|(p,p+P(1,1)))
        .reduce(|(a,z),(p,q)| (P(a.0.min(p.0),a.1.min(p.1)),P(z.0.max(q.0),z.1.max(q.1))))?;
    b.entities.iter().filter_map(|e| {
        let grade=e.attrs["quality"].as_str().unwrap_or("normal");
        let spec=grids().get(&e.name)?.get(grade)?;
        let radius=spec.supply as i32;
        let start=e.pos-P(radius,radius);
        let side=(spec.supply*2.) as i32;
        // A 2×2 source centered at q covers [q - 1, q] on each axis.
        rect(start,start+P(side+1,side+1)).filter(|&q| {
            covered(q) && square(q,2).all(|p| !(p-lo).inside(hi-lo) && !b.occ.contains_key(&p))
        }).min_by_key(|p| (p.square(e.pos),*p))
    }).min()
}

/// Expanding a service boundary can move the first exterior tile past
/// the last pole's supply radius, even when every internal load is served.
pub(crate) fn reach_edge(b: &mut Board, size: P, job: &Job) -> Answer<()> {
    if !b.generates_power()
        && b.entities.iter().any(Entity::is_pole)
        && external_source(b).is_none()
    {
        extend_to_edge(b, size, &Grid::parse(job)?)?;
    }
    Ok(())
}

fn extend_to_edge(b: &mut Board, size: P, grid: &Grid) -> Answer<()> {
    let bounds = b.bounds();
    let (lo, hi) = b.production_bounds().unwrap_or(bounds);
    let lattice = (grid.align == "strict").then(|| lattice::extension(grid, b));
    let mut best = None;
    for (id, e) in b.entities.iter().enumerate() {
        if e.name != grid.name {
            continue;
        }
        let reach = grid.spec.reach as i32;
        for p in square(e.pos, 2 * reach + 1) {
            if !grid.linked(p, e.pos)
                || lattice.as_ref().is_some_and(|fits| !fits(p))
                || !free(b, size, p, grid.spec.size)
                || outlet(bounds, p, grid.spec).is_none()
            {
                continue;
            }
            let outside = square(p, grid.spec.size)
                .filter(|&q| !(q - lo).inside(hi - lo))
                .count();
            let score = (
                outside,
                grid.align != "free" && p.0 != e.pos.0 && p.1 != e.pos.1,
                p.square(e.pos),
                p,
                id,
            );
            if best.is_none_or(|old| score < old) {
                best = Some(score);
            }
        }
    }
    let (_, _, _, p, id) = best.ok_or("缺少供电接口的安装位置")?;
    let next = grid.add_pole(b, p)?;
    if lattice.is_some() {
        let nodes = b.entities.iter().enumerate()
            .filter_map(|(i,e)| e.is_pole().then_some((e.pos,i))).collect::<Vec<_>>();
        lattice::mesh(b, grid, &nodes)?;
    } else {
        b.wire(id, next, 5);
    }
    Ok(())
}

pub(crate) fn check_lattice(b:&Board,job:&Job)->Answer<()> {
    if strict(job) {
        lattice::check(b,&Grid::parse(job)?)?;
    }
    Ok(())
}

pub(crate) fn strict(job: &Job) -> bool {
    !job.platform()
        && job
            .power
            .get("alignment")
            .is_some_and(|mode| mode == "strict")
}

struct Grid<'a> {
    name: &'a str,
    quality: &'a str,
    align: &'a str,
    spec: &'a Spec,
}
impl<'a> Grid<'a> {
    fn parse(job: &'a Job) -> Answer<Self> {
        let db = grids();
        let prop = |k: &str| job.power.get(k).and_then(Value::as_str);
        let name = prop("pole").unwrap_or(POLE);
        let quality = prop("quality").unwrap_or("normal");
        let align = job.grid_alignment();
        let spec = db
            .get(name)
            .and_then(|v| v.get(quality))
            .ok_or("没有该型号或品质的供电设备")?;
        if !matches!(align, "adaptive" | "free" | "strict") {
            return Err("未知电网对齐模式".into());
        }
        if let Some(k) = job.power.keys().find(|k| {
            !matches!(k.as_str(), "pole" | "quality" | "alignment") || !job.power[*k].is_string()
        }) {
            return Err(format!("电网设置无效 {k}"));
        }
        Ok(Self {
            name,
            quality,
            align,
            spec,
        })
    }
    fn serve(&self, p: P) -> impl Iterator<Item = P> {
        let lo = self.spec.supply as i32;
        let hi = (self.spec.supply * 2.) as i32 - lo;
        rect(p - P(lo, lo), p + P(hi, hi))
    }
    fn window(&self, e: &Entity) -> (P, P) {
        let lo = self.spec.supply as i32;
        let hi = (self.spec.supply * 2.) as i32 - lo;
        let left = e.pos - P(e.size.0 / 2, e.size.1 / 2);
        (left - P(hi - 1, hi - 1), left + e.size + P(lo, lo))
    }
    fn choices(&self, e: &Entity) -> impl Iterator<Item = P> {
        let (lo, hi) = self.window(e);
        rect(lo, hi)
    }
    fn put(&self, b: &mut Board, nodes: &mut Vec<(P, usize)>, p: P) -> Answer<()> {
        nodes.push((p, self.add_pole(b, p)?));
        Ok(())
    }
    fn add_pole(&self, b: &mut Board, p: P) -> Answer<usize> {
        let attrs = if self.quality == "normal" {
            json!({})
        } else {
            json!({"quality":self.quality})
        };
        b.add(self.name, p, N, attrs)
    }
    fn linked(&self, a: P, z: P) -> bool {
        (self.align != "strict" || a.0 == z.0 || a.1 == z.1)
            && a.square(z) as f64 <= self.spec.reach.powi(2)
    }
    fn tree(&self, b: &mut Board, size: P, nodes: &mut Vec<(P, usize)>) -> Answer<()> {
        for _ in 0..512 {
            let mut component = (0..nodes.len()).collect::<Vec<_>>();
            let mut candidates = Vec::new();
            for (i, &(p, _)) in nodes.iter().enumerate() {
                for (j, &(q, _)) in nodes.iter().enumerate().take(i) {
                    if self.linked(p, q) {
                        candidates.push((
                            self.align != "free" && p.0 != q.0 && p.1 != q.1,
                            p.square(q),
                            i,
                            j,
                        ));
                    }
                }
            }
            candidates.sort_unstable();
            let mut wires = Vec::new();
            for (_, _, i, j) in candidates {
                if component[i] != component[j] {
                    let c = component[i];
                    let dst = component[j];
                    for t in &mut component {
                        if *t == c {
                            *t = dst;
                        }
                    }
                    wires.push((nodes[i].1, nodes[j].1));
                }
            }
            if nodes.is_empty() || wires.len() + 1 == nodes.len() {
                for (i, j) in wires {
                    b.wire(i, j, 5);
                }
                return Ok(());
            }
            if self.align == "strict" {
                return Err("严格对齐的电网缺少格点中继".into());
            }
            let path = relay::bridge(self, b, size, nodes, &component)?;
            for p in path {
                self.put(b, nodes, p)?;
            }
        }
        Err("电网无法连通".into())
    }
}

fn installed(b:&Board)->impl Iterator<Item=(&Entity,&'static Spec)> {
    b.entities.iter().filter_map(|e|{
        let grade=e.attrs["quality"].as_str().unwrap_or("normal");
        Some((e,grids().get(&e.name)?.get(grade)?))
    })
}

pub(crate) fn supplied_tiles(b:&Board,job:&Job)->Answer<BTreeSet<P>>{
    Grid::parse(job)?;
    Ok(installed(b).flat_map(|(e,s)|{
        let lo=e.pos-P(s.supply as i32,s.supply as i32);
        let side=(2.*s.supply)as i32;
        rect(lo,lo+P(side,side))
    }).collect())
}

pub(crate) fn check_consumers(b:&Board)->Answer<()> {
    let areas=installed(b).map(|(e,s)|{
        let left=e.pos-P(s.supply as i32,s.supply as i32);
        let side=(2.*s.supply)as i32;
        (left,left+P(side,side))
    }).collect::<Vec<_>>();
    for e in b.entities.iter().filter(|e|e.electrical()){
        let lo=e.pos-P(e.size.0/2,e.size.1/2);
        let hi=lo+e.size;
        if !areas.iter().any(|&(a,z)|lo.0<z.0 && lo.1<z.1 && hi.0>a.0 && hi.1>a.1){
            return Err(format!("未供电 {} {:?}",e.name,e.pos));
        }
    }
    Ok(())
}

fn free(b: &Board, size: P, p: P, s: i32) -> bool {
    square(p, s).all(|q| {
        q.inside(size)
            && q.0 > 0
            && q.0 < size.0 - 1
            && !b.occ.contains_key(&q)
            && (b.tails.is_empty() || !b.reserved.contains(&q))
    })
}

// Construction coverage and wire reach are independent. Reserve buildable
// squares before routing can break the last power connection to a row.
pub(crate) fn reserve(b: &mut Board, size: P, job: &Job, links: &[Link]) -> Answer<()> {
    if job.platform() {
        return Ok(());
    }
    let grid = Grid::parse(job)?;
    let mut unavailable = vec![false; size.area() as usize];
    let mut block = |p: P| {
        if p.inside(size) {
            unavailable[p.index(size.0)] = true;
        }
    };
    for &p in b.occ.keys().chain(&b.reserved) {
        block(p)
    }
    for line in links {
        block(line.from.next());
        block(line.to.before());
    }
    for (p, d, _) in &b.faces {
        block(p.step(*d, 1));
    }
    for (p, k, out) in &b.ports {
        if data().is_fluid(k) {
            block(p.step(if *out { W } else { E }, 1));
        }
    }
    let fits = |p: P, side: i32, blocked: &[bool]| {
        square(p, side)
            .all(|q| q.inside(size) && q.0 > 0 && q.0 < size.0 - 1 && !blocked[q.index(size.0)])
    };
    if ports::required(b,job) {
        let sites = rect(P(2, 2), size)
            .filter(|&p| fits(p, 4, &unavailable))
            .collect();
        for p in construction_sites(size, sites, ports::radius(job))? {
            b.add("roboport", p, N, json!({}))?;
            for q in square(p, 4) {
                unavailable[q.index(size.0)] = true;
            }
        }
    }
    if grid.align == "strict" {
        lattice::reserve(b, size, &grid, links, &BTreeSet::new())?;
        return Ok(());
    }
    let side = grid.spec.size;
    let pads = rect(P(0, 0), size).map(|p| fits(p, side, &unavailable));
    let mut valid = vec![false; size.area() as usize];
    for (p, ok) in rect(P(0, 0), size).zip(pads) {
        valid[p.index(size.0)] = ok;
    }
    let mut demand = Vec::new();
    let mut users = vec![Vec::new(); valid.len()];
    for (id, e) in b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| e.electrical())
    {
        let choices = grid
            .choices(e)
            .filter(|p| p.inside(size) && valid[p.index(size.0)])
            .collect::<Vec<_>>();
        for &q in &choices {
            users[q.index(size.0)].push(id);
        }
        demand.push((id, choices));
    }
    demand.sort_by_key(|(_, v)| v.len());
    let mut done = vec![false; b.entities.len()];
    for (id, choices) in demand {
        if done[id] {
            continue;
        }
        let candidate = choices
            .iter()
            .copied()
            .filter(|p| fits(*p, side, &unavailable))
            .max_by_key(|&p| users[p.index(size.0)].iter().filter(|&&u| !done[u]).count());
        let Some(p) = candidate else {
            continue;
        };
        for &u in &users[p.index(size.0)] {
            done[u] = true;
        }
        for q in square(p, side) {
            unavailable[q.index(size.0)] = true;
            if b.reserved.insert(q) {
                b.power_reserve.push(q);
            }
        }
    }
    Ok(())
}

/// The summed-area table counts uncovered tiles under each candidate in O(1).
fn construction_sites(size: P, mut sites: Vec<P>, radius: i32) -> Answer<Vec<P>> {
    let mut ports: Vec<P> = Vec::new();
    let mut missing = vec![true; size.area() as usize];
    let stride = size.0 + 1;
    let mut sums = vec![0i32; stride as usize * (size.1 + 1) as usize];
    while let Some(first) = missing.iter().position(|&m| m) {
        let target = P(first as i32 % size.0, first as i32 / size.0);
        for y in 0..size.1 {
            let mut line = 0;
            for x in 0..size.0 {
                line += i32::from(missing[P(x, y).index(size.0)]);
                sums[P(x + 1, y + 1).index(stride)] = line + sums[P(x + 1, y).index(stride)];
            }
        }
        let at = |x: i32, y: i32| sums[P(x.clamp(0, size.0), y.clamp(0, size.1)).index(stride)];
        let score = |&p: &P| {
            let (x, y) = (p.0, p.1);
            let gain =
                at(x + radius, y + radius) + at(x - radius, y - radius)
                - at(x - radius, y + radius) - at(x + radius, y - radius);
            let goal = if gain > 0 {
                P(size.0 / 2, size.1 / 2)
            } else {
                target
            };
            (gain, Reverse(p.square(goal)))
        };
        let p = sites
            .iter()
            .copied()
            .filter(|&p| ports.is_empty() || ports.iter().any(|&q| within(p, q, 50)))
            .max_by_key(score)
            .ok_or("机器人平台之间缺少可连通的空位")?;
        ports.push(p);
        sites.retain(|&q| !within(p, q, 3));
        for q in square(p, 2 * radius).filter(|&q| q.inside(size)) {
            missing[q.index(size.0)] = false;
        }
        if ports.len() > 100 {
            return Err("机器人平台数量超过预算".into());
        }
    }
    Ok(ports)
}

// An inserter's two lateral pads reuse the same service strip. A gap
// against a production machine is preferable to an open routing channel.
fn frontage(b: &Board, p: P) -> usize {
    let mut alongside = false;
    let mut machine = false;
    for (d, q) in p.neighbors().into_iter().enumerate() {
        if let Some(e) = b.get(q) {
            machine |= !e.recipe.is_empty();
            alongside |= e.name.ends_with("inserter") && usize::from(e.d % 2) != d % 2;
        }
    }
    2 * usize::from(alongside) + usize::from(machine)
}

fn cover(b: &mut Board, size: P, grid: &Grid, bounds: Option<(P, P)>) -> Answer<Vec<(P, usize)>> {
    let (mut lo, mut hi) = bounds.unwrap_or((P(0, 0), size));
    let left = grid.spec.size / 2;
    let right = (grid.spec.size - 1) / 2;
    lo = lo + P(left, left);
    hi = hi - P(right, right);
    let mut pads = rect(P(1, 0), P(size.0 - 1, size.1))
        .filter(|&p| free(b, size, p, grid.spec.size))
        .collect::<BTreeSet<_>>();
    if grid.spec.size > 1 && crate::heat::perimeter::covered(b) {
        let access = crate::heat::Access::new(b, size);
        let radius = access.radius(std::iter::empty());
        pads.retain(|&p| access.radius(square(p, grid.spec.size)) <= radius);
    }
    let mut needed = BTreeSet::new();
    let mut sites = BTreeMap::<P, Vec<usize>>::new();
    let mut adj = BTreeMap::new();
    let mut nodes = b
        .entities
        .iter()
        .enumerate()
        .filter_map(|(id, e)| (e.name == grid.name).then_some((e.pos, id)))
        .collect::<Vec<_>>();
    let supplied = nodes
        .iter()
        .flat_map(|&(p, _)| grid.serve(p))
        .collect::<BTreeSet<_>>();
    let mut active = vec![false; b.entities.len()];
    for (id, e) in b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| e.electrical())
    {
        if e.tiles().any(|q| supplied.contains(&q)) {
            continue;
        }
        active[id] = true;
        let options = grid
            .choices(e)
            .filter(|p| pads.contains(p))
            .collect::<Vec<_>>();
        if options.is_empty() {
            return Err(format!("无法覆盖 {} {:?}", e.name, e.pos));
        }
        needed.insert((options.len(), id));
        for &p in &options {
            sites.entry(p).or_default().push(id);
        }
        adj.insert(id, options);
    }
    let mut xs = nodes.iter().map(|(p, _)| p.0).collect::<BTreeSet<_>>();
    let mut ys = nodes.iter().map(|(p, _)| p.1).collect::<BTreeSet<_>>();
    while let Some(&(count, id)) = needed.first() {
        let score = |&p: &P| {
            let n = sites[&p].iter().filter(|&&i| active[i]).count();
            let aligned = grid.align != "free" && (xs.contains(&p.0) || ys.contains(&p.1));
            let tied = nodes.iter().any(|(q, _)| grid.linked(*q, p));
            let fit = if grid.align == "adaptive" && grid.spec.size == 1 {
                frontage(b, p)
            } else {
                0
            };
            (
                n > 0,
                (p - lo).inside(hi - lo),
                6 * n + usize::from(aligned) * 2 + usize::from(tied) + fit * 2,
                aligned,
                tied,
                Reverse(p),
            )
        };
        let candidates = adj[&id].iter().filter(|p| sites.contains_key(p));
        let point = if count < 15 || sites.len() > 2000 {
            candidates.max_by_key(|p| score(p))
        } else {
            sites.keys().max_by_key(|p| score(p))
        };
        let p = *point.ok_or("变电站可用位置不足")?;
        if !sites[&p].iter().any(|&i| active[i]) {
            return Err("电网无法覆盖所有用电设备".into());
        }
        for &i in &sites[&p] {
            active[i] = false;
            needed.remove(&(adj[&i].len(), i));
        }
        grid.put(b, &mut nodes, p)?;
        xs.insert(p.0);
        ys.insert(p.1);
        for q in square(p, 2 * grid.spec.size - 1) {
            sites.remove(&q);
        }
    }
    grid.tree(b, size, &mut nodes)?;
    Ok(nodes)
}

/// Each entity has a distinct centre on the half-tile grid. Circular
/// coverage intersects every row of the grid in a single inclusive span.
struct RodTargets {
    origin: P,
    size: P,
    stride: usize,
    bits: Vec<u64>,
    spans: Vec<(i32, i32)>,
}

impl RodTargets {
    fn new(b: &Board, radius: f64) -> Self {
        let (origin, end) = b.bounds();
        let P(w, h) = end - origin;
        let size = P(2 * w, 2 * h);
        let stride = (size.0 as usize).div_ceil(64);
        let mut bits = vec![0u64; stride * size.1 as usize];
        for e in &b.entities {
            let (x, y) = e.center();
            let col = (2. * (x - origin.0 as f64)) as usize;
            let row = (2. * (y - origin.1 as f64)) as usize;
            bits[row * stride + col / 64] |= 1u64 << (col % 64);
        }
        let reach = 2. * radius;
        let extent = reach as i32;
        let spans = (-extent..=extent)
            .map(|dy| (dy, (reach.powi(2) - (dy as f64).powi(2)).sqrt() as i32))
            .collect();
        Self {
            origin,
            size,
            stride,
            bits,
            spans,
        }
    }

    fn cover(&mut self, p: P, clear: bool) -> usize {
        let P(x, y) = p - self.origin;
        let (cx, cy) = (2 * x + 1, 2 * y + 1);
        let mut count = 0;
        for &(dy, half) in &self.spans {
            let row = cy + dy;
            let start = (cx - half).max(0);
            let end = (cx + half + 1).min(self.size.0);
            if row < 0 || row >= self.size.1 || end <= start {
                continue;
            }
            let (start, end) = (start as usize, end as usize);
            for col in start / 64..end.div_ceil(64) {
                let mask = (u64::MAX << start.saturating_sub(col * 64))
                    & (u64::MAX >> ((col + 1) * 64).saturating_sub(end));
                let word = &mut self.bits[row as usize * self.stride + col];
                count += (*word & mask).count_ones() as usize;
                if clear {
                    *word &= !mask;
                }
            }
        }
        count
    }
}

fn rods(b: &mut Board, open: &BTreeSet<P>, radius: f64) -> Answer<()> {
    let mut left = b.entities.len();
    if left == 0 {
        return Ok(());
    }
    let mut targets = RodTargets::new(b, radius);
    for e in b.entities.iter().filter(|e| e.name == "lightning-rod") {
        left -= targets.cover(e.pos, true);
    }
    if left == 0 {
        return Ok(());
    }
    let mut options = open
        .iter()
        .filter(|p| !b.occ.contains_key(p))
        .filter_map(|&p| {
            let count = targets.cover(p, false);
            (count > 0).then_some((count, p))
        })
        .collect::<std::collections::BinaryHeap<_>>();
    while left > 0 {
        let Some((_, p)) = options.pop() else {
            return Err("避雷针缺少可供电的安装位置".into());
        };
        // Coverage only shrinks, so stale heap keys remain upper bounds.
        // The coordinate breaks ties in favour of the last ordered site.
        let count = targets.cover(p, false);
        if count == 0 {
            if options.is_empty() {
                return Err(format!("仍有 {left} 个实体缺少避雷覆盖"));
            }
            continue;
        }
        if options.peek().is_some_and(|&next| next > (count, p)) {
            options.push((count, p));
            continue;
        }
        b.add("lightning-rod", p, N, json!({}))?;
        left -= targets.cover(p, true);
    }
    Ok(())
}

/// Belt and pipe compaction can move an endpoint beyond a rod's radius.
pub(crate) fn extend_lightning(b: &mut Board, size: P, job: &Job, surface: &str) -> Answer<()> {
    let Some(&radius) = data().lightning.get(surface) else {
        return Ok(());
    };
    let mut served = supplied_tiles(b, job)?;
    served.retain(|p| p.inside(size) && p.0 > 0 && p.0 < size.0 - 1);
    rods(b, &served, radius)
}

#[test]
fn lightning_matches_ordered_greedy_for_mixed_entity_sizes() {
    let mut b = Board::default();
    let open: BTreeSet<_> = rect(P(-2, -2), P(82, 27)).collect();
    for &p in &open {
        if p.0.rem_euclid(4) == 1 && p.1.rem_euclid(5) == 1 {
            b.add(POLE, p, N, json!({})).unwrap();
        }
        if p.0.rem_euclid(4) == 3 && p.1.rem_euclid(3) == 1 {
            b.add("pipe", p, N, json!({})).unwrap();
        }
    }
    let start = b.entities.len();
    let radius = data().lightning["fulgora"];
    let mut left: Vec<_> = b.entities.iter().map(Entity::center).collect();
    let covers = |p: P, (x, y): (f64, f64)| {
        (p.0 as f64 + 0.5 - x).powi(2) + (p.1 as f64 + 0.5 - y).powi(2) <= radius.powi(2)
    };
    let mut expected = Vec::new();
    while !left.is_empty() {
        let (count, p) = open
            .iter()
            .filter(|p| !b.occ.contains_key(p))
            .map(|&p| (left.iter().filter(|&&xy| covers(p, xy)).count(), p))
            .max()
            .unwrap();
        assert!(count > 0);
        left.retain(|&xy| !covers(p, xy));
        expected.push(p);
    }
    rods(&mut b, &open, radius).unwrap();
    let actual = b.entities[start..]
        .iter()
        .map(|e| e.pos)
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}

#[test]
fn lightning_extends_only_beyond_the_covered_boundary() {
    let job = Job::default();
    let mut b = Board::default();
    let size = P(24, 18);
    b.add("lightning-rod", P(4, 8), N, json!({})).unwrap();
    b.add(POLE, P(12, 8), N, json!({})).unwrap();
    b.add("pipe", P(19, 8), N, json!({})).unwrap();
    extend_lightning(&mut b, size, &job, "fulgora").unwrap();
    assert_eq!(b.entities.len(), 3);
    b.add("pipe-to-ground", P(19, 9), N, json!({})).unwrap();
    extend_lightning(&mut b, size, &job, "fulgora").unwrap();
    assert_eq!(b.entities.len(), 5);
    assert_eq!(b.entities[4].name, "lightning-rod");
    assert!(b.entities[4].pos.square(P(19, 9)) <= 225);
    extend_lightning(&mut b, size, &job, "fulgora").unwrap();
    assert_eq!(b.entities.len(), 5);
}

/// A simultaneous pad assignment can consume every available site near
/// a load. Each returned set contains occupied pivots, at least one of
/// which must be released to restore coverage without rerouting a belt.
pub(crate) fn displaced_sites(base:&Board, next:&Board, size:P, job:&Job) -> Answer<Vec<Vec<P>>> {
    let grid=Grid::parse(job)?;
    if grid.spec.size!=1 || job.platform() {return Ok(Vec::new());}
    let mut clauses=BTreeSet::new();
    for e in next.entities.iter().filter(|e|e.electrical()){
        let mut clause=Vec::new();
        let supplied=grid.choices(e).any(|p|{
            if free(next,size,p,1)||next.get(p).is_some_and(|pole|pole.name==grid.name) {return true;}
            if free(base,size,p,1){clause.push(p);}
            false
        });
        if !supplied && !clause.is_empty(){clauses.insert(clause);}
    }
    Ok(clauses.into_iter().collect())
}

pub fn install(b: &mut Board, size: P, job: &Job, surface: &str) -> Answer<()> {
    for p in b.power_reserve.drain(..) {
        b.reserved.remove(&p);
    }
    if surface == "space-platform" {
        return Ok(());
    }
    if !b.entities.iter().any(Entity::electrical) && !data().lightning.contains_key(surface) {
        return Ok(());
    }
    let grid = Grid::parse(job)?;
    let bounds = b.production_bounds().unwrap_or_else(|| b.bounds());
    let mut poles = if grid.align == "strict" {
        lattice::cover(b, size, &grid)?
    } else {
        // An interior preference may consume the only pad for a later
        // device. A failed covering pass appends only poles and copper edges.
        let mut trial = b.clone();
        match cover(&mut trial, size, &grid, Some(bounds)) {
            Ok(poles) => {
                *b = trial;
                poles
            }
            Err(_) => {
                trial = b.clone();
                let poles = match cover(&mut trial, size, &grid, None) {
                    Err(first) if data().heating.iter().any(|s| s == surface) => {
                        trial = b.clone();
                        if !thermal::relieve(&mut trial, size, &grid)? {
                            return Err(first);
                        }
                        cover(&mut trial, size, &grid, None)?
                    }
                    Err(first) => {
                        trial = b.clone();
                        // Opening an empty crossing can consume the last free pad.
                        // Re-evaluate straight spans against the final surface.
                        if !guard::recover(&mut trial, size, job, true)? {
                            return Err(first);
                        }
                        trial.open_spans()?;
                        cover(&mut trial, size, &grid, None)?
                    }
                    other => other?,
                };
                *b = trial;
                poles
            }
        }
    };
    if let Some(&r) = data().lightning.get(surface) {
        let served = poles
            .iter()
            .flat_map(|(p, _)| grid.serve(*p))
            .filter(|p| p.inside(size) && p.0 > 0 && p.0 < size.0 - 1)
            .collect::<BTreeSet<_>>();
        if let Err(first) = rods(b, &served, r) {
            if grid.align == "strict" {
                return Err(first);
            }
            // Long passive transport corridors may sit beyond every consumer's supply area.
            let sites = rect(P(1, 0), P(size.0 - 1, size.1))
                .filter(|p| !b.occ.contains_key(p) && !b.reserved.contains(p))
                .filter(|&p| {
                    let x = grid.spec.supply as i32;
                    let y = (2. * grid.spec.supply) as i32 - x;
                    rect(p - P(y - 1, y - 1), p + P(x + 1, x + 1)).any(|pad| {
                        free(b, size, pad, grid.spec.size)
                            && !square(pad, grid.spec.size).any(|q| q == p)
                    })
                })
                .collect();
            rods(b, &sites, r)?;
            b.wires.retain(|w| w[1] != 5);
            poles = cover(b, size, &grid, None)?;
            extend_lightning(b, size, job, surface)?;
        }
    }
    if grid.align != "strict" {
        compact::relocate(
            b,
            size,
            bounds,
            &poles,
            &grid,
            data().lightning.get(surface).copied(),
        );
        if grid.align == "adaptive"
            && grid.spec.size == 1
            && !data().lightning.contains_key(surface)
        {
            compact::reconnect(b, size, bounds, &grid);
        }
    }
    if !b.generates_power() && external_source(b).is_none() {
        extend_to_edge(b, size, &grid)?;
    }
    Ok(())
}

fn within(p: P, q: P, reach: i32) -> bool {
    (p.0 - q.0).abs().max((p.1 - q.1).abs()) <= reach
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn regrid(b: &mut Board, size: P, job: &Job, points: &[(i32, i32)]) -> Answer<()> {
    let grid = Grid::parse(job)?;
    if grid.spec.size != 1 || grid.align == "strict" || points.is_empty() {
        return Err("选址实验需要可独立移动的单格电杆".into());
    }
    let removed = b
        .entities
        .iter()
        .filter_map(|e| (e.name == grid.name).then_some(e.pos))
        .collect::<BTreeSet<_>>();
    b.wires.retain(|w| w[1] != 5 || w[3] != 5);
    if b.wires.iter().any(|&[a, _, z, _]| {
        removed.contains(&b.entities[a - 1].pos) || removed.contains(&b.entities[z - 1].pos)
    }) {
        return Err("电杆带有电路信号连接".into());
    }
    let delta = b.bounds().0;
    b.remove_unwired(&removed);
    let mut nodes = Vec::new();
    for &(x, y) in points {
        if !P(x, y).inside(size) {
            return Err("选址越界".into());
        }
        let p = P(x, y) + delta;
        if !free(b, size + delta, p, 1) || p.0 <= delta.0 {
            return Err(format!("选址冲突 {p:?}"));
        }
        grid.put(b, &mut nodes, p)?;
    }
    let supplied = nodes
        .iter()
        .flat_map(|v| grid.serve(v.0))
        .collect::<BTreeSet<_>>();
    for e in b.entities.iter().filter(|e| e.electrical()) {
        if !e.tiles().any(|p| supplied.contains(&p)) {
            return Err(format!("未供电 {} {:?}", e.name, e.pos));
        }
    }
    grid.tree(b, size, &mut nodes)?;
    if nodes.len() != points.len() {
        return Err("电网需要额外的中继".into());
    }
    Ok(())
}

#[test]
fn exterior_power_can_fit_between_measurement_ports() -> Answer<()> {
    let mut b=Board::default();
    for p in [P(1,0),P(11,10)]{b.belt(p,E)?;}
    b.add("small-electric-pole",P(2,5),N,json!({}))?;
    for y in [0,5,10]{b.add(LOAD,P(0,y),E,json!({}))?;}
    assert!(external_source(&b).is_none());
    let p=validation_source(&b, "nauvis").unwrap();
    assert!(square(p,2).all(|q|q.0<1 && b.get(q).is_none()));
    assert!(square(p,2).any(|q|within(q,P(2,5),2)));
    for y in [2,3,4,6,7,8]{b.add(LOAD,P(0,y),E,json!({}))?;}
    assert!(validation_source(&b, "nauvis").is_none());
    Ok(())
}

#[test]
fn validation_supply_on_fulgora_must_be_under_a_rod() -> Answer<()> {
    let mut b = Board::default();
    b.belt(P(0, 0), E)?;
    b.belt(P(32, 12), E)?;
    b.add("medium-electric-pole", P(1, 6), N, json!({}))?;
    b.add("medium-electric-pole", P(31, 6), N, json!({}))?;
    b.add("lightning-rod", P(29, 7), N, json!({}))?;
    let a = validation_source(&b, "nauvis").unwrap();
    let z = validation_source(&b, "fulgora").unwrap();
    let distance = |p: P| (f64::from(p.0) - 29.5).hypot(f64::from(p.1) - 7.5);
    assert!(distance(a) > data().lightning["fulgora"]);
    assert!(distance(z) <= data().lightning["fulgora"]);
    assert!(square(z, 2).all(|p| p.0 > 32));
    Ok(())
}

#[test]
fn a_test_source_cannot_expand_production_boundaries() -> Answer<()> {
    let job = Job::parse(r#"{"spm":60,"power":{"pole":"medium-electric-pole"}}"#)?;
    for y in [0, 4] {
        let mut b = Board::default();
        for x in 1..10 {
            b.add(BULK, P(x, y), N, json!({}))?;
        }
        install(&mut b, P(11, 8), &job, "nauvis")?;
        assert!(!b.entities.iter().any(|e| e.name == POWER));
        assert!(external_source(&b).is_some());
    }
    let mut b = Board::default();
    for p in [P(2, 2), P(9, 6)] {
        b.add(BULK, p, N, json!({}))?;
    }
    install(&mut b, P(14, 11), &job, "nauvis")?;
    assert!(!b.entities.iter().any(|e| e.name == POWER));
    let source = external_source(&b).unwrap();
    let (lo, hi) = b.bounds();
    assert!(square(source, 2).all(|p| !(p - lo).inside(hi - lo)));
    Ok(())
}

pub fn construction(b: &mut Board, size: P, job: &Job) -> Answer<()> {
    if job.platform() {
        return Ok(());
    }
    let Some(mode) = job.constraints.get("construction") else {
        return Ok(());
    };
    if mode == "perimeter" {
        return if size.0.min(size.1) <= 106 {
            Ok(())
        } else {
            Err("边缘机器人平台不能覆盖工厂中心".into())
        };
    }
    if mode != "connected" {
        return Err("未知机器人建造覆盖要求".into());
    }
    if b.entities.iter().any(|e| e.name == "roboport") {
        return Ok(());
    }
    ports::place(
        b,
        size,
        &BTreeSet::new(),
        &BTreeSet::new(),
        &BTreeSet::new(),
        true,
        ports::radius(job),
    )
    .or_else(|reason| {
        if ports::thermal(b, size, ports::radius(job)) {
            Ok(Vec::new())
        } else {
            Err(reason)
        }
    })?;
    Ok(())
}
