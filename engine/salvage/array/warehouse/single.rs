//! The production face, local manufacturing loop and discharge array
//! draw from one inventory. A reversed product can fall directly into its
//! own assembler when the output is forwarded around their shared corner.
use super::circulation::{bias, reactor};
use super::*;
use crate::inserters::hand_capacity;
use crate::salvage::overflow::stock::{self as planner, Contract};

fn take(b: &mut Board, id: usize, p: P, dir: u8, item: &str, priority: usize) -> Answer<()> {
    let mut cfg = filter(item);
    if priority > 0 {
        cfg["control_behavior"] = json!({"circuit_enabled":true,
            "circuit_condition":{"first_signal":{"name":item},"constant":priority,"comparator":">"}});
    }
    let arm = b.add(STACK, p, dir, cfg)?;
    b.tag(p, item);
    if priority > 0 {
        b.wire(id, arm, 1);
    }
    Ok(())
}

fn close(b: &mut Board, term: &Contract, job: &Job) -> Answer<()> {
    let f = &term.assembly;
    let c = &f.contract;
    let mut e = Entity::new(&f.machine, P(0, 7), N, json!({}));
    e.recipe = f.recipe.clone();
    e.recovery = Some(f.dispatch());
    e.cargo.push(c.product.clone());
    if f.speed > 0 {
        e.attrs["items"] = json!(modules(0, f.speed, 4));
    }
    let maker = b.insert(e)?;
    for (i, hand) in term.pickups.iter().enumerate() {
        let p = P(i as i32 - term.pickups.len() as i32 / 2, 5);
        b.add(hand.kind, p, N, hand.attributes())?;
        for k in &hand.filters {
            b.tag(p, k);
        }
    }
    let product = &c.product;
    b.add(BULK, P(-1, 9), N, json!({}))?;
    b.add("steel-chest", P(-1, 10), N, json!({"bar":1}))?;
    b.add(BULK, P(0, 10), W, json!({}))?;
    for p in [P(-1, 9), P(-1, 10), P(0, 10)] {
        b.tag(p, product);
    }
    let pos = P(2, 11);
    let pose = Machine::outlets(pos, N)
        .find(|m| b.occ.get(&m.drop_tile()) == Some(&maker))
        .ok_or("拆解产物无法直接送回组装机")?;
    let slots = job
        .speed_override(&c.recycling)
        .unwrap_or(job.rules().machines["recycler"].slots);
    let r = pose.install(b, slots)?;
    b.entities[r].recipe = c.recycling.clone();
    b.entities[r].cargo.extend(c.returned_s.keys().cloned());
    Ok(())
}

fn face_work(
    b: &mut Board,
    hub: usize,
    job: &Job,
    contract: &Contract,
    draw: &Rates,
    phase: usize,
) -> Answer<()> {
    let hand = hand_capacity(STACK);
    let slots = job.rules().machines["recycler"].slots;
    let shift = contract.fast.len() as i32 - 3;
    let mut order = contract.fast.clone();
    if phase % 2 == 1 {
        order[contract.fast.len() - 2..].reverse();
    }
    for (j, k) in order.iter().enumerate() {
        let stop = if draw.contains_key(k) { hand } else { 0 };
        take(b, hub, P(j as i32 - 4, 5), N, k, stop)?;
    }
    let point = |x, y| P(x + shift, y);
    for x in [-4, -2] {
        reactor(b, point(x, 8), S, true, slots)?;
    }
    reactor(b, point(-4, 11), E, true, slots)?;
    // The return reactor feeds the second inlet reactor. Fresh pickups can
    // block both machines while a hand waits to put survivors back.
    let threshold = 2 * hand_capacity(BULK);
    let flight = order.len() * hand + hand_capacity(BULK);
    let stock = crate::contacts::storage::working_stock(
        contract.returns.iter().map(|k| (k.as_str(), threshold + flight)),
    );
    let bin = point(-2, 11);
    let mut prev = b.add("steel-chest", bin, N, stock)?;
    let back = point(-2, 10);
    b.add(BULK, back, S, json!({}))?;
    for k in &contract.returns {
        b.tag(bin, k);
        b.tag(back, k);
    }
    for (j, k) in order.iter().enumerate().rev() {
        if draw.contains_key(k) {
            continue;
        }
        let arm = b.occ[&P(j as i32 - 4, 5)];
        b.entities[arm].attrs["control_behavior"] = json!({"circuit_enabled":true,
            "circuit_condition":{"first_signal":{"type":"virtual","name":"signal-everything"},
                "constant":threshold,"comparator":"<"}});
        b.wire(prev, arm, 1);
        prev = arm;
    }
    let mut local = Board::default();
    close(&mut local, contract, job)?;
    b.append(&local, point(0, 0))?;
    for x in 3 + shift..=4 {
        take(
            b,
            hub,
            P(x, 5),
            N,
            &contract.pair,
            (2 - shift) as usize * hand,
        )?;
    }
    reactor(b, point(4, 8), S, false, slots)?;
    reactor(b, point(4, 12), N, false, slots)?;
    Ok(())
}

fn outlets(
    b: &mut Board,
    hub: usize,
    net: &Network<'_>,
    c: &Contract,
    draw: &Rates,
    steady: &Rates,
) -> Answer<Vec<Pin>> {
    // Size the working reserve for an outbound swing and its return.
    let keep = 2. * hand_capacity(STACK) as f64 / crate::inserters::throughput(STACK, "extract");
    for (j, (p, d, m)) in [(P(-5, 0), E, P(-7, 0)), (P(4, -5), S, P(5, -5))]
        .into_iter()
        .enumerate()
    {
        let offsets = net.root.outputs.keys().map(|k| {
            let offset = if c.vents[j].contains_key(k) {
                let active = c.assembly.contract.fresh_s.contains_key(k);
                let limited = !steady.contains_key(k) || active && !c.steady[j].contains_key(k);
                let requested = if limited {
                    draw.get(k).copied().unwrap_or_default().max(
                        c.assembly
                            .contract
                            .fresh_s
                            .get(k)
                            .copied()
                            .unwrap_or_default(),
                    )
                } else {
                    0.
                };
                -(hand_capacity(STACK).max((requested * keep).ceil() as usize) as i32)
            } else {
                -i32::MAX
            };
            (k.clone(), offset)
        });
        let gate = bias(b, m, offsets)?;
        let arm = b.add(
            STACK,
            p,
            d,
            json!({"use_filters":true,"control_behavior":{"circuit_set_filters":true}}),
        )?;
        b.wire(hub, arm, 1);
        b.wire(gate, arm, 2);
        for k in c.vents[j].keys() {
            b.tag(p, k);
        }
    }
    b.underground(P(-6, 0), P(-6, -11), N, 1)?;
    b.belt(P(4, -6), E)?;
    let mut pins = vec![Pin::new(P(-6, -11), N), Pin::new(P(4, -6), E)];
    if let Some(mix) = c.vents.get(2) {
        let single = mix.keys().next().ok_or("库存缺少独立出料")?;
        take(
            b,
            hub,
            P(2, 5),
            N,
            single,
            if draw.contains_key(single) {
                hand_capacity(STACK)
            } else {
                1
            },
        )?;
        b.underground(P(2, 6), P(2, 13), S, 1)?;
        pins.push(Pin::new(P(2, 13), S));
    }
    for (mix, p) in c.vents.iter().zip(&pins) {
        for k in mix.keys() {
            b.tag(p.p, k);
        }
    }
    Ok(pins)
}

mod packing;

struct Station {
    board: Board,
    origin: P,
    size: P,
    dir: u8,
}
impl Station {
    fn forms(b: &Board) -> Vec<Self> {
        let mut v = Vec::new();
        let mut board = b.clone();
        let mut point = P::default();
        for d in [E, S, W, N] {
            let (lo, hi) = board.bounds();
            v.push(Self {
                board: board.clone(),
                origin: point - lo,
                size: hi - lo,
                dir: d,
            });
            point = point.rotate_cw();
            board.rotate_cw();
        }
        v
    }
}

fn place(b: &mut Board, pins: Vec<Pin>, c: &Contract, job: &Job, exits: &Map<P>, phase:usize) -> Answer<(Vec<Link>,Vec<Drain>)> {
    let mut options = Vec::new();
    let mut sinks = Sinks::with_pitch(11);
    for (mix, steady) in c.vents.iter().zip(&c.steady) {
        sinks.provision(mix, steady, job)?;
        let mut module = Board::default();
        sinks.install(&mut module, P::default(), mix, steady)?;
        options.push(Station::forms(&module));
    }
    let n = pins.len();
    let (lo, hi) = b.bounds();
    let mut best = None;
    for code in 0..1usize << (2 * n) {
        let choice: Vec<&Station> = (0..n).map(|i| &options[i][(code >> (i * 2)) & 3]).collect();
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            if order[..n].iter().any(|&i| i >= n) {
                continue;
            }
            for mask in 0..(1usize << (n - 1)) {
                let start = hi.0 + 2;
                let mut pos = [P::default(); 3];
                let mut p = P(start, lo.1);
                let mut end = p;
                for (j, i) in order.into_iter().take(n).enumerate() {
                    if j > 0 && mask & (1 << (j - 1)) != 0 {
                        p = P(start, end.1 + 1);
                    }
                    pos[i] = p;
                    end.0 = end.0.max(p.0 + choice[i].size.0);
                    end.1 = end.1.max(p.1 + choice[i].size.1);
                    p.0 += choice[i].size.0 + 1;
                }
                let mut length = 0;
                let mut seen = BTreeSet::new();
                let mut valid = true;
                for i in 0..n {
                    let port = Pin::new(pos[i] + choice[i].origin, choice[i].dir);
                    let before = port.before();
                    valid &= seen.insert(before) && before.1 >= lo.1 && before.1 < hi.1.max(end.1);
                    length += before.distance(pins[i].next());
                }
                if !valid {
                    continue;
                }
                let height = hi.1.max(end.1) - lo.1;
                let key = ((end.0 - lo.0) * height + length * 2, height, length);
                if best.as_ref().is_none_or(|(s, _, _)| key < *s) {
                    best = Some((key, pos, code));
                }
            }
        }
    }
    let (pos,code) = packing::fit(b,&options,&pins,exits,1+phase as i32 % 6)
        .or_else(||best.map(|(_,pos,code)|(pos,code)))
        .ok_or("没有能接通余料接收端的排法")?;
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var_os("FBG_STAGE_TRACE").is_some() {
        eprintln!("recovery sites {pos:?} {code} {:?}",options.iter().map(|x|x[0].size).collect::<Vec<_>>());
    }
    let mut links = Vec::new();
    let mut drains = Vec::new();
    let release=job.floor.get("recovery_pack").is_some_and(|v|v==true)
        && job.floor.get("recovery_lateral").is_some_and(|v|v==true)
        && job.floor.get("free_drains").is_some_and(|v|v==true);
    for i in 0..n {
        let m = &options[i][(code >> (i * 2)) & 3];
        let shift = pos[i] - m.board.bounds().0;
        let mix = &c.vents[i];
        let item = mix
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0
            .clone();
        let mut arc=Link {
            item,
            rate:mix.values().sum(),
            from:pins[i],
            to:Pin::new(pos[i]+m.origin,m.dir),
        };
        if release{
            arc.to=arc.to.shift(P::default()-shift);
            drains.push(Drain{board:m.board.clone(),transfer:arc});
        }else{
            b.append(&m.board,shift)?;
            links.push(arc);
        }
    }
    Ok((links,drains))
}

pub(super) fn bank(
    job: &Job,
    net: &Network<'_>,
    groups: usize,
    draw: &Rates,
    phase: usize,
) -> Answer<Cell> {
    let rate = job.rules().belt_rate(net.feed);
    let (nominal, stop) = sort::limiting(net, draw, groups)?;
    let mix = |q: f64| {
        net.root
            .outputs
            .iter()
            .filter_map(|(k, &v)| {
                let excess = q * v - draw.get(k).copied().unwrap_or(0.);
                (k != &stop && excess > EPS).then(|| (k.clone(), excess))
            })
            .collect::<Rates>()
    };
    let inlet_capacity = rate * face::RAW.len() as f64;
    // Controlled groups can pause a temporary burst independently. Size
    // steady withdrawal against the feed manifold's uniform rate bound.
    let supplied = if job.floor.get("recovery_capacity").is_some_and(|v| v=="continuous") {
        inlet_capacity.min(rate * f64::from(net.input_belts()) / groups as f64)
    } else {
        inlet_capacity
    };
    let peak = mix(supplied);
    let steady = mix(nominal);
    let paired = net
        .branches
        .iter()
        .filter_map(|(k, t)| {
            (t.outputs.len() == 1 && !net.factory.inputs_s.contains_key(*k)).then_some(*k)
        })
        .collect::<Vec<_>>();
    let contract = planner::face(job, &peak, &steady, draw, &paired, phase)?;
    let mut block = Block::default();
    let b = &mut block.board;
    let hub = b.insert(stock::silo(P::default()))?;
    face::feed(b, hub, net, &stop)?;
    face::weigh(b, hub, net, &stop)?;
    expose(b, draw, net, phase, &mut block.exits)?;
    // Several banks can feed a common belt. A free branch can claim the
    // flow of another bank until that belt backs up. Preserve one local
    // pickup when the same item also drives the return loop.
    for (item, p) in &block.exits {
        if !contract.assembly.contract.fresh_s.contains_key(item) {
            continue;
        }
        let arm = b.occ[&p.step(W, 1)];
        b.entities[arm].attrs["control_behavior"] = json!({"circuit_enabled":true,
           "circuit_condition":{"first_signal":{"name":item},"constant":hand_capacity(BULK),"comparator":">"}});
        b.wire(hub, arm, 1);
    }
    face_work(b, hub, job, &contract, draw, phase)?;
    let pins = outlets(b, hub, net, &contract, draw, &steady)?;
    let clear = pins
        .iter()
        .map(|p| p.next())
        .chain(block.exits.values().map(|p| p.step(E, 1)))
        .collect::<BTreeSet<_>>();
    for site in [P(-8, 9), P(-5, 13), P(-2, 13), P(6, 10), P(7, 6), P(11, 6)] {
        let p = site + P(contract.fast.len() as i32 - 3, 0);
        if square(p, 3).all(|q| !clear.contains(&q) && b.get(q).is_none()) {
            b.beacon(p)?;
        }
    }
    let capacity = face::cover(b, net, rate, &clear)?;
    if capacity + EPS < nominal {
        return Err(format!("原料回收端面能力不足 · {capacity:.2}/s"));
    }
    let (transfers,drains) = place(b, pins, &contract, job, &block.exits,phase)?;
    let (lo, hi) = b.bounds();
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var_os("FBG_STAGE_TRACE").is_some() {
        eprintln!(
            "stock face {} {:?} routes {:?} capacity {capacity:.2} extent {lo:?} {hi:?}",
            contract.assembly.recipe, contract.fast, contract.vents
        );
    }
    Ok(Cell {
        drains,
        block,
        transfers,
        pitch: hi.1 - lo.1 + 1,
    })
}
