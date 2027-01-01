//! Assign one consecutive left-edge interval per solid and one separated
//! tile per raw fluid. Candidate splitter plans constrain the legal starts.

use super::{
    manifold::{self, Network},
    Answer, Board, Endpoint, Graph, Link, Pin, Plan, P,
};
use crate::board::E;
use crate::catalog::data;
use crate::plan::EPS;
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;
mod launches;

struct Bank {
    item: String,
    liquid: bool,
    center: f64,
    width: usize,
    costs: Vec<f64>,
    targets: Vec<Endpoint>,
    rates: Vec<f64>,
    networks: Vec<Network>,
}

fn alignment_cost(points:&[P],y:i32,weight:f64)->f64{
    points.iter().enumerate().map(|(i,p)|{
        f64::from((y+i as i32-p.1).abs())*(1.+weight*12./f64::from(p.0.max(2)))
    }).sum()
}

/// For taps sharing one row the y deviation is known for every
/// boundary slot. The closest column has the largest deviation cost,
/// so matching deviations in increasing order minimizes their sum.
fn fanout(points:&[P], y:i32) -> Vec<usize> {
    let mut order=(0..points.len()).collect::<Vec<_>>();
    let mut lo=0;
    while lo<points.len(){
        let row=points[lo].1;
        let mut end=lo+1;
        while end<points.len() && points[end].1==row{end+=1;}
        if end>lo+1 {
            let mut positions=(lo..end).collect::<Vec<_>>();
            positions.sort_by_key(|&i|(y+i as i32).abs_diff(row));
            let mut taps=(lo..end).collect::<Vec<_>>();
            taps.sort_by_key(|&i|points[i].0);
            for (p,t) in positions.into_iter().zip(taps){order[p]=t;}
        }
        lo=end;
    }
    order
}

fn median(pts: &[P]) -> f64 {
    let mut ys = pts.iter().map(|v| v.1).collect::<Vec<_>>();
    ys.sort_unstable();
    f64::from(ys[ys.len() / 2] + ys[(ys.len() - 1) / 2]) / 2.
}

#[derive(Clone)]
struct Order {
    cost: f64,
    path: Vec<(usize, i32)>,
}

#[derive(Default)]
struct Row {
    ids: BTreeMap<(usize, bool), usize>,
    states: Vec<((usize, bool), Order)>,
}

impl Row {
    fn relax(&mut self, key: (usize, bool), prev: &Order, step: Option<(usize, i32, f64)>) {
        let cost = prev.cost + step.map_or(0., |v| v.2);
        if !cost.is_finite() {
            return;
        }
        let id = *self.ids.entry(key).or_insert(self.states.len());
        if id < self.states.len() && self.states[id].1.cost <= cost {
            return;
        }
        let mut path = prev.path.clone();
        if let Some((i, y, _)) = step {
            path.push((i, y));
        }
        let next = (key, Order { cost, path });
        if id == self.states.len() {
            self.states.push(next)
        } else {
            self.states[id] = next
        }
    }
}

/// The state records placed intervals and whether the previous tile is a
/// fluid. Large instances use the median ordering with optimized spacing.
fn arrange(banks: &[Bank], height: usize) -> Answer<Vec<i32>> {
    if banks.is_empty() {
        return Ok(vec![]);
    }
    let sequential = banks.len() > 10;
    let limit = if sequential {
        banks.len()
    } else {
        (1 << banks.len()) - 1
    };
    let mut rows = (0..=height).map(|_| Row::default()).collect::<Vec<_>>();
    rows[0].relax(
        (0, false),
        &Order {
            cost: 0.,
            path: Vec::new(),
        },
        None,
    );
    for y in 0..height {
        for ((mask, wet), prev) in std::mem::take(&mut rows[y]).states {
            rows[y + 1].relax((mask, false), &prev, None);
            if mask == limit {
                continue;
            }
            let ids = if sequential {
                mask..mask + 1
            } else {
                0..banks.len()
            };
            for id in ids {
                let bank = &banks[id];
                if (!sequential && mask & (1 << id) != 0)
                    || (bank.liquid && wet)
                    || y + bank.width > height
                {
                    continue;
                }
                let next = if sequential {
                    mask + 1
                } else {
                    mask | (1 << id)
                };
                rows[y + bank.width].relax(
                    (next, bank.liquid),
                    &prev,
                    Some((id, y as i32, bank.costs[y])),
                );
            }
        }
    }
    let best = rows
        .pop()
        .unwrap()
        .states
        .into_iter()
        .filter(|((mask, _), _)| *mask == limit)
        .map(|(_, order)| order)
        .min_by(|a, b| a.cost.total_cmp(&b.cost))
        .ok_or("入口列放不下全部传送带与流体接口")?;
    let mut starts = vec![0; banks.len()];
    for (i, y) in best.path {
        starts[i] = y;
    }
    Ok(starts)
}

#[derive(Clone, Copy)]
pub(super) struct InletPolicy<'a> {
    pub inlets: &'a BTreeMap<String, usize>,
    pub balanced: &'a BTreeSet<String>,
    pub reserve: Option<f64>,
    pub weight: f64,
    pub optimize: bool,
}

pub(super) struct Supply {
    order: Vec<usize>,
    points: Vec<P>,
    rates: Vec<f64>,
    plans: Vec<Network>,
}

impl Supply {
    /// Rates use the same 240/s scale as the manifold solver.
    pub(super) fn prepare(
        targets: &[(P, f64)],
        count: usize,
        tight: bool,
        policy: InletPolicy<'_>,
    ) -> Answer<Self> {
        let width = targets.len();
        let mut order: Vec<_> = (0..width).collect();
        order.sort_by_key(|&i| {
            let P(x, y) = targets[i].0;
            (y, x)
        });
        let points = |ids: &[usize]| ids.iter().map(|&i| targets[i].0).collect::<Vec<_>>();
        // Fixed replays price the geometric order. Joint search prices the
        // terminals in the order selected by the splitter network.
        let mut positions = points(&order);
        let rates = |ids: &[usize]| ids.iter().map(|&i| targets[i].1).collect::<Vec<_>>();
        let mut plans = vec![];
        if count < width {
            if tight {
                let mut light = order
                    .iter()
                    .enumerate()
                    .filter(|&(_, &id)| targets[id].1 <= 120. + EPS)
                    .map(|(i, _)| i);
                if let (Some(i), None) = (light.next(), light.next()) {
                    let id = order.remove(i);
                    order.insert(if i * 2 < width { 0 } else { width - 1 }, id);
                }
            }
            let demand = rates(&order);
            let (indices, candidates) =
                manifold::ordered(&demand, count, if tight { None } else { policy.reserve })?;
            order = indices.into_iter().map(|i| order[i]).collect();
            plans = candidates;
            if policy.optimize {
                positions = points(&order);
            }
        }
        Ok(Self {
            points: positions,
            rates: rates(&order),
            order,
            plans,
        })
    }

    fn vertical(&self, y: i32, weight: f64) -> f64 {
        alignment_cost(&self.points,y,weight)
    }

    /// The first network that fits the selected interval is the one installed.
    pub(super) fn estimate(
        &self,
        board: &Board,
        height: usize,
        weight: f64,
    ) -> Option<(f64, usize, f64)> {
        let limit = height.checked_sub(self.points.len())?;
        let (y, cost, network) = (0..=limit)
            .filter_map(|start| {
                let y = start as i32;
                let network = self.plans.iter().find(|n| n.fits(board, y));
                (self.plans.is_empty() || network.is_some())
                    .then(|| (y, self.vertical(y, weight), network))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let peak = self.rates.iter().copied().fold(0., f64::max);
        let Some(net) = network else {
            return Some((cost, 0, peak / 240.));
        };
        // A terminal to the right of its target must double back.
        let reverse = self
            .points
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let back = (net.terminal(i) + 1 - p.0).max(0);
                f64::from(2 * back + i32::from(back > 0 && y + i as i32 == p.1) * 2)
            })
            .sum::<f64>();
        Some((
            cost + reverse,
            net.splitter_count(),
            peak.max(net.peak(&self.rates, true)) / 240.,
        ))
    }
}

pub(super) fn crowded(g: &Graph, border: i32) -> bool {
    let mut banks = BTreeMap::<&str, (usize, f64)>::new();
    for &p in &g.external {
        let target = g.sink(p);
        let item = target.name.as_str();
        let (n, q) = banks.entry(item).or_default();
        *n += 1;
        *q += target.rate;
    }
    // Symmetric redistribution can grow from both ends of the bank.
    // A long bank needs deeper turns than the existing strip border.
    banks.into_iter().any(|(k, (n, q))| {
        let loaders = (q / data().belt_rate(k) - 1e-12).ceil() as usize;
        loaders < n && loaders > 2 * (border as usize + 2)
    })
}

pub(super) fn reserve_frontage(
    g: &Graph,
    b: &mut Board,
    size: &mut P,
    offsets: &mut [P],
    policy: InletPolicy<'_>,
) -> Answer<()> {
    let mut grouped = BTreeMap::<&str, Vec<(P, f64)>>::new();
    for &p in &g.external {
        let t = g.sink(p);
        let k = t.name.as_str();
        grouped.entry(k).or_default().push((
            t.pin.p + offsets[p.owner],
            t.rate * 240. / data().belt_rate(k),
        ));
    }
    let mut depth = 0;
    for (k, taps) in grouped {
        let Some(&n) = policy.inlets.get(k) else {
            continue;
        };
        if n >= taps.len() {
            continue;
        }
        let network = Supply::prepare(&taps, n, policy.balanced.contains(k), policy)?;
        if let Some(choice) = network.plans.first() {
            depth = depth.max(
                (0..taps.len())
                    .map(|i| choice.terminal(i))
                    .max()
                    .unwrap_or(0),
            );
        }
    }
    if depth == 0 {
        return Ok(());
    }
    // Keep a free tile for the splitter exit and another for its turn.
    let edge = b
        .occ
        .keys()
        .chain(&b.reserved)
        .map(|p| p.0)
        .min()
        .unwrap_or(size.0);
    let extra = (depth + 3 - edge).max(0);
    if extra > 0 {
        size.0 += extra;
        crate::fabric::check_grid(*size)?;
        let delta = P(extra, 0);
        let previous = std::mem::take(b);
        b.append(&previous, delta)?;
        for p in offsets {
            *p = *p + delta;
        }
    }
    Ok(())
}

// Bends, underground spans and forks preserve lane order. A terminal
// with side loading, a forwarded stream or opposing pickups has no
// single preferred lane. Its split depends on the arriving traffic.
fn preferred_lane(g: &Graph, origin: Endpoint) -> Option<bool> {
    let item = &g.sink(origin).name;
    let mut pending = vec![origin];
    let mut seen = BTreeSet::new();
    let mut side = None;
    while let Some(end) = pending.pop() {
        if !seen.insert(end) {
            return None;
        }
        let block = &g.blocks[end.owner];
        if block.kind == "fork" {
            pending.extend(
                g.edges
                    .iter()
                    .filter_map(|(a, z)| (a.owner == end.owner).then_some(*z)),
            );
            continue;
        }
        if super::topology::junction(block.kind)
            || block.cell.outputs.iter().any(|f| f.name == *item)
        {
            return None;
        }
        let b = &block.cell.board;
        let mut tile = g.sink(end).pin.p;
        let mut path = BTreeSet::new();
        let mut found = false;
        while let Some(belt) = b.get(tile).filter(|e| e.name.ends_with("belt")) {
            if !path.insert(tile) || belt.cargo.iter().any(|k| k != item) {
                return None;
            }
            for d in 0..4 {
                for r in 1..=2 {
                    let Some(arm) = b.get(tile.step(d, r)) else {
                        continue;
                    };
                    if !arm.name.ends_with("inserter")
                        || (arm.d + 2) % 4 != d
                        || (r == 2) != (arm.name == "long-handed-inserter")
                    {
                        continue;
                    }
                    let right = match (d + 4 - belt.d) % 4 {
                        1 => true,
                        3 => false,
                        _ => return None,
                    };
                    if side.replace(right).is_some_and(|prev| prev != right) {
                        return None;
                    }
                    found = true;
                }
            }
            tile = if belt.attrs["type"] == "input" {
                b.tunnels.iter().find(|t| t.a == tile)?.b
            } else {
                tile.step(belt.d, 1)
            };
        }
        if !found {
            return None;
        }
    }
    side
}

pub(super) fn internal(g: &Graph, offsets: &[P]) -> Vec<Link> {
    g.edges
        .iter()
        .map(|&(a, z)| {
            let src = g.source(a);
            let dst = g.sink(z);
            Link {
                from: src.pin.shift(offsets[a.owner]),
                to: dst.pin.shift(offsets[z.owner]),
                item: src.name.clone(),
                rate: src.rate,
            }
        })
        .collect::<Vec<_>>()
}

/// A fluid inlet only has to reach one member of a connected pipe tree.
/// Two sweeps evaluate the distance to the closest mouth at every row.
fn branch_distance(points:&[P],height:usize) -> Vec<i32> {
    let mut cost=vec![i32::MAX/2;height];
    for &P(x,y) in points {
        if let Some(at)=cost.get_mut(y as usize) {*at=(*at).min(x);}
    }
    for i in 1..height {cost[i]=cost[i].min(cost[i-1]+1);}
    for i in (1..height).rev(){cost[i-1]=cost[i-1].min(cost[i]+1);}
    cost
}

pub(super) fn connect(
    g: &Graph,
    plan: &Plan,
    b: &mut Board,
    size: P,
    offsets: &[P],
    policy: InletPolicy<'_>,
    settings:Option<&crate::plan::Job>,
) -> Answer<Vec<Link>> {
    let inlet_run=settings.and_then(|job|job.allocation.get("inlet_run")?.as_u64()).map(|n|n as usize);
    let group=settings.is_none_or(|job|!job.allocation.get("group_inputs").is_some_and(|v|v==false));
    let flexible=settings.is_some_and(|job|job.allocation.get("movable_inputs").is_some_and(|v|v==true));
    let InletPolicy {inlets,balanced,weight,..}=policy;
    let mut links=internal(g,offsets);
    let mut items = BTreeMap::<String, Vec<Endpoint>>::new();
    let mut paired=super::lanes::Pair::find(g,plan,offsets);
    // A local pair can share an external belt only when it fits the inlet
    // budget of both materials. Otherwise join the lanes at the consumer.
    if !inlets.is_empty() && !paired.is_empty() {
        let mut roots = BTreeMap::<&str, BTreeSet<&str>>::new();
        for &p in &g.external {
            let item=g.sink(p).name.as_str();
            let root=paired.get(&p).map_or(item, |pair| pair.item.as_str());
            roots.entry(item).or_default().insert(root);
        }
        let split = roots.into_iter().filter_map(|(k, names)|
            inlets.get(k).filter(|&&limit| names.len()>limit).map(|_| k.to_owned())
        ).collect::<BTreeSet<_>>();
        paired.retain(|_,pair| ![pair.left,pair.right].iter().any(|&p|split.contains(&g.sink(p).name)));
    }
    for &p in &g.external {
        if let Some(pair)=paired.get(&p){
            if p==pair.left{items.entry(pair.item.clone()).or_default().push(p)}
        }else{
            items.entry(g.sink(p).name.clone()).or_default().push(p);
        }
    }
    let pin=|z:Endpoint|{
        paired.get(&z).map_or_else(||g.sink(z).pin.shift(offsets[z.owner]),|pair|pair.pin)
    };
    let load=|p:Endpoint|paired.get(&p).map_or_else(||g.sink(p).rate,|pair|pair.rate);
    let mut banks = Vec::new();
    let mut matching=BTreeMap::new();
    let height = size.1 as usize;
    let blocked=|y:usize| b.reserved.contains(&P(0,y as i32));
    for (item, targets) in items {
        let width = targets.len();
        if width > height {
            return Err(format!("{item} 的入口超过工厂宽度"));
        }
        let cap = data().belt_rate(&item);
        let count = inlets.get(&item).copied().or_else(|| {
            let (a,z)=item.split_once('|')?;
            if !inlets.contains_key(a) || !inlets.contains_key(z){return None}
            let limit=plan.belts.input.rate(data(),a).min(plan.belts.input.rate(data(),z));
            Some(((targets.iter().map(|&p|load(p)).sum::<f64>()/limit-EPS).ceil()as usize).max(1))
        }).unwrap_or(width);
        let taps = targets
            .iter()
            .map(|&p| (pin(p).p,load(p)*240./cap))
            .collect::<Vec<_>>();
        let supply = Supply::prepare(&taps, count, balanced.contains(&item), policy)
            .map_err(|s| format!("{item} {s}"))?;
        if !group && policy.optimize && supply.plans.is_empty() && width>1 {
            // With no shared splitter, distant groups have independent
            // boundary intervals. Keep adjacent taps in their physical order.
            let mut lo=0;
            for hi in 1..=width {
                if hi<width && supply.points[hi].1-supply.points[hi-1].1<=width as i32 {continue}
                let points=&supply.points[lo..hi];
                let len=hi-lo;
                let costs=(0..=height-len).map(|y|{
                    if (y..y+len).any(blocked){return f64::INFINITY}
                    alignment_cost(points,y as i32,weight)
                }).collect();
                banks.push(Bank{item:item.clone(),liquid:false,width:len,center:median(points),costs,
                    targets:supply.order[lo..hi].iter().map(|&i|targets[i]).collect(),
                    rates:supply.rates[lo..hi].to_vec(),networks:Vec::new()});
                lo=hi;
            }
            continue
        }
        let costs = (0..=height - width)
            .map(|y| {
                if (y..y+width).any(blocked) {
                    return f64::INFINITY;
                }
                if !supply.plans.is_empty() && !supply.plans.iter().any(|v| v.fits(b, y as i32)) {
                    return f64::INFINITY;
                }
                let mut cost=supply.vertical(y as i32,weight);
                if group && policy.optimize && supply.plans.is_empty() && width>1
                    && flexible {
                    let order=fanout(&supply.points,y as i32);
                    let taps=order.iter().map(|&i|supply.points[i]).collect::<Vec<_>>();
                    cost=alignment_cost(&taps,y as i32,weight);
                }
                if group && width>1 && supply.plans.is_empty(){
                    // Among equal total lengths, keep the longest crossing
                    // short enough to fan out near the boundary.
                    let longest=supply.points.iter().enumerate()
                        .map(|(i,p)|p.1.abs_diff((y+i)as i32)).max().unwrap_or(0);
                    cost+=weight*f64::from(longest);
                }
                if policy.optimize && !supply.plans.is_empty(){
                    let closest=supply.points.iter().enumerate()
                        .map(|(i,p)|p.1.abs_diff((y+i)as i32)).min().unwrap_or(0);
                    cost+=weight*f64::from(closest);
                }
                cost
            })
            .collect();
        if group && policy.optimize && flexible && supply.plans.is_empty() && width>1 {
            matching.insert(item.clone(),supply.points.clone());
        }
        banks.push(Bank {
            item,
            liquid: false,
            width,
            center: median(&supply.points),
            costs,
            targets: supply.order.into_iter().map(|i| targets[i]).collect(),
            rates: supply.rates,
            networks: supply.plans,
        });
    }
    // Network ordering follows the logical graph even when placement orders
    // cells by their vertical contours for deterministic entity numbering.
    b.terminals.clear();
    for (i, block) in g.blocks.iter().enumerate() {
        for (k, pts) in &block.cell.board.terminals {
            b.terminals
                .entry(k.clone())
                .or_default()
                .extend(pts.iter().map(|&p| p+offsets[i]));
        }
    }
    for (item, pts) in &b.terminals {
        if !plan.inputs_s.contains_key(item) || pts.is_empty() {
            continue;
        }
        let center = median(pts);
        let costs=if flexible {
            let direct=branch_distance(pts,height);
            let contested=g.external.iter().map(|&ep|pin(ep).before()).chain(
                links.iter().flat_map(|l|[l.to.before(),l.from.next()])).collect::<BTreeSet<_>>();
            (0..height).map(|i|{
                if blocked(i){return f64::INFINITY}
                let front=P(1,i as i32);
                let occupied=contested.contains(&front) || b.reserved.contains(&front)
                    || b.get(front).is_some() && !pts.contains(&front);
                let share=if occupied{f64::from(size.0+size.1)}else{0.};
                share+f64::from(direct[i])+0.5*(i as f64-center).abs()/height as f64
            }).collect()
        }else{
            (0..height).map(|i|if blocked(i){f64::INFINITY}else{0.7*(i as f64-center).abs()}).collect()
        };
        banks.push(Bank {
            item: item.clone(),
            liquid: true,
            width: 1,
            center,
            costs,
            targets: Vec::new(),
            rates: Vec::new(),
            networks: Vec::new(),
        });
    }
    banks.sort_by(|a, b| a.center.total_cmp(&b.center));
    let starts=if let Some(phase)=inlet_run {
        launches::stage(&mut banks,b,height,pin,phase)?
    }else{
        let starts = arrange(&banks, height)?;
        launches::resolve(&mut banks,b,height,starts,pin)
    };
    for (bank,&y) in banks.iter_mut().zip(&starts) {
        let Some(points)=matching.get(&bank.item)else{continue};
        if inlet_run.is_some() || points.iter().any(|p|p.0<=1){continue}
        let order=fanout(points,y);
        bank.targets=order.iter().map(|&i|bank.targets[i]).collect();
        bank.rates=order.iter().map(|&i|bank.rates[i]).collect();
    }
    let mut ordered = banks.iter().zip(starts).collect::<Vec<_>>();
    ordered.sort_by_key(|(bank, _)| (!bank.liquid, &bank.item));
    for (bank, y) in ordered {
        let k = &bank.item;
        if bank.liquid {
            let id = b.port(P(0, y), k, false)?;
            if plan
                .processes
                .iter()
                .any(|proc| proc.outputs.contains_key(k))
            {
                b.entities[id].attrs["infinity_settings"]["percentage"] = serde_json::json!(0.5);
            }
            continue;
        }
        let origins = if bank.networks.is_empty() {
            let mut origins = Vec::new();
            for i in 0..bank.width {
                let p = P(0, y + i as i32);
                b.port(p, k, false)?;
                b.feeder_load.insert(p, bank.rates[i]);
                origins.push(Pin::new(p, E));
            }
            origins
        } else {
            let plan = bank
                .networks
                .iter()
                .find(|n| n.fits(b, y))
                .ok_or_else(|| format!("{k} 入口没有可行的分流网络"))?;
            let mut shared = Vec::new();
            if balanced.contains(k) {
                shared.extend(bank.targets.iter().map(|&endpoint| {
                    let block = &g.blocks[endpoint.owner];
                    !super::topology::junction(block.kind)
                        && block.cell.outputs.iter().any(|port| &port.name == k)
                }));
            }
            let sides = if plan.splitter_count() >= 3 {
                bank.targets.iter().map(|&e| preferred_lane(g, e)).collect()
            } else {
                Vec::new()
            };
            plan.place(b, k, y, &bank.rates, &shared, &sides)?
        };
        for (&p, from) in bank.targets.iter().zip(origins) {
            links.push(Link {
                from,
                to: pin(p),
                item: k.clone(),
                rate: load(p),
            });
        }
    }
    reserve_edges(b,size);
    Ok(links)
}

fn reserve_edges(b: &mut Board, size: P) {
    // Occupied ports already block routing. Reserving a loader itself also
    // pins it during the final contraction of straight interface extensions.
    for x in [0, size.0 - 1] {
        for y in 0..size.1 {
            let p = P(x, y);
            if b.get(p).is_none() {
                b.reserved.insert(p);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn edge_guards_allow_a_common_output_cut() {
    let mut board = Board::default();
    for (row, name) in [(1, "iron-plate"), (5, "copper-plate")] {
        board.port(P(0, row), name, false).unwrap();
        for x in 1..9 {
            board.belt(P(x, row), E).unwrap();
        }
        board.port(P(9, row), name, true).unwrap();
    }
    board.reserved.insert(P(3, 1));
    board.reserved.insert(P(5, 5));
    reserve_edges(&mut board, P(10, 7));
    assert!(board.reserved.contains(&P(9, 2)));
    assert!(board.reserved.contains(&P(0, 3)));
    crate::fabric::access::trim_edges(&mut board);
    assert!(board.ports.iter().filter(|p| p.2).all(|p| p.0 .0 == 6));
    assert!(board.ports.iter().filter(|p| !p.2).all(|p| p.0 .0 == 2));
    assert!(board.get(P(5, 5)).is_some());
    assert_eq!(crate::fabric::access::trim_edges(&mut board), 0);
}
