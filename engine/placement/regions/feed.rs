//! Allocate contiguous source banks, then route each independent pressure zone.
use super::collect::belt;
use super::*;

pub(super) fn estimate(plan: &Plan, part: &Tile, count: i32) -> i32 {
    let demands = part
        .pins
        .iter()
        .filter(|(_, k, out)| !*out && !data().is_fluid(k))
        .count() as i32
        * count;
    let feeds = plan
        .inputs_s
        .iter()
        .filter(|(k, _)| !data().is_fluid(k))
        .map(|(k, q)| (q / data().belt_rate(k) - crate::plan::EPS).ceil() as i32)
        .sum::<i32>();
    // Independent vertical tracks are shared above and below each source bank.
    7 + (demands + 1) / 2 + i32::from(feeds == 0)
}

fn balance(b: &mut Board, k: &str, P(x, y): P, center: i32) -> Answer<P> {
    if y.abs_diff(center) > 1 {
        return Err("支路车道调整距离无效".into());
    }
    let a = P(x - 4, center);
    b.add("turbo-splitter", a, E, json!({}))?;
    b.tag(a, k);
    belt(b, k, x - 5, center, E)?;
    b.reserved.insert(P(x - 5, center - 1));
    for (dx, dy, d) in [
        (-3, -1, E),
        (-2, -1, S),
        (-3, 0, S),
        (-3, 1, E),
        (-2, 1, N),
        (-2, 0, E),
    ] {
        belt(b, k, x + dx, center + dy, d)?;
    }
    if center != y {
        belt(b, k, x - 1, center, if center > y { N } else { S })?;
    }
    belt(b, k, x - 1, y, E)?;
    belt(b, k, x, y, E)?;
    Ok(P(x - 5, center))
}

fn centers(part: &Tile) -> Answer<BTreeMap<i32, i32>> {
    let mut rows = part
        .pins
        .iter()
        .filter(|(_, k, out)| !*out && !data().is_fluid(k))
        .map(|(p, _, _)| p.1)
        .collect::<Vec<_>>();
    rows.sort_unstable();
    let mut last = part.size.1 + 1;
    let mut caps = BTreeMap::new();
    for &y in rows.iter().rev() {
        last = (last - 3).min(y + 1);
        caps.insert(y, last);
    }
    let mut first = -2;
    for &y in &rows {
        let center = y.max(first + 3).min(caps[&y]);
        if center < first + 3 || center.abs_diff(y) > 1 {
            return Err("分区输入两侧无法布置车道调整器".into());
        }
        first = center;
        caps.insert(y, center);
    }
    Ok(caps)
}

/// Preserve the lane assignment, feeder load and fluid port of each panel.
/// External supplies never share capacity across a panel boundary.
pub(super) fn independent(
    _: &Job,
    _: &Plan,
    part: &Tile,
    _: P,
    count: i32,
    pitch: i32,
    _: i32,
) -> Answer<(Board, usize)> {
    let mut b = Board::default();
    for i in 0..count {
        for (p, item, out) in &part.pins {
            if *out { continue; }
            if p.0 != 0 { return Err("分区输入端没有沿边排列".into()); }
            let target = *p + P(0, i * pitch);
            b.port(target, item, false)?;
            if let Some(&load) = part.feeder_load.get(p) {
                b.feeder_load.insert(target, load);
            }
        }
    }
    Ok((b, 0))
}

pub(super) fn build(
    job: &Job,
    plan: &Plan,
    part: &Tile,
    size: P,
    count: i32,
    pitch: i32,
    prefix: i32,
) -> Answer<(Board, usize)> {
    let mut graph = Graph::default();
    let mut entry = Block::new("row", 0);
    let mut liquids = BTreeMap::<(i32, String), Vec<P>>::new();
    let per = (pipeline::LIMIT / pitch).max(1);
    let counts = plan
        .inputs_s
        .iter()
        .filter(|(k, _)| !data().is_fluid(k))
        .map(|(k, q)| {
            (
                k.clone(),
                (q / data().belt_rate(k) - crate::plan::EPS).ceil() as usize,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut targets = BTreeMap::<String, usize>::new();
    for (_, k, out) in &part.pins {
        if !out {
            *targets.entry(k.clone()).or_default() += count as usize;
        }
    }
    let centers = centers(part)?;
    let mut sums = BTreeMap::<String, f64>::new();
    for (p, k, out) in &part.pins {
        if !*out && !data().is_fluid(k) {
            *sums.entry(k.clone()).or_default() += part.feeder_load.get(p).copied().unwrap_or(0.);
        }
    }
    for i in 0..count {
        for (p, k, out) in &part.pins {
            if *out {
                continue;
            }
            if p.0 != 0 {
                return Err("分区输入端没有沿边排列".into());
            }
            let target = *p + P(prefix, i * pitch);
            if data().is_fluid(k) {
                liquids
                    .entry((i / per, k.clone()))
                    .or_default()
                    .push(target);
            } else {
                let n = targets[k];
                let input = if n == counts[k] {
                    belt(&mut entry.cell.board, k, target.0, target.1, E)?;
                    target
                } else {
                    let center = centers[&p.1];
                    let fluid = part
                        .pins
                        .iter()
                        .any(|(q, f, output)| !output && data().is_fluid(f) && q.1 == center);
                    let anchor = if fluid {
                        for off in 0..3 {
                            belt(&mut entry.cell.board, k, target.0 - off, target.1, E)?;
                        }
                        target.step(W, 3)
                    } else {
                        target
                    };
                    balance(&mut entry.cell.board, k, anchor, center + i * pitch)?
                };
                graph.external.push(Endpoint {
                    owner: 0,
                    port: entry.cell.inputs.len(),
                });
                let rate = if n == count as usize || sums[k] <= crate::plan::EPS {
                    plan.inputs_s[k] / n as f64
                } else {
                    plan.inputs_s[k] * part.feeder_load.get(p).ok_or("分区缺少入口流量")?
                        / sums[k]
                        / f64::from(count)
                };
                entry.inlet(k, rate, Pin::new(input, E), true);
            }
        }
    }
    route(job,plan,size,prefix,entry,graph,counts,liquids,Vec::new())
}

type Zones=BTreeMap<(i32,String),Vec<P>>;

pub(super) fn route(job:&Job,plan:&Plan,size:P,prefix:i32,entry:Block,mut graph:Graph,
    counts:BTreeMap<String,usize>,liquids:Zones,mut paths:Vec<crate::fabric::Link>)->Answer<(Board,usize)>{
    let mut b = entry.cell.board.clone();
    graph.blocks.push(entry);
    let dims = P(prefix + 1, size.1);
    let policy = banks::InletPolicy {
        inlets: &counts,
        balanced: &BTreeSet::new(),
        reserve: None,
        weight: 0.,
        optimize: true,
    };
    // Keep a free launch step at each intake while placing splitter trees.
    let old=b.reserved.clone();
    for &end in &graph.external{
        let at=graph.sink(end).pin.before();
        if at.0>0 {b.reserved.insert(at);}
    }
    for points in liquids.values(){b.reserved.extend(points);}
    let links = banks::connect(&graph, plan, &mut b, dims, &[P(0, 0)], policy,None)?;
    b.reserved.retain(|p|p.0==0 || p.0==prefix || old.contains(p));
    paths.extend(links);
    let mut original = BTreeMap::new();
    for ((i, k), mut points) in liquids {
        let key = format!("{k}:{i}");
        let y0 = points[points.len() / 2].1;
        let y = (0..size.1)
            .filter(|&y| {
                b.get(P(0, y)).is_none()
                    && b.get(P(1, y)).is_none()
                    && !b.reserved.contains(&P(1, y))
                    && [-1, 1]
                        .iter()
                        .all(|dy| b.get(P(0, y + dy)).is_none_or(|e| e.name != FLUID))
            })
            .min_by_key(|&y| y.abs_diff(y0))
            .ok_or("分区入口没有可用流体端口")?;
        for &p in &points {
            b.add("pipe", p, N, json!({}))?;
            b.tag(p, &k);
        }
        let p = P(0, y);
        b.port(p, &k, false)?;
        points.push(p);
        b.pipes.remove(&k);
        b.pipes.insert(key.clone(), points);
        original.insert(key, k);
    }
    b.terminals.clone_from(&b.pipes);
    let rounds = fabric::route(&mut b, dims, &paths, job.seed)?;
    b.reserved.clear();
    b.terminals.clear();
    for (name, points) in std::mem::take(&mut b.pipes) {
        b.pipes
            .entry(original[&name].clone())
            .or_default()
            .extend(points);
    }
    for e in &mut b.entities {
        for k in &mut e.cargo {
            if let Some(new) = original.get(k) {
                k.clone_from(new);
            }
        }
    }
    Ok((b, rounds))
}

/// Keep the lane order of each branch. Independent, full-capacity feeds
/// can still share a contiguous range of inlet positions without splitters.
pub(super) fn parallel(job:&Job,plan:&Plan,part:&Tile,size:P,count:i32,pitch:i32,prefix:i32)->Answer<(Board,usize)>{
    let mut graph=Graph::default();
    let mut entry=Block::new("row",0);
    let mut liquids=Zones::new();
    let span=(pipeline::LIMIT/pitch).max(1);
    let mut totals=BTreeMap::<&str,f64>::new();
    let mut multiplicity=BTreeMap::<&str,usize>::new();
    for (pos,k,out) in &part.pins{
        if *out || pos.0!=0{return Err("分区需要同侧输入".into())}
        if !data().is_fluid(k) {
            *totals.entry(k).or_default()+=part.feeder_load.get(pos).copied().unwrap_or(1.);
            *multiplicity.entry(k).or_default()+=1;
        }
    }
    let mut counts=BTreeMap::new();
    let mut paths=Vec::new();
    for i in 0..count{
        for (pos,k,_) in &part.pins{
            let dest=*pos+P(prefix,pitch*i);
            if data().is_fluid(k){
                liquids.entry((i/span,k.clone())).or_default().push(dest);
                continue
            }
            let total=k.split('|').map(|m|plan.inputs_s.get(m).copied().ok_or_else(||format!("未知分区输入 {m}")))
                .collect::<Answer<Vec<_>>>()?;
            let demand=total.iter().copied().fold(0.,f64::max)*total.len()as f64;
            let capacity=k.split('|').map(|m|plan.belts.input.rate(data(),m)).fold(f64::INFINITY,f64::min);
            let needed=(demand/capacity-crate::plan::EPS).ceil() as usize;
            let weight=part.feeder_load.get(pos).copied().unwrap_or(1.);
            let flow=demand*weight/totals[k.as_str()]/f64::from(count);
            belt(&mut entry.cell.board,k,dest.0,dest.1,E)?;
            let sink=Pin::new(dest,E);
            let group = !job.allocation.get("group_inputs").is_some_and(|v| v == false);
            if needed==count as usize*multiplicity[k.as_str()] && (!group || count == 1) {
                let origin=P(0,dest.1);
                let b=&mut entry.cell.board;
                b.port(origin,k,false)?;
                b.reserved.insert(origin);
                b.feeder_load.insert(origin,flow*240./data().belt_rate(k));
                paths.push(crate::fabric::Link{from:Pin::new(origin,E),to:sink,item:k.clone(),rate:flow});
            }else{
                counts.insert(k.clone(),needed);
                graph.external.push(Endpoint{owner:0,port:entry.cell.inputs.len()});
                entry.inlet(k,flow,sink,true);
            }
        }
    }
    route(job,plan,size,prefix,entry,graph,counts,liquids,paths)
}
