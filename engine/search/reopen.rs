//! Joint assignments use the same graph constructors as replay. An assignment
//! owns no junctions, power grid, routes or output slots from the seed.
#[cfg(not(target_arch = "wasm32"))]
pub mod study;
mod adjacent;
mod frontier;
mod supply;
pub(super) use supply::distribute;
pub(super) use adjacent::shrink;
use super::{resolve, Answer, Candidate, Job, Plan};
use crate::board::P;
use crate::placement::{self, joint::Assignment, Placement};
use crate::solver::pressure::Pressure;
use crate::solver::{
    domain::Stats,
    floor::{Floor, Proposal},
};
use crate::{
    fabric,
    plan::PlacementMode,
    synthesis::{self, Graph},
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

struct Problem {
    floor: Floor,
    job: Job,
    variant: usize,
    lateral: Option<bool>,
    demand: Plan,
    rows: Option<Graph>,
}

fn enabled(job: &Job, plan: &Plan) -> bool {
    let unplaced=job.floor.is_empty() || job.recycle_overflow && job.floor.keys().all(|key|
        matches!(key.as_str(),"recovery_links"|"recovery_contacts"|"recovery_capacity"|"recovery_overlap"|"recovery_supply"|"recovery_sort"|"recovery_faces"|"recovery_reserve"|"recovery_band"));
    (job.placement == PlacementMode::Adaptive || super::population::active(job))
        && job.design.is_empty()
        && unplaced
        && job.allocation.is_empty()
        && job.layout_search.is_empty()
        && plan.processes.len() > 1
        && (job.recycle_overflow || plan.recycle_s.is_empty() || synthesis::stone_loop(plan))
        && !placement::regions::large(job, plan)
}

fn problem(base: &Job, plan: &Plan, round: usize, seed: Option<&Candidate>) -> Answer<Problem> {
    let base = &*base.for_surface(&plan.surface);
    let replay = seed.map(|c| &c.replay).filter(|r| {
        r["design"]["shared"] == true
            && ["transverse", "regions", "assignment"]
                .iter()
                .all(|k| r["floor"].get(*k).is_none())
    });
    let mut job = match replay {
        Some(settings) => resolve(base, settings)?,
        None => base.clone(),
    };
    let variant = job
        .floor
        .get("variant")
        .and_then(Value::as_u64)
        .map_or(round, |i| i as usize);
    job.floor.insert("variant".into(), json!(variant));
    job.design.insert("shared".into(), json!(true));
    let lateral = seed.is_none_or(|c| c.metrics["depth"].as_i64() > c.metrics["interface_width"].as_i64());
    assemble(job,plan,variant,lateral,None,round)
}

fn assemble(job:Job,plan:&Plan,variant:usize,lateral:bool,free:Option<bool>,round:usize)->Answer<Problem>{
    if job.recycle_overflow && !synthesis::composed(&job) {
        let independent=(free!=Some(false) && !job.floor.contains_key("recovery_band"))
            .then(||crate::salvage::independent(&job,plan,variant).ok())
            .flatten().filter(|f|free.unwrap_or_else(||f.global_window()));
        let floor = match independent {
            Some(floor) => floor,
            None => crate::salvage::decision_floor(&job, plan, variant, lateral)?,
        };
        return Ok(Problem {
            floor,
            job,
            variant,
            lateral: Some(lateral),
            rows: None,
            demand: plan.clone(),
        });
    }
    let demand = super::design_plan(&job, plan);
    let mut g = synthesis::lower(&job, &demand, variant)?;
    if !crate::catalog::data().heating.contains(&plan.surface) {
        crate::discharge::stage(&mut g, &job, &demand)?;
        placement::adaptive::apply(&job, &mut g)?;
    }
    let independent = (!crate::catalog::data().heating.contains(&plan.surface) && free.unwrap_or(round % 3 == 2))
        .then(|| {
            let mut draft = g.clone();
            synthesis::forms::shared(&mut draft, &job, &demand);
            placement::joint::independent(&draft, &demand).ok()
        })
        .flatten()
        .filter(|f|free.unwrap_or_else(||f.global_window()));
    let floor = match independent {
        Some(floor) => floor,
        None => placement::joint::prepare(&job, &demand, g.clone(), variant, Default::default())?,
    };
    Ok(Problem {
        floor,
        job,
        variant,
        lateral: None,
        rows: Some(g),
        demand,
    })
}

#[derive(Default)]
struct Survey {
    stats: Stats,
    inspected: usize,
    inlet_trials:usize,
    inlet_priced:usize,
    inlet_duplicates:usize,
    inlet_rescued:usize,
    failed: usize,
    unresolved: usize,
    pending: usize,
    repairs: usize,
    weak: usize,
    reduced: usize,
    supported: usize,
    anchors: Vec<P>,
    hot: BTreeSet<crate::board::P>,
    reason: Option<String>,
}

struct Quote {
    penalty:i64,
    hull:i64,
    congestion:i64,
    wire:i64,
    extension:bool,
}

struct Offer {
    extension:bool,
    unresolved:bool,
    rank: i64,
    weak: bool,
    job: Job,
    edits: usize,
    size:P,
    hull:i64,
    congestion:i64,
    wire:i64,
}

impl Problem {
    fn assignment(&self, p: &Proposal) -> Job {
        let mut job = self.job.clone();
        let mut assignment = Assignment::encode(self.floor.size, p);
        assignment.lateral = self.lateral;
        job.floor.insert("assignment".into(), json!(assignment));
        job
    }

    fn mount(&self, job: &Job) -> Answer<(Plan, Graph, Placement, P)> {
        let Some(g) = &self.rows else {
            return crate::salvage::decision_probe(
                job,
                &self.demand,
                self.variant,
                self.lateral.unwrap(),
            );
        };
        let demand = &self.demand;
        let mut graph = g.clone();
        let p = if !crate::catalog::data().heating.contains(&demand.surface) {
            placement::layout(job, demand, &mut graph, self.variant)?
        } else {
            placement::place(job, demand, &mut graph, self.variant)?
        };
        Ok((demand.clone(), graph, p, P::default()))
    }

    fn inspect(&self, job: &Job, pressure: &mut Pressure, stats: &mut Survey,
        mounted: (Plan, Graph, Placement, P)) -> Answer<Quote> {
        let (demand, graph, p, by) = mounted;
        let joint = !crate::catalog::data().heating.contains(&demand.surface);
        let seed = job
            .floor
            .get("seed")
            .and_then(Value::as_u64)
            .unwrap_or(job.seed.into()) as u32;
        let mut conflict = fabric::Conflict::default();
        let preview=match fabric::survey(&p.b,p.size,&p.links,seed,job,&mut conflict){
            Ok(v)=>v,
            Err(reason)=>{
                pressure.conflict(conflict,by);
                stats.unresolved+=1;
                stats.reason.get_or_insert(reason);
                // An estimate is conditional on the provisional lane and
                // junction assignments. The complete router can change both.
                let bound=p.links.iter().map(|l|i64::from((l.from.p.distance(l.to.p)-1).max(0))).sum();
                return Ok(Quote{penalty:bound,hull:i64::from((p.size.0-2)*p.size.1),congestion:0,wire:bound,extension:false});
            }
        };
        let extension=crate::belts::projects_extension(&p.b,&preview,job.effective_belts());
        let conflicts = preview.hot.len() as i64;
        pressure.routes(preview.hot.iter().copied(), by, 55);
        stats.hot.extend(preview.hot);
        let mut pads=vec![];
        let missing = if joint && job.beacons {
            let coverage = crate::towers::coverage(job, &demand, self.variant, &graph, &p);
            if coverage.minimum < 1. - crate::plan::EPS {
                stats.weak += 1;
                pressure.coverage(coverage.weak, by);
            }
            pressure.protect(coverage.pads.iter().copied(), by);
            pads=coverage.pads;
            ((1. - coverage.minimum).max(0.) * f64::from(p.size.area())).ceil() as i64
        } else {
            0
        };
        let length = preview.belts.iter().map(|l| l[0] as i64).sum::<i64>();
        let hull=if self.job.envelope() || self.job.design.get("dense").is_some_and(|v|v==true){
            crate::report::hull::projected(&p.b,p.size,&preview.occupied,&pads)
        }else{i64::from((p.size.0-2)*p.size.1)};
        let wire=p.links.iter().map(|l|i64::from((l.from.p.distance(l.to.p)-1).max(0))).sum::<i64>()
            +p.b.entities.iter().filter(|e|e.name.ends_with("belt") || e.name.ends_with("splitter")).count() as i64;
        Ok(Quote{penalty:4 * missing + 35 * conflicts + length + preview.pipe_tiles as i64,
            hull,congestion:conflicts,wire,extension})
    }

    fn choices(&self, round: usize, stats: &mut Survey) -> Vec<Proposal> {
        if self.floor.size == P::default() {
            return self.floor.pack(&self.job, round, &mut stats.stats);
        }
        let mut candidates = Vec::new();
        if self.rows.is_some() && self.floor.units.len() >= 4 {
            let pads = if self.job.beacons {
                self.mount(&self.job)
                    .ok()
                    .map(|(plan, graph, p, _)| {
                        crate::towers::coverage(&self.job, &plan, self.variant, &graph, &p).pads
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            stats.anchors = pads.clone();
            candidates = self
                .floor
                .supported(&self.job, round, &pads, &mut stats.stats);
            stats.supported = candidates.len();
        }
        if candidates.is_empty() || self.floor.units.len() < 10 || super::population::active_for_design(&self.job) {
            candidates.extend(self.floor.propose(&self.job, round, &[], &mut stats.stats));
        }
        candidates
    }

    fn offers(&self, round:usize, stats:&mut Survey)->Vec<Offer>{
        let choices=self.choices(round,stats);
        self.inspect_choices(choices,stats)
    }

    fn inspect_choices(&self,mut choices:Vec<Proposal>,stats:&mut Survey)->Vec<Offer>{
        let independent = self.floor.size == P::default();
        let limit = if independent && self.job.design.contains_key("assembly") {
            112
        } else if independent {
            42
        } else if stats.supported > 0 {
            12
        } else {
            8
        };
        let target_wire = self.job.route_targets().contains(&true);
        let rank = |p: &Proposal| {
            let size = p.size;
            let lost = self
                .job
                .max_depth
                .map_or(0, |cap| (size.0 - 2 - cap).max(0) * size.1)
                + self
                    .job
                    .max_interface
                    .map_or(0, |cap| (size.1 - cap).max(0) * size.0);
            let footprint = if target_wire { 0 } else { size.area() };
            i64::from(footprint + lost * 3) * 4 + p.cost
        };
        choices.sort_by_key(&rank);
        // Each envelope gets its next proposal before a different
        // envelope can consume all probes with nearly identical poses.
        let mut selected = BTreeSet::new();
        let mut order = BTreeMap::<P, usize>::new();
        let mut pending = Vec::new();
        for p in choices {
            if selected.insert((p.size, p.changes.clone())) {
                let index = order.entry(p.size).or_default();
                pending.push((*index, p));
                *index += 1;
            }
        }
        pending.sort_by_key(|(n, _)| *n);
        let mut pending = pending
            .into_iter()
            .map(|(_, p)| (p, Pressure::default(), None))
            .collect::<VecDeque<_>>();
        let mut tried = BTreeSet::new();
        let mut feedback = BTreeSet::new();
        let mut eligible = 0;
        let mut offers = Vec::new();
        while let Some((p, mut pressure, prev)) = pending.pop_front() {
            if stats.inspected >= limit
                || eligible
                    >= if independent && self.job.design.contains_key("assembly") {
                        36
                    } else if independent {
                        12
                    } else if stats.supported > 0 {
                        6
                    } else {
                        4
                    }
            {
                stats.pending+=1+pending.len();
                break;
            }
            if !tried.insert((p.size, p.changes.clone())) {
                continue;
            }
            stats.inspected += 1;
            let mut job = self.assignment(&p);
            let movable = independent && job.design.contains_key("assembly")
                && self.demand.belts.input.tier != self.demand.belts.allowed.primary().key;
            if movable {job.allocation.remove("inlet_run");}
            let unpriced=stats.unresolved;
            let before = stats.weak;
            let extra = self.mount(&job).and_then(|m|self.inspect(&job, &mut pressure, stats,m));
            let weak = stats.weak != before;
            let unresolved=unpriced!=stats.unresolved;
            let score = if unresolved{i64::MAX}else{extra.as_ref().map_or(i64::MAX,|x|x.penalty)};
            if let Some(old) = prev {
                stats.repairs += 1;
                if score < old {
                    stats.reduced += 1;
                }
            }
            let primary=extra.is_ok() && !weak && !unresolved;
            let mut quoted=primary;
            if movable {
                // A new placement invalidates the inherited loader intervals.
                // A phase only changes the matching of approach pins to banks.
                let mut assignments=Vec::new();
                for phase in 0..3 {
                    let mut staged=job.clone();
                    staged.allocation.insert("inlet_run".into(),json!((phase+self.variant)%3));
                    stats.inlet_trials+=1;
                    let Ok(mounted)=self.mount(&staged) else{continue;};
                    let placement=&mounted.2;
                    let key=(
                        placement.b.ports.clone(),placement.b.feeder_load.clone(),
                        placement.links.iter().map(|l|(l.from,l.to,l.item.clone(),l.rate.to_bits())).collect::<Vec<_>>()
                    );
                    if assignments.contains(&key) {
                        stats.inlet_duplicates+=1;
                        continue;
                    }
                    assignments.push(key);
                    let mut quote=Survey::default();
                    if let Ok(Quote{penalty,hull,congestion,wire,extension})=self.inspect(&staged,&mut Pressure::default(),&mut quote,mounted){
                        if quote.unresolved==0 {
                            stats.inlet_priced+=1;
                            quoted|=quote.weak==0;
                            offers.push(Offer{unresolved:false,weak:quote.weak>0,rank:rank(&p)+4*penalty,
                                job:staged,edits:p.changes.len(),size:p.size,hull,congestion,wire,extension});
                        }
                    }
                }
                stats.inlet_rescued+=usize::from(quoted && !primary);
            }
            eligible+=usize::from(quoted);
            match extra {
                Ok(Quote{penalty:extra,hull,congestion,wire,extension}) => {
                    offers.push(Offer {
                        unresolved, weak, extension,
                        rank: rank(&p) + 4 * extra,
                        job,
                        edits: p.changes.len(),size:p.size,hull,congestion,wire,
                    });
                }
                Err(e) => {
                    stats.failed += 1;
                    stats.reason.get_or_insert(e);
                }
            }
            if !pressure.focus.is_empty()
                && prev.is_none()
                && stats.inspected < limit
                && !self.job.design.contains_key("assembly")
                && ((!independent && stats.supported == 0) || feedback.insert(p.size))
            {
                let others = if stats.supported == 0 {
                    self.floor
                        .repair(&self.job, &p, &pressure, &mut stats.stats)
                } else {
                    self.floor.restore_access(
                        &self.job,
                        &p,
                        &stats.anchors,
                        &pressure,
                        &mut stats.stats,
                    )
                };
                if let Some(next) = others
                    .into_iter()
                    .find(|q| !tried.contains(&(q.size, q.changes.clone())))
                {
                    pending.push_front((next, pressure, Some(score)));
                }
            }
        }
        offers.sort_by_key(|o| (o.unresolved,o.weak, o.rank));
        offers
    }
}

/// Keep the strongest routing estimate and spend another slot on the
/// objective's best projected footprint. Neither is a feasibility proof.
fn order(job:&Job,mut choices:Vec<Offer>,keep_estimate:bool)->Vec<Offer>{
    if choices.len()<=1 {return choices}
    let key=super::ranking(job).ok().and_then(|v|v.first().map(|k|k.0));
    let footprint=|o:&Offer|match key{
        Some("manhattan_hull")=>o.hull,
        Some("depth")=>i64::from(o.size.0),
        Some("interface_width")=>i64::from(o.size.1),
        Some("area"|"non_routing_occupancy"|"machine_occupancy"|"compact")=>i64::from((o.size.0-2)*o.size.1),
        _=>o.rank,
    };
    let mut seen=BTreeSet::new();
    let mut result=Vec::with_capacity(choices.len());
    if keep_estimate{
        let estimate=choices.remove(0);
        seen.insert(estimate.size);
        result.push(estimate);
    }
    choices.sort_by_key(|o|(o.unresolved,o.weak,footprint(o),o.rank));
    let mut ranked=choices.into_iter()
        .map(|o|((o.unresolved,o.weak,!seen.insert(o.size)),o)).collect::<Vec<_>>();
    ranked.sort_by_key(|(k,_)|*k);
    let mut deferred=VecDeque::new();
    for (_,o) in ranked{
        if o.unresolved{deferred.push_back(o);}else{result.push(o);}
    }
    // A wider routing budget samples both groups. No finite-distance
    // estimate can certify a placement impossible.
    let mut slot=3;
    while let Some(o)=deferred.pop_front(){
        if slot>=result.len(){result.push(o);result.extend(deferred);break;}
        result.insert(slot,o);
        slot+=4;
    }
    result
}

fn route(job:&Job,plan:&Plan,offers:Vec<Offer>,budget:usize,keep_estimate:bool,trace:&mut Value)->Answer<Vec<Candidate>>{
    let mut error=None;
    let mut visits=Vec::new();
    let mut complete=vec![];
    let candidates=offers.len();
    let offers=if keep_estimate && offers.first().is_some_and(|o|o.job.design.contains_key("assembly")){
        portfolio::prioritize(offers,budget)
    }else{order(job,offers,keep_estimate)};
    let total = offers.len().min(budget);
    for (i, offer) in offers.into_iter().take(budget).enumerate(){
        crate::progress::step("验证新排布", i + 1, total);
        let assignment=&offer.job.floor["assignment"];
        let substitutions=assignment["sites"].as_array().into_iter().flatten().filter_map(|site|{
            let id=site[1].as_u64()?/u64::from(synthesis::forms::STRIDE);
            (id>0).then(||json!([site[0],id]))
        }).collect::<Vec<_>>();
        let mut entry=json!({"moves":offer.edits,"size":assignment["size"],"estimate":offer.rank,
            "weak":offer.weak,"substitutions":substitutions});
        entry["unresolved_probe"]=json!(offer.unresolved);
        if let Some(program)=offer.job.design.get("assembly"){
            entry["program"]=program.clone();
            entry["inlet_run"]=offer.job.allocation.get("inlet_run").cloned().unwrap_or(Value::Null);
            entry["conflicts"]=json!(offer.congestion);
            entry["inlet_extension"]=json!(offer.extension);
            entry["wire_estimate"]=json!(offer.wire);
        }
        match super::attempt(&offer.job,plan,0){
            Ok(mut v)=>{
                if offer.job.seed!=job.seed && v.replay.is_object(){v.replay["seed"]=json!(offer.job.seed);}
                entry["area"]=v.metrics["area"].clone();
                entry["hull"]=v.metrics["manhattan_hull"].clone();
                entry["wiring"]=v.metrics["routing_tiles"].clone();
                if let Err(reason)=v.admit(job,plan){entry["rejected"]=json!(reason);}
                complete.push(v);
            }
            Err(e)=>{entry["reason"]=json!(e); error=Some(e);}
        }
        visits.push(entry);
        if keep_estimate && !complete.is_empty() && !super::population::active(job){break}
    }
    let metrics=complete.iter().map(|c| &c.metrics).collect::<Vec<_>>();
    let winner=super::selection::select_draft(job,&metrics).ok().flatten().unwrap_or(0);
    if let Some(entry)=visits.iter().filter(|v|v.get("area").is_some()).nth(winner).or_else(||visits.first()){
        for key in ["moves","size","area","wiring","substitutions"]{
            if let Some(v)=entry.get(key){trace[key]=v.clone();}
        }
    }
    trace["offers"]=json!(candidates);
    trace["routed"]=json!(visits.len());
    trace["not_routed"]=json!(candidates-visits.len());
    trace["feasible"]=json!(complete.len());
    trace["visits"]=json!(visits);
    if complete.is_empty(){return Err(error.unwrap_or_else(||"当前候选域内没有可重排的生产单元".into()))}
    Ok(complete)
}

mod portfolio;
pub(super) use portfolio::redistribute;

pub(super) fn descend(job:&Job, plan:&Plan, round:usize, seed:&super::Score,budget:usize)->Option<(Value,Vec<Candidate>)>{
    let mut cfg=resolve(job,&seed.replay).ok()?;
    if ["transverse","regions","contacts"].iter().any(|k|cfg.floor.contains_key(*k)){return None}
    let prior=Assignment::incumbent(&cfg);
    let free=placement::joint::free(&cfg);
    let lateral=cfg.floor.get("assignment").and_then(|a|a["lateral"].as_bool()).unwrap_or(false);
    cfg.floor.remove("assignment");
    if !job.floor.contains_key("pickup_routes"){cfg.floor.remove("pickup_routes");}
    // Endpoint choices refer to a complete graph. A new assignment can
    // move either end, so both fixed and movable contracts remain eligible.
    for key in ["movable_inputs","inventory_contacts","inlet_run"] {
        if !job.allocation.contains_key(key) {cfg.allocation.remove(key);}
    }
    let trial=super::variant(&cfg,0).ok()?;
    let mut trace=json!({"free":free});
    let mut run=||->Answer<Vec<Candidate>>{
        let problem=assemble(cfg.clone(),plan,trial,lateral,Some(free),round)?;
        let floor=&problem.floor;
        let start=prior.clone().unwrap_or_else(||Proposal{size:floor.size,changes:vec![],cost:0,pads:vec![]});
        // The domain order depends on the production problem. Wire prices,
        // service poles and belt tiers do not change the starting unit.
        let random=job.seed.wrapping_add(round as u32);
        let mut stats=Survey::default();
        let mut choices=Vec::new();
        let alternate=free.then(||floor.with_movable_inlets(&problem.job)).flatten();
        let phases=if free && floor.global_window() && problem.job.design.contains_key("assembly") {
            floor.units.len().min(budget.saturating_mul(3)).max(1)
        }else{1};
        let mut movable=0;
        for step in 0..phases {
            let phase=random.wrapping_add(step as u32);
            choices.extend(floor.refit(&problem.job,&start,phase,&mut stats.stats));
            if free {
                choices.extend(floor.revisit(&start,phase,budget.clamp(1,4)));
                if let Some(variant)=&alternate {
                    let alternatives=variant.refit(&problem.job,&start,phase,&mut stats.stats);
                    movable+=alternatives.len();
                    choices.extend(alternatives);
                    choices.extend(variant.revisit(&start,phase,budget.clamp(1,4)));
                }
            }
        }
        trace["phases"]=json!(phases);
        trace["movable_inlets"]=json!(movable);
        trace["proposals"]=json!(choices.len());
        let offers=problem.inspect_choices(choices,&mut stats);
        trace["inspected"]=json!(stats.inspected);
        trace["rejected"]=json!(stats.failed);
        trace["unresolved_probes"]=json!(stats.unresolved);
        trace["not_probed"]=json!(stats.pending);
        trace["weak"]=json!(stats.weak);
        trace["repairs"]=json!(stats.repairs);
        route(job,plan,offers,budget,false,&mut trace)
    };
    let result=job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(job,plan,&mut run)));
    let values=result.unwrap_or_else(|e|{trace["reason"]=json!(e);vec![]});
    Some((trace,values))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Domain {
    FixedTaps,
    Full,
    Relaxed,
}

pub(super) fn solve(
    domain: Domain,
    job: &Job,
    plan: &Plan,
    round: usize,
    base: Option<&Candidate>,
) -> Option<(Value, Answer<Vec<Candidate>>)> {
    if !enabled(job, plan) {
        return None;
    }
    crate::progress::stage("搜索联合排布");
    let mut survey = Survey::default();
    survey.stats.relax = domain == Domain::Relaxed;
    let mut trace = json!({});
    let mut run = || -> Answer<Vec<Candidate>> {
        let mut problem = problem(job, plan, round, base)?;
        let sorter = |code:u8| (synthesis::forms::SORTER_FACES..synthesis::forms::RECOVERY_PICKUP)
            .contains(&(code/synthesis::forms::STRIDE));
        // A change to the available forms changes the entire packing beam.
        // The relaxed search keeps an independent seed from the original ports.
        if domain == Domain::Relaxed && problem.floor.size==P::default() {
            for u in &mut problem.floor.units {
                u.shapes.retain(|s|s.code/synthesis::forms::STRIDE<synthesis::forms::TERMINALS);
                let minimum=u.shapes.iter().map(|s|s.local_cost).min().unwrap_or(0);
                for s in &mut u.shapes{s.local_cost-=minimum;}
            }
        }
        if domain == Domain::FixedTaps {
            for u in &mut problem.floor.units {
                u.shapes.retain(|s| !sorter(s.code));
            }
        } else if problem
            .floor
            .units
            .iter()
            .any(|u| u.shapes.iter().any(|s| sorter(s.code)))
        {
            trace["variable_taps"] = json!(true);
        }
        trace["units"] = json!(problem.floor.units.len());
        trace["substitutable"] = json!(problem
            .floor
            .units
            .iter()
            .filter(|u| u.shapes.iter().any(|s| s.code >= synthesis::forms::STRIDE))
            .count());
        let independent = problem.floor.size == P::default();
        trace["free"] = json!(independent);
        if independent {
            trace["mass"] = json!(problem
                .floor
                .units
                .iter()
                .map(|u| u.shapes[0].body.len())
                .sum::<usize>());
        }
        let offers = problem.offers(round, &mut survey);
        let active=super::population::active(job);
        let budget=if independent {8} else if active || base.is_none(){2}else{1};
        route(job,plan,offers,budget,true,&mut trace).map_err(|reason|
            if trace["offers"]==0{survey.reason.take().unwrap_or(reason)}else{reason})
    };
    let result = job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            crate::inserters::dispatch(job, plan, &mut run)
        })
    });
    let s = survey.stats;
    trace["problems"] = json!(s.domains);
    trace["visited"] = json!(s.visited);
    trace["pruned"] = json!(s.pruned);
    trace["complete"] = json!(s.complete);
    trace["solutions"] = json!(s.solutions);
    if s.relax {
        trace["relax"] =
            json!({"sampled":s.sampled,"contributed":s.contributed,"lowered":s.lowered});
    }
    if s.worker.is_some() || s.error.is_some() {
        trace["worker"] = json!({"name":s.worker,"sampled":s.sampled,"contributed":s.contributed,"invalid":s.invalid,"lowered":s.lowered,"error":s.error});
    }
    trace["inspected"] = json!(survey.inspected);
    trace["rejected"] = json!(survey.failed);
    trace["unresolved_probes"]=json!(survey.unresolved);
    trace["not_probed"]=json!(survey.pending);
    trace["hot"] = json!(survey.hot.len());
    trace["repairs"] = json!(survey.repairs);
    trace["retained_pads"] = json!(survey.anchors.len());
    trace["supported"] = json!(survey.supported);
    trace["reduced"] = json!(survey.reduced);
    trace["weak"] = json!(survey.weak);
    if let Some(reason) = survey.reason {
        trace["blocked"] = json!(reason);
    }
    if let Err(e) = &result {
        trace["reason"] = json!(e);
    }
    Some((trace, result))
}
