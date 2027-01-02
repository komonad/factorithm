//! Union of belt layers, protected fluid contacts, and surface occupancy.

use crate::board::*;
use crate::catalog::{data, label};
use crate::plan::Answer;
use crate::router;
use std::collections::{BTreeMap, BTreeSet};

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
pub(crate) mod terminals;
pub(crate) mod lanes;
pub(crate) use flexible::hand_pools;
use flexible::Rules;

#[derive(Clone, Debug, PartialEq)]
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

fn wet_sites(b: &Board, size: P, conflict: &mut Conflict, released: Option<&crate::heat::Crossings>) -> Answer<BTreeMap<P, usize>> {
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
        if p.inside(size) && (!b.occ.contains_key(&p) || released.is_some_and(|r|r.allows(p))) {
            let slot = wet.entry(p).or_insert(k);
            if *slot != k {
                *slot = isolated;
            }
        }
        Ok(())
    };
    for (&p, &id) in &terminals {
        for d in [N, E, S, W] {
            let q = p.step(d, 1);
            if [(p,d),(q,d ^ 2)].into_iter().any(|(point,dir)| {
                b.get(point).is_some_and(|e| e.name == "pipe-to-ground" && e.d != dir)
            }) {
                continue;
            }
            allow(q, id)?;
        }
    }
    for (&p, k) in &b.openings {
        // An unused socket shares a fluid box with another contact. A
        // buried mouth at its tile only connects through its surface face.
        if let Some(mouth)=b.get(p).filter(|e|e.name=="pipe-to-ground"){
            let mut ports=Vec::new();
            for d in [N,E,S,W]{
                let Some(machine)=b.get(p.step(d,1)).filter(|e|!e.recipe.is_empty())else{continue;};
                if machine.sockets()?.iter().any(|s|s.fluid==*k && s.direction==d^2
                    && machine.pos+P(s.dx,s.dy)==p){
                    ports.push(d);
                }
            }
            if !ports.is_empty() && !ports.contains(&mouth.d){continue;}
        }
        allow(p, ids.get(k).copied().unwrap_or(isolated))?;
    }
    Ok(wet)
}

/// Fixed pipe contacts cannot be separated by rerouting a free segment.
pub(crate) fn check_fluids(b: &Board, size: P) -> Answer<()> {
    wet_sites(b, size, &mut Conflict::default(), None).map(drop)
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
    priced(b, size, links, seed, &BTreeMap::new(), false)
}

pub fn priced(
    b: &mut Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
    opening: bool,
) -> Answer<usize> {
    priced_report(
        b,
        size,
        links,
        seed,
        prices,
        opening,
        &mut Conflict::default(),
    )
}

pub(crate) fn priced_report(
    b: &mut Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
    opening: bool,
    failure: &mut Conflict,
) -> Answer<usize> {
    let mode = if opening { Mode::Opening } else { Mode::Fixed };
    *failure = Conflict::Unknown;
    match solve_report(b, size, links, seed, prices, mode, failure)? {
        Run::Routed(rounds, _) => Ok(rounds),
        Run::Preview(..) => Err("正式布线没有返回几何路径".into()),
    }
}

// Fixed terminals allow thermal rerouting without changing contact lanes.
// Opening bounds negotiation time while retaining the same terminal rules.
#[derive(Clone, Copy)]
enum Mode<'a> {
    Fixed,
    Opening,
    Flexible(&'a Rules),
}

enum Run {
    Routed(usize,BTreeSet<P>),
    Preview(Preview),
}

/// Physical evidence from a routing attempt. A failed path describes
/// congestion in one embedding, not an incompatibility of the recipes.
#[derive(Default, Debug, PartialEq, Eq, PartialOrd, Ord)]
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

/// Entry assignment, path finding and capacity negotiation can fail at
/// different stages for the same placement. Prefer evidence from the most
/// complete stage and break ties by recurrence across independent attempts.
#[derive(Default)]
struct Failures(BTreeMap<Conflict,(usize,String)>);
impl Failures {
    fn record(&mut self, evidence:Conflict,reason:String){
        self.0.entry(evidence).or_insert((0,reason)).0+=1;
    }
    fn strongest(self)->(Conflict,String){
        let (evidence,(_,reason))=self.0.into_iter().max_by_key(|(failure,(count,_))|{
            let phase=match failure {
                Conflict::Unknown=>0,
                Conflict::Boundary(_)|Conflict::Contact(_)=>1,
                Conflict::Access{..}=>2,
                Conflict::Path(_)=>3,
                Conflict::Capacity(_)=>4,
            };
            (phase,*count)
        }).expect("each failed survey records its initial attempt");
        (evidence,reason)
    }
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
    let first=estimate(b,size,links,&BTreeMap::new(),seed,opts,conflict);
    if first.is_err() && reopen_departures(b,size,links,job) {
        let mut free=Rules::new(Some(job),true);
        free.source_turns=true;
        let mut other=Conflict::default();
        let result=estimate(b,size,links,&BTreeMap::new(),seed,free,&mut other);
        if result.is_ok() || !matches!(other,Conflict::Unknown|Conflict::Boundary(_)|Conflict::Access{..}){
            *conflict=other;
            return result;
        }
    }
    first
}

/// Test alternate arrivals before treating one blocked service pose as
/// evidence against a floor. A changed junction may introduce a trunk,
/// so this summary is for placement pricing, not per-link capacities.
pub(crate) fn survey(
    b:&Board,size:P,links:&[Link],seed:u32,job:&crate::plan::Job,conflict:&mut Conflict,
)->Answer<Preview>{
    let first=probe(b,size,links,seed,job,conflict);
    if first.as_ref().is_ok_and(|r|r.hot.is_empty()) ||
        (!lanes::flexible_feeds(job) && !job.design.contains_key("assembly") && !job.allocation.get("handoffs").is_some_and(|v|v==true)) {
        return first;
    }
    let draft=crate::floor::Draft{b:b.clone(),size,links:links.to_vec(),offsets:Vec::new()};
    let trial=job.floor.get("variant").and_then(|v|v.as_u64()).unwrap_or_default() as usize;
    let mut alts=lanes::approaches(&draft,trial,job);
    if first.is_err() || job.allocation.get("handoffs").is_some_and(|v|v==true){
        alts.extend(lanes::handoffs(&draft,job));
    }
    let mut adjusted=draft.clone();
    lanes::prepare(&mut adjusted);
    if adjusted.links.len()!=links.len(){
        alts.insert(0,adjusted);
        lanes::distinct(&draft,&mut alts);
    }
    let mut failures=Failures::default();
    let mut best=match first {
        Ok(v)=>Some(v),
        Err(reason)=>{
            failures.record(std::mem::take(conflict),reason);
            None
        }
    };
    let rank=|r:&Preview|(r.hot.len(),r.belts.iter().map(|v|v[0]).sum::<usize>()+r.pipe_tiles);
    for alt in alts{
        let mut evidence=Conflict::default();
        match probe(&alt.b,size,&alt.links,seed,job,&mut evidence){
            Ok(mut v)=>{
                v.occupied.extend(alt.b.occ.keys().filter(|p|!b.occ.contains_key(*p)).copied());
                if best.as_ref().is_none_or(|old|rank(&v)<rank(old)){best=Some(v);}
                if best.as_ref().is_some_and(|v|v.hot.is_empty()){break;}
            }
            Err(reason) if best.is_none()=>failures.record(evidence,reason),
            Err(_)=>{}
        }
    }
    best.ok_or_else(||{
        let (evidence,reason)=failures.strongest();
        *conflict=evidence;
        reason
    })
}

pub(crate) struct Preview {
    pub occupied: BTreeSet<P>,
    pub hot: BTreeSet<P>,
    pub pipe_tiles: usize,
    pub belts: Vec<[usize; 4]>,
    pub inlet_spans:Vec<(P,P)> ,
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
    priced_probe(b, size, links, seed, job, &BTreeMap::new()).map(|p| p.hot.len())
}

pub(crate) fn priced_probe(
    b: &Board,
    size: P,
    links: &[Link],
    seed: u32,
    job: &crate::plan::Job,
    prices: &BTreeMap<P,i32>,
) -> Answer<Preview> {
    let mut opts = Rules::new(Some(job), true);
    opts.rounds = 18;
    estimate(
        b,
        size,
        links,
        prices,
        seed,
        opts,
        &mut Conflict::default(),
    )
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
    // A preview stops before committed row ends can require rollback.
    match solve_once(Surface::Read(b),size,links,seed,prices,Mode::Flexible(&opts),conflict)? {
        Run::Preview(view) => Ok(view),
        Run::Routed(..) => Err("预布线没有返回占用图".into()),
    }
}

fn reopen_departures(b:&Board,size:P,links:&[Link],job:&crate::plan::Job)->bool{
    !job.allocation.contains_key("source_turns")
        && (lanes::flexible_feeds(job) || job.design.contains_key("assembly"))
        && lanes::headings(b,size,links).iter().any(|&mask|mask!=0)
}

pub(crate) fn negotiated(
    b: &mut Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
    job: &crate::plan::Job,
) -> Answer<usize> {
    let mut opts = Rules::new(Some(job), false);
    let mut draft = b.clone();
    let mut conflict=Conflict::default();
    let mut result=solve_report(&mut draft,size,links,seed,prices,Mode::Flexible(&opts),&mut conflict);
    let congested=match &conflict{
        Conflict::Access{..}|Conflict::Path(_)=>true,
        Conflict::Capacity(positions)=>positions.len()<=6,
        _=>false,
    };
    let stock=congested && job.floor.get("recovery_pack").is_some_and(|v|v==true)
        && !job.allocation.contains_key("source_turns")
        && lanes::headings(b,size,links).iter().any(|&mask|mask!=0);
    if result.is_err() && (stock || reopen_departures(b,size,links,job)) {
        draft.clone_from(b);
        opts.source_turns=true;
        result=solve(&mut draft,size,links,seed,prices,Mode::Flexible(&opts));
    }
    if result.is_err() && congested && opts.cohesive && !links.is_empty() {
        let mut mixed = b.clone();
        opts.bury_belts = true;
        if let Ok(run) = solve(&mut mixed, size, links, seed, prices, Mode::Flexible(&opts)) {
            result = Ok(run);
            draft = mixed;
        }
    }
    if result.is_err() && links.is_empty() && !b.terminals.is_empty()
        && b.tails.is_empty() && b.hands.is_empty()
    {
        draft.clone_from(b);
        opts.bury_belts=true;
        result=solve(&mut draft,size,links,seed,prices,Mode::Flexible(&opts));
    }
    match result? {
        Run::Routed(rounds,_) => {
            *b = draft;
            Ok(rounds)
        }
        Run::Preview(..) => Err("正式布线没有返回几何路径".into()),
    }
}

/// Every emitting tile has its own downstream contact. A priority
/// splitter can use its idle outlet whenever the preferred outlet stalls.
fn open_ends(b: &Board, size: P, links: &[Link]) -> Vec<Pin> {
    let outgoing = links
        .iter()
        .map(|link| (link.from.p, link.from.d))
        .collect::<BTreeSet<_>>();
    b.entities
        .iter()
        .filter(|e| e.emits_belt())
        .flat_map(|e| e.tiles().map(move |p| Pin::new(p, e.d)))
        .filter(|p| !outgoing.contains(&(p.p, p.d))
            && p.next().inside(size) && !b.occ.contains_key(&p.next()))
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
                    e.stroke().is_some_and(|stroke|stroke.pickup.tile==pin.p)
                })
            });
        }
    }
    turn
}

fn isolate_ends(b: &mut Board, ends: &[Pin]) -> BTreeSet<P> {
    let mut cuts = BTreeSet::new();
    for &pin in ends {
        if b.get(pin.p).is_none_or(|e| !e.emits_belt() || e.d != pin.d) {
            continue;
        }
        let contact = pin.next();
        let Some(downstream) = b.get(contact) else {
            continue;
        };
        if [crate::contacts::Lane::Left, crate::contacts::Lane::Right]
            .into_iter().all(|lane| b.entrance(downstream, pin.d, lane).is_none())
        {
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
    mode: Mode<'_>,
) -> Answer<Run> {
    solve_report(
        b,
        size,
        links,
        seed,
        prices,
        mode,
        &mut Conflict::default(),
    )
}

fn solve_report(
    b: &mut Board,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
    mode: Mode<'_>,
    conflict: &mut Conflict,
) -> Answer<Run> {
    let ends = open_ends(b, size, links);
    if ends.is_empty() {
        return solve_once(Surface::Write(b), size, links, seed, prices, mode, conflict);
    }
    let mut draft = b.clone();
    let mut reserved = b.reserved.clone();
    loop {
        let run = solve_once(Surface::Write(&mut draft), size, links, seed, prices, mode, conflict)?;
        if let Run::Preview(..) = run {
            return Ok(run);
        }
        // A new track may pass through a released cell. Only outlets
        // belonging to the retained part of the original board survive.
        let Run::Routed(_,released)=&run else{unreachable!()};
        let active=ends.iter().copied().filter(|pin|!released.contains(&pin.p)).collect::<Vec<_>>();
        let cuts = isolate_ends(&mut draft, &active);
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

/// Preview and failed negotiations leave the input board untouched.
enum Surface<'a> {
    Read(&'a Board),
    Write(&'a mut Board),
}

fn solve_once(
    surface: Surface<'_>,
    size: P,
    links: &[Link],
    seed: u32,
    prices: &BTreeMap<P, i32>,
    mode: Mode<'_>,
    conflict: &mut Conflict,
) -> Answer<Run> {
    let rules = match mode {
        Mode::Flexible(rules) => Some(rules),
        Mode::Fixed | Mode::Opening => None,
    };
    let b = match &surface {
        Surface::Read(b) => *b,
        Surface::Write(b) => &**b,
    };
    let P(w, h) = size;
    check_grid(size)?;
    let cells = size.area() as usize;
    let flex=terminals::Terminals::collect(b,size,links,rules.is_some_and(|r|r.movable_inputs),
        rules.is_some_and(|r|r.inventory_contacts),rules.is_none_or(|r|r.group_inputs));
    let pools = if rules.is_some() {
        hand_pools(b).into_iter().filter(|(used,_)|used.iter().all(|p|!flex.free.contains(p))).collect()
    } else {
        Vec::new()
    };
    let mobile = pools
        .iter()
        .flat_map(|(used, _)| used.iter().map(|&p| (p, b.occ[&p])))
        .collect::<BTreeMap<_, _>>();
    let mut blocked = router::Obstacles::default();
    // A fixed belt can yield a temporary surface socket. Price that choice
    // and commit all resulting tunnel intervals in the same transaction.
    let yielding = rules.is_some_and(|r| r.bury_belts).then(|| {
        let mut pins = access::protected(b);
        pins.extend(links.iter().flat_map(|link| [link.from.p, link.to.p]));
        pins.extend(flex.free.iter().copied());
        crate::heat::Crossings::new(b, &pins)
    });
    let mut movable = BTreeSet::new();
    for &p in b.occ.keys().chain(&b.reserved) {
        if !p.inside(size) {
            *conflict = Conflict::Boundary(p);
            return Err(format!("端点超出网格 {p:?}"));
        }
        if yielding.as_ref().is_some_and(|r|r.allows(p)) && !b.reserved.contains(&p) {
            movable.insert(p);
        } else if !mobile.contains_key(&p) && !flex.free.contains(&p) {
            blocked.insert(p.index(w));
        }
    }
    if yielding.is_some() && !links.is_empty() && movable.is_empty() {
        return Err("没有可让出的输送带段".into());
    }
    for (&p,&mask) in &b.tunnel_barriers {
        if !p.inside(size){return Err(format!("地下通行限制超出网格 {p:?}"))}
        for layer in [1,3,7] {
            if mask & (1<<layer)!=0 {
                for axis in 0..2{blocked.insert((layer+axis)*cells+p.index(w));}
            }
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
    let large =
        prices.is_empty() && links.len() >= 256 && !b.entities.iter().any(|e| e.name == TOWER);
    // One negotiation window includes a full conflict-repair pass.
    let rounds = if matches!(mode, Mode::Opening) {
        12
    } else if large {
        84
    } else if links.len() < 75 {
        40
    } else {
        24
    };
    let rounds = rules.map_or(rounds, |r| r.rounds);
    let mut spec=router::Request {
        w:w as usize, h:h as usize, rounds, seed,
        compact:rules.is_none_or(|r|r.compact), blocked,
        cohesive:rules.is_some_and(|r|r.cohesive),
        patience:rules.map_or(if large {18}else{0},|v|v.patience),
        costs:rules.map_or_else(router::Costs::default, |opts|opts.costs),
        ..Default::default()
    };
    for (&p, &penalty) in prices {
        if !p.inside(size) || penalty < 0 {
            return Err("布线代价超出范围".into());
        }
        spec.prices.push((p.index(w),penalty.min(10000)));
    }
    for p in &movable {
        let penalty=prices.get(p).copied().unwrap_or(0).saturating_add(90);
        spec.prices.push((p.index(w),penalty.min(10000)));
    }
    let terminals = if rules.is_some() && !b.terminals.is_empty() {
        &b.terminals
    } else {
        &b.pipes
    };
    spec.nets.reserve(terminals.len() + links.len());
    let mut names = Vec::new();
    let headers = crate::pipeline::headers(b)?;
    for (k, ps) in terminals {
        let points: BTreeSet<_> = ps.iter()
            .filter(|&&p| b.get(p).is_none_or(|e| e.name != "pipe-to-ground")).collect();
        for header in &headers {
            let mut group = header.taps.iter().filter(|p| points.contains(p))
                .map(|p| p.index(w)).collect::<Vec<_>>();
            if group.is_empty() { continue; }
            for port in &header.ports {
                let outside = port.inside.step(port.direction, 1);
                if port.fluid != *k || !outside.inside(size) || spec.blocked.contains(outside.index(w)) {
                    continue;
                }
                let inside = port.inside.index(w);
                group.push(inside);
                spec.through.push((inside, port.direction));
            }
            if group.len() >= 2 {
                spec.headers.push(group);
            }
        }
        if points.len() < 2 {
            return Err(format!("{} 缺少流体连接端点", label(k)));
        }
        spec.nets.push(router::Net::Pipe(points.into_iter().map(|p|p.index(w)).collect()));
        names.push(k.clone());
    }
    let fluid_count = terminals.len();
    let mut approaches = BTreeMap::<P, u8>::new();
    for l in links {
        *approaches.entry(l.to.p).or_default() |= 1 << l.to.d;
    }
    let departures=if rules.is_some_and(|r|r.source_turns){
        lanes::headings(b,size,links)
    }else{vec![0;links.len()]};
    for (i,(link,&depart)) in links.iter().zip(&departures).enumerate() {
        let (a, z) = (link.from, link.to);
        let trunk = b
            .get(z.p)
            .is_some_and(|e| e.name.ends_with("transport-belt") && e.d == z.d);
        let others = approaches[&z.p] & !(1 << z.d);
        let mask = z.arrivals;
        let turns = mask != 0 || trunk && others == 0 && rules.is_some_and(|r| r.turns);
        if a.next() != z.p && !flex.active(i) {
            for p in (depart==0).then_some(a.next()).into_iter().chain((!turns).then_some(z.before())) {
                if !p.inside(size) || spec.blocked.contains(p.index(w)) {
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
        if depart!=0 {
            spec.departures.push((a.p.index(w),depart));
        }
        let arrival=usize::from(z.d + 4 * u8::from(turns) + 8 * u8::from(express) + 16 * mask);
        flex.register(&mut spec,i,link,arrival);
        spec.nets.push(router::Net::Belt(
            a.p.index(w),usize::from(a.d),z.p.index(w),arrival,
        ));
        names.push(link.item.clone());
    }
    spec.hands=pools.iter().map(|(used, slots)|
        (used.len(),slots.iter().map(|p|p.index(w)).collect())).collect();
    spec.wet=wet_sites(b,size,conflict,yielding.as_ref())?.into_iter().map(|(p,k)|(p.index(w),k)).collect();
    if rules.is_none() && (large || !b.reserved.is_empty()) {
        let reserved = b
            .reserved
            .iter()
            .filter(|p| !b.occ.contains_key(p))
            .collect::<Vec<_>>();
        // An empty reservation cannot keep a tunnel underground. Crossing
        // an open belt end there may feed the expanded surface span.
        for &p in reserved {
            let end = [N, E, S, W].into_iter().any(|d| {
                b.feeds_belt(p.step(d, -1), d)
            });
            spec.reservations.push((p.index(w),end));
        }
    }
    // Provisional routes discard appended entities by index. Their original
    // pipe terminals must survive that rollback unchanged.
    spec.sockets = if rules.is_some() {
        socket_launches(b, w)
    } else {
        Vec::new()
    };
    spec.merges = if rules.is_some_and(|r| r.share) {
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
    spec.hull = if let Some(rate) = rules.map(|s|s.hull_price).filter(|&v|v>0) {
        crate::report::hull::marginal(b,size).into_iter()
            .map(|tiles| tiles.saturating_mul(rate).min(128) as u8).collect::<Vec<_>>()
    } else { vec![] };
    if let Some(price)=rules.map(|r|r.outline_price).filter(|&v|v>0){
        if let Some((P(x,y),P(u,v)))=b.production_bounds(){
            spec.outline=Some(([x,y,u,v],price));
        }
    }
    let sockets=spec.sockets.clone();
    let point = |i: usize| P(i as i32 % w, i as i32 / w);
    spec.merges.retain(|m|m.inputs.iter().all(|&n|!flex.active(n-fluid_count)));
    let (n,paths,installed,choices)=match router::solve(spec) {
        router::Solution::Routed {rounds,paths,merges,choices} => (rounds,paths,merges,choices),
        router::Solution::Preview { occupied,hot,estimates:mut loads,launches } => {
        if loads.len() != fluid_count + links.len() {
            return Err("预布线网络数量不一致".into());
        }
        let belts = loads.split_off(fluid_count);
        return Ok(Run::Preview(Preview {
            occupied: occupied.into_iter().map(point).collect(),
            inlet_spans:launches.into_iter().map(|[a,b]|(point(a),point(b))).collect(),
            hot: hot.into_iter().map(point).collect(),
            pipe_tiles: loads.iter().map(|t| t[0]).sum(),
            belts,
        }));
    }
        router::Solution::Missing(n) => {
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
        router::Solution::Conflict { count: n, nets, resources } => {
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
    };
    let Surface::Write(b)=surface else {return Err("预布线返回了完整路径".into());};
    let displaced = yielding.is_some();
    if let Some(relief)=yielding {
        let pads=paths.iter().flatten().flat_map(|e|[point(e.from),point(e.to)])
            .filter(|p|movable.contains(p)).collect::<BTreeSet<_>>();
        relief.apply(b,&pads)?;
        b.check_belt_pairs()?;
    }
    let mut selected;
    let mut released=BTreeSet::new();
    let mut mobile=mobile;
    let links=if choices.is_empty(){links}else{
        selected=links.to_vec();
        released=flex.install(b,&mut selected,&choices,fluid_count,w)?;
        &selected
    };
    if displaced || !choices.is_empty() {
        for (point, id) in &mut mobile {
            *id = *b.occ.get(point).ok_or("调整走线后缺少接料机械臂")?;
        }
    }
    for link in links {
        b.tag(link.from.p,&link.item);
        b.tag(link.to.p,&link.item);
    }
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
    for p in mobile.keys() {
        b.occ.remove(p);
    }
    if names.len()!=paths.len() {return Err("网络数量不一致".into());}
    for (i,(k,path)) in names.into_iter().zip(paths).enumerate() {
        if let Some(j)=i.checked_sub(fluid_count).filter(|&j|departures.get(j).is_some_and(|&m|m!=0)){
            let start=links[j].from.p;
            let first=point(path.first().ok_or("可转向的出料带缺少首段")?.from);
            let d=[N,E,S,W].into_iter().find(|&d|start.step(d,1)==first && departures[j]&(1<<d)!=0)
                .ok_or("出料方向与允许的接触不一致")?;
            lanes::turn(b, start, d)?;
        }
        for edge in path {
            let (kind, a, z) = (edge.kind, point(edge.from), point(edge.to));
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
    if displaced && !links.is_empty() {
        // The routed paths and the displaced belts share underground layers.
        b.check_belt_pairs()?;
    }
    Ok(Run::Routed(n,released))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mandatory_arrival_can_displace_a_crossing_run() -> Answer<()> {
        let mut b = Board::default();
        for x in 1..=7 {
            b.belt(P(x, 5), E)?;
            b.tag(P(x, 5), "copper-plate");
        }
        let link = Link {
            from: Pin::new(P(4, 1), S),
            to: Pin::new(P(4, 6), S),
            item: "iron-plate".into(),
            rate: 1.,
        };
        for pin in [link.from, link.to] {
            b.belt(pin.p, pin.d)?;
            b.tag(pin.p, &link.item);
        }
        let mut job = crate::plan::Job::parse("{}")?;
        job.allocation.insert("turns".into(), serde_json::json!(false));
        job.floor.insert("recovery_pack".into(), serde_json::json!(true));
        let run = |b: &mut Board| negotiated(b, P(9, 9), std::slice::from_ref(&link), 0, &BTreeMap::new(), &job);
        let mut pinned = b.clone();
        pinned.reserved.insert(P(4, 5));
        let saved = pinned.clone();
        assert!(run(&mut pinned).is_err());
        assert!(pinned == saved);
        run(&mut b)?;
        assert!(b.tunnels.iter().any(|t| t.d == E && t.inside().any(|p| p == P(4, 5))));
        assert!(b.feeds_belt(P(4, 5), S));
        b.check_belt_pairs()
    }

    #[test]
    fn underground_mouth_only_touches_the_machine_on_its_exposed_side() -> Answer<()> {
        let check=|d:u8|->Answer<()>{
            let mut b=Board::default();
            let mut e=Entity::new("assembling-machine-3",P(5,7),N,serde_json::json!({}));
            e.recipe="rocket-fuel".into();
            let socket=e.sockets()?.into_iter().find(|v|v.fluid=="light-oil" && v.direction==N).unwrap();
            let p=e.pos+P(socket.dx,socket.dy);
            b.insert(e)?;
            b.openings.insert(p,socket.fluid);
            let end=p.step(d,3);
            b.underground(p,end,d,3)?;
            b.pipes.insert("water".into(),vec![p,end]);
            check_fluids(&b,P(14,12))
        };
        check(E)?;
        check(W)?;
        assert!(check(N).is_err());
        Ok(())
    }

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
        solve(&mut b, P(9, 10), &[], 0, &BTreeMap::new(), Mode::Flexible(&opts)).unwrap();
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
    fn unused_splitter_output_isolates_a_crossing_tunnel_mouth() -> Answer<()> {
        let mut b = Board::default();
        b.add("fast-splitter", P(6, 5), E, serde_json::json!({"output_priority":"right"}))?;
        let link = Link { from: Pin::new(P(6, 5), E), to: Pin::new(P(10, 5), E),
            item: "stone".into(), rate: 1. };
        let ends = open_ends(&b, P(12, 10), &[link]);
        assert_eq!(ends, vec![Pin::new(P(6, 4), E)]);
        let q = P(7, 4);
        let mut cross = b.clone();
        cross.underground(P(7, 7), q, N, 1)?;
        assert_eq!(isolate_ends(&mut cross, &ends), BTreeSet::from([q]));
        b.belt(q, W)?;
        assert!(isolate_ends(&mut b, &ends).is_empty());
        Ok(())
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
