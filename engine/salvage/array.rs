//! Parallel recycler pairs eject onto opposite lanes. Commodity collectors
//! expose product pins toward their consumers.

use super::{
    distribution::{Sinks, Split},
    junction::{collect, east, rise, tap},
    packing::{self, Block},
    production::{Branch, Network},
    rack::Rack,
    sorting::{self, Mode, Outlet, Sorter},
};
use crate::{
    board::*,
    catalog::{Map, Rates},
    plan::{Answer, Job, Process},
};
use serde_json::json;

mod columns;
mod contacts;
mod warehouse;
pub(crate) use columns::{proposals, validate_columns};
pub(super) use columns::balance;

struct Shape {
    banks: i32,
    rows: i32,
    body: i32,
    detached: bool,
    beacons: usize,
    pass: usize,
    trial: usize,
    shape_height: i32,
}

pub(super) struct Plant<'a> {
    pub net: Network<'a>,
    pub rows: i32,
    pub inlets: i32,
    pub(super) pitch: i32,
    pub beacons: usize,
    pub faces: usize,
    returns: Vec<super::distribution::Blend>,
    take: Vec<Option<String>>,
    pickup: Vec<bool>,
    extract_primary: bool,
    pub branches: Vec<Branch>,
    blocks: Vec<Block>,
    column_groups: Vec<Vec<usize>>,
    column_head: std::cell::OnceCell<(Rack, Vec<P>,i32)>,
    routed_columns: std::cell::RefCell<std::collections::BTreeMap<Vec<(i32,String)>,Answer<Rack>>>,
    pub rack: Rack,
    retry_bands: Vec<i32>,
    pub draw_limits: Map<std::ops::RangeInclusive<f64>>,
    sinks: Sinks,
    compact: bool,
    sorters: std::collections::BTreeMap<Vec<usize>, Outlet>,
    common: Option<Outlet>,
    taps: Vec<Option<Sorter>>,
    detached: bool,
}

fn products(op: &Process, rate: f64) -> Rates {
    op.outputs
        .iter()
        .map(|(k, q)| (k.clone(), q * rate))
        .collect()
}

impl<'a> Plant<'a> {
    pub(super) fn separations(&self) -> Vec<sorting::branches::Choice> {
        sorting::branches::choices(&self.sorters, &self.net, &self.branches, self.column_groups.len())
    }

    pub(super) fn collectors(&self) -> Vec<sorting::branches::Choice> {
        sorting::branches::collectors(&self.sorters, self.column_groups.len())
    }

    pub fn new(
        job: &Job,
        net: Network<'a>,
        graph: &crate::synthesis::Graph,
        trial: usize,
    ) -> Answer<Self> {
        Self::create(job, net, graph, trial, false)
    }

    pub fn create(
        job: &Job,
        net: Network<'a>,
        graph: &crate::synthesis::Graph,
        trial: usize,
        detached: bool,
    ) -> Answer<Self> {
        if job.floor.get("recovery_storage").is_some_and(|v|v=="silo") {
            return Self::shared(job,net,trial,detached);
        }
        if let Some(raw) = job.floor.get("recovery_columns") {
            let shape = columns::shape(raw, job, &net, trial, detached)?;
            return Self::build(job, net, shape);
        }
        let beacons = if job.beacons { 2 } else { 0 };
        let faces = net.faces(beacons, job);
        let take = net.machine_rate(beacons) * faces as f64;
        let capacity = take * job.utilization.min(0.95);
        let total = (net.root.runs_s / capacity).ceil().max(1.);
        let mut banks = 1.;
        let headroom = job.utilization.min(0.93);
        for (_, op) in &net.branches {
            let rate = super::production::branch_rate(op);
            banks = f64::max(banks, (op.runs_s / (rate * headroom)).ceil());
        }
        if !total.is_finite()
            || total + net.branches.len() as f64 * banks > crate::fabric::GRID_TILES as f64 / 8.
        {
            return Err("回收机占地超出可用布局网格".into());
        }
        let mut bounds = Board::default();
        if faces == 2 {
            super::stacks::paired(&mut bounds, P(0, 0), net.root, net.feed, beacons)?;
        } else {
            super::stacks::discharge(&mut bounds, P(0, 0), net.root, net.feed, beacons, None)?;
        }
        let (lower, upper) = bounds.bounds();
        let body = upper.1 - lower.1;
        super::stacks::support(&mut bounds, net.root, beacons)?;
        let (lo, hi) = bounds.bounds();
        let mut choices = super::shape::rank(job, &net, graph, total as i32, banks as i32, hi - lo);
        if let Some(rows) = job.floor.get("recovery_rows").and_then(|v| v.as_i64()) {
            choices.retain(|&(_, n)| i64::from(n) == rows);
        }
        let branch = crate::search::branch_index(trial);
        let mut failure = None;
        for step in 0..choices.len() {
            crate::progress::step("排布回收阵列", step + 1, choices.len());
            let (banks, rows) = choices[(branch + step) % choices.len()];
            let shape = Shape {
                banks,
                rows,
                body,
                detached,
                beacons,
                pass: branch / choices.len(),
                trial,
                shape_height: hi.1 - lo.1,
            };
            match Self::build(job, net.clone(), shape) {
                Ok(mut plant) => {
                    plant.choose_band(job)?;
                    return Ok(plant)
                },
                Err(e) => {
                    failure.get_or_insert(e);
                }
            }
        }
        Err(failure.unwrap_or_else(|| "没有可用的回收阵列尺寸".into()))
    }

    fn build(job: &Job, net: Network<'a>, shape: Shape) -> Answer<Self> {
        let Shape {
            banks,
            rows,
            body,
            detached,
            beacons,
            pass,
            trial,
            shape_height,
        } = shape;
        let columns = job.floor.contains_key("recovery_columns");
        let shared = job.floor.get("recovery_storage").is_some_and(|v|v=="silo");
        let faces = if columns { 1 } else { net.faces(beacons, job) };
        let take = if shared {
            super::production::pickups(net.root,beacons,3).rate
        } else if columns {
            columns::pair_rate(&net, beacons, rows)
        } else {
            net.machine_rate(beacons) * faces as f64
        };
        let capacity = take * job.utilization.min(0.95);
        let headroom = job.utilization.min(0.93);
        let mut branches = Vec::new();
        let mut returns = net
            .branches
            .iter()
            .map(|&(_, op)| products(op, super::production::branch_rate(op)))
            .collect::<Vec<_>>();
        let first = products(net.root, take);
        let mode = Mode::select(job);
        let merged = columns || rows == 2
            && mode.mixed()
            && first.values().sum::<f64>() <= super::production::lane_rate() + crate::plan::EPS;
        let collectors = if merged { 1 } else { rows };
        let streaming = mode != Mode::Arms && collectors == 1;
        let sorted_hands = job.floor.get("recovery_contacts").is_some_and(|v|v=="hybrid" || v=="pickup");
        let sparse_faces=shared && job.floor.get("recovery_contacts").is_some_and(|v|v=="hybrid");
        let mut withdrawals=Vec::new();
        let mut pickup=Vec::new();
        let mut secondary = Vec::new();
        let mut taps = Vec::new();
        let inlets = if job.floor.get("recovery_columns").is_some_and(|s| s["independent"] == true) {
            2 * banks
        } else if !columns && !shared {
            net.manifold_inlets(job, rows, banks, take)
        } else {
            net.inlets(job, if columns { 2 } else { rows }, banks)
        };
        let per_bank = if inlets == net.input_belts() {
            net.bank_capacity(take, rows, banks)
        } else {
            (f64::from(inlets) * crate::catalog::data().belt_rate(net.feed) / f64::from(banks))
                .min(take * f64::from(rows))
        };
        let utilization = (capacity / take).min(per_bank / (take * f64::from(rows)));
        let mut mixed_headroom = true;
        let mut active = vec![Vec::new(); banks as usize];
        let mut draw_limits = Map::new();
        let mut target = vec![Rates::new(); banks as usize];
        for (i, (&(feed, op), rates)) in net.branches.iter().zip(&mut returns).enumerate() {
            let (k, amount) = op.outputs.first_key_value().unwrap();
            let supply = net.root.outputs[feed] * per_bank;
            let cap = (rates[k] / amount).min(supply);
            let draw = net.branch_draw(feed, op);
            let n = (op.runs_s / (cap * headroom)).max(draw / (supply * headroom)).ceil().max(1.) as usize;
            if n > active.len() {
                return Err(format!("回收支路的取料上限不足 · {feed}"));
            }
            let n = if sparse_faces {
                // Independent outlets need both enough feed and enough discharge capacity.
                if op.outputs.len() == 1 {
                    // Local converters follow the inlet gate of their own
                    // station. Reserve a second origin for a paused draw.
                    let outlets = (op.runs_s * amount / contacts::single_capacity(k)).ceil() as usize;
                    n.max(outlets).saturating_add(1).min(active.len())
                } else {
                    (n..=active.len()).min_by_key(|&count| {
                        let each=Branch::size(op,op.runs_s/(count as f64*headroom));
                        (count*each.sides,count)
                    }).unwrap_or(n)
                }
            } else if shared {
                active.len()
            } else if super::production::unstacked() {
                net.collectors(
                    feed,
                    op,
                    n..=active.len(),
                    per_bank,
                    job.seconds.max(1) as f64,
                )
            } else if op.outputs.len() == 1 {
                active.len()
            } else {
                n
            };
            let nominal = op.runs_s / n as f64;
            // A shared belt can lose part of a batch to the terminal sink.
            // Retain dedicated separation for branches needing nearly every item.
            mixed_headroom &= draw / n as f64 <= supply * super::distribution::MIN_DRAW;
            let branch = Branch::size(op, nominal / headroom);
            let cap = branch.rate.min(supply);
            branches.push(branch);
            let mut outlet = Sorter::default();
            let mut steady = Rates::new();
            let incoming = net.root.outputs[feed] * net.root.runs_s / f64::from(banks);
            let detached_branch = detached || columns || net.factory.inputs_s.contains_key(feed);
            let take = (sorted_hands && detached_branch)
                .then(||contacts::take_product(op,&net.factory.inputs_s,n,branch)).flatten();
            let isolated = sorted_hands && op.outputs.len()==1 && !super::production::unstacked()
                && nominal * amount <= branch.sides as f64 * contacts::single_capacity(k) * headroom;
            pickup.push(isolated);
            withdrawals.push(take.cloned());
            // A receiver may block even when the recycler has spare crafting
            // capacity. Only an independently drained branch may own the
            // entire incoming stream at a filtered splitter.
            let full = !net.factory.inputs_s.contains_key(feed) && take.is_none() && streaming
                && mode.mixed()
                && op.outputs.len() > 1
                && branch.rate * headroom >= first[feed] * f64::from(rows);
            let processed = if full { incoming.min(cap) } else { nominal };
            let supply_limited = sparse_faces && take.is_none()
                && job.floor.get("recovery_sort").is_some_and(|v|v=="mixed")
                && net.root.outputs[feed] * net.root.runs_s > draw + crate::plan::EPS;
            let limiting = supply_limited.then(||sorting::limiting_product(
                &op.outputs, op.runs_s, &net.factory.inputs_s)).flatten();
            for (item, q) in rates.iter_mut() {
                let available = cap * op.outputs[item];
                let demand = net.factory.inputs_s.get(item).copied().unwrap_or_default() / n as f64;
                if demand > 0. {
                    outlet.add(if limiting.is_some(){Mode::Filters}else{mode},
                        item,available,demand,limiting==Some(item));
                }
                *q = available - 0.9 * demand.min(available);
                steady.insert(
                    item.clone(),
                    (processed * op.outputs[item] - demand).max(0.),
                );
            }
            let steady: &Rates = if super::production::unstacked() || shared {
                &steady
            } else {
                rates
            };
            let mut residue=super::distribution::Blend::new(rates, steady);
            if let Some(selected)=take.or(limiting) {
                residue.peak.remove(selected);
                residue.available.remove(selected);
            }
            secondary.push(residue);
            taps.push((limiting.is_some() || mode != Mode::Arms && op.outputs.len() > 1).then_some(outlet));
            if op.outputs.len() == 1 {
                let low = nominal * super::distribution::MIN_DRAW;
                let high = cap * headroom;
                draw_limits.insert(k.clone(), low * amount..=high * amount);
            }
            let mut candidates = (0..active.len()).collect::<Vec<_>>();
            candidates.sort_by_key(|&a| (active[a].len(), std::cmp::Reverse(a)));
            for id in candidates.into_iter().take(n) {
                active[id].push(i);
                target[id].insert(
                    feed.into(),
                    if take.is_some() || op.outputs.len() == 1 || net.factory.inputs_s.contains_key(feed) {
                        draw / n as f64
                    } else {
                        cap
                    },
                );
            }
        }
        // Allocate collector faces before sizing any sink. Reducing the number of
        // origins shifts a material to the local waste stream at the other origins.
        let restart = net.restart_inputs();
        let independent = sparse_faces && (job.floor.get("redundant_feeds").is_some_and(|v| v == true)
            || warehouse::needs_independent_draws(&net));
        let mut needed = net
            .direct
            .iter()
            .map(|k| {
                let supply = net.root.outputs[k] * per_bank;
                let need = net.factory.inputs_s[k];
                let n = (need / (supply * job.utilization.min(0.9)))
                    .ceil()
                    .clamp(1., banks as f64) as usize;
                let count = if sparse_faces {
                    // Every independently gated inventory must be able to
                    // supply the co-inputs that release its limiting output.
                    let origins = if independent && restart.contains(k) { banks as usize } else { 1 };
                    n.max(origins).max((need / contacts::single_capacity(k)).ceil() as usize).min(banks as usize)
                } else if shared {banks as usize} else {n};
                (count,k,need)
            })
            .collect::<Vec<_>>();
        needed.sort_by_key(|&(n, k, _)| (std::cmp::Reverse(n), k));
        for (n, k, q) in needed {
            let available = first[k] * rows as f64 * utilization;
            draw_limits.insert(
                k.clone(),
                super::distribution::draw_limits(q / n as f64, available),
            );
            let mut choices = (0..target.len()).collect::<Vec<_>>();
            choices.sort_by(|&i, &j| {
                let flow = |id: usize| target[id].keys().map(|key| first[key]).sum::<f64>();
                flow(i).total_cmp(&flow(j)).then(i.cmp(&j))
            });
            if sparse_faces && n<target.len() {
                choices.sort_by_key(|&i|(i==0,std::cmp::Reverse(i)));
            }
            for i in choices.into_iter().take(n) {
                target[i].insert(k.clone(), q / n as f64);
            }
        }
        let mut splits = active
            .iter()
            .zip(&target)
            .map(|(group, draw)| Split::plan(&net, &first, group, rows, draw, utilization))
            .collect::<Vec<_>>();
        // A mixed belt needs room for both discharges. Each secondary
        // filter unloads onto a single unstacked lane.
        let lane =
            crate::catalog::data().belts[crate::inserters::tiers().primary().key].speed * 240.;
        let filter_capacity = crate::inserters::throughput(BULK, "feed-filtered")
            .min(crate::inserters::throughput(BULK, "extract"))
            .min(lane)
            * headroom;
        let compact = super::production::unstacked()
            || (job.max_interface.is_some()
                || job.placement == crate::plan::PlacementMode::Adaptive)
                && trial % 3 != 2
                && mixed_headroom
                && rows == 1
                && first.values().sum::<f64>() <= crate::catalog::data().belt_rate(net.feed) / 2.
                && splits.iter().all(Option::is_some)
                && net.branches.iter().all(|(_, op)| {
                    op.outputs.len() == 1
                        || op
                            .outputs
                            .keys()
                            .filter_map(|k| net.factory.inputs_s.get(k))
                            .all(|&q| q <= filter_capacity)
                });
        if compact || splits.iter().any(Option::is_none) {
            draw_limits.clear();
        }
        let pitch = super::overflow::pitch_for_branch(body.max(banks), pass);
        let mut sinks = Sinks::with_pitch(pitch);
        if super::joint(job) && !super::production::unstacked() {
            sinks.guide(&net.factory.solver);
        }
        let fresh = products(net.root, net.root.runs_s / f64::from(banks * rows));
        let selection = if !shared && super::joint(job) && !compact {
            super::distribution::allocate(job, &net, &target, &first, rows, utilization, &mut sinks)
        } else {
            None
        };
        let pooled=job.floor.get("recovery_columns").filter(|s|s["common_output"]==true)
            .map(|s|columns::community(&net,s["dominant_output"]==true)).unwrap_or_default();
        let common = if !pooled.is_empty() {
            let rate=(f64::from(inlets)*crate::catalog::data().belt_rate(net.feed))
                .min(take*f64::from(rows*banks));
            let flow=|r:f64|pooled.iter().map(|k|(k.clone(),net.root.outputs[k]*r)).collect::<Rates>();
            let limit=flow(rate);
            if limit.values().sum::<f64>()>2.*super::production::lane_rate()+crate::plan::EPS {
                return Err("共用出料带超过双车道容量".into());
            }
            let mut line=Outlet::new(limit,flow(net.root.runs_s),true);
            for item in &pooled {
                if let Some(&draw)=net.factory.inputs_s.get(item) {
                    line.divert(mode,item,draw,false);
                } else if let Some((id,(_,op)))=net.branches.iter().enumerate().find(|(_,t)|t.0==item) {
                    if active.iter().filter(|g|g.contains(&id)).count()!=1 {
                        return Err("共用出料带需要可集中供料的回收支路".into());
                    }
                    line.divert(mode,item,op.runs_s,false);
                }
            }
            sinks.provision(&line.residue.peak,&line.residue.available,job)?;
            Some(line)
        } else { None };
        let mut sorters = std::collections::BTreeMap::new();
        if selection.is_none() && !shared {
            for ((group, split), sum) in active.iter().zip(&mut splits).zip(&target) {
                if let Some(c) = split.as_mut().filter(|_| !compact) {
                    let taps = c.direct.iter().filter(|k| c.protect.contains(*k)).count();
                    let projected = 11 + (c.direct.len() + group.len() - 1 + 3 * taps) as i32;
                    c.balance(&mut sinks, job, rows, &first, projected);
                    let mut draw = sum.clone();
                    for &i in group {
                        let (item, op) = net.branches[i];
                        let n = active.iter().filter(|g| g.contains(&i)).count();
                        draw.insert(item.into(), net.branch_draw(item, op) / n as f64);
                    }
                    c.provision(
                        &mut sinks,
                        job,
                        rows,
                        &fresh,
                        net.branches[c.target].0,
                        &draw,
                    )?;
                } else {
                    let peak = products(net.root, take * f64::from(rows / collectors));
                    let steady = if super::production::unstacked() {
                        products(net.root, net.root.runs_s / f64::from(banks * collectors))
                    } else {
                        peak.clone()
                    };
                    let mut outlet = Outlet::new(peak, steady, streaming);
                    if super::production::unstacked() || streaming {
                        for k in &pooled {
                            outlet.residue.peak.remove(k);
                            outlet.residue.available.remove(k);
                        }
                        for k in &net.direct {
                            if pooled.contains(k) {continue;}
                            let draw = net.factory.inputs_s[k] / f64::from(banks * collectors);
                            outlet.divert(mode, k, draw, false);
                        }
                        for &i in group.iter().rev() {
                            let (k, op) = net.branches[i];
                            if pooled.iter().any(|item|item==k) {continue;}
                            let n = active.iter().filter(|g| g.contains(&i)).count();
                            let drain = !net.factory.inputs_s.contains_key(k) && withdrawals[i].is_none() && op.outputs.len() > 1
                                && branches[i].rate * headroom >= first[k] * f64::from(rows);
                            outlet.divert(
                                mode,
                                k,
                                net.branch_draw(k, op) / (n as f64 * f64::from(collectors)),
                                drain,
                            );
                        }
                    }
                    let mix = &outlet.residue;
                    sinks.provision(&mix.peak, &mix.available, job)?;
                    sorters.insert(group.clone(), outlet);
                }
            }
        }
        for (i, (_, op)) in net.branches.iter().enumerate() {
            if op.outputs.len() > 1 {
                let mix = &secondary[i];
                sinks.provision(&mix.peak, &mix.available, job)?;
            }
        }
        let mut plant = Self {
            net,
            inlets,
            rows,
            pitch: 0,
            beacons,
            faces,
            returns: secondary,
            take:withdrawals,
            pickup,
            extract_primary: !super::production::unstacked() && job.floor.get("recovery_contacts").is_some_and(|v|v=="pickup"),
            branches,
            sinks,
            compact,
            sorters,
            common,
            taps,
            detached,
            blocks: Vec::new(),
            column_groups: Vec::new(),
            column_head:Default::default(),
            routed_columns:Default::default(),
            rack: Rack::default(),
            retry_bands: Vec::new(),
            draw_limits,
        };
        if shared {
            plant.stock_rack(job, &target,trial)?;
            return Ok(plant);
        }
        if columns {
            plant.stack_columns(job, &active)?;
            return Ok(plant);
        }
        let physical = shape_height
            .max(plant.sinks.height())
            .max(selection.as_ref().map_or(0, |s| s.max_height()));
        let mut err = String::new();
        let order = (0..active.len()).collect::<Vec<_>>();
        // A separate unobstructed track per remaining inlet supplies a
        // physical bound on row pitch when no underground passage fits.
        // A shared collector has one terminal bank between the two rows.
        // Its height constrains the outer envelope, not the inlet spacing.
        let sink_pitch = if merged { 0 } else { plant.sinks.height() };
        for pitch in body.max(sink_pitch).max(banks)..=physical + banks - 1 {
            plant.pitch = pitch;
            if let Some(plan) = &selection {
                let name = plant.net.feed;
                let Some((blocks, (rack, retry_bands))) = plan.realize(
                    pitch,
                    |group, split| {
                        split.materialize(&mut plant.sinks, job).ok()?;
                        let block = plant.bank(group, Some(split), N).ok()?;
                        let (lo, hi) = block.board.bounds();
                        Some((hi.0 - lo.0, block))
                    },
                    |blocks| {
                        if detached {
                            return Some((Rack::default(), Vec::new()));
                        }
                        Rack::pack(blocks, &order, rows, pitch, name)
                            .ok()
                            .or_else(|| Rack::reorder(blocks, rows, pitch, name))
                    },
                ) else {
                    err = "分拣、进料和余料设备在当前行距内无法同时布置".into();
                    continue;
                };
                plant.blocks = blocks;
                plant.retry_bands = retry_bands;
                plant.rack = rack;
                return Ok(plant);
            }
            plant.blocks = match active
                .iter()
                .zip(&splits)
                .map(|(group, split)| plant.bank(group, split.as_ref(), N))
                .collect::<Answer<_>>()
            {
                Ok(blocks) => blocks,
                Err(e) => {
                    err = e;
                    continue;
                }
            };
            if detached {
                return Ok(plant);
            }
            match Rack::pack(&plant.blocks, &order, rows, pitch, plant.net.feed) {
                Ok((rack, retry_bands)) => {
                    plant.retry_bands = retry_bands;
                    plant.rack = rack;
                    return Ok(plant);
                }
                Err(failure) => err = failure,
            }
        }
        Err(err)
    }
    pub(super) fn feed_capacity(&self, machines: usize) -> f64 {
        let pair = if self.rack.shared {
            super::production::pickups(self.net.root,self.beacons,3).rate
        } else if self.column_groups.is_empty() {
            self.net.machine_rate(self.beacons)
        } else {
            columns::pair_rate(&self.net, self.beacons, self.rows)
        };
        let supply = crate::catalog::data().belt_rate(self.net.feed) * f64::from(self.inlets);
        (pair * machines as f64 / 2.).min(supply)
    }

    pub fn arrange(&mut self, graph: &crate::synthesis::Graph, offsets: &[P], edge: i32) {
        if self.rack.shared {return;}
        use super::ordering::{self, Origin};
        let origins = self
            .blocks
            .iter()
            .map(|b| Origin {
                width: b.board.bounds().1 .0 + 1,
                exits: &b.exits,
            })
            .collect::<Vec<_>>();
        let order = ordering::arrange(&origins, graph, offsets, edge, self.rows);
        if order.iter().copied().eq(0..self.blocks.len()) {
            return;
        }
        if let Ok(rack) = Rack::in_band(
            &self.blocks,
            &order,
            self.rows,
            self.pitch,
            self.net.feed,
            self.rack.above,
        ) {
            self.rack = rack;
        }
    }
    pub(super) fn choose_band(&mut self,job:&Job)->Answer<()>{
        if let Some(band)=job.floor.get("recovery_band").and_then(|v|v.as_i64()).filter(|_| !self.detached){
            let band=i32::try_from(band).map_err(|_|"进料带编号超出范围")?;
            if !(0..self.pitch).contains(&band){return Err("进料带编号超出行距".into())}
            let order=(0..self.blocks.len()).collect::<Vec<_>>();
            self.rack=Rack::in_band(&self.blocks,&order,self.rows,self.pitch,self.net.feed,band)?;
            self.retry_bands.clear();
        }
        Ok(())
    }

    pub(super) fn feed_state(&self)->(Rack,Vec<i32>){
        (self.rack.clone(),self.retry_bands.clone())
    }

    pub(super) fn reset_feed(&mut self,initial:&(Rack,Vec<i32>)){
        self.rack.clone_from(&initial.0);
        self.retry_bands.clone_from(&initial.1);
    }

    pub fn retry_feed(&mut self) -> bool {
        let order = (0..self.blocks.len()).collect::<Vec<_>>();
        while let Some(above) = self.retry_bands.pop() {
            if let Ok(rack) = Rack::in_band(
                &self.blocks,
                &order,
                self.rows,
                self.pitch,
                self.net.feed,
                above,
            ) {
                self.rack = rack;
                return true;
            }
        }
        false
    }
    pub fn sources(&self) -> crate::placement::Sources {
        let (lo, hi) = self.rack.board.bounds();
        let mut outlets = crate::placement::Sources {
            size: P(self.rack.width, hi.1 - lo.1 + 1),
            ..Default::default()
        };
        for (item, points) in &self.rack.ports {
            outlets.ports.insert(
                item.clone(),
                points
                    .iter()
                    .map(|p| {
                        let d=if self.rack.shared{self.rack.board.get(*p).map_or(N,|e|e.d)}else{N};
                        Pin::new(P(p.0 - self.rack.width - 1, p.1 - lo.1 + 1), d)
                    })
                    .collect(),
            );
        }
        outlets
    }
    fn bank(&self, group: &[usize], split: Option<&Split>, d: u8) -> Answer<Block> {
        let mut unit = Block::default();
        let b = &mut unit.board;
        let start = P(0, 0);
        let net = &self.net;
        let sign = if d == N { 1 } else { -1 };
        let mut output = Map::<P>::new();
        let discharge_pair = if self.extract_primary { super::stacks::extract } else { super::stacks::discharge };
        if let Some(c) = split.filter(|_| !self.compact) {
            let mut last: Option<P> = None;
            let mut crossings = Vec::new();
            let high = net.branches[c.target].0;
            for row in (0..self.rows).rev() {
                let base = start.step(d ^ 2, row * self.pitch);
                let q = base + P(11, 0);
                let outlet = q.step(d, 3);
                let discharge = discharge_pair(
                    b,
                    base,
                    net.root,
                    net.feed,
                    self.beacons,
                    Some((&c.owners, outlet.step(d, 1))),
                )?;
                crossings.extend(discharge.crossings);
                let mix = &c.discharges[row as usize];
                self.sinks
                    .install(b, discharge.end, &mix.peak, &mix.available)?;
                let turn = base + P(9, 0);
                b.belt(turn, d)?;
                b.underground(turn.step(d, 1), turn.step(d, 6), d, 1)?;
                b.add(
                    super::junction::SPLITTER,
                    q + P(0, i32::from(d == S)),
                    E,
                    json!({"output_priority":if d==N{"left"}else{"right"}}),
                )?;
                let next = q + P(1, 0);
                b.belt(next.step(d, 1), d)?;
                if let Some(lo) = output.insert(high.into(), outlet) {
                    rise(b, lo.step(d, 1), q.1 + sign * 2, high, d)?;
                    b.underground(q.step(d ^ 2, 1), q.step(d, 2), d, 1)?;
                    b.belt(next.step(d, 2), d)?;
                    b.belt(next.step(d, 3), W)?;
                    b.belt(outlet, d)?;
                } else {
                    b.belt(next.step(d, 2), W)?;
                    b.belt(q.step(d, 2), d)?;
                    b.belt(outlet, d)?;
                }
                b.tag(outlet, high);
                let join = base + P(10, -7 * sign);
                if let Some(low) = last {
                    rise(b, low.step(d, 1), join.1 + sign, "", d)?;
                    b.add(
                        super::junction::SPLITTER,
                        join,
                        d,
                        json!({"output_priority":if d==N{"right"}else{"left"}}),
                    )?;
                } else {
                    b.belt(join - P(1, 0), E)?;
                    b.belt(join, d)?;
                }
                last = Some(join);
            }
            // Lay the waste runs once the vertical collectors have claimed
            // their ground turns and mouths.
            for (from, length) in crossings {
                super::junction::track(b, from, length, "", E)?;
            }
            let mut header = Board::default();
            let mut ports = Map::<P>::new();
            let join = last.ok_or("回收列缺少汇流端口")?;
            let mut x = join.0 + 1;
            header.belt(P(join.0, 0), E)?;
            for k in c.direct.iter().map(String::as_str).chain(
                group
                    .iter()
                    .rev()
                    .filter(|&&i| i != c.target)
                    .map(|&i| net.branches[i].0),
            ) {
                if c.protect.contains(k) && net.factory.inputs_s.contains_key(k) {
                    ports.insert(k.to_string(), tap(&mut header, P(x, 0), k, d)?);
                    x += 4;
                } else {
                    header.belt(P(x, 0), E)?;
                    ports.insert(k.to_string(), collect(&mut header, P(x, 0), k, d)?);
                    x += 1;
                }
            }
            let mix = c.collector.as_ref().ok_or("余料汇流端缺少可用流量")?;
            self.sinks
                .install(&mut header, P(x, 0), &mix.peak, &mix.available)?;
            return packing::compact(b, &header, join, d, |board, by| {
                let mut exits = output.clone();
                exits.extend(ports.iter().map(|(k, &p)| (k.clone(), p + by)));
                self.complete(Block { board, exits }, &[c.target], d)
            });
        } else {
            let outlet = self.sorters.get(group).ok_or("缺少分拣带流量")?;
            let mix = &outlet.residue;
            let mut lower = None;
            for row in (0..self.rows).rev() {
                let base = start.step(d ^ 2, row * self.pitch);
                let mut pos = if self.faces == 2 {
                    super::stacks::paired(b, base, net.root, net.feed, self.beacons)?.end
                } else {
                    discharge_pair(b, base, net.root, net.feed, self.beacons, None)?.end
                };
                let keys = net
                    .direct
                    .iter()
                    .map(String::as_str)
                    .chain(group.iter().rev().map(|&i| net.branches[i].0));
                if let Some(sorter) = &outlet.sorter {
                    if self.rows == 2 {
                        let Some(second) = lower else {
                            lower = Some(pos);
                            continue;
                        };
                        pos = sorting::join(b, pos, second)?;
                    }
                    let end = sorter.place(b, pos, d, &mut output)?;
                    self.sinks.install(b, end, &mix.peak, &mix.available)?;
                    continue;
                }
                east(b, base.1, pos.0, pos.0 + 1, "")?;
                pos.0 += 1;
                for k in keys {
                    if self.rows == 1
                        && self.compact
                        && split.is_some_and(|s| s.protect.contains(k))
                    {
                        output.insert(k.into(), tap(b, pos, k, d)?);
                        pos.0 += 4;
                        continue;
                    }
                    let step = if self.compact && self.rows == 1 { 1 } else { 2 };
                    east(b, base.1, pos.0, pos.0 + step, "")?;
                    let pin = collect(b, pos, k, d)?;
                    if let Some(lower) = output.insert(k.into(), pin) {
                        rise(b, lower.step(d, 1), pin.1 + sign * 5, k, d)?;
                    }
                    pos.0 += step;
                }
                self.sinks.install(b, pos, &mix.peak, &mix.available)?;
            }
        }
        unit.exits = output;
        self.complete(unit, group, d)
    }
    fn complete(&self, mut unit: Block, group: &[usize], d: u8) -> Answer<Block> {
        let net = &self.net;
        super::stacks::support(&mut unit.board, net.root, self.beacons)?;
        unit.seal();
        if self.detached {
            return Ok(unit);
        }
        for &i in group {
            // A shared ingredient remains a rack outlet. Its secondary recycler
            // is mounted on the consumer side of the distribution graph.
            if net.factory.inputs_s.contains_key(net.branches[i].0) {continue;}
            let mut choices = Vec::new();
            for side in self.branches[i].orientations() {
                let forward = self.branch(i, d, side)?;
                let mut back = self.branch(i, d ^ 2, side)?;
                back.reverse();
                choices.extend([(forward, P(0, 0)), (back, P(-1, -1))]);
            }
            packing::place(&mut unit, &choices, net.branches[i].0, d)?;
        }
        Ok(unit)
    }

    pub fn processors(
        &self,
        graph: &mut crate::synthesis::Graph,
        inputs: &mut Rates,
        domains:Option<(&Job,bool)>,
    ) -> Answer<()> {
        use crate::synthesis::{forms,Block as ProcessBlock, Endpoint};
        let mut included=Vec::new();
        if let Some((block,ids))=domains.filter(|(job,_)|self.rack.shared &&
            job.floor.get("recovery_share").is_some_and(|v|v==true)).and_then(|(job,_)|warehouse::wagon::shared(job,&self.net)){
            let owner=graph.blocks.len();
            graph.supply.extend((0..block.cell.outputs.len()).map(|port|Endpoint{owner,port}));
            graph.external.extend((0..block.cell.inputs.len()).map(|port|Endpoint{owner,port}));
            graph.blocks.push(block);
            included=ids;
        }
        for (i, &(k, op)) in self.net.branches.iter().enumerate() {
            let n = self
                .blocks
                .iter()
                .filter(|b| b.exits.contains_key(k))
                .count();
            if n == 0 {
                continue;
            }
            *inputs.entry(k.into()).or_default() += op.runs_s;
            for item in op.outputs.keys() {
                inputs.remove(item);
            }
            if included.contains(&i){continue;}
            let policy = domains.and_then(|(j,_)| j.floor.get("recovery_contacts"))
                .and_then(|s|s.as_str()).unwrap_or("belt");
            if policy!="belt" && domains.is_some_and(|(job,_)|
                self.fit_consumer(graph,i,job,policy)) {
                continue;
            }
            let stock=domains.map(|(job,_)|job).filter(|job|
                job.floor.get("recovery_storage").is_some_and(|v|v=="wagon" ||
                    v=="silo" && job.floor.get("recovery_links").is_some_and(|k|k=="cascade")));
            if let Some(block)=stock.and_then(|job|warehouse::wagon::combine(job,n,k,op,&self.net.factory.inputs_s)){
                let owner=graph.blocks.len();
                graph.supply.extend((0..block.cell.outputs.len()).map(|port|Endpoint{owner,port}));
                graph.blocks.push(block);
                graph.external.push(Endpoint{owner,port:0});
                continue;
            }
            let separated = self.take[i].as_deref().map(|item| self.separate(i,item)
                .ok_or_else(||format!("回收机直取产物缺少独立出口 · {item}"))).transpose()?;
            for _ in 0..n {
                let make=|branch:Block|{
                    let mut block=ProcessBlock::new("recovery",0);
                    block.cell.board=branch.board;
                    block.inlet(k,op.runs_s/n as f64,Pin::new(P(0,0),E),false);
                    for (product,p) in branch.exits {
                        block.outlet(&product,self.net.factory.inputs_s[&product]/n as f64,Pin::new(p,N));
                    }
                    block.finish()
                };
                let mut block=make(match &separated {
                    Some(branch) => branch.clone(),
                    None => self.branch(i,N,1)?,
                })?;
                if let Some((job,probe))=domains.filter(|_|op.outputs.len()>1 && separated.is_none()) {
                    let wanted=forms::selected(job);
                    for (code,mode) in [(forms::RECOVERY,"shallow"),(forms::RECOVERY+1,"narrow"),
                                       (forms::RECOVERY+2,"return"),(forms::RECOVERY_PICKUP,"pickup")] {
                        if !probe && !wanted.contains(&code){continue;}
                        if let Ok(alt)=self.processor(i,N,1,Some((job,mode))).and_then(make) {
                            block.offer(code,alt.cell);
                        }
                    }
                }
                let owner = graph.blocks.len();
                graph
                    .supply
                    .extend((0..block.cell.outputs.len()).map(|port| Endpoint { owner, port }));
                graph.blocks.push(block);
                graph.external.push(Endpoint { owner, port: 0 });
            }
        }
        Ok(())
    }

    /// Each bank is a producer with real supply pins. Its processors and
    /// downstream consumers compete for the same space around those pins.
    pub fn expose(
        &self,
        graph: &mut crate::synthesis::Graph,
        plan: &mut crate::plan::Plan,
    ) -> Answer<()> {
        use crate::synthesis::{Block as Producer, Endpoint};
        self.processors(graph, &mut plan.inputs_s,None)?;
        let rate = self.net.root.runs_s / (self.blocks.len() as f64 * f64::from(self.rows));
        let mut count = Map::<usize>::new();
        for item in self.blocks.iter().flat_map(|b| b.exits.keys()) {
            *count.entry(item.clone()).or_default() += 1;
        }
        let mut demand = Rates::new();
        for &p in &graph.external {
            let flow = graph.sink(p);
            *demand.entry(flow.name.clone()).or_default() += flow.rate;
        }
        for &p in &graph.supply {
            let flow = graph.source(p);
            *demand.entry(flow.name.clone()).or_default() -= flow.rate;
        }
        for bank in &self.blocks {
            let mut source = Producer::new("recovery", 0);
            source.cell.board = bank.board.clone();
            for row in 0..self.rows {
                source.inlet(
                    self.net.feed,
                    rate,
                    Pin::new(P(0, row * self.pitch), E),
                    true,
                );
            }
            for (item, &p) in &bank.exits {
                let q = demand.get(item).copied().unwrap_or_default() / count[item] as f64;
                source.outlet(item, q, Pin::new(p, N));
                plan.inputs_s.remove(item);
            }
            let owner = graph.blocks.len();
            let source = source.finish()?;
            graph
                .supply
                .extend((0..source.cell.outputs.len()).map(|port| Endpoint { owner, port }));
            graph
                .external
                .extend((0..source.cell.inputs.len()).map(|port| Endpoint { owner, port }));
            graph.blocks.push(source);
        }
        plan.inputs_s
            .insert(self.net.feed.into(), self.net.root.runs_s);
        graph.audit(plan)
    }

    fn branch(&self, i: usize, d: u8, side: i32) -> Answer<Block> {
        self.processor(i,d,side,None)
    }

    fn processor(&self, i:usize,d:u8,side:i32,form:Option<(&Job,&str)>)->Answer<Block>{
        let (k, op) = self.net.branches[i];
        let mut unit = Block::default();
        let b = &mut unit.board;
        let mut to = process(b, P(0, 0), op, k, self.branches[i], side, self.pickup[i])?;
        let products = op
            .outputs
            .keys()
            .filter(|k| self.net.factory.inputs_s.contains_key(*k));
        if let Some(sorter) = &self.taps[i] {
            to = sorter.place(b, to, d, &mut unit.exits)?;
        } else {
            for product in products {
                let pin = if op.outputs.len() == 1 {
                    b.belt(to, d)?;
                    b.tag(to, product);
                    to
                } else if self.compact {
                    b.belt(to, E)?;
                    b.add(
                        BULK,
                        to.step(d, 1),
                        d ^ 2,
                        json!({"use_filters":true,"filters":[{"index":1, "name":product,
                         "quality":"normal","comparator":"="}]}),
                    )?;
                    let out = to.step(d, 2);
                    b.belt(out, d)?;
                    b.tag(out, product);
                    out
                } else {
                    tap(b, to, product, d)?
                };
                unit.exits.insert(product.clone(), pin);
                to.0 += if self.compact { 1 } else { 4 };
            }
        }
        if op.outputs.len() > 1 {
            let mix = &self.returns[i];
            if let Some((job,mode))=form{
                b.append(&self.sinks.alternate(mix,job,mode)?,to)?;
            }else{
                self.sinks.install(b, to, &mix.peak, &mix.available)?;
            }
        }
        unit.seal();
        Ok(unit)
    }
}

pub(super) fn process(
    b: &mut Board,
    base: P,
    op: &Process,
    k: &str,
    branch: Branch,
    first: i32,
    pickup: bool,
) -> Answer<P> {
    let contacts = branch.contacts;
    if super::production::unstacked() {
        return super::stacks::single_layer(b, base, op, k, contacts, branch.sides, first);
    }
    east(b, base.1, base.0, base.0 + 1 + contacts, k)?;
    for side in [first, -first].into_iter().take(branch.sides) {
        let d = if side < 0 { S } else { N };
        let at = base + P(3, if side < 0 { -2 } else { 3 });
        let pose = super::stacks::receiver(b, at, E, base.1, |p| {
            [p.step(E, 1), p.step(E, 2)].into_iter()
                .all(|q| b.get(q).is_none() && !b.reserved.contains(&q))
        })?;
        let chute = pose.process(b, op)?;
        if pickup {
            let product = op.outputs.keys().next().ok_or("回收支路缺少产物")?;
            for x in 1..=contacts {
                let at = base + P(x, side);
                b.add(BULK, at, d, json!({}))?;
                b.tag(at, k);
            }
            b.add(crate::inserters::output(product),chute,W,json!({}))?;
            b.tag(chute,product);
            if branch.sides == 1 { return Ok(chute.step(E,1)); }
            for i in 1..=(chute.1 - base.1).abs() {
                let at = base + P(6,side*i);
                b.belt(at,d)?;
                b.tag(at,product);
            }
            continue;
        }
        let bin = super::stacks::buffered_intake(b, op, k, chute, base + P(1, side), d, contacts)?;
        let tip = chute + P(1, 0);
        if op.outputs.len() == 1 {
            b.add(STACK, tip, W, json!({}))?;
        } else {
            let bias = b.add(
                "constant-combinator",
                tip - P(0, side),
                N,
                super::stacks::bias(op),
            )?;
            let arm = b.add(
                STACK,
                tip,
                W,
                json!({"use_filters":true,"control_behavior":{"circuit_set_filters":true}}),
            )?;
            b.wire(bin, arm, 1);
            b.wire(bias, arm, 2);
        }
        for product in op.outputs.keys() {
            b.tag(tip, product);
        }
        if branch.sides == 1 {
            let out = tip + P(1, 0);
            if op.outputs.len() == 1 {
                return Ok(out);
            }
            b.belt(out, E)?;
            return Ok(out + P(1, 0));
        }
        for i in 1..=(chute.1 - base.1).abs() {
            b.belt(base + P(7, side * i), d)?;
        }
    }
    let collector = if pickup {6} else {7};
    b.belt(base + P(collector, 0), E)?;
    Ok(base + P(collector + 1, 0))
}
