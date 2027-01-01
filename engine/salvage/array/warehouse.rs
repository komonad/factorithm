//! The storage face accepts all products before assigning any downstream
//! transport. Feed lanes, production taps and residue lines have separate
//! capacities and share a single inventory signal.
use super::*;
use crate::contacts::warehouse as stock;
use crate::fabric::Link;
use crate::plan::EPS;
use crate::recovery::pairs::Machine;
use serde_json::json;
use std::collections::BTreeSet;

mod circulation;
mod single;
mod face;
mod sort;
pub(super) mod wagon;

/// The mass gate has to accommodate two pickup cycles per chute after
/// shutting off the feed. At its lower clamp, a burst can exhaust the
/// remaining space and interrupt supplies from a single active inventory.
fn gate_budget(net: &Network<'_>, machines: usize) -> (i32, bool) {
    let db = crate::catalog::data();
    let capacity = db.rocket.weight as f64;
    let hand = crate::inserters::hand_capacity(BULK) as f64;
    let per_item = net.root.outputs.iter()
        .map(|(k, &q)| q * db.cargo.get(k).map_or(capacity, |item| item.weight))
        .sum::<f64>();
    let pending = (2. * machines as f64 * hand * per_item).ceil();
    let threshold = (capacity - pending).clamp(0.4 * capacity, 0.85 * capacity).floor();
    (threshold as i32, threshold + pending > capacity)
}

pub(super) fn needs_independent_draws(net: &Network<'_>) -> bool {
    gate_budget(net, 2 * face::RAW.len()).1
}

fn filter(item: &str) -> serde_json::Value {
    json!({"use_filters":true,"filters":[{"index":1,"name":item,"quality":"normal","comparator":"="}]})
}

fn drain(
    b: &mut Board,
    center: usize,
    streams: &sort::Streams,
    p: P,
    id: usize,
    n: i32,
) -> Answer<()> {
    let mask=streams.reserve.iter().enumerate().map(|(i,(k,&limit))|{
        let count=if streams.groups[id].contains_key(k){1-limit as i32}else{-i32::MAX};
        json!({"name":k,"index":i+1,"quality":"normal","comparator":"=","count":count})
    }).chain(std::iter::once(json!({"name":streams.limit,"index":streams.reserve.len()+1,"count":-i32::MAX,"quality":"normal","comparator":"="})))
        .collect::<Vec<_>>();
    let (dir, at) = if n == 1 {
        (E, p.step(W, 2))
    } else {
        (N, p + P(1, 2))
    };
    let mask = b.add(
        "constant-combinator",
        at,
        N,
        json!({"control_behavior":{"sections":{"sections":[{"index":1,"filters":mask}]}}}),
    )?;
    for i in -n / 2..=n / 2 {
        let q = p + P(i, 0);
        let arm = b.add(
            STACK,
            q,
            dir,
            json!({"use_filters":true,"control_behavior":{"circuit_set_filters":true}}),
        )?;
        if n > 1 && i == 0 {
            b.entities[arm].set_mirror(true);
        }
        b.wire(center, arm, 1);
        b.wire(mask, arm, 2);
        if n > 1 {
            b.belt(
                q.step(S, 1),
                if i < 0 {
                    E
                } else if i > 0 {
                    W
                } else {
                    S
                },
            )?;
        }
        for k in streams.groups[id].keys() {
            b.tag(q, k);
            b.tag(q.step(dir ^ 2, 1), k);
        }
    }
    Ok(())
}

fn expose(
    b: &mut Board,
    draw: &Rates,
    net: &Network<'_>,
    phase: usize,
    exits: &mut Map<P>,
) -> Answer<()> {
    let mut row = -4;
    let mut products = draw.iter().collect::<Vec<_>>();
    products.sort_by_key(|(k, _)| {
        net.branches
            .iter()
            .any(|(feed, op)| *feed == k.as_str() && op.outputs.len() == 1)
    });
    if phase % 2 == 1 {
        products.reverse();
    }
    for (k, &q) in products {
        let op = net.branches.iter().find(|(item, op)| {
            k.as_str() == *item
                && op.outputs.len() == 1
                && !net.factory.inputs_s.contains_key(*item)
        });
        if let Some((_, op)) = op {
            let (item, yield_each) = op.outputs.first_key_value().unwrap();
            let bulk=crate::inserters::throughput(BULK,"direct");
            let arm=if q>bulk {STACK}else{BULK};
            let hands=(q/(crate::inserters::throughput(arm,"direct")*0.9)).ceil() as i32;
            if q > op.capacity(0) + EPS
                || hands > 2
                || q * yield_each > super::contacts::single_capacity(item) + EPS
            {
                return Err(format!("{k} 的库存直供能力不足"));
            }
            for y in row..row + hands {
                let p = P(5, y);
                b.add(arm, p, W, filter(k))?;
                b.tag(p, k);
            }
            let center = P(8, row + 1);
            let pose = Machine::outlets(center, E)
                .nth(phase % 2)
                .ok_or("回收机缺少对应朝向")?;
            let drop = pose.process(b, op)?;
            b.add(STACK, drop, W, json!({}))?;
            b.tag(drop, item);
            let pin = drop.step(E, 1);
            b.belt(pin, E)?;
            b.tag(pin, item);
            exits.insert(item.clone(), pin);
            row += 2;
        } else {
            if q > super::contacts::single_capacity(k) + EPS {
                return Err(format!("{k} 的分拣井出料超过单臂运力"));
            }
            b.add(STACK, P(5, row), W, filter(k))?;
            let pin = P(6, row);
            b.belt(pin, E)?;
            b.tag(pin, k);
            b.tag(P(5, row), k);
            exits.insert(k.clone(), pin);
            row += 1;
        }
    }
    if row > 5 {
        return Err("分拣井出料臂超过可用边长".into());
    }
    Ok(())
}

use crate::salvage::rack::Drain;
struct Cell {
    drains: Vec<Drain>,
    block: Block,
    transfers: Vec<Link>,
    pitch: i32,
}

fn bank(job: &Job, net: &Network<'_>, groups: usize, draw: &Rates, phase: usize) -> Answer<Cell> {
    if job.floor.get("recovery_contacts").is_some_and(|v|v=="hybrid"){
        return single::bank(job,net,groups,draw,phase);
    }
    if job
        .floor
        .get("recovery_links")
        .is_some_and(|s| s == "cascade")
    {
        return circulation::bank(job, net, groups, draw, phase);
    }
    let db = job.rules();
    let max = db.belt_rate(net.feed);
    let mut block = Block::default();
    let b = &mut block.board;
    let stock = b.insert(stock::silo(P(0, 0)))?;
    let streams = sort::partition(job, net, draw, groups, max * face::RAW.len() as f64, phase)?;
    face::feed(b, stock, net, &streams.limit)?;
    expose(b, draw, net, phase, &mut block.exits)?;
    b.underground(P(-6, 0), P(-6, -11), N, 1)?;
    let pins = [
        Pin::new(P(-6, -11), N),
        Pin::new(P(-3, 6), S),
        Pin::new(P(0, 6), S),
        Pin::new(P(3, 6), S),
    ];
    drain(b, stock, &streams, P(-5, 0), 0, 1)?;
    for (i, pin) in pins.iter().enumerate().skip(1) {
        drain(b, stock, &streams, pin.before(), i, 3)?;
    }
    let clear = pins
        .iter()
        .map(|p| p.next())
        .chain(block.exits.values().map(|p| p.step(E, 1)))
        .collect::<BTreeSet<_>>();
    let capacity = face::cover(b, net, max, &clear)?;
    if capacity + EPS < net.root.runs_s / groups as f64 {
        return Err(format!("分拣井进料塔覆盖不足 · {capacity:.2}/s"));
    }
    let mut sinks = Sinks::with_pitch(11);
    sinks.guide(&net.factory.solver);
    let mut units = Vec::new();
    for (i, mix) in streams.groups.iter().enumerate() {
        let mut station = Board::default();
        let steady = &streams.steady[i];
        sinks.provision(mix, steady, job)?;
        sinks.install(&mut station, P(0, 0), mix, steady)?;
        let (lo, hi) = station.bounds();
        units.push((i, station, lo, hi));
    }
    // Pack closed return paths into two shelves. Matching nearby shelf
    // entrances keeps the two vertical fanouts independent.
    let mut best = None;
    let mut transfers = Vec::new();
    for a in 0..4 {
        for c in 0..4 {
            for e in 0..4 {
                if a == c || a == e || c == e {
                    continue;
                }
                let order = [a, c, e, 6 - a - c - e];
                let mut at = [P(0, 0); 4];
                let mut height = 0;
                let mut length = 0;
                let mut width = 0;
                for strip in order.chunks_exact(2) {
                    let top = strip.iter().map(|&i| -units[i].2 .1).max().unwrap();
                    let bottom = strip.iter().map(|&i| units[i].3 .1).max().unwrap();
                    let mut x = 14;
                    for &i in strip {
                        let (_, _, lo, hi) = units[i];
                        let origin = P(x - lo.0, face::RAW[0] + height + top);
                        at[i] = origin;
                        length += pins[i].next().distance(origin.step(W, 1));
                        x += hi.0 - lo.0 + 2;
                    }
                    height += top + bottom + 1;
                    width = width.max(x - 2);
                }
                let pitch = height.max(23);
                let cost = (pitch * (width + 14) + length, pitch, width);
                if best.is_none_or(|(k, _)| cost < k) {
                    best = Some((cost, at));
                }
            }
        }
    }
    let ((_, pitch, _), at) = best.ok_or("余料回收机没有可放置的位置")?;
    for (i, unit, _, _) in units {
        b.append(&unit, at[i])?;
        let mix = &streams.groups[i];
        let item = mix
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .ok_or("缺少余料")?
            .0
            .clone();
        transfers.push(Link {
            item,
            rate: mix.values().sum(),
            from: pins[i],
            to: Pin::new(at[i], E),
        });
    }
    Ok(Cell {
        drains: vec![],
        block,
        transfers,
        pitch,
    })
}

/// Recess the turns of a following receiver into straight approach
/// belts. Nesting is shared by every row so equal columns stay aligned.
fn interlock(board:&Board, item:&str, inset:i32)->Option<Board>{
    let lo=board.bounds().0;
    let leads=face::RAW.into_iter().enumerate().map(|(i,y)| {
        let turn=lo.0+inset-i as i32-1;
        (P(face::LEFT,y),(turn-face::LEFT).max(0))
    });
    let body=crate::salvage::junction::leading::trim(board,item,leads)?;
    for (i,y) in face::RAW.into_iter().enumerate(){
        let x=lo.0+inset-i as i32-1;
        if x>=face::LEFT && !body.feeds_belt(P(x,y),E){return None;}
        if (lo.1..y).any(|k|body.occ.contains_key(&P(x,k)) || body.reserved.contains(&P(x,k))){
            return None;
        }
    }
    Some(body)
}

fn rack_columns(count: i32, cell: P, channels: i32, ceiling: i32, balanced: bool) -> i32 {
    (1..=count)
        .min_by_key(|&cols| {
            let rows = (count + cols - 1) / cols;
            let height = rows * cell.1 + (count - rows) * channels;
            let width = cols * cell.0 + (cols - 1) * channels;
            // A long inlet face also stretches the production rows. The
            // shortest maximum span accounts for the inter-column feeders.
            let longest = if balanced { width.max(height) } else { width };
            ((height - ceiling).max(0), longest, width)
        })
        .unwrap_or(1)
}

impl<'a> Plant<'a> {
    pub(super) fn shared(
        job: &Job,
        net: Network<'a>,
        trial: usize,
        detached: bool,
    ) -> Answer<Self> {
        if detached
            || !job.beacons
            || super::super::production::unstacked()
            || !job.inserters.contains(BULK)
            || !job.rules().allowed(stock::SILO, &job.surface)
        {
            return Err("共享分拣井需要插件塔、集装机械臂和堆叠机械臂".into());
        }
        let rows = face::RAW.len() as i32;
        let feeds = net.input_belts();
        let minimum = (feeds + rows - 1) / rows;
        if job.floor.get("recovery_rows").is_some_and(|v| v != rows) || !(1..=32).contains(&minimum) {
            return Err("共享分拣井与进料行数不匹配".into());
        }
        // Feed lanes bound raw throughput. The return loop and disposal
        // contacts see the productivity-adjusted yields of each material.
        let build = |net, banks| {
            Self::build(job, net, Shape {
                banks, rows, body: 11, beacons: 5, pass: 0, trial,
                shape_height: 11, detached,
            })
        };
        let first = build(net.clone(), minimum);
        if first.is_ok() || !job.floor.get("recovery_capacity").is_some_and(|v| v == "continuous") {
            return first;
        }
        let limit = feeds.min(32);
        for banks in minimum + 1..=limit {
            crate::progress::step("按回收产物分配分拣站", banks as usize, limit as usize);
            if let Ok(rack) = build(net.clone(), banks) {
                return Ok(rack);
            }
        }
        first
    }

    pub(super) fn stock_rack(&mut self, job: &Job, draws: &[Rates], phase: usize) -> Answer<()> {
        let first=self.allocate_rack(job,draws,phase);
        if first.is_ok() {return first;}
        // Opening another local conversion outlet removes work from the
        // corresponding disposal loop. The aggregate draw remains invariant.
        let mut balanced=draws.to_vec();
        let mut moves=Vec::new();
        for &(item,op) in &self.net.branches {
            if op.outputs.len()!=1 || self.net.factory.inputs_s.contains_key(item){continue;}
            let assigned=draws.iter().filter(|d|d.contains_key(item)).count();
            if assigned>0 && assigned<draws.len(){
                moves.push((item,op.runs_s));
            }
        }
        moves.sort_by(|a,b|b.1.total_cmp(&a.1));
        for (item,rate) in moves {
            for row in &mut balanced{
                row.insert(item.to_owned(),rate/draws.len() as f64);
            }
            if self.allocate_rack(job,&balanced,phase).is_ok(){return Ok(());}
        }
        first
    }

    fn allocate_rack(&mut self, job: &Job, draws: &[Rates], phase: usize) -> Answer<()> {
        let mut rack=Rack {shared:true,..Rack::default()};
        let mut pitch=self.pitch;
        let mut blocks=Vec::with_capacity(draws.len());
        let mut cells = Vec::new();
        let mut indices=Vec::new();
        let mut size=P::default();
        for (i,draw) in draws.iter().enumerate(){
            if let Some(other)=draws[..i].iter().position(|v|v==draw) {
                indices.push(indices[other]);
                continue;
            }
            let cell=bank(job,&self.net,draws.len(),draw,phase)?;
            let (lo,hi)=cell.block.board.bounds();
            size.0=size.0.max(hi.0-lo.0);
            size.1=size.1.max(hi.1-lo.1);
            pitch=pitch.max(cell.pitch);
            indices.push(cells.len());
            cells.push(cell);
        }
        let count = draws.len() as i32;
        let channels = face::RAW.len() as i32;
        let columns = if job
            .floor
            .get("recovery_lateral")
            .is_some_and(|v| v == false)
        {
            1
        } else {
            // A change in column count moves every downstream port.
            // Permit a draft to recover an end strip during routing.
            let slack=job.floor.get("station_slack").and_then(serde_json::Value::as_i64).unwrap_or_default() as i32;
            let ceiling = job.max_interface.unwrap_or(i32::MAX).saturating_sub(2).saturating_add(slack);
            let balanced = job.floor.get("balance_stations").is_some_and(|v| v == true);
            rack_columns(count, size, channels, ceiling, balanced)
        };
        let rows = (count + columns - 1) / columns;
        let mut inset=0;
        let mut bodies=Vec::new();
        let inset_limit = match job.floor.get("nest_stations") {
            Some(v) if v == true => channels,
            Some(v) => v.as_u64().unwrap_or(0).min(channels as u64) as i32,
            None => 0,
        };
        if columns > 1 && inset_limit > 0 {
            for delta in (1..=inset_limit).rev() {
                if let Some(variants)=cells.iter().map(|c|interlock(&c.block.board,self.net.feed,delta)).collect::<Option<Vec<_>>>(){
                    inset=delta;
                    bodies=variants;
                    break;
                }
            }
        }
        let stride=size.0+channels-inset;
        let width=stride*(columns-1)+size.0;
        rack.width = width;
        let mut offset = 0;
        for row in 0..rows {
            let span = (count - row * columns).min(columns);
            offset += (span - 1) * channels;
            if span < columns{
                let begin=P(stride*span,offset);
                rack.vacancy=Some((begin,P(width,offset+size.1)-begin));
            }
            for column in 0..span {
                let j = (row * columns + column) as usize;
                let cell=&cells[indices[j]];
                let lo=cell.block.board.bounds().0;
                let shift = P(column * stride - lo.0, offset - lo.1);
                let body=if column==0 || inset==0{&cell.block.board}else{&bodies[indices[j]]};
                rack.board.append(body, shift)?;
                for (i, y) in face::RAW.into_iter().enumerate() {
                    let first = shift.0 + face::LEFT;
                    let to = shift.1 + y;
                    if column == 0 {
                        east(&mut rack.board, to, -1, first, self.net.feed)?;
                        rack.slots.push(to);
                    } else {
                        // The deepest stack crosses above the nearer ones.
                        // Nested turns preserve the lanes without splitters.
                        let line = offset - column * channels + i as i32;
                        let x = column * stride + inset - 1 - i as i32;
                        east(&mut rack.board, line, -1, x, self.net.feed)?;
                        for h in line..to {
                            let p = P(x, h);
                            rack.board.belt(p, S)?;
                            rack.board.tag(p, self.net.feed);
                        }
                        east(&mut rack.board, to, x, first, self.net.feed)?;
                        rack.slots.push(line);
                    }
                }
                for (k, &p) in &cell.block.exits {
                    rack
                        .ports
                        .entry(k.clone())
                        .or_default()
                        .push(p + shift);
                }
                for mut drain in cell.drains.iter().cloned(){
                    drain.transfer.from=drain.transfer.from.shift(shift);
                    rack.drains.push(drain);
                }
                for arc in &cell.transfers {
                    rack.transfers.push(Link {
                        item: arc.item.clone(),
                        rate: arc.rate,
                        from: arc.from.shift(shift),
                        to: arc.to.shift(shift),
                    });
                }
                blocks.push(cell.block.clone());
            }
            offset += pitch;
        }
        rack.slots.sort_unstable();
        self.blocks=blocks;
        self.rack=rack;
        self.pitch=pitch;
        self.draw_limits.clear();
        Ok(())
    }
}

#[test]
fn station_span_includes_the_interleaved_feeds() {
    assert_eq!(rack_columns(3, P(10, 12), 2, i32::MAX, true), 2);
    assert_eq!(rack_columns(3, P(20, 12), 2, i32::MAX, true), 1);
    assert_eq!(rack_columns(3, P(10, 12), 2, 18, true), 3);
    assert_eq!(rack_columns(3, P(10, 12), 2, i32::MAX, false), 1);
}
