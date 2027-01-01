//! Resolve each consumer pin to a producer at the rate that pin must carry.
//! The dependency order includes the inputs of every selected solid producer.
use super::*;
use crate::plan::Job;
use std::collections::{BTreeMap, VecDeque};

mod liquid;
mod nodes;

impl Policy {
    pub(super) fn new(job: &Job, trial: usize) -> Answer<Self> {
        let num = |key: &str, default: f64| {
            job.design
                .get(key)
                .and_then(Value::as_f64)
                .unwrap_or(default)
        };
        let flag = |key: &str, default: bool| {
            job.design
                .get(key)
                .and_then(Value::as_bool)
                .unwrap_or(default)
        };
        let margin = 1. + num("reserve", 0.06);
        let hand_use = num("hand_use", 0.93);
        let lane = num("lane", 104.);
        let taps = job
            .design
            .get("max_taps")
            .and_then(Value::as_u64)
            .unwrap_or(3) as usize;
        if !((1.0..=8.).contains(&margin)
            && hand_use > 0.
            && hand_use <= 1.
            && lane > 0.
            && taps > 0)
        {
            return Err("无效的生产余量、机械臂利用率或车道负荷".into());
        }
        let bridge = match job.design.get("bridge") {
            None if trial % 4 == 2 => 8.min(job.rules().beacon.profile.len()),
            None => 0,
            Some(value) => value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n <= job.rules().beacon.profile.len())
                .ok_or("直插组合的估算塔数超出原型范围")?,
        };
        Ok(Self {
            margin,
            hand_use,
            lane,
            taps,
            towers: job.towers.min(
                job.design
                    .get("towers")
                    .and_then(Value::as_u64)
                    .unwrap_or(job.towers as u64) as usize,
            ),
            objective: job
                .design
                .get("objective")
                .and_then(Value::as_str)
                .unwrap_or(match job.objective.as_str() {
                    "area"
                    | "compact"
                    | "machine_occupancy"
                    | "non_routing_occupancy"
                    | "manhattan_hull" => "area",
                    _ if job.update_priority() => "ups",
                    "cost" => "cost",
                    _ => "arms",
                })
                .into(),
            direct: flag("direct", true),
            dense: flag("dense",job.machine_density()),
            contact: None,
            series: None,
            island_depth: 0,
            compose:None,
            row_limit: None,
            duplex: false,
            banks: None,
            allow_spur: job.discharge != "straight",
            counter: job
                .design
                .get("feed_mode")
                .map_or(trial % 3 != 2, |m| m == "counter"),
            variant: job
                .design
                .get("seed")
                .and_then(Value::as_u64)
                .map_or(trial, |n| n as usize),
            fan: flag("fold", trial % 4 != 3),
            fan_layout: clusters::FanLayout {
                pitch: num("fan_pitch", 12. + (trial % 3) as f64).clamp(12., 20.) as i32,
                recessed: flag("recessed_feeds", true),
                serial: flag("serial_feeds", true),
                split: flag("split_feeds", true),
            },
            star: flag("star", trial % 4 != 3),
            star_layout: clusters::StarLayout {
                pitch: job
                    .design
                    .get("star_pitch")
                    .and_then(Value::as_u64)
                    .map(|n| n.clamp(8, 11) as i32),
                paired_pickups: flag("paired_pickups", trial % 2 == 1),
                open: flag("open_cores", false),
                rim: num("rim", 2.).clamp(0., 2.) as usize,
            },
            bridge,
            shared: flag("shared", true),
            islands: flag("islands", trial % 3 == 1),
            casters: num("casters", if trial % 3 == 2 { 1. } else { 0. }) > 0.,
            individual: flag("individual", true),
            outlets: num("outlets", 5.).clamp(2., 6.) as usize,
            bulk_outlets: num("bulk_outlets", 5.).clamp(2., 6.) as usize,
            opposed: num("opposed", 1.).clamp(0., 2.) as usize,
            pair_bus: flag("pair_bus", true),
            pooled_buses: flag("pooled_buses", !flag("individual",true) || job.design.contains_key("bus_rows")),
            bus_rows: job.design.get("bus_rows").and_then(Value::as_u64).unwrap_or(2) as usize,
            facing_suppliers: flag("facing_suppliers", false),
            side_ports: flag("side_ports", true),
            independent_feeds: flag("independent_feeds", true),
            flexible: flag("flexible", true),
            grouped: flag("pair", true),
            switches: job
                .constraints
                .get("switches")
                .and_then(Value::as_bool)
                .unwrap_or(flag("switches", true)),
        })
    }
    fn for_item(&self, job: &Job, item: &str) -> Answer<Self> {
        let mut local = self.clone();
        if let Some(choices) = job.design.get("choices").and_then(Value::as_array) {
            for choice in choices.iter().filter(|c| c[0] == item) {
                let boolean = || {
                    choice[2]
                        .as_bool()
                        .ok_or_else(|| format!("{item} 的选项 {} 需要布尔值", choice[1]))
                };
                let amount = |min, max| {
                    choice[2]
                        .as_u64()
                        .filter(|v| (min..=max).contains(v))
                        .map(|v| v as usize)
                        .ok_or_else(|| {
                            format!("{item} 的选项 {} 需要 {min} 到 {max} 的整数", choice[1])
                        })
                };
                match choice[1].as_str() {
                    Some("compose") => {
                        let [depth, index]:[usize;2]=serde_json::from_value(choice[2].clone())
                            .map_err(|_|format!("{item} 的组合参数需要层数和序号"))?;
                        if !(1..=64).contains(&depth){return Err("组合深度应在 1 到 64 之间".into())}
                        local.compose=Some((depth,index));
                    }
                    Some("island_depth") => local.island_depth=amount(0,3)?,
                    Some("series") => local.series = Some(amount(0, 7)?),
                    Some("contact") => {
                        local.contact = Some(
                            choice[2]
                                .as_str()
                                .ok_or_else(|| format!("{item} 的直插原料需要物品名"))?
                                .to_owned(),
                        )
                    }
                    Some("recessed_feeds") => local.fan_layout.recessed = boolean()?,
                    Some("bridge") => {
                        local.bridge = amount(0, job.rules().beacon.profile.len() as u64)?
                    }
                    Some("shared") => local.shared = boolean()?,
                    Some("side_ports") => local.side_ports = boolean()?,
                    Some("islands") => local.islands = boolean()?,
                    Some("casters") => local.casters = amount(0, 3)? > 0,
                    Some("independent_feeds") => local.independent_feeds = boolean()?,
                    Some("opposed") => local.opposed = amount(0, 2)?,
                    Some("pair_bus") => local.pair_bus = boolean()?,
                    Some("seed") => local.variant = amount(0, u32::MAX as u64)?,
                    Some("individual") => local.individual = boolean()?,
                    Some("switches") => {
                        local.switches =
                            boolean()? && job.constraints.get("switches").is_none_or(|v| v != false)
                    }
                    Some("star") => local.star = boolean()?,
                    Some("fold") => local.fan = boolean()?,
                    Some("bulk_outlets") => local.bulk_outlets = amount(2, 6)?,
                    Some("outlets") => local.outlets = amount(2, 6)?,
                    Some("max_taps") => local.taps = amount(1, u32::MAX as u64)?,
                    Some("hand_use") => {
                        local.hand_use = choice[2]
                            .as_f64()
                            .filter(|&n| n > 0. && n <= 1.)
                            .ok_or("机械臂利用率无效")?
                    }
                    Some("towers") => {
                        let n = choice[2].as_u64().ok_or("每个工序的塔数必须为非负整数")? as usize;
                        if n > job.rules().beacon.profile.len() {
                            return Err(format!("{item} 的插件塔数超出原型范围"));
                        }
                        local.towers = if job.beacons { n } else { 0 };
                    }
                    Some("reserve") => {
                        local.margin = 1.
                            + choice[2]
                                .as_f64()
                                .filter(|v| (0.0..=7.).contains(v))
                                .ok_or("生产余量无效")?
                    }
                    Some("direct") => {
                        local.direct = choice[2].as_bool().ok_or("直插选项应为布尔值")?
                    }
                    Some("feed_mode") => local.counter = choice[2] == "counter",
                    Some("banks") => {
                        local.banks = Some(serde_json::from_value(choice[2].clone())
                            .map_err(|_| format!("{item} 的直插排配置无效"))?);
                    }
                    Some("duplex") => local.duplex = boolean()?,
                    Some("row_limit") => {
                        local.row_limit = Some(
                            choice[2]
                                .as_f64()
                                .filter(|v| *v > 0.)
                                .ok_or("生产排负荷需要正数")?,
                        );
                    }
                    Some("pair") => {
                        local.grouped = choice[2].as_bool().ok_or("合并选项应为布尔值")?
                    }
                    _ => return Err(format!("未知的生产单元设置 {}", choice[1])),
                }
            }
        }
        Ok(local)
    }
}

mod banks;
pub(crate) use banks::{bank_sets,Estimate};
mod forward;
mod groups;
mod order;
use groups::Group;

fn junction(item: &str, rates: &[f64], goal: bool) -> Answer<Block> {
    let mut block = Block::new(if goal { "goal" } else { "join" }, 0);
    if goal && rates.len() == 2 {
        for (&q, sign) in rates.iter().zip([-1, 1]) {
            let p = P(0, sign);
            block.cell.board.belt(p, E)?;
            block
                .cell
                .board
                .belt(P(1, sign), if sign < 0 { S } else { N })?;
            block.inlet(item, q, Pin::new(p, E), false);
        }
    } else {
        block.cell.board.belt(P(0, 0), E)?;
        for (i, &rate) in rates.iter().enumerate() {
            let d = if rates.len() == 1 { E } else { [S, N][i] };
            block.inlet(item, rate, Pin::new(P(0, 0), d), false);
        }
    }
    if goal {
        for x in 1..=3 {
            block.cell.board.belt(P(x, 0), E)?;
        }
        block.cell.board.port(P(4, 0), item, true)?;
    } else {
        block.outlet(item, rates.iter().sum(), Pin::new(P(0, 0), E));
    }
    block.finish()
}

fn fork(k: &str, rate: [f64; 2]) -> Answer<Block> {
    let mut block = Block::new("fork", 0);
    block
        .cell
        .board
        .add("turbo-splitter", P(0, 1), E, json!({}))?;
    block.cell.board.reserved.insert(P(-1, 1));
    block.inlet(k, rate.iter().sum(), Pin::new(P(0, 0), E), false);
    for (i, q) in rate.into_iter().enumerate() {
        block.outlet(k, q, Pin::new(P(0, i as i32), E));
    }
    block.finish()
}

#[derive(Default)]
struct Builder {
    g: Graph,
    pending: BTreeMap<String, Vec<Endpoint>>,
}

fn output_load(k: &str, amount: f64) -> (usize, f64, bool) {
    let capacity = data().belt_rate(k);
    let belts = ((amount / capacity - EPS).ceil() as usize).max(1);
    let q = amount / belts as f64;
    (belts, q, q > capacity * 0.5 + EPS)
}

/// A pair of n-machine rows gains 2n² when the collector runs across both.
/// Families with the same feed count and pitch share a routing envelope.
pub(crate) fn line_groups(job: &Job, plan: &Plan, trial: usize) -> Answer<Vec<Vec<Value>>> {
    let base = Policy::new(job, trial)?;
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    let mut singles = Vec::new();
    for k in order::targets(job, plan) {
        if data().is_fluid(k) {
            continue;
        }
        let (belts, rate, both) = output_load(k, plan.outputs_s[k]);
        if !both {
            continue;
        }
        let policy = base.for_item(job, k)?;
        let Some(line) = duplex::build(plan, &policy, k, rate) else {
            continue;
        };
        let c = &line.cell;
        let pitch = c.board.get(c.services[0].centers[0]).unwrap().size.0;
        if job.max_depth.is_some_and(|w| w < pitch * c.count as i32) {
            continue;
        }
        let gain = belts * c.count * c.count / 2;
        let choice = json!([k, "duplex", true]);
        singles.push((gain, choice.clone()));
        groups
            .entry((pitch, c.inputs.len()))
            .or_default()
            .push((gain, choice));
    }
    singles.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut families = Vec::new();
    for mut group in groups.into_values() {
        group.sort_by_key(|e| std::cmp::Reverse(e.0));
        if group.len() > 2 {
            // Release one shared corridor at a time when the combined
            // envelope leaves too little space for beacon coverage.
            for i in (0..group.len()).rev().take(6) {
                let mut subset = group.clone();
                subset.remove(i);
                families.push(subset);
            }
        }
        families.push(group);
    }
    families.sort_by_key(|v| std::cmp::Reverse(v.iter().map(|e| e.0).sum::<usize>()));
    let mut out = Vec::new();
    for group in families
        .iter()
        .map(Vec::as_slice)
        .chain(singles.iter().map(std::slice::from_ref))
        .chain(std::iter::once(singles.as_slice()))
    {
        let choices = group.iter().map(|e| e.1.clone()).collect::<Vec<_>>();
        if !choices.is_empty() && !out.contains(&choices) {
            out.push(choices);
        }
    }
    Ok(out)
}

impl Builder {
    fn add(&mut self, block: Block, enqueue: bool) -> usize {
        let owner = self.g.blocks.len();
        if enqueue {
            for (port, f) in block.cell.inputs.iter().enumerate() {
                self.pending
                    .entry(f.name.clone())
                    .or_default()
                    .push(Endpoint { owner, port });
            }
        }
        self.g.blocks.push(block);
        owner
    }

    fn targets(&mut self, job: &Job, plan: &Plan, policy: &Policy, trial: usize,
        rows:&[crate::solver::assembly::Program]) -> Answer<()> {
        for k in order::targets(job, plan) {
            let policy = policy.for_item(job, k)?;
            let amount = plan.outputs_s[k];
            if data().is_fluid(k) {
                let mut b = Block::new("goal", 0);
                b.cell.board.port(P(0, 0), k, true)?;
                self.add(b.finish()?, false);
                continue;
            }
            let (belts, q, both) = output_load(k, amount);
            // A materialized discharge delivers a single belt, including
            // a two-lane belt from opposed banks. It needs no second join.
            if rows.iter().any(|p|p.rows.iter().any(|(name,_)|name==k)){
                self.add(junction(k,&[amount],true)?,true);
                continue;
            }
            for _ in 0..belts {
                if let Some(choice) = policy.banks {
                    if choice.copies != belts {return Err(format!("{k} 的直插排数量与出口数不符"));}
                    let row = plane::banks::build(plan, &policy, k, q, choice)
                        .ok_or_else(|| format!("{k} 缺少直插排接触面"))?;
                    let driver = self.add(row, true);
                    let goal = self.add(junction(k, &[q * 0.5; 2], true)?, false);
                    for port in 0..2 {
                        self.g.edges.push((
                            Endpoint { owner: driver, port },
                            Endpoint { owner: goal, port },
                        ));
                    }
                    continue;
                }
                let combined = if policy.compose.is_none() && policy.duplex && both {
                    Some(
                        duplex::build(plan, &policy, k, q)
                            .ok_or_else(|| format!("{k} 无法在同一排汇集两条车道"))?,
                    )
                } else if policy.compose.is_none() && policy.island_depth==0 && policy.direct && policy.towers >= 7 && policy.fan {
                    clusters::fan_variant(
                        plan,
                        k,
                        q,
                        trial,
                        policy.allow_spur,
                        policy.variant,
                        policy.fan_layout,
                    )
                } else {
                    None
                };
                if let Some(block) = combined {
                    let driver = self.add(block, true);
                    let goal = self.add(junction(k, &[q], true)?, false);
                    self.g.edges.push((
                        Endpoint {
                            owner: driver,
                            port: 0,
                        },
                        Endpoint {
                            owner: goal,
                            port: 0,
                        },
                    ));
                    continue;
                }
                let lanes = if both { 2 } else { 1 };
                self.add(junction(k, &vec![q / lanes as f64; lanes], true)?, true);
            }
        }
        Ok(())
    }

    fn fluids(&mut self, job: &Job, plan: &Plan, policy: &Policy, ops: &[usize]) -> Answer<()> {
        let group = !job.beacons
            && !crate::inserters::allowed(STACK)
            && policy.shared
            && !data().heating.contains(&plan.surface);
        let mut pure = vec![];
        for &step in ops {
            let op = &plan.processes[step];
            if op.solid_output().is_some() {
                continue;
            }
            if op.inputs.keys().any(|k| !data().is_fluid(k)) {
                let (material, &yield_) = op.outputs.first_key_value().ok_or("流体工序没有产物")?;
                let policy = policy.for_item(job, material)?;
                let q = op.runs_s * yield_;
                let mut chunks = 1;
                let row = loop {
                    if let Some(row) =
                        rows::select(plan, &policy, step, material, q / chunks as f64)
                    {
                        break row;
                    }
                    if q / (chunks as f64) < 1. / 1024. {
                        return Err(format!("{} 无可用供料窗口", op.recipe));
                    }
                    chunks *= 2;
                };
                for _ in 0..chunks {
                    self.add(row.clone(), true);
                }
                continue;
            }
            let n = ((op.runs_s * policy.margin / op.capacity(policy.towers) - EPS).ceil()
                as usize)
                .max(1);
            if group {
                if op.outputs.len() > 1 && job.floor.get("headers").is_some_and(|v|v==true) {
                    if let Some(row) = headers::bank(plan, step, n, policy.variant)
                        .filter(|r| job.max_depth.is_none_or(|w| r.cell.size.0 <= w))
                    {
                        pure.push(row);
                        continue;
                    }
                }
                if let Some(row) = liquid::bank(plan, step, n, policy.variant)
                    .filter(|r| job.max_depth.is_none_or(|w| r.cell.size.0 <= w))
                {
                    pure.push(row);
                    continue;
                }
            }
            // A joint row can share edge pipes only when both sockets
            // carry the same fluid after choosing each local orientation.
            if n > 1 && !op.beacons && op.outputs.len() > 1 && policy.shared && n <= 64 {
                let side = data().machines[&op.machine].size;
                let span = side * n as i32;
                let front = crate::weave::Front::uniform(N, side, n);
                let options = front.variants(op, 1)?;
                if let Some(block) = options
                    .into_iter()
                    .filter(|f| f.width(side) == span)
                    .find_map(|f| {
                        let mut b = Block::new("fluid", step);
                        let centers = f.install(&mut b.cell.board, op, 1, true).ok()?;
                        crate::fabric::check_fluids(&b.cell.board, P(span, side + 2)).ok()?;
                        b.cell.services.push(Service {
                            step,
                            required: op.runs_s,
                            centers,
                        });
                        b.finish().ok()
                    })
                {
                    if job.max_depth.is_none_or(|w| block.cell.size.0 <= w) {
                        if group {
                            pure.push(block);
                        } else {
                            self.add(block, true);
                        }
                        continue;
                    }
                }
            }
            for _ in 0..n {
                let mut b = Block::new("fluid", step);
                rows::fluid_machine(&mut b.cell.board, plan, step, P(0, 0), N, true)
                    .ok_or_else(|| format!("{} 管口冲突", op.recipe))?;
                b.cell.services.push(Service {
                    step,
                    required: op.runs_s / n as f64,
                    centers: vec![P(0, 0)],
                });
                if group {
                    pure.push(b.finish()?);
                } else {
                    self.add(b.finish()?, true);
                }
            }
        }
        for block in liquid::arrange(pure, plan, job, policy) {
            self.add(block, true);
        }
        Ok(())
    }

    fn merge_into(&mut self, sources: &[Endpoint], dest: Endpoint) -> Answer<()> {
        if let [src] = sources {
            self.g.edges.push((*src, dest));
            return Ok(());
        }
        let (left, right) = sources.split_at(sources.len() / 2);
        let rates = [left, right].map(|part| part.iter().map(|&src| self.g.source(src).rate).sum());
        let block = junction(&self.g.sink(dest).name, &rates, false)?;
        let owner = self.add(block, false);
        self.g.edges.push((Endpoint { owner, port: 0 }, dest));
        for (port, group) in [left, right].into_iter().enumerate() {
            self.merge_into(group, Endpoint { owner, port })?;
        }
        Ok(())
    }
    fn split_to(&mut self, src: Endpoint, targets: &[Endpoint]) -> Answer<()> {
        if targets.len() == 1 {
            self.g.edges.push((src, targets[0]));
            return Ok(());
        }
        let mid = targets.len() / 2;
        let parts = [&targets[..mid], &targets[mid..]];
        let rates = parts.map(|t| self.sum(t));
        let owner = self.add(fork(&self.g.source(src).name, rates)?, false);
        self.g.edges.push((src, Endpoint { owner, port: 0 }));
        for (port, part) in parts.into_iter().enumerate() {
            self.split_to(Endpoint { owner, port }, part)?;
        }
        Ok(())
    }
    fn sum(&self, ports: &[Endpoint]) -> f64 {
        ports.iter().map(|&p| self.g.sink(p).rate).sum()
    }

    /// Whole consumer lanes are assigned first. Only a residual lane at
    /// a supplier boundary needs a physical join between production lines.
    fn allocate_sources(
        &mut self,
        plan: &Plan,
        item: &str,
        requests: Vec<Endpoint>,
        trial: usize,
        inputs: Inputs,
        dedicated:bool,
    ) -> Answer<Vec<(usize, Vec<Endpoint>)>> {
        let mut sources = providers(plan, item)
            .map(|i| {
                let op = &plan.processes[i];
                (Some(i), op.runs_s * op.outputs[item])
            })
            .collect::<Vec<_>>();
        if let Some(&rate) = plan.inputs_s.get(item) {
            sources.push((None, rate));
        }
        if let [(Some(i), _)] = sources.as_slice() {
            return Ok(vec![(*i, requests)]);
        }
        if sources.is_empty()
            || (self.sum(&requests) - sources.iter().map(|s| s.1).sum::<f64>()).abs() > EPS
        {
            return Err(format!("{item} 各生产工序的供给与消耗不平衡"));
        }
        let capacity = data().belt_rate(item) * 0.5;
        let mut pending = Vec::new();
        let mut consumers=std::collections::BTreeMap::new();
        let mut loads=std::collections::BTreeMap::new();
        for request in requests {
            let start=pending.len();
            let rate = self.g.sink(request).rate;
            let user=&self.g.blocks[request.owner];
            let group=(user.kind,user.cell.step);
            *loads.entry(group).or_insert(0.)+=rate;
            let double = self.g.blocks[request.owner].full.contains(&request.port);
            self.divide(
                request,
                if double || rate > capacity + EPS {
                    2
                } else {
                    1
                },
                &mut pending,
            )?;
            for &pin in &pending[start..] {consumers.insert(pin,group);}
        }
        let recovered = inputs == Inputs::Recovered;
        // Assign whole draws to recovery outlets first. Local producers absorb
        // the residual demand at a shared input.
        sources.sort_by(|a, b| {
            (recovered && a.0.is_some())
                .cmp(&(recovered && b.0.is_some()))
                .then_with(|| a.1.total_cmp(&b.1))
        });
        if trial % 2 == 1 && !(dedicated && recovered) {
            sources.reverse();
        }
        let mut allocations = Vec::new();
        for (i, mut budget) in sources {
            // Concentrate gated supply on one consumer family when it can
            // absorb the entire draw. Other families then keep independent
            // access to local production while the shared inventory is full.
            let exclusive=if recovered && dedicated && i.is_none() && loads.len()>1 {
                loads.iter().filter(|(_,q)|**q+EPS>=budget)
                    .min_by(|x,y|x.1.total_cmp(y.1)).map(|(&key,_)|key)
                    .filter(|&key|pending.iter().filter(|p|consumers.get(p)==Some(&key))
                        .map(|&p|self.g.sink(p).rate).sum::<f64>()+EPS>=budget)
            }else{None};
            let mut assigned = Vec::new();
            while budget > EPS {
                let Some((index, &sink)) = pending.iter().enumerate()
                    .filter(|(_,p)|exclusive.is_none_or(|key|consumers.get(p)==Some(&key)))
                    .min_by(|(_, &a), (_, &b)| {
                    if exclusive.is_some(){
                        let target=budget/((budget/capacity-EPS).ceil().max(1.));
                        return (self.g.sink(a).rate-target).abs().total_cmp(&(self.g.sink(b).rate-target).abs());
                    }
                    let x = budget - self.g.sink(a).rate;
                    let y = budget - self.g.sink(b).rate;
                    (x < -EPS)
                        .cmp(&(y < -EPS))
                        .then_with(|| x.abs().total_cmp(&y.abs()))
                }) else {
                    return Err(format!("{item} 生产工序有未分配的产量"));
                };
                pending.swap_remove(index);
                let q = self.g.sink(sink).rate;
                if q <= budget + EPS {
                    assigned.push(sink);
                    budget -= q;
                } else {
                    let mut mix = junction(item, &[budget, q - budget], false)?;
                    // Successive side loads can select just one incoming lane.
                    // Pool the two providers before a shared single-lane draw.
                    mix.details["provider"] = json!(usize::from(budget < q - budget));
                    let owner = self.add(mix, false);
                    self.g.edges.push((Endpoint { owner, port: 0 }, sink));
                    assigned.push(Endpoint { owner, port: 0 });
                    let remainder=Endpoint { owner, port: 1 };
                    consumers.insert(remainder,consumers[&sink]);
                    pending.push(remainder);
                    budget = 0.;
                }
            }
            if let Some(step) = i {
                allocations.push((step, assigned));
            } else {
                self.pending.insert(item.into(), assigned);
            }
        }
        if !pending.is_empty() {
            return Err(format!("{item} 仍有支路未分配生产工序"));
        }
        Ok(allocations)
    }

    fn divide(&mut self, dst: Endpoint, n: usize, ports: &mut Vec<Endpoint>) -> Answer<()> {
        if n == 1 {
            ports.push(dst);
            return Ok(());
        }
        let flow = self.g.sink(dst);
        let parts = [n / 2, n - n / 2];
        let rates = parts.map(|k| flow.rate * k as f64 / n as f64);
        let owner = self.add(junction(&flow.name, &rates, false)?, false);
        self.g.edges.push((Endpoint { owner, port: 0 }, dst));
        for (port, k) in parts.into_iter().enumerate() {
            self.divide(Endpoint { owner, port }, k, ports)?;
        }
        Ok(())
    }
}

struct Supply<'a> {
    plan: &'a Plan,
    policy: &'a Policy,
    item: &'a str,
    step: usize,
    trial: usize,
    probe: Option<plane::Probe>,
    limit: f64,
    rows: BTreeMap<u64, Option<Block>>,
}

impl Supply<'_> {
    fn row(&mut self, q: f64) -> Option<&Block> {
        self.rows
            .entry(q.to_bits())
            .or_insert_with(|| {
                if let Some(mode) = self.policy.series {
                    return transfer_rows::series(self.plan, self.policy, self.item, q, mode);
                }
                if let Some((depth,index))=self.policy.compose {
                    let options=plane::derive::catalog(self.plan,self.policy,self.step,self.item,q,depth,24);
                    return Block::alternatives(options,index);
                }
                if self.policy.island_depth>0 {
                    if let Some(block)=plane::search(self.plan,self.policy,self.step,self.item,q,
                        self.policy.island_depth,24) {
                        return Some(block);
                    }
                }
                if let Some(b) =
                    transfer_rows::select(self.plan, self.policy, self.step, self.item, q)
                {
                    return Some(b);
                }
                if self.policy.direct
                    && self.policy.shared
                    && self.policy.side_ports
                    && self.policy.bridge > 0
                {
                    if let Some(b) = inline::build(
                        self.plan,
                        self.item,
                        q,
                        self.policy.counter,
                        self.policy.allow_spur,
                        self.policy.bridge,
                        self.policy.lane,
                    ) {
                        return Some(b);
                    }
                }
                self.probe
                    .and_then(|p| p.select(self.plan, self.policy, self.item, q))
                    .or_else(|| contact::select(self.plan, self.policy, self.step, self.item, q))
                    .or_else(|| rows::select(self.plan, self.policy, self.step, self.item, q))
            })
            .as_ref()
    }
    fn partition(
        &mut self,
        b: &mut Builder,
        target: Endpoint,
        ports: &mut Vec<Endpoint>,
    ) -> Answer<()> {
        let q = b.g.sink(target).rate;
        let consumer = &b.g.blocks[target.owner];
        let full = consumer.full.contains(&target.port);
        if !full
            && self.policy.contact.is_none()
            && self.policy.compose.is_none()
            && self.policy.island_depth==0
            && self.policy.direct
            && self.policy.towers >= 7
            && q <= 110.
            && self.policy.star
        {
            if let Some(cluster) = clusters::star_variant(
                self.plan,
                self.item,
                q,
                self.trial,
                self.policy.variant,
                self.policy.star_layout,
            ) {
                let owner = b.add(cluster, true);
                b.g.edges.push((Endpoint { owner, port: 0 }, target));
                return Ok(());
            }
        }
        let max = if consumer.kind == "goal" {
            data().belt_rate(self.item) * 0.5
        } else {
            self.limit
        };
        let max = max.min(self.policy.row_limit.unwrap_or(max));
        if !full && q <= max + EPS && self.row(q).is_some() {
            ports.push(target);
            return Ok(());
        }
        let lanes = if full { 2 } else { 1 };
        let part = q / lanes as f64;
        let mut hi = ((part / self.limit.min(max) - EPS).ceil() as usize).max(1);
        if self.policy.row_limit.is_some() && hi > 1024 {
            return Err(format!("{} 的生产排数超过上限", self.item));
        }
        let mut lo = hi - 1;
        while self.row(part / hi as f64).is_none() {
            if part / (hi as f64) < 1. / 1024. {
                return Err(format!("{} 缺少可用的生产单元", self.item));
            }
            lo = hi;
            hi *= 2;
        }
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if self.row(part / mid as f64).is_some() {
                hi = mid
            } else {
                lo = mid
            }
        }
        b.divide(target, hi * lanes, ports)
    }

    fn independent(&self) -> bool {
        if !self.policy.grouped
            || !self.policy.direct
            || self.policy.towers < 7
            || self.plan.outputs_s.contains_key(self.item)
        {
            return false;
        }
        let op = &self.plan.processes[self.step];
        let solids = clusters::solid_inputs(op).collect::<Vec<_>>();
        if solids.len() != op.inputs.len() {
            return solids.len() <= 1;
        }
        solids.len() == 2
            && solids.iter().all(|k| {
                provider(self.plan, k).is_some_and(|i| {
                    let supplier = &self.plan.processes[i];
                    supplier.inputs.keys().all(|k| data().is_fluid(k))
                        && data().machines[&supplier.machine].size == 5
                })
            })
    }

    fn combine(&mut self, groups: &VecDeque<Group>) -> Option<Block> {
        if self.policy.series.is_some() || self.policy.compose.is_some() || self.policy.contact.is_some() || self.policy.island_depth>0 {
            return None;
        }
        if let Some(row) = self.through_row(groups) {
            return Some(row);
        }
        if groups.len() == 2 {
            if let Some(row) = transfer_rows::facing_rows(
                self.plan,
                self.policy,
                self.step,
                self.item,
                [groups[0].rate, groups[1].rate],
            ) {
                return Some(row);
            }
        }
        if !self.policy.direct
            || !self.policy.grouped
            || self.policy.towers < 7
            || self.plan.outputs_s.contains_key(self.item)
        {
            return None;
        }
        let rates = groups.iter().take(6).map(|g| g.rate).collect::<Vec<_>>();
        let pair = rates.get(..2)?;
        if self.policy.islands {
            if let Some(v) = island::combine(self.plan, self.item, pair, self.trial) {
                return Some(v);
            }
        }
        for n in (2..=rates.len()).rev() {
            let part = &rates[..n];
            if self.policy.casters {
                if let Some(v) = flank::combine(self.plan, self.item, part, self.trial) {
                    return Some(v);
                }
            }
        }
        None
    }

    fn supply(&mut self, b: &mut Builder, requests: Vec<Endpoint>) -> Answer<()> {
        if let Some(choice) = self.policy.banks.filter(|_| !self.plan.outputs_s.contains_key(self.item)) {
            return self.banked(b, requests,choice);
        }
        let mut ports = Vec::new();
        for target in requests {
            self.partition(b, target, &mut ports)?;
        }
        let bins = self.group(b, ports);
        let bins = self.satellites(b, bins);
        let mut groups = self.share(b, bins)?;
        while !groups.is_empty() {
            if let Some(row) = self.combine(&groups) {
                let n = row.cell.outputs.len();
                if n < 2 || n > groups.len() {
                    return Err("生产组出口数不匹配".into());
                }
                let owner = b.add(row, true);
                for (port, group) in groups.drain(..n).enumerate() {
                    b.split_to(Endpoint { owner, port }, &group.endpoints)?;
                }
                continue;
            }
            let Group { rate, endpoints } = groups.pop_front().unwrap();
            let mut row = self
                .row(rate)
                .cloned()
                .ok_or_else(|| format!("{} 产能不足，需求 {rate}/s", self.item))?;
            if let Some(sections) = self.independent_rows(b, &row, &endpoints) {
                for (r, target) in sections.into_iter().zip(endpoints) {
                    let owner = b.add(r, true);
                    b.g.edges.push((Endpoint { owner, port: 0 }, target));
                }
                continue;
            }
            if self.policy.switches && self.policy.compose.is_none() {
                if let Some(switched) = batch::coalesce(self.plan, &row) {
                    row = switched;
                }
            }
            if self.policy.compose.is_none() && endpoints.len() >= 2
                && self.policy.opposed > 0
                && !self.balance_mixed(b, &row, &endpoints)
                && !self.plan.outputs_s.contains_key(self.item)
            {
                let (a, z) = endpoints.split_at(endpoints.len() / 2);
                let rates = [b.sum(a), b.sum(z)];
                if let Some(paired) =
                    branches::distribute(self.plan, &row, &rates, self.policy.opposed)
                {
                    let owner = b.add(paired, true);
                    b.split_to(Endpoint { owner, port: 0 }, a)?;
                    b.split_to(Endpoint { owner, port: 1 }, z)?;
                    continue;
                }
            }
            let owner = b.add(row, true);
            b.split_to(Endpoint { owner, port: 0 }, &endpoints)?;
        }
        Ok(())
    }
}

/// Two-process jobs can use a shared production row when the output has one
/// local solid supplier and a reachable feed face. Avoid constructing a graph
/// for the remaining ordinary trials.
pub(crate) fn can_contact(job: &Job, plan: &Plan, trial: usize) -> bool {
    if plan.processes.len() != 2 || data().heating.contains(&plan.surface) {
        return false;
    }
    let Ok(root) = Policy::new(job, trial) else {
        return false;
    };
    let probe = plane::probe(plan, trial);
    plan.outputs_s.iter().any(|(item, rate)| {
        let Some(step) = provider(plan, item) else {
            return false;
        };
        root.for_item(job, item).is_ok_and(|policy| {
            probe.is_some_and(|p| p.applies(&policy, step))
                || contact::possible(
                    plan,
                    &policy,
                    step,
                    item,
                    rate.min(data().belt_rate(item) * 0.5),
                )
        })
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inputs {
    External,
    Recovered,
}

pub(crate) fn orient_feeds(job: &Job, plan: &Plan, g: &mut Graph, offsets: &mut [P]) -> Answer<()> {
    let Some(spec) = job.floor.get("inlet_faces") else {
        return Ok(());
    };
    let poses: Vec<(usize, u8)> =
        serde_json::from_value(spec.clone()).map_err(|_| "无效的供料朝向")?;
    let trial = job
        .floor
        .get("variant")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let policy = Policy::new(job, trial)?;
    let mut used = BTreeSet::new();
    for (i, mode) in poses {
        let old = g
            .blocks
            .get(i)
            .filter(|b| b.kind == "duplex" && b.quarter_turns == 0 && used.insert(i) && mode < 8)
            .ok_or("供料朝向要求未旋转的连续生产排")?;
        let item = old.details["item"].as_str().ok_or("缺少连续生产排产物")?;
        let local = policy.for_item(job, item)?;
        let alt = duplex::orient(plan, &local, item, old.cell.outputs[0].rate, mode)
            .and_then(|b| rows::align_ports(old, b))
            .ok_or_else(|| format!("{item} 的供料朝向没有可用窗口"))?;
        if old.cell.count != alt.cell.count {
            return Err(format!("{item} 的供料负荷无法保留"));
        }
        offsets[i] = offsets[i] + old.cell.origin - alt.cell.origin;
        g.blocks[i] = alt;
    }
    Ok(())
}

pub(crate) fn lower(job: &Job, plan: &Plan, trial: usize) -> Answer<Graph> {
    build(job, plan, trial, Inputs::External)
}

pub(crate) fn unfed(job: &Job, plan: &Plan, trial: usize) -> Answer<Graph> {
    build(job, plan, trial, Inputs::Recovered)
}

/// A belt fed entirely by recovered stock can land at its consumer.
/// Keeping lane joins in the placement graph makes them independent
/// destinations and hides the actual transport distance from placement.
fn collapse_supply_joins(graph: &mut Graph) {
    let mut external: BTreeSet<_> = graph.external.iter().copied().collect();
    let mut remove = BTreeSet::new();
    // Edges run from new upstream blocks to earlier consumers.
    for &(src, dst) in graph.edges.iter().rev() {
        let owner = src.owner;
        let block = &graph.blocks[owner];
        if block.kind == "join"
            && block.cell.outputs.len() == 1
            && (0..block.cell.inputs.len()).all(|port| external.contains(&Endpoint { owner, port }))
        {
            external.insert(dst);
            remove.insert(owner);
        }
    }
    if remove.is_empty() {
        return;
    }
    let mut remap = Vec::with_capacity(graph.blocks.len());
    let mut n = 0;
    graph.blocks.retain(|_| {
        let keep = !remove.contains(&remap.len());
        remap.push(n);
        n += usize::from(keep);
        keep
    });
    graph.external = external
        .into_iter()
        .filter(|p| !remove.contains(&p.owner))
        .map(|p| Endpoint {
            owner: remap[p.owner],
            port: p.port,
        })
        .collect();
    graph.edges.retain_mut(|(a, z)| {
        if remove.contains(&a.owner) {
            return false;
        }
        a.owner = remap[a.owner];
        z.owner = remap[z.owner];
        true
    });
}

/// One shared inventory can feed exclusive consumers and a supplemented
/// branch. A priority merge on the latter can drain the former's allocation.
/// Alternation admits at least half of the local line under contention.
fn distribute_recovered_inputs(graph: &mut Graph) {
    let mut outlets = BTreeMap::new();
    for &pin in &graph.external {
        *outlets.entry(graph.sink(pin).name.clone()).or_insert(0) += 1;
    }
    for &pin in &graph.external {
        let block = &mut graph.blocks[pin.owner];
        if block.kind != "join" || !block.details["provider"].is_u64() {
            continue;
        }
        block.details["provider"] = json!(pin.port);
        let feed = &block.cell.inputs[pin.port];
        if let [a, b] = block.cell.inputs.as_slice() {
            if outlets[&feed.name] > 1 && 2. * feed.rate <= a.rate + b.rate + EPS {
                block.details["alternate_inputs"] = json!(true);
            }
        }
    }
}

fn build(job: &Job, plan: &Plan, trial: usize, inputs: Inputs) -> Answer<Graph> {
    let policy = Policy::new(job, trial)?;
    let ops = order::processes(job, plan);
    let order = order::solids(job, plan, &ops)?;
    let probe = plane::probe(plan, trial);
    let mut b = Builder::default();
    b.g.mixed_inlets=job.design.get("mixed_inlets").and_then(Value::as_bool)
        .unwrap_or(!plan.nodes.is_empty());
    let programs:Vec<crate::solver::assembly::Program>=job.design.get("assembly")
        .map(|raw|serde_json::from_value(raw.clone())).transpose()
        .map_err(|e|format!("接触面选择无效 {e}"))?.unwrap_or_default();
    b.targets(job, plan, &policy, trial,&programs)?;
    let local=nodes::place(&mut b,job,plan,trial)?;
    for pr in programs{
        let mut rates=BTreeMap::new();
        for (k,_) in &pr.rows{
            let endpoints=b.pending.get(k).ok_or_else(||format!("缺少 {k} 的下游接口"))?;
            rates.insert(k.clone(),b.sum(endpoints));
        }
        let row=crate::solver::assembly::compile(plan,&pr,&rates)?;
        // A product on one discharge lane can also feed the other recipe.
        // Only the requests priced above belong to this block's outputs.
        let captured=row.cell.outputs.iter().map(|out| {
            b.pending.remove(&out.name).ok_or("接触面重复供应")
        }).collect::<Result<Vec<_>,_>>()?;
        let owner=b.add(row,true);
        for (port,requests) in captured.iter().enumerate(){
            b.split_to(Endpoint{owner,port},requests)?;
        }
    }
    let cast_in_place=b.g.blocks.iter().any(|b|b.details["infill"]==true);
    if inputs == Inputs::External && stone_loop(plan) && !cast_in_place {
        let mut sinks = casting::stone_sinks(job, plan, trial)?;
        if sinks.len() == 1 && policy.direct && (trial % 3 != 2 || job.design.get("shared_casting")==Some(&json!(true))) {
            if let Some(units) = casting::compact_landfill(job, plan, trial) {
                let dest = b.add(sinks.pop().unwrap(), false);
                let sources = units
                    .into_iter()
                    .map(|unit| Endpoint {
                        owner: b.add(unit, true),
                        port: 0,
                    })
                    .collect::<Vec<_>>();
                b.merge_into(
                    &sources,
                    Endpoint {
                        owner: dest,
                        port: 0,
                    },
                )?;
            }
        }
        for unit in sinks {
            b.add(unit, true);
        }
    }
    if inputs == Inputs::External && !plan.fluid_void_s.is_empty() {
        for block in casting::sinks(job, plan)? {
            b.add(block, false);
        }
    }
    b.fluids(job, plan, &policy, &ops)?;
    for k in order {
        let policy = policy.for_item(job, &k)?;
        b.pair_bus(&k, plan, &policy);
        let Some(requests) = b.pending.remove(&k) else {
            continue;
        };
        for (step, requests) in b.allocate_sources(plan, &k, requests, trial, inputs,job.floor.get("dedicated_draws").is_some_and(|v|v==true))? {
            if data().machines[&plan.processes[step].machine].vector_to_place_result.is_some() {
                return Err(format!("{k} 的自动出料口尚未绑定接收端"));
            }
            let limit = policy
                .lane
                .min(data().belt_rate(&k) * 0.5)
                .min(policy.row_limit.unwrap_or(policy.lane));
            let mut supplier = Supply {
                plan,
                policy: &policy,
                item: &k,
                step,
                trial,
                probe: probe.filter(|p| p.applies(&policy, step)),
                limit,
                rows: BTreeMap::new(),
            };
            supplier.supply(&mut b, requests)?;
        }
    }
    nodes::distribute(&mut b,local,job,trial)?;
    if inputs == Inputs::External {
        if job.floor.get("spatial_inputs").is_some_and(|v| v == true) {
            b.g.external.extend(b.pending.into_values().flatten());
        } else {
            b.external(&policy,plan)?;
        }
    } else {
        b.g.external.extend(b.pending.into_values().flatten());
        collapse_supply_joins(&mut b.g);
        distribute_recovered_inputs(&mut b.g);
    }
    if let Some(raw) = job.design.get("machine_counts") {
        let entries: Vec<(usize, usize)> =
            serde_json::from_value(raw.clone()).map_err(|_| "生产组机器数设置无效")?;
        let mut seen = BTreeSet::new();
        for (i, count) in entries {
            let old =
                b.g.blocks
                    .get(i)
                    .filter(|_| seen.insert(i))
                    .ok_or("生产组编号无效或重复")?;
            b.g.blocks[i] = resized(job, plan, trial, old, count)
                .ok_or_else(|| format!("生产组 {i} 无法用 {count} 台机器保留供料接口"))?;
        }
    }
    if job.design.get("contiguous_rows").is_some_and(|v|v==true){
        continuous::combine(&mut b.g,job);
    }
    b.g.audit(plan)?;
    Ok(b.g)
}

pub(crate) fn resized(
    job: &Job,
    plan: &Plan,
    trial: usize,
    old: &Block,
    count: usize,
) -> Option<Block> {
    let item = old.details["item"].as_str()?;
    let policy = Policy::new(job, trial).ok()?.for_item(job, item).ok()?;
    rows::resize(plan, &policy, old, count)
}

fn row_output<'a>(block: &'a Block, plan: &'a Plan) -> Option<(&'a str, f64)> {
    if block.kind != "row" {
        return None;
    }
    let op = &plan.processes[block.cell.step];
    match block.cell.outputs.as_slice() {
        [f] => Some((&f.name, f.rate)),
        [] if op.solid_output().is_none() => {
            let (name, &yield_) = op.outputs.first_key_value()?;
            Some((name, block.cell.required * yield_))
        }
        _ => None,
    }
}

/// Derive a row proposal from the actual loads on the consumer graph. Solid
/// intermediates can lose a beacon pad to the belt that serves the next row.
pub(crate) fn paired_rows(job: &Job, plan: &Plan, trial: usize) -> Answer<Vec<Value>> {
    if let Some(choices) = job.design.get("choices") {
        return choices
            .as_array()
            .cloned()
            .ok_or("生产单元设置需要数组".into());
    }
    let policy = Policy::new(job, trial)?;
    let graph = unfed(job, plan, trial)?;
    paired_edits(plan, &policy, &graph)
}

fn paired_edits(plan: &Plan, policy: &Policy, graph: &Graph) -> Answer<Vec<Value>> {
    let mut edits = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for block in &graph.blocks {
        let Some((item, rate)) = row_output(block, plan) else {
            continue;
        };
        let cell = &block.cell;
        let [service] = cell.services.as_slice() else {
            continue;
        };
        if service.step != cell.step || !seen.insert((cell.step, rate.to_bits())) {
            continue;
        }
        let op = &plan.processes[cell.step];
        let count = service.centers.len();
        let budget = policy.towers.saturating_sub(1);
        if !data().is_fluid(item)
            && !plan.outputs_s.contains_key(item)
            && op.capacity(budget) < op.capacity(policy.towers)
            && service.required * policy.margin > count as f64 * op.capacity(budget) + EPS
        {
            edits.insert((item, "towers", budget));
        }
        if count > 1 && !cell.board.faces.is_empty() {
            if let Some(index) = rows::paired_face(plan, policy, block, item, rate)? {
                edits.insert((item, "seed", index));
            }
        }
    }
    Ok(edits
        .into_iter()
        .map(|(k, key, n)| json!([k, key, n]))
        .collect())
}

/// Generate local alternatives from the actual production groups. A direct
/// supplier can change both the receiver count and its belt requirements.
/// Rebuilding the graph charges the alternative for any new upstream feeders.
pub(crate) fn row_moves(job: &Job, plan: &Plan, trial: usize) -> Answer<Vec<Vec<Value>>> {
    let policy = Policy::new(job, trial)?;
    let graph = lower(job, plan, trial)?;
    let mut groups = BTreeMap::new();
    for block in &graph.blocks {
        let Some((item, rate)) = row_output(block, plan) else {
            continue;
        };
        let op = &plan.processes[block.cell.step];
        if !op.inputs.keys().any(|k| data().is_fluid(k))
            || !op.inputs.keys().any(|k| !data().is_fluid(k))
        {
            continue;
        }
        // Direct transfers have a separate rate constraint per machine.
        let xs = block
            .cell
            .services
            .iter()
            .filter(|g| g.step == block.cell.step)
            .flat_map(|g| g.centers.iter().map(|p| p.0));
        let count = xs.clone().count() as i32;
        if count < 2 {
            continue;
        }
        let size = data().machines[&op.machine].size;
        let span = xs.clone().max().unwrap() - xs.min().unwrap() + size;
        let slack = span - count * size;
        if slack > 0 {
            let group = groups.entry(item).or_insert((0, 0., 0, 0));
            if slack > group.0 {
                *group = (slack, rate, block.cell.step, span);
            }
        }
    }
    let mut moves = Vec::new();
    for (item, (slack, rate, step, span)) in groups {
        let mut local = policy.for_item(job, item)?;
        if job
            .design
            .get("choices")
            .and_then(Value::as_array)
            .is_some_and(|cs| {
                cs.iter()
                    .any(|c| c[0] == *item && (c[1] == "seed" || c[1] == "direct"))
            })
        {
            continue;
        }
        let mut loose = local.clone();
        loose.direct = false;
        let Some(seeds) = rows::compact_fronts(job, plan, loose, step, item, rate, span) else {
            continue;
        };
        let mut variants = Vec::new();
        for seed in seeds {
            local.variant = seed;
            let mut edits = vec![json!([item, "seed", seed])];
            if contact::possible(plan, &local, step, item, rate) {
                edits.push(json!([item, "direct", false]));
            }
            variants.push(edits);
        }
        if !variants.is_empty() {
            moves.push((slack, variants));
        }
    }
    // Start with the cheapest shortest face on each affected row. The
    // subsequent alternatives vary one interface at a time in slack order.
    moves.sort_by_key(|v| std::cmp::Reverse(v.0));
    let mut alternatives = Vec::new();
    for rank in 0..moves.iter().map(|(_, v)| v.len()).max().unwrap_or(0) {
        for i in 0..moves.len() {
            if rank >= moves[i].1.len() {
                continue;
            }
            alternatives.push(
                moves
                    .iter()
                    .enumerate()
                    .flat_map(|(j, (_, variants))| {
                        variants[if i == j { rank } else { 0 }].iter().cloned()
                    })
                    .collect(),
            );
            if rank == 0 {
                break;
            }
        }
    }
    if !job.design.contains_key("choices") {
        let paired = paired_edits(plan, &policy, &graph)?;
        if !paired.is_empty() && !alternatives.contains(&paired) {
            alternatives.insert(1.min(alternatives.len()), paired);
        }
    }
    Ok(alternatives)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_layer_lines_share_manifolds_and_transfer_intermediates() {
        let mut job = Job::parse(include_str!("../../research/lowtech/plates.json")).unwrap();
        job.design.insert("objective".into(), json!("cost"));
        job.design.insert("shared".into(), json!(true));
        let plan = crate::plan::for_layout(&job).unwrap();
        job.inserters
            .scope(|| {
                job.quality.build(job.modules, || {
                    crate::inserters::supply(&plan, || {
                        let g = lower(&job, &plan, 0)?;
                        let row = |recipe: &str| {
                            g.blocks
                                .iter()
                                .find(|b| {
                                    b.cell
                                        .services
                                        .iter()
                                        .any(|s| plan.processes[s.step].recipe == recipe)
                                })
                                .unwrap()
                        };
                        let refineries = &row("advanced-oil-processing").cell;
                        let mut facing = refineries
                            .board
                            .entities
                            .iter()
                            .filter(|e| e.name == "oil-refinery")
                            .collect::<Vec<_>>();
                        facing.sort_by_key(|e| e.pos.0);
                        assert_eq!(facing.len(), 9);
                        assert!(facing.windows(2).all(|pair| {
                            let (a, b) = (pair[0], pair[1]);
                            b.pos - a.pos == P(5, 0)
                                && (a.attrs["mirror"] == true) != (b.attrs["mirror"] == true)
                        }));
                        let plastic = &row("plastic-bar").cell;
                        assert_eq!(plastic.size.0, 3 * plastic.count as i32);
                        let gas = &plastic.board.pipes["petroleum-gas"];
                        assert!(gas.iter().all(|p| p.1 == gas[0].1));
                        assert_eq!(gas.len(), plastic.count * 3 - 4);
                        let chain = &row("processing-unit").cell;
                        assert_eq!(
                            chain
                                .services
                                .iter()
                                .map(|s| s.centers.len())
                                .collect::<Vec<_>>(),
                            [12, 8, 8]
                        );
                        assert_eq!(chain.board.tunnels.len(), 4);
                        assert!(!chain.inputs.iter().any(|f| matches!(
                            f.name.as_str(),
                            "copper-cable" | "electronic-circuit"
                        )));
                        assert_eq!(chain.board.pipes["sulfuric-acid"].len(), 32);
                        let circuits = &row("advanced-circuit").cell;
                        assert_eq!(circuits.services.len(), 2);
                        assert_eq!(circuits.outputs.len(), 2);
                        assert_eq!(circuits.inputs.len(), 4);
                        for key in ["electronic-circuit", "plastic-bar"] {
                            let f = circuits.inputs.iter().find(|f| f.name == key).unwrap();
                            assert_eq!(f.pin.p.1, 0);
                            assert!((f.rate - 9.25).abs() < EPS);
                        }
                        let shared = circuits.board.entities.iter().filter(|e| {
                            e.name == "long-handed-inserter" && e.pos.step(e.d, 2).1 == 0
                        });
                        assert_eq!(shared.count(), circuits.count);
                        let chemical = &row("chemical-science-pack").cell;
                        let iron = chemical
                            .inputs
                            .iter()
                            .find(|f| f.name == "iron-plate")
                            .unwrap();
                        assert!((iron.rate - 3.).abs() < EPS);
                        assert!(chemical.inputs.iter().all(|f| !matches!(
                            f.name.as_str(),
                            "pipe" | "iron-gear-wheel" | "engine-unit"
                        )));
                        let rates = |c: &Cell| {
                            c.services
                                .iter()
                                .map(|s| (plan.processes[s.step].recipe.as_str(), s.centers.len()))
                                .collect::<BTreeMap<_, _>>()
                        };
                        let stations = rates(chemical);
                        assert_eq!(stations["iron-gear-wheel"], 1);
                        assert_eq!(stations["pipe"], 2);
                        let electric = &row("electric-engine-unit").cell;
                        assert_eq!(
                            rates(electric)["engine-unit"],
                            rates(electric)["electric-engine-unit"]
                        );
                        assert_eq!(electric.board.pipes["lubricant"].len(), 10);
                        let rail = &row("rail").cell;
                        assert_eq!((rates(rail)["rail"], rates(rail)["iron-stick"]), (3, 2));
                        assert!(!rail.inputs.iter().any(|f| f.name == "iron-stick"));
                        let shells = &row("piercing-rounds-magazine").cell;
                        assert_eq!(
                            (
                                rates(shells)["piercing-rounds-magazine"],
                                rates(shells)["firearm-magazine"]
                            ),
                            (2, 1)
                        );
                        assert!(shells.board.tunnels.is_empty());
                        assert_eq!(crate::fabric::express_lane_capacity("iron-plate"), 3.75);
                        Ok(())
                    })
                })
            })
            .unwrap();
    }

    #[test]
    fn opposing_suppliers_share_stock_and_put_products_on_distinct_lanes() {
        let mut job = Job::parse(include_str!("../../research/lowtech/plates.json")).unwrap();
        job.design.insert("objective".into(), json!("cost"));
        job.design.insert("shared".into(), json!(true));
        job.design.insert("facing_suppliers".into(), json!(true));
        let plan = crate::plan::for_layout(&job).unwrap();
        job.inserters
            .scope(|| {
                job.quality.build(job.modules, || {
                    crate::inserters::supply(&plan, || {
                        let g = lower(&job, &plan, 0)?;
                        g.audit(&plan)?;
                        for recipe in ["chemical-science-pack", "electric-engine-unit"] {
                            let c = &g
                                .blocks
                                .iter()
                                .find(|b| b.details["item"] == recipe)
                                .unwrap()
                                .cell;
                            let iron = c.inputs.iter().find(|f| f.name == "iron-plate").unwrap();
                            let mut stock = BTreeSet::new();
                            let mut drops = BTreeSet::new();
                            for hand in c
                                .board
                                .entities
                                .iter()
                                .filter(|e| e.name.ends_with("inserter"))
                            {
                                let reach = if hand.name == crate::inserters::LONG {
                                    2
                                } else {
                                    1
                                };
                                let take = hand.pos.step(hand.d, reach);
                                let give = hand.pos.step(hand.d, -reach);
                                let Some(src) = c.board.get(take) else {
                                    continue;
                                };
                                let Some(dest) = c.board.get(give) else {
                                    continue;
                                };
                                if matches!(dest.recipe.as_str(), "iron-gear-wheel" | "pipe") {
                                    assert_eq!(take.1, iron.pin.p.1);
                                    assert!(src.cargo.iter().any(|k| k == "iron-plate"));
                                    stock.insert(dest.recipe.as_str());
                                }
                                if matches!(src.recipe.as_str(), "iron-gear-wheel" | "pipe") {
                                    assert_eq!(give.1, iron.pin.p.1 - 1);
                                    assert!(dest.cargo.contains(&src.recipe));
                                    drops.insert(hand.d);
                                }
                            }
                            assert_eq!(stock, BTreeSet::from(["pipe", "iron-gear-wheel"]));
                            assert_eq!(drops, BTreeSet::from([N, S]));
                        }
                        Ok(())
                    })
                })
            })
            .unwrap();
    }

    #[test]
    fn resizing_one_face_keeps_all_external_rates_and_every_sibling() {
        let mut job =
            Job::parse(include_str!("../../research/density/jobs/fluid-red.json")).unwrap();
        job.design.insert("shared".into(), json!(true));
        let plan = crate::plan::for_layout(&job).unwrap();
        let g = lower(&job, &plan, 0).unwrap();
        let (id, n) = g
            .blocks
            .iter()
            .enumerate()
            .find_map(|(i, b)| {
                let count = b.cell.count + 1;
                resized(&job, &plan, 0, b, count).map(|_| (i, count))
            })
            .unwrap();
        job.design.insert("machine_counts".into(), json!([[id, n]]));
        let revised = lower(&job, &plan, 0).unwrap();
        revised.audit(&plan).unwrap();
        assert_eq!(revised.blocks.len(), g.blocks.len());
        for (i, (a, b)) in g.blocks.iter().zip(revised.blocks.iter()).enumerate() {
            assert_eq!(a.cell.count + usize::from(i == id), b.cell.count);
            assert_eq!(a.cell.inputs.len(), b.cell.inputs.len());
            assert_eq!(a.full, b.full);
            for (u, v) in a.cell.inputs.iter().zip(&b.cell.inputs) {
                assert_eq!(u.name, v.name);
                assert!((u.rate - v.rate).abs() < EPS);
            }
        }
        for bad in [
            json!([[id, n], [id, n]]),
            json!([[id, 0]]),
            json!([[g.blocks.len(), 1]]),
        ] {
            job.design.insert("machine_counts".into(), bad);
            assert!(lower(&job, &plan, 0).is_err());
        }
    }

    #[test]
    fn paired_rows_protect_only_suppliers_exposed_to_a_lost_beacon() {
        let mut job = Job::parse(
            &json!({
                "surface":"fulgora","per_min":{"electromagnetic-science-pack":7200},
                "raw":["electrolyte","holmium-solution","battery","iron-plate","supercapacitor"],
                "buildings":{"accumulator":"electromagnetic-plant"},
                "speed_modules":{"accumulator":5},
                "design":{"towers":5,"shared":true}
            })
            .to_string(),
        )
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let choices = paired_rows(&job, &plan, 0).unwrap();
        assert_eq!(
            choices,
            vec![
                json!(["accumulator", "towers", 4]),
                json!(["electromagnetic-science-pack", "seed", 1])
            ]
        );
        assert!(row_moves(&job, &plan, 0).unwrap().contains(&choices));
        let explicit = vec![json!(["accumulator", "reserve", 0.1])];
        job.design.insert("choices".into(), json!(explicit));
        assert_eq!(paired_rows(&job, &plan, 0).unwrap(), explicit);
    }

    #[test]
    fn single_socket_pairs_share_a_feed_without_losing_the_close_packed_face() {
        let item = "electromagnetic-science-pack";
        let mut job = Job::parse(
            &json!({
                "surface":"fulgora", "per_min":{(item):7200},
                "raw":["accumulator","supercapacitor","electrolyte","holmium-solution"],
                "design":{"towers":5,"seed":0}
            })
            .to_string(),
        )
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let geometry = |job: &Job| {
            let g = lower(job, &plan, 0).unwrap();
            let row = g.blocks.iter().find(|b| b.kind == "row").unwrap();
            let centers = &row.cell.services[0].centers;
            let taps = row
                .cell
                .board
                .faces
                .iter()
                .map(|f| f.0)
                .collect::<BTreeSet<_>>();
            (
                centers.len(),
                centers.last().unwrap().0 - centers[0].0,
                taps.len(),
            )
        };
        let (n, span, taps) = geometry(&job);
        assert!(n > 1);
        assert_eq!((span, taps), (7 * (n as i32 - 1), 2 * n));
        let alternatives = row_moves(&job, &plan, 0).unwrap();
        job.design
            .insert("choices".into(), json!([[item, "seed", 1]]));
        let shared = geometry(&job);
        assert_eq!(shared, (n, 5 * (n as i32 - 1), n + 1));
        let faces = alternatives
            .into_iter()
            .map(|edits| {
                job.design.insert("choices".into(), json!(edits));
                geometry(&job)
            })
            .collect::<Vec<_>>();
        assert!(faces.contains(&shared), "{faces:?}");
        assert!(faces.contains(&(n, 4 * (n as i32 - 1), 2 * n)), "{faces:?}");
    }

    #[test]
    fn fluid_output_rows_keep_each_inlet_on_one_side_of_a_shared_outlet() {
        let mut job = Job::parse(
            &json!({
                "surface":"fulgora","per_min":{"electrolyte":120000},
                "raw":["heavy-oil","holmium-solution","stone"],
                "design":{"towers":5,"seed":0}
            })
            .to_string(),
        )
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let alternatives = row_moves(&job, &plan, 0).unwrap();
        assert!(!alternatives.is_empty());
        job.design
            .insert("choices".into(), json!([["electrolyte", "seed", 1]]));
        let g = lower(&job, &plan, 0).unwrap();
        let row = g.blocks.iter().find(|b| b.kind == "row").unwrap();
        let centers = &row.cell.services[0].centers;
        assert!(centers.len() > 1 && centers.windows(2).all(|p| p[1] - p[0] == P(4, 0)));
        let b = &row.cell.board;
        assert_eq!(b.pipes["electrolyte"].len(), 1);
        for side in [N, S] {
            let streams = b
                .faces
                .iter()
                .filter(|f| f.1 == side)
                .map(|f| &f.2)
                .collect::<Vec<_>>();
            assert_eq!(streams.len(), centers.len());
            assert!(streams.windows(2).all(|w| w[0] == w[1]));
        }
        assert!(row_moves(&job, &plan, 0).unwrap().is_empty());
    }

    #[test]
    fn mixed_rows_explore_shorter_faces_without_overwriting_local_choices() {
        for (item, ingredients) in [
            ("rocket-fuel", vec!["solid-fuel", "light-oil"]),
            (
                "low-density-structure",
                vec!["plastic-bar", "molten-iron", "molten-copper"],
            ),
        ] {
            let mut job = Job::parse(
                &json!({
                    "per_min":{(item):7200},"raw":ingredients,
                    "design":{"shared":true,"seed":0,"towers":7,"objective":"area"}
                })
                .to_string(),
            )
            .unwrap();
            let plan = crate::plan::for_layout(&job).unwrap();
            let spans = |job: &Job| {
                let graph = lower(job, &plan, 0).unwrap();
                graph
                    .blocks
                    .iter()
                    .filter(|b| b.cell.outputs.iter().any(|p| p.name == item))
                    .flat_map(|b| b.cell.services.iter().filter(|s| s.step == b.cell.step))
                    .map(|s| {
                        (
                            s.centers.last().unwrap().0 - s.centers[0].0,
                            (s.centers.len() as i32 - 1)
                                * data().machines[&plan.processes[s.step].machine].size,
                        )
                    })
                    .collect::<Vec<_>>()
            };
            let wide = spans(&job);
            assert!(wide.iter().any(|(a, b)| a > b), "{item} {wide:?}");
            let moves = row_moves(&job, &plan, 0).unwrap();
            assert!(!moves.is_empty(), "{item}");
            job.design.insert("choices".into(), json!(moves[0]));
            let compact = spans(&job);
            assert!(
                !compact.is_empty() && compact.iter().all(|(a, b)| a == b),
                "{item} {compact:?}"
            );
            assert!(row_moves(&job, &plan, 0).unwrap().is_empty());
            job.design
                .insert("choices".into(), json!([[item, "seed", 0]]));
            assert!(row_moves(&job, &plan, 0).unwrap().is_empty());
        }
    }

    #[test]
    fn local_geometry_selection_leaves_other_work_faces_unchanged() {
        let mut job = Job::default();
        job.design
            .insert("choices".into(), json!([["copper-cable", "seed", 4]]));
        let policy = Policy::new(&job, 11).unwrap();
        assert_eq!(policy.for_item(&job, "copper-cable").unwrap().variant, 4);
        assert_eq!(
            policy.for_item(&job, "iron-gear-wheel").unwrap().variant,
            11
        );
    }

    #[test]
    fn local_topology_choices_do_not_change_neighboring_products() {
        let mut job = Job::parse(include_str!("../../examples/science.json")).unwrap();
        job.design = serde_json::from_value(json!({
            "bridge":8, "feed_mode":"forward", "recessed_feeds":false,
            "choices":[["utility-science-pack","bridge",0]]
        }))
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let g = lower(&job, &plan, 0).unwrap();
        let bridging = g
            .blocks
            .iter()
            .filter(|b| b.details["bridge"].is_number())
            .collect::<Vec<_>>();
        assert_eq!(bridging.len(), 2);
        for block in bridging {
            assert_eq!(block.kind, "row");
            assert_eq!(block.details["item"], "chemical-science-pack");
            assert_eq!(block.details["bridge"], 7);
            assert_eq!(block.details["centers"].as_array().unwrap().len(), 14);
            assert_eq!(block.cell.inputs[0].name, "pipe");
            assert_eq!(block.cell.inputs[1].name, "advanced-circuit");
        }
        let fan = g.blocks.iter().find(|b| b.kind == "fan").unwrap();
        assert_ne!(fan.cell.inputs[0].pin.p, fan.cell.inputs[1].pin.p);
        assert!(fan.cell.inputs[..2].iter().all(|f| f.pin.d == E));
        let p = Policy::new(&job, 0).unwrap();
        assert_eq!(p.for_item(&job, "utility-science-pack").unwrap().bridge, 0);
        assert_eq!(p.for_item(&job, "chemical-science-pack").unwrap().bridge, 8);
        job.design.get_mut("choices").unwrap()[0][2] = json!(-1);
        assert!(p.for_item(&job, "utility-science-pack").is_err());
    }

    #[test]
    fn multiple_recipes_supply_their_planned_shares() {
        let job = Job::parse(include_str!("../../examples/rocket-supplies.json")).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let sources: Vec<_> = providers(&plan, "solid-fuel").collect();
        assert_eq!(sources.len(), 2);
        for trial in 0..2 {
            let g = lower(&job, &plan, trial).unwrap();
            for &step in &sources {
                let actual: f64 = g
                    .blocks
                    .iter()
                    .flat_map(|b| &b.cell.services)
                    .filter(|s| s.step == step)
                    .map(|s| s.required)
                    .sum();
                assert!((actual - plan.processes[step].runs_s).abs() < EPS);
            }
            assert_eq!(g.blocks.iter().filter(|b| b.kind == "goal").count(), 3);
        }
    }

    #[test]
    fn imports_and_local_producers_share_consumer_lanes() {
        let job = Job::parse(
            &json!({
                "planner": "auto",
                "objective": "inputs",
                "per_min": {"iron-gear-wheel": 7200},
                "raw": ["iron-ore", "iron-plate"],
                "recipes": {"iron-plate": "iron-plate"},
                "input_limits_s": {"iron-plate": 40},
                "input_prices": {"iron-ore": 10, "iron-plate": 1}
            })
            .to_string(),
        )
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        assert!((plan.inputs_s["iron-plate"] - 40.).abs() < EPS);
        for trial in 0..2 {
            let g = lower(&job, &plan, trial).unwrap();
            let imported: f64 = g
                .external
                .iter()
                .map(|&port| g.sink(port))
                .filter(|f| f.name == "iron-plate")
                .map(|f| f.rate)
                .sum();
            assert!((imported - 40.).abs() < EPS);
            let mixed = g
                .blocks
                .iter()
                .find(|b| b.details["provider"].is_u64())
                .unwrap();
            assert_eq!(mixed.kind, "join");
            let i = mixed.details["provider"].as_u64().unwrap() as usize;
            assert!(mixed.cell.inputs[i].rate >= mixed.cell.inputs[1 - i].rate);
            let step = providers(&plan, "iron-plate").next().unwrap();
            let produced: f64 = g
                .blocks
                .iter()
                .flat_map(|b| &b.cell.services)
                .filter(|s| s.step == step)
                .map(|s| s.required)
                .sum();
            assert!((produced - plan.processes[step].runs_s).abs() < EPS);
        }
    }

    #[test]
    fn contested_supply_admits_the_local_share_on_either_side() -> Answer<()> {
        for port in 0..2 {
            for (rates, peer, alternate) in [
                ([32., 48.], "iron-plate", true),
                ([40., 40.], "iron-plate", true),
                ([41., 39.], "iron-plate", false),
                ([32., 48.], "steel-plate", false),
            ] {
                let mut inputs = rates;
                inputs.swap(0, port);
                let mut graph = Graph::default();
                let mut merger = junction("iron-plate", &inputs, false)?;
                merger.details["provider"] = json!(1 - port);
                graph.blocks.push(merger);
                graph.blocks.push(junction(peer, &[20.], false)?);
                graph.external = vec![Endpoint { owner: 0, port }, Endpoint { owner: 1, port: 0 }];
                distribute_recovered_inputs(&mut graph);
                let details = &graph.blocks[0].details;
                assert_eq!(details["provider"], port);
                assert_eq!(details["alternate_inputs"] == true, alternate);
            }
        }
        Ok(())
    }

    #[test]
    fn recovered_stock_and_local_producers_can_exchange_the_residual_draw() -> Answer<()> {
        let job = Job::parse(
            &json!({
                "planner":"auto", "objective":"inputs",
                "per_min":{"iron-gear-wheel":7200},
                "raw":["iron-ore","iron-plate"],
                "recipes":{"iron-plate":"iron-plate"},
                "input_limits_s":{"iron-plate":97},
                "input_prices":{"iron-ore":10,"iron-plate":1}
            })
            .to_string(),
        )?;
        let plan = crate::plan::for_layout(&job)?;
        assert!((plan.inputs_s["iron-plate"] - 97.).abs() < EPS);
        for trial in 0..2 {
            let graph = unfed(&job, &plan, trial)?;
            let recovered = graph
                .external
                .iter()
                .filter(|&&p| graph.sink(p).name == "iron-plate")
                .copied()
                .collect::<Vec<_>>();
            let mixed = recovered
                .iter()
                .find(|p| graph.blocks[p.owner].details["provider"].is_u64())
                .unwrap();
            assert_eq!(mixed.port, trial);
            assert_eq!(graph.blocks[mixed.owner].details["provider"],json!(mixed.port));
            assert!((recovered.iter().map(|&p| graph.sink(p).rate).sum::<f64>() - 97.).abs() < EPS);
        }
        Ok(())
    }

    #[test]
    fn common_belt_keeps_intra_recipe_demand_upstream() -> Answer<()> {
        let mut cfg:Value=serde_json::from_str(include_str!("../../examples/circuit-bus.json")).unwrap();
        cfg["per_min"]=json!({"electronic-circuit":120,"advanced-circuit":60});
        cfg["beacons"]=json!(false);
        cfg["machine_modules"]=json!(false);
        cfg["design"]=json!({"shared":true,"assembly":[{"rows":[
            ["electronic-circuit",0],["advanced-circuit",0]
        ]}]});
        let job=Job::parse(&cfg.to_string())?;
        let plan=crate::plan::for_layout(&job)?;
        job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(&job,&plan,||{
            let g=lower(&job,&plan,0)?;
            assert!(g.edges.iter().all(|(a,b)|a.owner!=b.owner));
            let row=g.blocks.iter().find(|b|b.kind=="assembly").unwrap();
            assert!(row.cell.board.entities.iter().any(|e|e.size==P(4,4)));
            assert_eq!(row.cell.outputs.len(),2);
            assert!(row.cell.inputs.iter().any(|i|i.name=="electronic-circuit"));
            for (i,op) in plan.processes.iter().enumerate(){
                let used=g.blocks.iter().flat_map(|b|&b.cell.services).filter(|s|s.step==i)
                    .map(|s|s.required).sum::<f64>();
                assert!((op.runs_s-used).abs()<EPS,"{} {used} vs {}",op.recipe,op.runs_s);
            }
            Ok(())
        })))
    }

    #[test]
    fn conserved_graph_for_mixed_production() {
        let mut job = Job::parse(include_str!("../../examples/science.json")).unwrap();
        job.constraints.insert("switches".into(), json!(false));
        let plan = crate::plan::for_layout(&job).unwrap();
        let g = lower(&job, &plan, 0).unwrap();
        let mut counts = BTreeMap::new();
        for b in &g.blocks {
            *counts.entry(b.kind).or_insert(0) += 1;
        }

        assert_eq!(counts["goal"], plan.outputs_s.len());
        assert!(g.blocks.iter().any(|b| b.cell.services.len() > 1));
        assert!(g
            .blocks
            .iter()
            .any(|b| b.cell.outputs.len() > 1 && b.kind != "fork"));
        for (step, op) in plan.processes.iter().enumerate() {
            let load = g
                .blocks
                .iter()
                .flat_map(|b| &b.cell.services)
                .filter(|s| s.step == step)
                .map(|s| s.required)
                .sum::<f64>();
            assert!(
                (op.runs_s - load).abs() < EPS,
                "{} {load} vs {}",
                op.recipe,
                op.runs_s
            );
        }
    }
}
