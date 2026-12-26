//! Union of belt layers, protected fluid contacts, and surface occupancy.

use crate::board::*;
use crate::catalog::{data, label};
use crate::plan::Answer;
use crate::router;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// Each cell owns nine routing slots and four directed distance states.
pub(crate) const GRID_TILES: i64 = 120_000;

pub(crate) fn check_grid(P(w, h): P) -> Answer<()> {
    if w < 3 || h < 3 {
        return Err(format!("布线网格 {w}×{h} 太小，长宽都需要至少 3 格。"));
    }
    let area = i64::from(w) * i64::from(h);
    if area > GRID_TILES {
        return Err(format!(
            "本轮布线网格 {w}×{h}（含接口，共 {area} 格），超过单区布线预算 {GRID_TILES} 格。"
        ));
    }
    Ok(())
}

pub(crate) mod access;
mod flexible;
pub(crate) mod lanes;
pub(crate) use flexible::hand_pools;
use flexible::Rules;

#[derive(Clone, Debug)]
pub struct Link {
    pub from: Pin,
    pub to: Pin,
    pub item: String,
    pub rate: f64,
}

/// A shipment may occupy just one lane of the auxiliary belt tier.
pub(crate) fn express_lane_capacity(item: &str) -> f64 {
    data().belt_rate(item) * crate::inserters::tiers().auxiliary_fraction() * 0.5
}

fn wet_sites(b: &Board, size: P, conflict: &mut Conflict) -> Answer<BTreeMap<P, usize>> {
    let ids: BTreeMap<_, _> = b
        .pipes
        .keys()
        .enumerate()
        .map(|(i, k)| (k, i + 1))
        .collect();
    let terminals: BTreeMap<_, _> = b
        .pipes
        .iter()
        .flat_map(|(k, ps)| ps.iter().map(|&p| (p, ids[k])))
        .collect();
    let isolated = ids.len() + 1;
    let mut wet = BTreeMap::new();
    let mut allow = |p: P, k: usize| -> Answer<()> {
        if terminals.get(&p).is_some_and(|&id| id != k) {
            *conflict = Conflict::Contact(p);
            return Err(format!("不同流体在 {p:?} 接触"));
        }
        if p.inside(size) && !b.occ.contains_key(&p) {
            let slot = wet.entry(p).or_insert(k);
            if *slot != k {
                *slot = isolated;
            }
        }
        Ok(())
    };
    for (&p, &id) in &terminals {
        for next in p.neighbors() {
            allow(next, id)?;
        }
    }
    for (&p, k) in &b.openings {
        allow(p, ids.get(k).copied().unwrap_or(isolated))?;
    }
    Ok(wet)
}

/// Fixed pipe contacts cannot be separated by rerouting a free segment.
pub(crate) fn check_fluids(b: &Board, size: P) -> Answer<()> {
    wet_sites(b, size, &mut Conflict::default()).map(drop)
}

/// A pipe shared by several sockets or by a fixed branch needs more than
/// the single surface connection of a pipe-to-ground.
fn socket_launches(b: &Board, width: i32) -> Vec<(usize, u8)> {
    let mut sockets = BTreeMap::new();
    for (p, d, _) in &b.faces {
        if b.get(*p).is_none_or(|e| e.name != "pipe")
            || !b.occ.contains_key(&p.step(*d, 1))
            || b.get(p.step(*d, -1)).is_none_or(|e| e.recipe.is_empty())
            || p.neighbors().into_iter().any(|q| {
                b.get(q)
                    .is_some_and(|e| matches!(e.name.as_str(), "pipe" | "pipe-to-ground" | "pump"))
            })
        {
            continue;
        }
        sockets
            .entry(p.index(width))
            .and_modify(|v| *v = 4)
            .or_insert(*d);
    }
    sockets.into_iter().filter(|&(_, d)| d < 4).collect()
}

pub fn route(b: &mut Board, size: P, links: &[Link], seed: u32) -> Answer<usize> {
    priced(b, size, links, seed, &BTreeMap::new())
}

pub fn priced(
    b: &mut Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
) -> Answer<usize> {
    match solve(b, size, links, seed, prices, None)? {
        Run::Routed(rounds) => Ok(rounds),
        Run::Preview(..) => Err("正式布线没有返回几何路径".into()),
    }
}

enum Run {
    Routed(usize),
    Preview(Preview),
}

/// Physical evidence from a routing attempt. A failed path describes
/// congestion in one embedding, not an incompatibility of the recipes.
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) enum Conflict {
    #[default]
    Unknown,
    Boundary(P),
    Contact(P),
    Access {
        blocked: P,
        endpoint: P,
    },
    Path(Vec<P>),
    Capacity(Vec<P>),
}

pub(crate) fn probe(
    b: &Board,
    size: P,
    links: &[Link],
    seed: u32,
    job: &crate::plan::Job,
    conflict: &mut Conflict,
) -> Answer<Preview> {
    let opts = Rules::new(Some(job), true);
    *conflict = Conflict::Unknown;
    estimate(b, size, links, &BTreeMap::new(), seed, opts, conflict)
}

pub(crate) struct Preview {
    pub occupied: BTreeSet<P>,
    pub hot: BTreeSet<P>,
    pub pipe_tiles: usize,
    pub belts: Vec<[usize; 4]>,
}

pub(crate) fn preview(
    b: &Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
) -> Answer<(BTreeSet<P>, BTreeSet<P>)> {
    let view = inspect(b, size, links, seed, prices)?;
    Ok((view.occupied, view.hot))
}

pub(crate) fn inspect(
    b: &Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
) -> Answer<Preview> {
    estimate(
        b,
        size,
        links,
        prices,
        seed,
        Rules::new(None, true),
        &mut Conflict::default(),
    )
}

pub(crate) fn congestion(
    b: &Board,
    size: P,
    links: &[Link],
    seed: u32,
    job: &crate::plan::Job,
) -> Answer<usize> {
    let mut opts = Rules::new(Some(job), true);
    opts.rounds = 18;
    estimate(
        b,
        size,
        links,
        &BTreeMap::new(),
        seed,
        opts,
        &mut Conflict::default(),
    )
    .map(|p| p.hot.len())
}

fn estimate(
    b: &Board,
    size: P,
    links: &[Link],
    prices: &BTreeMap<P, i32>,
    seed: u32,
    opts: Rules,
    conflict: &mut Conflict,
) -> Answer<Preview> {
    match solve_report(
        &mut b.clone(),
        size,
        links,
        seed,
        prices,
        Some(&opts),
        conflict,
    )? {
        Run::Preview(view) => Ok(view),
        Run::Routed(_) => Err("预布线没有返回占用图".into()),
    }
}

pub(crate) fn negotiated(
    b: &mut Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
    job: &crate::plan::Job,
) -> Answer<usize> {
    let opts = Rules::new(Some(job), false);
    let mut draft = b.clone();
    match solve(&mut draft, size, links, seed, prices, Some(&opts))? {
        Run::Routed(rounds) => {
            *b = draft;
            Ok(rounds)
        }
        Run::Preview(..) => Err("正式布线没有返回几何路径".into()),
    }
}

/// The tile beyond a pickup belt is empty in the source cell. A perpendicular
/// route there would accept items from that belt even without an explicit link.
fn open_ends(b: &Board, size: P, links: &[Link]) -> Vec<Pin> {
    let outgoing = links
        .iter()
        .map(|link| (link.from.p, link.from.d))
        .collect::<BTreeSet<_>>();
    b.entities
        .iter()
        .filter(|e| {
            e.name.ends_with("belt")
                && e.attrs["type"] != "input"
                && !outgoing.contains(&(e.pos, e.d))
        })
        .map(|e| Pin::new(e.pos, e.d))
        .filter(|p| p.next().inside(size) && !b.occ.contains_key(&p.next()))
        .collect()
}

pub(crate) fn pickup_turn(b: &Board, pin: Pin) -> Option<u8> {
    let mut turn = None;
    let id = *b.occ.get(&pin.p)?;
    let src = &b.entities[id];
    if src.attrs.get("control_behavior").is_some()
        || b.wires.iter().any(|w| w[0] == id + 1 || w[2] == id + 1)
    {
        return None;
    }
    if src.name.ends_with("transport-belt") {
        let sides = [(pin.d + 1) % 4, (pin.d + 3) % 4];
        // Turning a pickup towards its own hand leaves the pickup tile and
        // both lanes intact when the belt has just one straight approach.
        let straight = b.get(pin.before()).is_some_and(|e| {
            e.name.ends_with("belt") && e.d == pin.d && e.attrs["type"] != "input"
        });
        let mixed = sides.iter().any(|&d| {
            b.get(pin.p.step(d, 1)).is_some_and(|e| {
                (e.name.ends_with("belt") || e.name.ends_with("splitter") || e.name == LOAD)
                    && e.d == (d + 2) % 4
                    && e.attrs["type"] != "input"
            })
        });
        if straight && !mixed {
            turn = sides.into_iter().find(|&d| {
                b.get(pin.p.step(d, 1)).is_some_and(|e| {
                    e.name.ends_with("inserter")
                        && e.name != "long-handed-inserter"
                        && e.d == (d + 2) % 4
                })
            });
        }
    }
    turn
}

fn isolate_ends(b: &mut Board, ends: &[Pin]) -> BTreeSet<P> {
    let mut cuts = BTreeSet::new();
    for &pin in ends {
        if b.get(pin.p).is_some_and(|e| e.d != pin.d) {
            continue;
        }
        let contact = pin.next();
        let Some(downstream) = b.get(contact) else {
            continue;
        };
        if !(downstream.name.ends_with("belt") || downstream.name.ends_with("splitter")) {
            continue;
        }
        if downstream.d == (pin.d + 2) % 4 {
            continue;
        }
        let turn = pickup_turn(b, pin);
        if let Some(d) = turn {
            b.entities[b.occ[&pin.p]].d = d;
        } else {
            cuts.insert(contact);
        }
    }
    cuts
}

fn solve(
    b: &mut Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
    rules: Option<&Rules>,
) -> Answer<Run> {
    solve_report(
        b,
        size,
        links,
        seed,
        prices,
        rules,
        &mut Conflict::default(),
    )
}

fn solve_report(
    b: &mut Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
    rules: Option<&Rules>,
    conflict: &mut Conflict,
) -> Answer<Run> {
    let ends = open_ends(b, size, links);
    if ends.is_empty() {
        return solve_once(b, size, links, seed, prices, rules, conflict);
    }
    let mut draft = b.clone();
    let mut reserved = b.reserved.clone();
    loop {
        let run = solve_once(&mut draft, size, links, seed, prices, rules, conflict)?;
        if let Run::Preview(..) = run {
            return Ok(run);
        }
        let cuts = isolate_ends(&mut draft, &ends);
        if cuts.is_empty() {
            *b = draft;
            return Ok(run);
        }
        // Roll back any released row ends together with the provisional paths.
        let n = reserved.len();
        reserved.extend(cuts);
        if reserved.len() == n {
            return Err("独立供料带形成意外侧入".into());
        }
        draft = b.clone();
        draft.reserved.clone_from(&reserved);
    }
}

fn solve_once(
    b: &mut Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
    rules: Option<&Rules>,
    conflict: &mut Conflict,
) -> Answer<Run> {
    let P(w, h) = size;
    check_grid(size)?;
    let cells = size.area() as usize;
    let pools = if rules.is_some() {
        hand_pools(b)
    } else {
        Vec::new()
    };
    let mobile = pools
        .iter()
        .flat_map(|(used, _)| used.iter().map(|&p| (p, b.occ[&p])))
        .collect::<BTreeMap<_, _>>();
    let mut blocked = BTreeSet::new();
    for &p in b.occ.keys().chain(&b.reserved) {
        if !p.inside(size) {
            *conflict = Conflict::Boundary(p);
            return Err(format!("端点超出网格 {p:?}"));
        }
        if !mobile.contains_key(&p) {
            blocked.insert(p.index(w));
        }
    }
    for t in &b.tails {
        let layer = (1 + usize::from(t.forward % 2)) * cells;
        for p in t.channel() {
            blocked.insert(layer + p.index(w));
        }
    }
    for t in &b.tunnels {
        let layer = (t.layer + usize::from(t.d % 2)) * cells;
        for i in 0..=t.a.distance(t.b) {
            blocked.insert(layer + t.a.step(t.d, i).index(w));
        }
    }
    for y in 0..h {
        blocked.insert(P(0, y).index(w));
        blocked.insert(P(w - 1, y).index(w));
    }
    let mut spec = String::new();
    let large =
        prices.is_empty() && links.len() >= 256 && !b.entities.iter().any(|e| e.name == TOWER);
    let rounds = if large {
        84
    } else if links.len() < 75 {
        40
    } else {
        24
    };
    let rounds = rules.map_or(rounds, |r| r.rounds);
    let compact = usize::from(rules.is_none_or(|r| r.compact));
    write!(spec, "{w} {h} {rounds} {compact} {seed} {} ", blocked.len()).unwrap();
    for id in &blocked {
        write!(spec, "{id} ").unwrap();
    }
    write!(spec, "{} ", prices.len()).unwrap();
    for (&p, &penalty) in prices {
        if !p.inside(size) || penalty < 0 {
            return Err("布线代价超出范围".into());
        }
        write!(spec, "{} {} ", p.index(w), penalty.min(10000)).unwrap();
    }
    let terminals = if rules.is_some() && !b.terminals.is_empty() {
        &b.terminals
    } else {
        &b.pipes
    };
    write!(spec, "{} ", terminals.len() + links.len()).unwrap();
    let mut names = Vec::new();
    for (k, ps) in terminals {
        let points: BTreeSet<_> = ps.iter().collect();
        if points.len() < 2 {
            return Err(format!("{} 缺少流体连接端点", label(k)));
        }
        write!(spec, "1 {} ", points.len()).unwrap();
        for p in points {
            write!(spec, "{} ", p.index(w)).unwrap();
        }
        names.push(k.clone());
    }
    let fluid_count = terminals.len();
    let mut approaches = BTreeMap::<P, u8>::new();
    for l in links {
        *approaches.entry(l.to.p).or_default() |= 1 << l.to.d;
    }
    for link in links {
        b.tag(link.from.p, &link.item);
        b.tag(link.to.p, &link.item);
        let (a, z) = (link.from, link.to);
        let trunk = b
            .get(z.p)
            .is_some_and(|e| e.name.ends_with("transport-belt") && e.d == z.d);
        let others = approaches[&z.p] & !(1 << z.d);
        let mask = z.arrivals;
        let turns = mask != 0 || trunk && others == 0 && rules.is_some_and(|r| r.turns);
        if a.next() != z.p {
            for p in std::iter::once(a.next()).chain((!turns).then_some(z.before())) {
                if !p.inside(size) || blocked.contains(&p.index(w)) {
                    *conflict = Conflict::Access {
                        blocked: p,
                        endpoint: if p == a.next() { a.p } else { z.p },
                    };
                    return Err(format!("{} 传送带入口被占用 {p:?}", label(&link.item)));
                }
            }
        }
        let express = link.rate
            <= rules
                .map_or(f64::INFINITY, |r| r.express)
                .min(express_lane_capacity(&link.item))
                + 1e-8;
        write!(
            spec,
            "0 {} {} {} {} ",
            a.p.index(w),
            a.d,
            z.p.index(w),
            z.d + 4 * u8::from(turns) + 8 * u8::from(express) + 16 * mask
        )
        .unwrap();
        names.push(link.item.clone());
    }
    let wet = wet_sites(b, size, conflict)?;
    write!(spec, "{} ", pools.len()).unwrap();
    for (used, slots) in &pools {
        write!(spec, "{} {} ", used.len(), slots.len()).unwrap();
        for &p in slots {
            write!(spec, "{} ", p.index(w)).unwrap();
        }
    }
    write!(spec, "{} ", wet.len()).unwrap();
    for (p, id) in wet {
        write!(spec, "{} {id} ", p.index(w)).unwrap();
    }
    if let Some(opts) = rules {
        for v in opts.options {
            write!(spec, "{v} ").unwrap();
        }
    } else {
        spec.push_str("30 1 1 1 1 2 0 0 0 8");
    }
    if rules.is_none() && (large || !b.reserved.is_empty()) {
        let reserved = b
            .reserved
            .iter()
            .filter(|p| !b.occ.contains_key(p))
            .collect::<Vec<_>>();
        // An empty reservation cannot keep a tunnel underground. Crossing
        // an open belt end there may feed the expanded surface span.
        let patience = if rules.is_none() && large { 18 } else { 0 };
        write!(spec, " {patience} {}", reserved.len()).unwrap();
        for &p in reserved {
            let end = [N, E, S, W].into_iter().any(|d| {
                b.get(p.step(d, -1)).is_some_and(|e| {
                    e.d == d && e.name.ends_with("belt") && e.attrs["type"] != "input"
                })
            });
            write!(spec, " {} {}", p.index(w), usize::from(end)).unwrap();
        }
    }
    // Provisional routes discard appended entities by index. Their original
    // pipe terminals must survive that rollback unchanged.
    let sockets = if rules.is_some() {
        socket_launches(b, w)
    } else {
        Vec::new()
    };
    let merges = if rules.is_some_and(|r| r.share) {
        let mut sites = lanes::shareable(b, size, links, fluid_count);
        if !rules.is_some_and(|r| r.swap_lanes) {
            for site in &mut sites {
                site.swappable = false;
            }
        }
        sites
    } else {
        Vec::new()
    };
    let mut installed = Vec::new();
    let out = router::solve(&spec, &sockets, &merges, &mut installed);
    for m in installed {
        let [a, z] = m.inputs;
        if let Some(far) = m.far {
            let start = links[a - fluid_count].to.p;
            let end = P(far as i32 % w, far as i32 / w);
            let d = m.heading as u8;
            for k in 0..=start.distance(end) {
                let p = start.step(d, k);
                b.entities[b.occ[&p]].d = d ^ 2;
            }
            b.reserved.remove(&end.step(d, 1));
            b.reserved.insert(start.step(d, -1));
        }
        names.push(format!("{}|{}", names[a], names[z]));
    }
    let mut lines = out.lines();
    let mut head = lines.next().unwrap_or_default().split_ascii_whitespace();
    let code = head.next().unwrap_or_default();
    let n: usize = head
        .next()
        .and_then(|x| x.parse().ok())
        .ok_or("布线返回值缺失")?;
    let point = |i: usize| P(i as i32 % w, i as i32 / w);
    if code == "PROBE" {
        let body = head.collect::<String>();
        type Packet = (Vec<usize>, Vec<usize>, Vec<[usize; 4]>);
        let (occupied, hot, mut loads) =
            serde_json::from_str::<Packet>(&body).map_err(|e| format!("无效的预布线占用图 {e}"))?;
        if loads.len() != fluid_count + links.len() {
            return Err("预布线网络数量不一致".into());
        }
        let belts = loads.split_off(fluid_count);
        return Ok(Run::Preview(Preview {
            occupied: occupied.into_iter().map(point).collect(),
            hot: hot.into_iter().map(point).collect(),
            pipe_tiles: loads.iter().map(|t| t[0]).sum(),
            belts,
        }));
    }
    if code == "NO" {
        *conflict = Conflict::Path(
            match n.checked_sub(fluid_count).and_then(|i| links.get(i)) {
                Some(l) => vec![l.from.next(), l.to.before()],
                None => b.terminals.get(&names[n]).cloned().unwrap_or_default(),
            },
        );
        let pin = n
            .checked_sub(fluid_count)
            .and_then(|i| links.get(i))
            .map(|edge| format!(" {:?}→{:?}", edge.from.p, edge.to.p))
            .unwrap_or_default();
        return Err(format!("{} 找不到可用的连接路径{pin}", label(&names[n])));
    }
    if code != "OK" {
        let body = head.collect::<String>();
        let [nets, resources] = serde_json::from_str::<[Vec<usize>; 2]>(&body).unwrap_or_default();
        *conflict = Conflict::Capacity(resources.iter().map(|i| point(i % cells)).collect());
        let sites = resources
            .iter()
            .take(4)
            .map(|i| (point(i % cells), i / cells))
            .collect::<Vec<_>>();
        let net_name = |i: usize| {
            if let Some(j) = i.checked_sub(fluid_count).and_then(|id| links.get(id)) {
                format!("{} {:?}→{:?}", j.item, j.from.p, j.to.p)
            } else {
                names.get(i).cloned().unwrap_or_default()
            }
        };
        let offenders = nets
            .iter()
            .take(4)
            .map(|&i| net_name(i))
            .collect::<Vec<_>>()
            .join("、");
        return Err(format!(
            "布线剩余 {n} 处冲突，位置和层号 {sites:?}，涉及 {offenders}"
        ));
    }
    for p in mobile.keys() {
        b.occ.remove(p);
    }
    for k in names {
        let line = lines.next().ok_or("网络数量不一致")?;
        let ids = line
            .split_ascii_whitespace()
            .map(|v| v.parse::<usize>().unwrap())
            .collect::<Vec<_>>();
        for e in ids.chunks_exact(3) {
            let (kind, a, z) = (e[0], point(e[1]), point(e[2]));
            match kind {
                0..=3 => {
                    b.belt(a, kind as u8)?;
                    b.tag(a, &k);
                }
                8 => b.pipe(a, &k)?,
                _ => {
                    let (layer, d) = if kind >= 13 {
                        (7, kind - 13)
                    } else if kind >= 9 {
                        (3, kind - 9)
                    } else {
                        (1, kind - 4)
                    };
                    let on_socket = layer == 3 && b.get(a).is_some_and(|e| e.name == "pipe");
                    if on_socket {
                        if !sockets.contains(&(a.index(w), d as u8)) {
                            return Err(format!("地下管道起点 {a:?} 与机器管口不匹配"));
                        }
                        b.connect_socket(a, z, d as u8)?;
                    } else {
                        b.underground(a, z, d as u8, layer)?;
                    }
                    b.tag(a, &k);
                    b.tag(z, &k);
                    if layer == 3 {
                        let points = b.pipes.get_mut(&k).ok_or("地下管道没有流体网络")?;
                        if !on_socket {
                            points.push(a);
                        }
                        points.push(z);
                    }
                }
            }
        }
    }
    flexible::relocate(b, &pools, mobile)?;
    Ok(Run::Routed(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked_socket() -> Board {
        let mut b = Board::default();
        let mut e = Entity::new("assembling-machine-3", P(4, 7), N, serde_json::json!({}));
        e.recipe = "rocket-fuel".into();
        b.insert(e).unwrap();
        let p = P(4, 5);
        b.pipe(p, "light-oil").unwrap();
        b.faces.push((p, N, "light-oil".into()));
        b.openings.insert(p, "light-oil".into());
        b.pipe(P(4, 1), "light-oil").unwrap();
        for q in [P(3, 5), P(5, 5)] {
            b.add(STACK, q, S, serde_json::json!({})).unwrap();
        }
        b.belt(P(4, 4), E).unwrap();
        b
    }

    #[test]
    fn a_machine_port_between_inserters_can_launch_under_a_belt() {
        let mut b = blocked_socket();
        let opts = Rules::new(None, false);
        solve(&mut b, P(9, 10), &[], 0, &BTreeMap::new(), Some(&opts)).unwrap();
        let p = P(4, 5);
        let e = b.get(p).unwrap();
        assert_eq!(e.name, "pipe-to-ground");
        assert_eq!(e.d, S);
        assert_eq!(b.pipes["light-oil"].iter().filter(|&&q| q == p).count(), 1);
        crate::pipeline::check(&b, 320).unwrap();
    }

    #[test]
    fn shared_pipe_terminals_keep_all_surface_connections() {
        let mut b = blocked_socket();
        assert_eq!(socket_launches(&b, 9).len(), 1);
        b.faces.push((P(4, 5), N, "light-oil".into()));
        assert!(socket_launches(&b, 9).is_empty());
        b.faces.pop();
        let id = b.occ[&P(3, 5)];
        b.entities[id] = Entity::new("pipe", P(3, 5), N, serde_json::json!({}));
        assert!(socket_launches(&b, 9).is_empty());
    }

    #[test]
    fn terminal_turn_preserves_a_straight_pickup_and_excludes_mixed_inputs() {
        let mut b = Board::default();
        let p = P(4, 3);
        b.belt(p.step(W, 1), E).unwrap();
        b.belt(p, E).unwrap();
        b.add(STACK, p.step(S, 1), N, serde_json::json!({}))
            .unwrap();
        let end = Pin::new(p, E);
        let mut mixed = b.clone();
        b.belt(end.next(), N).unwrap();
        assert!(isolate_ends(&mut b, &[end]).is_empty());
        assert_eq!(b.get(p).unwrap().d, S);
        mixed.belt(end.next(), N).unwrap();
        mixed.belt(p.step(N, 1), S).unwrap();
        assert_eq!(
            isolate_ends(&mut mixed, &[end]),
            BTreeSet::from([end.next()])
        );
        assert_eq!(mixed.get(p).unwrap().d, E);
    }

    #[test]
    fn an_open_end_is_not_a_surface_obstruction() {
        let mut b = Board::default();
        let start = P(1, 4);
        let finish = P(11, 4);
        b.belt(start, E).unwrap();
        b.belt(finish, E).unwrap();
        b.belt(P(6, 3), S).unwrap();
        let end = P(6, 4);
        let link = Link {
            from: Pin::new(start, E),
            to: Pin::new(finish, E),
            item: "iron-plate".into(),
            rate: 100.,
        };
        let size = P(13, 8);
        let ends = open_ends(&b, size, std::slice::from_ref(&link));
        assert!(ends.iter().any(|p| p.next() == end));
        assert!(ends.iter().all(|p| p.next() != start.step(E, 1)));
        route(&mut b, size, &[link], 0).unwrap();
        b.open_spans().unwrap();
        assert!(b.get(end).is_none());
    }

    #[test]
    fn unfolded_spans_isolate_both_flanks_at_each_belt_tier() {
        for prefix in ["", "fast-", "express-", "turbo-"] {
            for direction in [N, E, S, W] {
                let mut b = Board::default();
                let cross = P(8, 8);
                let a = cross.step(direction, -3);
                let z = cross.step(direction, 3);
                b.underground(a, z, direction, if prefix == "express-" { 7 } else { 1 })
                    .unwrap();
                for p in [a, z] {
                    b.entities[b.occ[&p]].name = format!("{prefix}underground-belt");
                }
                let mut ends = Vec::new();
                for (d, shift) in [((direction + 1) % 4, -1), ((direction + 3) % 4, 1)] {
                    let source = cross.step(direction, shift).step(d, -1);
                    let pin = Pin::new(source, d);
                    b.belt(pin.before(), d).unwrap();
                    b.belt(pin.p, d).unwrap();
                    b.add(
                        STACK,
                        source.step(direction, 1),
                        (direction + 2) % 4,
                        serde_json::json!({}),
                    )
                    .unwrap();
                    ends.push(pin);
                }
                b.open_spans().unwrap();
                for p in ends {
                    assert_eq!(b.get(p.p).unwrap().d, direction);
                }
                for p in (-3..=3).map(|i| cross.step(direction, i)) {
                    let e = b.get(p).unwrap();
                    assert_eq!(e.name, format!("{prefix}transport-belt"));
                    assert_eq!(e.d, direction);
                }
            }
        }
    }

    #[test]
    fn each_mixed_pickup_blocks_a_projected_crossing() {
        let mut b = Board::default();
        b.underground(P(1, 3), P(9, 3), E, 7).unwrap();
        let ends = [Pin::new(P(3, 2), S), Pin::new(P(7, 4), N)];
        for pin in ends {
            b.belt(pin.before(), pin.d).unwrap();
            b.belt(pin.p, pin.d).unwrap();
            b.belt(pin.p.step(W, 1), E).unwrap();
            b.add(STACK, pin.p.step(E, 1), W, serde_json::json!({}))
                .unwrap();
        }
        for &pin in &ends {
            assert_eq!(pickup_turn(&b, pin), None);
        }
        for p in ends {
            assert_eq!(b.get(p.p).unwrap().d, p.d);
        }
        assert!(b.open_spans().is_err());
    }

    #[test]
    fn a_surface_crossing_retains_the_longer_span() {
        let mut b = Board::default();
        b.underground(P(1, 5), P(10, 5), E, 1).unwrap();
        b.underground(P(4, 3), P(4, 7), S, 1).unwrap();
        let pin = Pin::new(P(8, 4), S);
        b.belt(pin.p, pin.d).unwrap();

        b.open_spans().unwrap();
        assert!(b.get(pin.next()).is_none());
        assert_eq!(b.tunnels.len(), 1);
        assert_eq!(b.tunnels[0].d, E);
    }

    #[test]
    fn a_wired_terminal_keeps_its_direction() {
        let mut b = Board::default();
        let source = Pin::new(P(4, 3), S);
        b.underground(P(1, 4), P(8, 4), E, 1).unwrap();
        let first = b.belt(source.before(), S).unwrap();
        let id = b.belt(source.p, S).unwrap();
        b.add(STACK, source.p.step(E, 1), W, serde_json::json!({}))
            .unwrap();
        assert_eq!(pickup_turn(&b, source), Some(E));
        b.wire(first, id, 1);
        assert_eq!(pickup_turn(&b, source), None);
        assert!(b.open_spans().is_err());
    }

    #[test]
    fn a_blocked_flank_leaves_the_opposite_end_intact() {
        let mut b = Board::default();
        b.underground(P(1, 3), P(7, 3), E, 1).unwrap();
        let end = Pin::new(P(4, 2), S);
        b.belt(end.before(), S).unwrap();
        b.belt(end.p, S).unwrap();
        b.add(STACK, end.p.step(E, 1), W, serde_json::json!({}))
            .unwrap();
        b.belt(P(4, 4), N).unwrap();
        assert!(b.open_spans().is_err());
        assert_eq!(b.get(end.p).unwrap().d, S);
        assert_eq!(b.tunnels.len(), 1);
        assert!(b.get(P(4, 3)).is_none());
    }

    #[test]
    fn opening_trims_only_the_unserved_straight_tail() {
        let mut b = Board::default();
        let end = Pin::new(P(4, 3), S);
        b.belt(end.before(), S).unwrap();
        b.belt(end.p, S).unwrap();
        b.underground(P(1, 4), P(8, 4), E, 1).unwrap();
        let mut remote = b.clone();
        remote
            .add(
                "long-handed-inserter",
                end.p.step(E, 2),
                W,
                serde_json::json!({}),
            )
            .unwrap();
        assert!(remote.open_spans().is_err());
        assert!(remote.get(end.p).is_some());
        let mut covered = b.clone();
        covered.underground(P(2, 3), P(6, 3), E, 7).unwrap();
        assert!(covered.open_spans().is_err());
        assert!(covered.get(end.p).is_some());
        b.open_spans().unwrap();
        assert!(b.get(end.before()).is_some());
        assert!(b.get(end.p).is_none());
        assert_eq!(b.get(end.next()).unwrap().d, E);
    }

    #[test]
    fn loading_a_span_from_a_splitter_or_loader_is_rejected() {
        for name in ["fast-splitter", LOAD] {
            let mut b = Board::default();
            b.add(name, P(4, 3), S, serde_json::json!({"type":"output"}))
                .unwrap();
            b.underground(P(1, 4), P(8, 4), E, 1).unwrap();
            assert!(b.open_spans().is_err());
            assert_eq!(b.tunnels.len(), 1);
        }
    }
}
