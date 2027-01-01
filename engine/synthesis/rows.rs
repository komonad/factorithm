//! Enumerate machine counts, adjacent suppliers, lane assignments and pickup
//! windows before the block receives a location or a set of shared beacons.
use super::{hands, *};
use crate::{catalog::Rates, geometry::fluid_sockets, weave};
use std::cmp::Reverse;
pub(super) mod trunk;

#[derive(Clone)]
pub(super) struct Track<'a> {
    pub(super) items: Vec<&'a str>,
    pub(super) full: bool,
    tier: &'static str,
}

pub(super) fn tracks<'a>(
    plan: &Plan,
    rates: &'a Rates,
    limit: f64,
    partition: Option<[usize; 2]>,
) -> Vec<Vec<Track<'a>>> {
    if rates.is_empty() {
        return vec![vec![]];
    }
    if rates.len() > 4 {
        return Vec::new();
    }
    let mut assignments = Vec::new();
    let share = partition.map_or(1., |[a, b]| a.max(b) as f64 / (a + b) as f64);
    for mask in 1..1usize << rates.len() {
        let mut tracks = Vec::new();
        for i in 0..2 {
            let names = rates
                .keys()
                .enumerate()
                .filter_map(|(j, k)| ((mask >> j) & 1 == 1 - i).then_some(k.as_str()))
                .collect::<Vec<_>>();
            if names.is_empty() {
                continue;
            }
            if names.len() > 2 {
                tracks.clear();
                break;
            }
            let factor = if i == 0 {
                1.
            } else {
                crate::inserters::tiers().auxiliary_fraction()
            };
            let ceiling = |k: &str| {
                let cap = data().belt_rate(k);
                // A side load transfers both lanes of an external feed
                // onto one lane of the local track.
                if names.len() == 2 && plan.inputs_s.contains_key(k) && !plan.belts.input.stacked {
                    let tier = plan.belts.allowed.primary();
                    let local = data().belts[tier.key].speed * 480.;
                    return cap.min(factor * limit.min(local * 0.5));
                }
                factor * limit.min(cap * 0.5)
            };
            let peak = if i == 0 { share } else { 1. };
            let full = names.len() == 1 && peak * rates[names[0]] > ceiling(names[0]) + EPS;
            if names
                .iter()
                .any(|k| peak * rates[*k] > ceiling(k) * if full { 2. } else { 1. } + EPS)
            {
                tracks.clear();
                break;
            }
            tracks.push(Track {
                items: names,
                full,
                tier: if i == 0 { TURBO } else { EXPRESS },
            });
        }
        if !tracks.is_empty() {
            assignments.push(tracks)
        }
    }
    assignments.sort_by_cached_key(|u| {
        let n = u.iter().filter(|t| t.full).count();
        let local = u
            .iter()
            .filter(|t| t.full && !plan.inputs_s.contains_key(t.items[0]))
            .count();
        let load = u
            .iter()
            .map(|t| t.items.iter().map(|k| rates[*k]).sum::<f64>())
            .fold(0., f64::max);
        (
            u.len(),
            local,
            n,
            (1e5 * load).round() as i64,
            u[0].items.first().copied().unwrap_or_default().to_owned(),
            Reverse(u[0].items.len()),
            u[0].items.last().copied().unwrap_or_default().to_owned(),
        )
    });
    assignments
}

fn mix(c: &mut Block, track: &Track<'_>, rates: &Rates, p: P, d: u8, fraction: f64) -> Option<()> {
    for (i, &k) in track.items.iter().enumerate() {
        let face = if track.items.len() == 1 { d } else { [S, N][i] };
        c.inlet(k, rates[k] * fraction, Pin::new(p, face), track.full);
    }
    c.cell.board.add(track.tier, p, d, json!({})).ok()?;
    Some(())
}

struct Geometry {
    front: weave::Front,
    size: i32,
    count: i32,
    top: i32,
    left: i32,
    phase: i32,
    split: Option<usize>,
}
impl Geometry {
    fn edge(&self) -> i32 {
        self.front.width(self.size) - 1
    }
}

/// Two counter-running surface tracks leave one pad per machine for
/// a long inserter. Offset each mixing point beyond the other track's
/// last discharge so its side contacts cannot pick up the wrong stream.
fn parallel_inputs(
    c: &mut Block,
    g: &Geometry,
    tracks: &[Track<'_>],
    rates: &Rates,
    hands: &mut [hands::Pickup],
    policy: &Policy,
) -> Option<Vec<Vec<i32>>> {
    let far = tracks.get(1)?;
    if g.size < 2 || g.split.is_some() || hands[0].hands.len() >= g.size as usize {
        return None;
    }
    let qty = far.items.iter().map(|&k| rates[k]).sum::<f64>() / g.count as f64;
    let stack = far.items.iter().map(|&k| data().stack(k)).min()?;
    let allowance = policy.hand_use * if far.items.len() > 1 { 0.70 } else { 1. };
    if !crate::inserters::long_feed(qty * policy.margin / allowance, stack) {
        return None;
    }
    let mut exposed = Vec::new();
    for (i, track) in tracks.iter().enumerate() {
        let dir = [E, W][i];
        let y = g.top - 2 - i as i32;
        let (first, last) = if dir == E {
            (g.left, g.edge())
        } else {
            (g.edge(), g.left)
        };
        let first = P(first, y).step(dir, if track.items.len() == 2 { -2 } else { 0 });
        mix(c, track, rates, first, dir, 1.)?;
        let b = &mut c.cell.board;
        let mut tile = first;
        loop {
            for &k in &track.items {
                b.tag(tile, k);
            }
            if tile.0 == last {
                break;
            }
            tile = tile.step(dir, 1);
            b.add(track.tier, tile, dir, json!({})).ok()?;
        }
        b.reserved.insert(tile.step(dir, 1));
        exposed.push((g.left..=g.edge()).collect());
    }
    let kind = crate::inserters::LONG;
    hands[1] = hands::Pickup {
        hands: vec![hands::Hand { kind, filter: None }],
        peak: qty / (crate::inserters::speed(kind, "feed") * allowance),
    };
    Some(exposed)
}

fn inputs(
    c: &mut Block,
    g: &Geometry,
    tracks: &[Track<'_>],
    rates: &Rates,
    hands: &[hands::Pickup],
    counter: bool,
) -> Option<Vec<Vec<i32>>> {
    let y = g.top - 2;
    let edge = g.edge();
    if tracks.is_empty() {
        return Some(vec![]);
    }
    let first = &tracks[0];
    if tracks.len() == 1 && g.split.is_none() {
        let crossing = (g.left..=edge).any(|x| c.cell.board.get(P(x, y)).is_some());
        let x = g.left - i32::from(first.items.len() > 1 || crossing);
        mix(c, first, rates, P(x, y), E, 1.)?;
        let b = &mut c.cell.board;
        let run = if crossing {
            let windows = g.front.windows(g.size, [hands[0].hands.len(), 0]);
            weave::feed(b, y, x + 1, edge, &windows).ok()?
        } else {
            for col in x + 1..=edge {
                b.belt(P(col, y), E).ok()?;
            }
            (g.left..=edge).collect()
        };
        for &col in &run {
            for k in &first.items {
                b.tag(P(col, y), k);
            }
        }
        let end = P(run.last()? + 1, y);
        if b.get(end).is_none() {
            b.reserved.insert(end);
        }
        return Some(vec![run]);
    }
    let x = g.left - g.phase;
    let windows = g.front.windows(
        g.size,
        [
            hands[0].hands.len(),
            hands.get(1).map_or(0, |p| p.hands.len()),
        ],
    );
    let dirs = [E, if counter { W } else { E }];
    let second_mix = P(x - weave::LEAD - 1, y);
    let exposed = if let Some(n) = g.split {
        let ratio = n as f64 / g.count as f64;
        mix(c, first, rates, P(x - 1, y), E, ratio)?;
        mix(c, first, rates, P(edge + 1, y), W, 1. - ratio)?;
        if let Some(second) = tracks.get(1) {
            mix(c, second, rates, second_mix, E, 1.)?;
        }
        weave::opposed_feed(&mut c.cell.board, x, y, &windows, n)?
    } else {
        let second = &tracks[1];
        let initial = [0, if counter { weave::DORMANT } else { weave::LEAD }];
        let path =
            weave::schedule_access(x, edge, &windows, initial, counter.then_some(1), |col| {
                let b = &c.cell.board;
                (b.get(P(col, y)).is_none(), b.get(P(col, y + 1)).is_none())
            })?;
        if counter {
            for (t, col, dir) in [(first, x, E), (second, edge, W)] {
                if t.items.len() == 1 {
                    let k = t.items[0];
                    c.inlet(k, rates[k], Pin::new(P(col, y), dir), t.full);
                } else {
                    mix(c, t, rates, P(col, y).step(dir, -1), dir, 1.)?;
                }
            }
        } else {
            mix(c, second, rates, second_mix, E, 1.)?;
            mix(c, first, rates, P(x - 1, y), E, 1.)?;
        }
        weave::materialize(&mut c.cell.board, x, y, &path, initial, dirs).ok()?
    };
    let b = &mut c.cell.board;
    for (i, run) in exposed.iter().enumerate().take(tracks.len()) {
        if i != 0 || g.split.is_none() {
            let end = if dirs[i] == E {
                run.last()
            } else {
                run.first()
            }?;
            let after = P(*end, y).step(dirs[i], 1);
            if !b.occ.contains_key(&after) {
                b.reserved.insert(after);
            }
        }
        for &x in run {
            for k in &tracks[i].items {
                b.tag(P(x, y), k);
            }
        }
    }
    Some(exposed.into())
}

pub(crate) fn fluid_machine(
    b: &mut Board,
    plan: &Plan,
    step: usize,
    p: P,
    d: u8,
    manage: bool,
) -> Option<()> {
    oriented_machine(b, plan, step, p, d, false, manage)
}

pub(crate) fn oriented_machine(
    b: &mut Board,
    plan: &Plan,
    step: usize,
    p: P,
    d: u8,
    mirror: bool,
    manage: bool,
) -> Option<()> {
    let op = &plan.processes[step];
    let id = b.machine(op, p, d).ok()?;
    if mirror {
        b.entities[id].attrs["mirror"] = json!(true);
    }
    bind_sockets(b,plan,step,id,manage,None)
}

/// Opposite inlet and outlet faces can form an isolated connection. Derive
/// their relative placement from the oriented fluid-box coordinates.
pub(crate) fn paired_machines(
    b:&mut Board,plan:&Plan, first:(usize,P,u8,bool), second:(usize,u8,bool), fluid:&str
)->Answer<P>{
    let (a,p,da,ma)=first;
    let (z,dz,mz)=second;
    let first=&plan.processes[a];
    let second=&plan.processes[z];
    let ia=b.machine(first,p,da)?;
    if ma {b.entities[ia].attrs["mirror"]=json!(true);}
    let out=b.entities[ia].sockets()?.into_iter()
        .find(|s| s.primary && !s.inlet && s.fluid==fluid).ok_or("缺少直连出口")?;
    let input=crate::geometry::oriented_sockets(&second.machine,&second.recipe,dz,mz)?
        .into_iter().find(|s| s.primary && s.inlet && s.fluid==fluid && s.direction==out.direction^2)
        .ok_or("缺少相向的直连入口")?;
    let face=p+P(out.dx,out.dy);
    let inside=face.step(out.direction,-1);
    let q=inside-P(input.dx,input.dy);
    let iz=b.machine(second,q,dz)?;
    if mz {b.entities[iz].attrs["mirror"]=json!(true);}
    if b.occ.get(&face)!=Some(&iz)||b.occ.get(&inside)!=Some(&ia) {return Err("供液设备未相邻".into());}
    bind_sockets(b,plan,a,ia,false,Some(face)).ok_or("直连来源的管口被占用")?;
    bind_sockets(b,plan,z,iz,false,Some(inside)).ok_or("直连去向的管口被占用")?;
    Ok(q)
}

fn bind_sockets(b:&mut Board,plan:&Plan,step:usize,id:usize,manage:bool,paired:Option<P>)->Option<()>{
    let op=&plan.processes[step];
    let p=b.entities[id].pos;
    let mut sockets = b.entities[id].sockets().ok()?;
    sockets.retain(|s|Some(p+P(s.dx,s.dy))!=paired);
    // Several physical mouths can belong to one fluid box. A hand or a
    // belt may occupy its nominal connection while another mouth is free.
    let usable = |s: &crate::geometry::Socket| {
        let q = p + P(s.dx, s.dy);
        b.get(q).is_none() || b.pipes.get(&s.fluid).is_some_and(|ps| ps.contains(&q))
            && b.get(q).is_some_and(|e| crate::pipeline::faces(e, s.direction ^ 2))
    };
    for i in 0..sockets.len() {
        if !sockets[i].primary || usable(&sockets[i]) {
            continue;
        }
        let j = sockets.iter().position(|s| !s.primary && s.fluid == sockets[i].fluid
            && s.inlet == sockets[i].inlet && usable(s))?;
        sockets[i].primary = false;
        sockets[j].primary = true;
    }
    for socket in sockets {
        let k = socket.fluid;
        let q = p + P(socket.dx, socket.dy);
        if b.openings.insert(q, k.clone()).is_some_and(|old| old != k) {
            return None;
        }
        if !socket.primary {
            continue;
        }
        let dir = socket.direction;
        b.pipe(q, &k).ok()?;
        // A cracking plant yields to direct consumers of a shared oil
        // fraction. A pipe reports its own fill on a 0..100 scale.
        if manage
            && socket.inlet
            && plan.processes.iter().any(|r| {
                r.outputs.contains_key(&k)
                    && r.outputs
                        .keys()
                        .any(|t| t != &k && op.outputs.contains_key(t))
            })
            && plan
                .processes
                .iter()
                .filter(|v| v.inputs.contains_key(&k))
                .nth(1)
                .is_some()
        {
            if b.entities[id].attrs.get("control_behavior").is_some() {
                return None;
            }
            b.entities[id].attrs["control_behavior"] = json!({
                "circuit_enabled":true,
                "circuit_condition":{
                    "first_signal":{"type":"fluid","name":k},
                    "comparator":">","constant":80
                }
            });
            b.wire(b.occ[&q],id,1);
            // Anchor the reader at the machine. Only the connection beyond
            // the wired pipe may become an underground mouth.
            let lead=q.step(dir,1);
            b.terminals.get_mut(&k)?.retain(|&p|p!=q);
            b.pipe(lead,&k).ok()?;
            b.faces.push((lead,dir,k));
        } else {
            b.faces.push((q,dir,k));
        }
    }
    Some(())
}

/// Install the ingredient side independently of the discharge. A receiver
/// can occupy the entire opposite edge when all liquid ports face outward.
pub(super) struct Intake {
    pub count: usize,
    pub pitch: i32,
    pub per_receiver: usize,
    pub gap: i32,
    pub opposed: bool,
}

pub(super) fn intake_face(
    block: &mut Block, plan: &Plan, policy: &Policy, step: usize, runs: f64, row: Intake
) -> Option<Vec<P>> {
    let Intake { count, pitch, per_receiver, gap, opposed } = row;
    let op = &plan.processes[step];
    let size = data().machines[&op.machine].size;
    let sockets = fluid_sockets(&op.machine, &op.recipe, N).ok()?;
    let d = sockets.first().map_or(N, |p| (4 + N - p.direction) % 4);
    let rates = op.inputs.iter().filter(|(k, _)| !data().is_fluid(k))
        .map(|(k, v)| (k.clone(), v * runs)).collect::<Rates>();
    let mut front = if sockets.iter().all(|p| (p.direction + d) % 4 == N) {
        weave::Front::uniform(d, pitch, count)
    } else {
        weave::Front::lateral(op, pitch, count)?
    };
    front.separate_groups(per_receiver, gap);
    let mut g = Geometry {front, size, count:count as i32, top:0, left:0, phase:0, split:None};
    let b=&mut block.cell.board;
    let face=b.faces.len();
    let centers=g.front.install(b, op, 0, false).ok()?;
    for j in face..b.faces.len() {
        let (p,dir,k)=b.faces[j].clone();
        if dir==N {
            b.pipe(p.step(dir,1),&k).ok()?;
        } else if matches!(dir,E | W) {
            if (0..=g.edge()).contains(&p.0) {
                // Lead shared mouths out through the feed belt. The discharge
                // edge remains free for direct machine-to-consumer hands.
                for y in -2..p.1 {
                    b.pipe(P(p.0,y),&k).ok()?;
                }
                b.faces[j]=(P(p.0,-2),N,k);
            }
        } else {
            return None;
        }
    }
    let split = (count / per_receiver / 2) * per_receiver;
    let needs_split = opposed && split > 0 && rates.iter()
        .any(|(k,&q)| q > data().belt_rate(k)/2. + EPS);
    let partition = needs_split.then_some([split, count - split]);
    let choices=tracks(plan,&rates, f64::INFINITY,partition);
    for choice in choices {
        g.split = partition.map(|[left,_]|left);
        let mut proposed=block.clone();
        let picks=choice.iter().map(|t| {
            let loads=t.items.iter().map(|&k|(k,rates[k]/count as f64)).collect::<Vec<_>>();
            hands::pickup(&loads,size as usize,policy)
        }).collect::<Option<Vec<_>>>()?;
        let Some(exposed)=inputs(&mut proposed,&g,&choice,&rates,&picks,policy.counter)else{continue};
        let mut legal=true;
        for p in &centers{
            let a=p.0-size/2;
            for (i,t) in choice.iter().enumerate(){
                let xs=exposed[i].iter().copied().filter(|x| (a..a+size).contains(x));
                let b=&mut proposed.cell.board;
                let pads=weave::pads(b,xs,p.0,-1);
                if hands::place(b,&pads,S,&picks[i],&t.items).is_none(){legal=false;break;}
            }
        }
        if legal{
            *block=proposed;
            return Some(centers)
        }
    }
    None
}

struct Order<'a> {
    plan: &'a Plan,
    policy: &'a Policy,
    step: usize,
    item: &'a str,
    rate: f64,
    runs: f64,
}

fn pads(points: impl Iterator<Item = i32>, center: i32, y: i32) -> Vec<P> {
    let mut xs = points.map(|x| P(x, y)).collect::<Vec<_>>();
    xs.sort_by_key(|p| ((p.0 - center).abs(), p.0));
    xs
}

impl Order<'_> {
    /// Solid inputs cross the output belt by long inserter. Every machine
    /// presents its liquid inlet to a single continuous rear manifold.
    fn manifold(&self) -> Option<Block> {
        let op = &self.plan.processes[self.step];
        let db = data();
        if op.beacons
            || op.outputs.len() != 1
            || db.is_fluid(self.item)
            || self.plan.belts.input.stacked
            || !crate::inserters::allowed(crate::inserters::LONG)
        {
            return None;
        }
        let inputs = op
            .inputs
            .iter()
            .filter(|(k, _)| !db.is_fluid(k))
            .map(|(k, q)| (k.as_str(), *q * self.runs))
            .collect::<Vec<_>>();
        if !(1..=2).contains(&inputs.len()) || inputs.len() + 1 != op.inputs.len() {
            return None;
        }
        let side = db.machines[&op.machine].size;
        if side < 3 || side % 2 == 0 {
            return None;
        }
        let count = ((self.runs * self.policy.margin / op.capacity(0) - EPS).ceil() as i32).max(1);
        if !(2..=256).contains(&count) {
            return None;
        }
        let span = side * count;
        let qty = inputs.iter().map(|t| t.1).sum::<f64>();
        let limit = inputs.iter().map(|t| db.stack(t.0)).min()?;
        let allowance = self.policy.hand_use * if inputs.len() == 2 { 0.7 } else { 1. };
        if !crate::inserters::long_feed(qty * self.policy.margin / count as f64 / allowance, limit)
            || inputs
                .iter()
                .any(|(k, q)| *q > db.belt_rate(k) * if inputs.len() == 1 { 1. } else { 0.5 } + EPS)
        {
            return None;
        }
        let mut c = Block::new("row", self.step);
        let mut centers = Vec::new();
        let mut drops = Vec::new();
        for i in 0..count {
            let x = i * side;
            let p = P(x + side / 2, side / 2);
            let mirror = i + 1 == count;
            oriented_machine(&mut c.cell.board, self.plan, self.step, p, S, mirror, false)?;
            centers.push(p);
            let pickup = P(x, -1);
            c.cell
                .board
                .add(crate::inserters::LONG, pickup, N, json!({}))
                .ok()?;
            for &(k, _) in &inputs {
                c.cell.board.tag(pickup, k);
            }
            let pads = weave::pads(&c.cell.board, x + 1..x + side, x + side / 2, -1);
            let n = hands::transfer(
                &mut c.cell.board,
                &pads,
                N,
                self.item,
                self.rate / count as f64,
                self.policy,
                Some(self.plan),
            )?;
            drops.extend(pads[..n].iter().map(|p| p.0));
        }
        let b = &mut c.cell.board;
        let (liquid, sites) = b.terminals.first_key_value()?;
        if b.terminals.len() != 1
            || sites.len() != count as usize
            || sites.iter().any(|p| p.1 != side)
        {
            return None;
        }
        let lo = sites.iter().map(|p| p.0).min()?;
        let hi = sites.iter().map(|p| p.0).max()?;
        let fluid = liquid.clone();
        for x in lo..=hi {
            b.pipe(P(x, side), &fluid).ok()?;
        }
        let end = weave::collect(b, -2, self.item, drops).ok()?;
        c.outlet(self.item, self.rate, Pin::new(end, E));
        let first = if inputs.len() == 1 { 0 } else { -1 };
        for (i, &(k, q)) in inputs.iter().enumerate() {
            let d = if inputs.len() == 1 { E } else { [N, S][i] };
            c.inlet(
                k,
                q,
                Pin::new(P(first, -3), d),
                inputs.len() == 1 && q > db.belt_rate(k) * 0.5 + EPS,
            );
        }
        for x in first..span - side + 1 {
            c.cell.board.belt(P(x, -3), E).ok()?;
            for &(k, _) in &inputs {
                c.cell.board.tag(P(x, -3), k);
            }
        }
        c.cell.board.reserved.insert(P(span - side + 1, -3));
        c.cell.services.push(Service {
            step: self.step,
            required: self.runs,
            centers,
        });
        c.details = json!({"item":self.item,"recipe":op.recipe,"rate":self.rate,"manifold":fluid,"count":count});
        c.finish().ok()
    }
    fn pitch(&self, size: i32, tracks: &[Track<'_>]) -> i32 {
        let op = &self.plan.processes[self.step];
        let inlet = op.inputs.keys().any(|k| data().is_fluid(k));
        let outlet = op.outputs.keys().any(|k| data().is_fluid(k));
        if !tracks.is_empty() && (inlet || (outlet && !data().is_fluid(self.item))) {
            size + 3
        } else {
            size
        }
    }

    fn fronts(&self, tracks: &[Track<'_>], count: i32, pitch: i32) -> Option<Vec<weave::Front>> {
        let op = &self.plan.processes[self.step];
        let output_fluid = data().is_fluid(self.item);
        let sockets = fluid_sockets(&op.machine, &op.recipe, N).ok()?;
        let port = sockets.iter().find(|s| s.inlet).or_else(|| sockets.first());
        let target = if tracks.is_empty() {
            N
        } else if port.is_some_and(|s| s.inlet) || !output_fluid {
            W
        } else if port.is_some_and(|s| s.direction == N) {
            S
        } else {
            port?.direction
        };
        let d = port.map_or(N, |s| (target + 4 - s.direction) % 4);

        let default = weave::Front::uniform(d, pitch, count as usize);
        if tracks.is_empty() || sockets.is_empty() {
            return Some(vec![default]);
        }
        default.variants(op, self.policy.variant).ok()
    }
    fn build(
        &self,
        g: &Geometry,
        feed: &Rates,
        tracks: &[Track<'_>],
        direct: &[&str],
        counter: bool,
    ) -> Option<Block> {
        let op = &self.plan.processes[self.step];
        let output_fluid = data().is_fluid(self.item);
        let mut c = Block::new("row", self.step);
        let machines = g.front.install(&mut c.cell.board, op, g.top, false).ok()?;
        let centers = machines.iter().map(|p| p.0).collect::<Vec<_>>();
        c.cell.services.push(Service {
            step: self.step,
            required: self.runs,
            centers: machines,
        });
        for (i, &k) in direct.iter().enumerate() {
            let step = provider(self.plan, k)?;
            let q = self.runs * op.inputs[k];
            let work = needs(self.plan, step, k, q);
            if work * self.policy.margin
                > self.plan.processes[step].capacity(self.policy.towers) + EPS
            {
                return None;
            }
            let (x, arm, d) = if i == 0 {
                (-4, -1, E)
            } else {
                (g.size + 3, g.size, W)
            };
            let center = P(x, 2);
            fluid_machine(&mut c.cell.board, self.plan, step, center, d, false)?;
            c.cell.services.push(Service {
                step,
                required: work,
                centers: vec![center],
            });
            let ys = pads(g.top..(g.top + g.size).min(5), 2, arm)
                .into_iter()
                .map(|p| P(p.1, p.0))
                .collect::<Vec<_>>();
            hands::transfer(&mut c.cell.board, &ys, d, k, q, self.policy, None)?;
        }
        let mut picks = tracks
            .iter()
            .map(|track| {
                let loads = track
                    .items
                    .iter()
                    .map(|&k| (k, feed[k] / g.count as f64))
                    .collect::<Vec<_>>();
                hands::pickup(&loads, g.size as usize, self.policy)
            })
            .collect::<Option<Vec<_>>>()?;
        let parallel = counter
            && self.policy.objective == "cost"
            && !crate::inserters::allowed(STACK)
            && direct.is_empty()
            && !op.inputs.keys().any(|k| data().is_fluid(k));
        let exposed = if parallel {
            parallel_inputs(&mut c, g, tracks, feed, &mut picks, self.policy)?
        } else {
            inputs(&mut c, g, tracks, feed, &picks, counter)?
        };
        let oy = g.top + g.size + 1;
        let dual = !output_fluid && self.policy.duplex
            && self.rate > data().belt_rate(self.item) * 0.5 + EPS;
        let mut drops = Vec::new();
        for &center in &centers {
            let start = center - g.size / 2;
            let xs = start..start + g.size;
            for (t, group) in picks.iter().enumerate() {
                let contacts = weave::pads(
                    &c.cell.board,
                    exposed[t].iter().copied().filter(|x| xs.contains(x)),
                    center,
                    g.top - 1,
                );
                hands::place(&mut c.cell.board, &contacts, S, group, &tracks[t].items)?;
                if !parallel && self.policy.flexible && contacts.len() > group.hands.len() {
                    c.cell
                        .board
                        .hands
                        .push((contacts[..group.hands.len()].to_vec(), contacts));
                }
            }
            if !output_fluid && !dual {
                let positions = weave::pads(&c.cell.board, xs, center, oy - 1);
                let n = hands::transfer(
                    &mut c.cell.board,
                    &positions,
                    S,
                    self.item,
                    self.rate / g.count as f64,
                    self.policy,
                    Some(self.plan),
                )?;
                drops.extend(positions[..n].iter().map(|p| p.0));
            }
        }
        if dual {
            duplex::collector::Collector {
                item:self.item, rate:self.rate, policy:self.policy, plan:self.plan,
                width:g.size, y:oy,
            }.build(&mut c)?;
        } else if !output_fluid {
            let end = weave::collect(&mut c.cell.board, oy, self.item, drops).ok()?;
            c.outlet(self.item, self.rate, Pin::new(end, E));
        }
        c.details = json!({"recipe":op.recipe,"item":self.item,"rate":self.rate,"centers":centers,
          "count":g.count,"chain":direct,"phase":g.phase,"counter":counter,
          "tracks":tracks.iter().map(|a|&a.items).collect::<Vec<_>>(),
          "pickup_utilization":picks.iter().map(|p|p.peak).fold(0.,f64::max)});
        c.finish().ok()
    }

    fn select(&self) -> Option<Block> {
        if !self.policy.duplex && self.policy.shared && self.policy.variant % 3 != 2 {
            if let Some(row) = self.manifold() {
                return Some(row);
            }
        }
        self.with_feeds(None)
    }

    fn with_feeds(&self, partition: Option<[usize; 2]>) -> Option<Block> {
        self.sized(partition, None)
    }

    fn sized(&self, partition: Option<[usize; 2]>, exact: Option<i32>) -> Option<Block> {
        let op = &self.plan.processes[self.step];
        let ctrl = self.policy;
        let size = data().machines[&op.machine].size;
        let nmin =
            ((self.runs * ctrl.margin / op.capacity(ctrl.towers) - EPS).ceil() as i32).max(1);
        let base = op
            .inputs
            .iter()
            .filter(|(k, _)| !data().is_fluid(k))
            .map(|(k, q)| (k.clone(), self.runs * q))
            .collect::<Rates>();
        let mut choices = vec![Vec::<&str>::new()];
        if exact.is_none()
            && partition.is_none()
            && ctrl.direct
            && nmin == 1
            && size <= 5
            && base.len() == op.inputs.len()
            && !data().is_fluid(self.item)
        {
            // Direct candidates tie on many costs. Preserve the prototype's
            // ingredient order when assigning the two machine faces.
            for (k, _) in &data().recipes[&op.recipe].inputs {
                let Some((k, _)) = base.get_key_value(k) else {
                    continue;
                };
                let Some(i) = provider(self.plan, k) else {
                    continue;
                };
                let u = &self.plan.processes[i];
                if data().machines[&u.machine].size == 5
                    && u.outputs.len() == 1
                    && u.inputs.keys().all(|k| data().is_fluid(k))
                {
                    for mut group in choices.clone().into_iter().filter(|v| v.len() < 2) {
                        group.push(k);
                        choices.push(group);
                    }
                }
            }
        }
        choices.sort_by_key(|v| Reverse(v.len()));
        let mut best = None;
        for chain in choices {
            let feed = base
                .iter()
                .filter(|(k, _)| !chain.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), *v))
                .collect::<Rates>();
            for tracks in tracks(self.plan, &feed, ctrl.lane, partition) {
                let pitch = self.pitch(size, &tracks);
                let high = if chain.is_empty() {
                    (nmin * 3 + 3).max(5)
                } else {
                    1
                };
                let left = if chain.is_empty() || feed.len() == 1 {
                    0
                } else {
                    -6
                };
                let top = i32::from(!chain.is_empty() && size == 3);
                let counts = if let Some(n) = exact {
                    n..=n
                } else if let Some([a, b]) = partition {
                    let n = i32::try_from(a + b).ok()?;
                    nmin.max(n)..=n
                } else {
                    nmin..=high
                };
                'machine: for count in counts {
                    for phase in 0..if tracks.len() > 1 { 4 } else { 1 } {
                        let counter = partition.is_none() && ctrl.counter && tracks.len() > 1;
                        let fronts = self.fronts(&tracks, count, pitch)?;
                        let Some(b) = fronts.into_iter().find_map(|front| {
                            let g = Geometry {
                                size,
                                count,
                                top,
                                left,
                                phase,
                                split: partition.map(|[a, _]| a),
                                front,
                            };
                            self.build(&g, &feed, &tracks, &chain, counter).or_else(|| {
                                counter
                                    .then(|| self.build(&g, &feed, &tracks, &chain, false))
                                    .flatten()
                            })
                        }) else {
                            continue;
                        };
                        let m = &b.cell;
                        let arms = m
                            .board
                            .entities
                            .iter()
                            .filter(|e| e.name.ends_with("inserter"))
                            .count() as f64;
                        let inputs = m.inputs.len() as f64;
                        let area = m.size.area() as f64;
                        let score = match ctrl.objective.as_str() {
                            "area" => area + inputs * 40.,
                            "cost" => {
                                m.count as f64 * 8.
                                    + arms
                                    + inputs * 7.
                                    + m.board.tunnels.iter().filter(|p| p.layer != 3).count() as f64
                                        * 4.
                            }
                            "inputs" => area + inputs * 55.,
                            "ups" => crate::report::update_work(&m.board) as f64 + inputs,
                            "arms" => arms + inputs * 2.2,
                            _ => area + arms * 14. + inputs * 70.,
                        };
                        let risk = (b.details["pickup_utilization"].as_f64().unwrap_or_default()
                            * ctrl.margin
                            - 1.)
                            .max(0.);
                        let key = ((score * 1000.).round() as i64, (risk * 1e6).round() as i64);
                        if best.as_ref().is_none_or(|(k, _)| key < *k) {
                            best = Some((key, b))
                        }
                        break 'machine;
                    }
                }
            }
        }
        best.map(|(_, v)| v)
    }
}

pub(super) fn taps(board: &Board) -> usize {
    board
        .faces
        .iter()
        .map(|f| f.0)
        .collect::<BTreeSet<_>>()
        .len()
}

/// Opposed ports of the same flow direction can form a continuous chain of
/// wet joints. Check the installed feed and pickup geometry on the full row.
pub(super) fn paired_face(
    plan: &Plan,
    policy: &Policy,
    block: &Block,
    item: &str,
    rate: f64,
) -> Answer<Option<usize>> {
    let cell = &block.cell;
    let op = &plan.processes[cell.step];
    let ports = fluid_sockets(&op.machine, &op.recipe, N)?;
    if !ports.iter().any(|a| {
        ports
            .iter()
            .any(|b| a.direction == (b.direction ^ 2) && a.inlet == b.inlet)
    }) {
        return Ok(None);
    }
    let paired = paired_policy(policy);
    let Some(row) = select(plan, &paired, cell.step, item, rate) else {
        return Ok(None);
    };
    Ok((row.cell.count == cell.count
        && row.cell.size.0 < cell.size.0
        && taps(&row.cell.board) < taps(&cell.board))
    .then_some(paired.variant))
}

/// Count transitions between fluids along each service face. Two consecutive
/// mouths on different networks need a break in the surface manifold.
fn face_load(board: &Board) -> ([usize; 4], usize) {
    let mut counts = [0; 4];
    let mut taps = Vec::new();
    for (p, d, fluid) in &board.faces {
        counts[*d as usize] += 1;
        let position = if matches!(*d, N | S) { p.0 } else { p.1 };
        taps.push((*d, position, fluid));
    }
    taps.sort_unstable();
    let breaks = taps
        .windows(2)
        .filter(|w| w[0].0 == w[1].0 && w[0].2 != w[1].2)
        .count();
    (counts, breaks)
}

/// Route internal fluid nets in the same clearance envelope used to estimate
/// beacon coverage. A single terminal still needs an external connection.
fn probe(job: &crate::plan::Job, row: &Block, plan: &Plan) -> Option<(u64, usize, usize)> {
    let (mut board, size, offset) = contact::staging(row)?;
    board.terminals.retain(|_, ps| ps.len() >= 2);
    board.pipes.retain(|_, ps| ps.len() >= 2);
    crate::fabric::negotiated(&mut board, size, &[], 0, &Default::default(), job).ok()?;
    let mut lengths = json!({});
    crate::report::physical::transport(&board, &mut lengths);
    let visible = board.entities.len();
    crate::towers::assign(
        &mut board,
        size,
        &[],
        plan,
        std::slice::from_ref(&row.cell),
        &[offset],
        0,
    )
    .ok()?;
    Some((
        lengths["routing_tiles"].as_u64()?,
        board.entities.len() - visible,
        board.tunnels.len(),
    ))
}

/// The first physically buildable row for a cyclic ordering can be the same
/// for several seeds. Only different working faces need a coverage solve.
pub(super) fn compact_fronts(
    job: &crate::plan::Job,
    plan: &Plan,
    mut policy: Policy,
    step: usize,
    item: &str,
    rate: f64,
    span_limit: i32,
) -> Option<Vec<usize>> {
    let op = &plan.processes[step];
    let size = data().machines[&op.machine].size;
    policy.variant = 0;
    let order = Order {
        plan,
        policy: &policy,
        step,
        item,
        rate,
        runs: needs(plan, step, item, rate),
    };
    let feed = op
        .inputs
        .iter()
        .filter(|(k, _)| !data().is_fluid(k))
        .map(|(k, q)| (k.clone(), q * order.runs))
        .collect::<Rates>();
    let tracks = tracks(plan, &feed, policy.lane, None).into_iter().next()?;
    let count = order.select()?.details["count"].as_i64()? as i32;
    let fronts = order.fronts(&tracks, count, order.pitch(size, &tracks))?;
    let mut seen = BTreeSet::new();
    let mut candidates = std::collections::BTreeMap::new();
    for (i, front) in fronts.iter().enumerate() {
        if front.width(size) >= span_limit {
            continue;
        }
        policy.variant = i;
        let Some(row) = select(plan, &policy, step, item, rate) else {
            continue;
        };
        let board = &row.cell.board;
        let key = board
            .entities
            .iter()
            .map(|e| (e.pos, e.d, e.name.clone(), e.attrs["mirror"] == true))
            .collect::<Vec<_>>();
        if !seen.insert(key) {
            continue;
        }
        let centers = &row.cell.services[0].centers;
        let span = centers.last()?.0 - centers.first()?.0 + size;
        if span >= span_limit {
            continue;
        }
        // Two reciprocal mouths can use the same pipe tile. Retain the
        // shortest row and wider rows that reduce the external tap count.
        let taps = taps(board);
        if candidates.keys().any(|&(width, count, _)| {
            width <= span && count <= taps && (width, count) != (span, taps)
        }) {
            continue;
        }
        let routes = probe(job, &row, plan);
        // An isolated row can require external routing space. Keep such a
        // candidate behind routed ones when its beacon pads still fit.
        if routes.is_none() && contact::coverage(&row, plan).is_none() {
            continue;
        }
        candidates.retain(|&(width, count, _), _| {
            width < span || count < taps || (width, count) == (span, taps)
        });
        let (shape, breaks) = face_load(board);
        let score = (span, routes.is_none(), breaks, routes, i);
        let best = candidates.entry((span, taps, shape)).or_insert(score);
        *best = (*best).min(score);
    }
    let mut ordered = candidates.into_values().collect::<Vec<_>>();
    ordered.sort_unstable();
    Some(ordered.into_iter().map(|(_, _, _, _, seed)| seed).collect())
}

fn paired_policy(policy: &Policy) -> Policy {
    Policy {
        variant: weave::Front::MOST_JOINED,
        ..policy.clone()
    }
}

pub(super) fn through(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    rate: f64,
    parts: [usize; 2],
) -> Option<Block> {
    let paired = paired_policy(policy);
    let runs = needs(plan, step, item, rate);
    if parts.contains(&0) || runs <= 0. || !runs.is_finite() {
        return None;
    }
    let order = Order {
        plan,
        policy: &paired,
        step,
        item,
        rate,
        runs,
    };
    order.select().or_else(|| order.with_feeds(Some(parts)))
}

/// Rebuild the entire work face. Neighbouring producers keep their port
/// indices and rates, including the distinction between full and mixed lanes.
pub(super) fn resize(plan: &Plan, policy: &Policy, old: &Block, count: usize) -> Option<Block> {
    let c = &old.cell;
    let same_row = match (old.kind,c.services.as_slice()) {
        ("row",[_]) => true,
        ("duplex",[_,_]) => policy.duplex,
        _ => false,
    };
    if !same_row
        || old.quarter_turns != 0
        || c.count.abs_diff(count) != 1
        || count == 0
        || c.count != c.services.iter().map(|s|s.centers.len()).sum::<usize>()
        || c.services.iter().any(|s| s.step != c.step)
        || old.details["tracks"].is_null()
    {
        return None;
    }
    let item = old.details["item"].as_str()?;
    let rate = old.details["rate"].as_f64()?;
    let op = &plan.processes[c.step];
    if op.capacity(if op.beacons {
        data().beacon.profile.len()
    } else {
        0
    }) * count as f64
        + EPS
        < c.required
    {
        return None;
    }
    let order = Order {
        plan,
        policy,
        step: c.step,
        item,
        rate,
        runs: c.required,
    };
    let next = order.sized(None, Some(i32::try_from(count).ok()?))?;
    align_ports(old, next)
}

/// Edges address ports by index, even when a face change reorders lanes.
pub(super) fn align_ports(old: &Block, mut next: Block) -> Option<Block> {
    let c = &old.cell;
    if next.cell.inputs.len() != c.inputs.len() || next.cell.outputs.len() != c.outputs.len() {
        return None;
    }
    let same = |u: &Flow, v: &Flow| u.name == v.name && (u.rate - v.rate).abs() < EPS;
    if !next
        .cell
        .outputs
        .iter()
        .zip(&c.outputs)
        .all(|(u, v)| same(u, v))
    {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut aligned = Vec::new();
    for (i, f) in c.inputs.iter().enumerate() {
        let (j, replacement) = next.cell.inputs.iter().enumerate().find(|(j, r)| {
            !seen.contains(j) && same(f, r) && old.full.contains(&i) == next.full.contains(j)
        })?;
        seen.insert(j);
        aligned.push(replacement.clone());
    }
    next.cell.inputs = aligned;
    next.full.clone_from(&old.full);
    Some(next)
}

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    rate: f64,
) -> Option<Block> {
    let runs = needs(plan, step, item, rate);
    if runs <= 0. || !runs.is_finite() {
        return None;
    }
    Order {
        plan,
        policy,
        step,
        item,
        rate,
        runs,
    }
    .select()
}
