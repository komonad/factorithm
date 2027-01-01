//! Joint routing for cells that share equipment across their boundaries.
//! Planned pads carry prices. A pad becomes a physical beacon only after
//! routing, when its full footprint and service can be checked again.

use super::{allocation as solve, Answer, Board, Cell, Link, Model, Plan, P};
use crate::board::square;
use crate::fabric;
use crate::plan::Job;
use crate::power::clearance::Clearance;
use crate::power::guard::{self, Pads};
use solve::{Row, Solution};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const DEFAULT_PRICE: f64 = 590.;

pub(crate) fn margin(job:&Job)->f64 {
    job.allocation.get("margin").and_then(|v|v.as_f64())
        .unwrap_or(0.014).clamp(0.,0.5)
}

struct Settings {
    lines: bool,
    margin: f64,
    price: f64,
    share: f64,
    reserve: usize,
    previews: usize,
    repairs: usize,
    seed: u32,
}

impl Settings {
    fn new(job: &Job, trial: usize) -> Self {
        let option = |name: &str, otherwise: f64| {
            job.allocation
                .get(name)
                .and_then(|v| v.as_f64())
                .unwrap_or(otherwise)
        };
        let seed = job
            .floor
            .get("seed")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32)
            .unwrap_or(job.seed);
        Self {
            lines: job.allocation.get("regular").is_some_and(|v| v == true),
            margin: margin(job),
            price: option("price", DEFAULT_PRICE).clamp(0., 10_000.),
            share: option("share", 0.41).clamp(0., 0.95),
            reserve: option("reserve_power", 5.).clamp(0., 64.) as usize,
            previews: option("previews", 1.).clamp(0., 4.) as usize,
            repairs: option("repairs", 1.).clamp(0., 4.) as usize,
            seed: seed.wrapping_add(trial as u32),
        }
    }
}

fn fees(
    chosen: &Solution,
    discount: &BTreeMap<P, f64>,
    price: f64,
    preview: bool,
    penalties: &BTreeMap<P, i32>,
) -> BTreeMap<P, i32> {
    let mut fees = BTreeMap::new();
    for &p in &chosen.anchors {
        let factor = match (preview, chosen.critical.contains(&p)) {
            (true, true) => 1.3,
            (true, false) => 0.45,
            (false, true) => 2.5,
            (false, false) => 1.,
        };
        let fee = (price * (1. - discount.get(&p).copied().unwrap_or(0.).min(0.)) * factor)
            .round_ties_even() as i32;
        for t in square(p, 3) {
            fees.insert(t, fee + penalties.get(&p).copied().unwrap_or(0));
        }
    }
    fees
}

struct Layout<'a> {
    size: P,
    links: &'a [Link],
    job: &'a Job,
    plan: &'a Plan,
    cells: &'a [Cell],
    offsets: &'a [P],
    settings: Settings,
}

impl Layout<'_> {
    fn model(&self, b: &Board, links: &[Link]) -> Model {
        self.with_clearances(b, b, links)
    }

    fn with_clearances(&self, b: &Board, clearances: &Board, links: &[Link]) -> Model {
        let mut global = Vec::new();
        for (cell, &offset) in self.cells.iter().zip(self.offsets) {
            let rows = super::groups(std::slice::from_ref(cell), &[offset]);
            let fixed = cell
                .board
                .entities
                .iter()
                .any(|e| e.name == crate::board::BEACON);
            // A fully self-contained cell cannot gain usable throughput by
            // reserving shared pads around it. Its loads still need power.
            let complete = fixed
                && rows.iter().all(|g| {
                    let op = &self.plan.processes[g.rates[0].0];
                    let side = crate::catalog::data().machines[&op.machine].size;
                    let speed = g
                        .positions
                        .iter()
                        .map(|&pos| {
                            op.capacity(super::coverage_at(b, pos, side))
                                .min(g.limit(b, self.plan, pos))
                        })
                        .sum::<f64>();
                    speed + super::EPS >= g.required(self.plan)
                });
            if !complete {
                global.extend(rows);
            }
        }
        let mut model = Model::from_groups(b, clearances, self.size, links, self.plan, global);
        let coupled = self.job.allocation.get("regular").and_then(|v| v.as_bool())
            .unwrap_or_else(|| self.job.design.get("shared_bank").is_some_and(|v| v == true));
        if coupled && !model.sites.is_empty() {
            model.pad_pairs = crate::report::pattern::pad_pairs(b, model.sites.iter().map(|s| s.pos));
        }
        model
    }

    fn propose(
        &self,
        b: &Board,
        m: &Model,
        rows: &[Row],
        costs: &BTreeMap<P, f64>,
        mut draft: Solution,
    ) -> Solution {
        let cfg = &self.settings;
        if cfg.previews == 0 || draft.anchors.is_empty() {
            return draft;
        }
        let mut score = f64::INFINITY;
        let mut best = draft.clone();
        let mut prices = costs.clone();
        let none = Pads {
            side: 1,
            needs: Vec::new(),
        };
        for pass in 0..=cfg.previews {
            let cost = fees(&draft, costs, cfg.price, true, &BTreeMap::new());
            let Ok((occupied, hot)) = fabric::preview(b, self.size, self.links, cfg.seed, &cost)
            else {
                break;
            };
            let missing = draft
                .anchors
                .iter()
                .filter(|&&a| square(a, 3).any(|p| occupied.contains(&p)))
                .copied()
                .collect::<BTreeSet<_>>();
            let critical = missing.intersection(&draft.critical).count();
            let value = (1. - draft.minimum).max(0.) * 550.
                + (critical * 3 + missing.len()) as f64
                + 0.06 * hot.len() as f64;
            if value < score
                || (value == score
                    && (draft.anchors.len(), draft.cost) < (best.anchors.len(), best.cost))
            {
                score = value;
                best = draft.clone();
            }
            if pass == cfg.previews || (missing.is_empty() && draft.valid() && hot.len() < 10) {
                break;
            }
            for s in &m.sites {
                let mut tax = if missing.contains(&s.pos) { 3. } else { 0. };
                for p in square(s.pos, 3) {
                    if hot.contains(&p) {
                        tax += 1.;
                    }
                    if occupied.contains(&p) {
                        tax += 0.5;
                    }
                }
                *prices.entry(s.pos).or_default() += tax;
            }
            draft = solve::solve(
                m,
                rows,
                &prices,
                &none,
                cfg.margin,
                pass + 1,
                &BTreeSet::new(),
            );
        }
        best
    }

    fn finish(
        &self,
        b: &mut Board,
        rows: &[Row],
        costs: &BTreeMap<P, f64>,
        planned: &Solution,
    ) -> Answer<Solution> {
        if !self.job.platform() && !crate::power::ports::required(b, self.job) {
            return self.electrify(b, rows, costs, planned);
        }
        let m = self.model(b, &[]);
        let none = Pads {
            side: 1,
            needs: Vec::new(),
        };
        let candidate = solve::solve(
            &m,
            rows,
            costs,
            &none,
            self.settings.margin,
            0,
            &planned.anchors,
        );
        if !candidate.valid() {
            return Ok(candidate);
        }
        if self.job.platform() {
            for &p in &candidate.anchors {
                b.beacon(p)?;
            }
            return Ok(candidate);
        }
        let mut avoid = BTreeSet::new();
        let mut last = None;
        for _ in 0..4 {
            let mut trial = b.clone();
            let ports = crate::power::ports::place(
                &mut trial,
                self.size,
                &candidate.anchors,
                &candidate.critical,
                &avoid,
                true,
                crate::power::ports::radius(self.job),
            )?;
            let actual = self.electrify(&mut trial, rows, costs, &candidate)?;
            if actual.valid() {
                *b = trial;
                return Ok(actual);
            }
            let n = avoid.len();
            for &p in &ports {
                if square(p, 4).any(|q| square(q, 3).any(|c| candidate.anchors.contains(&c))) {
                    avoid.insert(p);
                }
            }
            last = Some(actual);
            if avoid.len() == n {
                break;
            }
        }
        Ok(last.unwrap())
    }

    fn electrify(
        &self,
        b: &mut Board,
        rows: &[Row],
        costs: &BTreeMap<P, f64>,
        planned: &Solution,
    ) -> Answer<Solution> {
        let mut m = self.model(b, &[]);
        let mut pads = Pads {
            side: 1,
            needs: Vec::new(),
        };
        let mut retained = planned.anchors.clone();
        for pass in 0..=6 {
            let result = solve::solve(
                &m,
                rows,
                costs,
                &pads,
                self.settings.margin,
                pass,
                &retained,
            );
            if !result.valid() {
                return Ok(result);
            }
            let mut draft = b.clone();
            pads.install(&mut draft, self.job, &result.stations)?;
            let needs = guard::requirements(&draft, self.size, self.job, &result.anchors);
            if needs.as_ref().is_ok_and(|p| p.needs.is_empty()) {
                for &p in &result.anchors {
                    draft.beacon(p)?;
                }
                *b = draft;
                return Ok(result);
            }
            if pass == 0 {
                for &p in &result.anchors {
                    draft.beacon(p)?;
                }
                if guard::relieve(&mut draft, self.size, self.job)? {
                    *b = draft;
                    return Ok(result);
                }
            }
            // A fixed load with no free site cannot be served by swapping
            // beacons alone. Recompute its candidates after clearing the belts.
            let missing = match needs {
                Err(error) if pass == 0 => {
                    let mut cleared = b.clone();
                    if !guard::relieve(&mut cleared, self.size, self.job)? {
                        return Err(error);
                    }
                    *b = cleared;
                    m = self.model(b, &[]);
                    retained = result.anchors;
                    continue;
                }
                other => other?,
            };
            retained = result.anchors;
            pads.side = missing.side;
            pads.needs.extend(missing.needs);
        }
        Err("插件塔与电网的联合覆盖未收敛".into())
    }

    /// Pending links keep both approach tiles and their inserters fixed.
    /// After routing, the same search can also exchange equivalent contacts.
    fn reclaim(
        &self,
        b: &mut Board,
        rows: &[Row],
        costs: &BTreeMap<P, f64>,
        first: &Solution,
        clearance: Clearance,
        pending: Option<&[Link]>,
    ) -> Answer<Option<Solution>> {
        let mut relieved = b.clone();
        relieved.occ.retain(|&p, _| !clearance.allows(p));
        // Moving an arm releases its footprint while its service remains
        // attached to the same machine and material.
        let mut model = self.with_clearances(b, &relieved, pending.unwrap_or_default());
        let mut prices = costs.clone();
        let mut allowed = 0;
        model.sites.retain(|s| {
            let footprint = square(s.pos, 3).collect::<BTreeSet<_>>();
            let count = footprint.iter().filter(|p| b.occ.contains_key(p)).count();
            if count == 0 {
                return true;
            }
            if clearance.conflict(&footprint).is_some() {
                return false;
            }
            *prices.entry(s.pos).or_default() += 3. + count as f64;
            allowed += 1;
            true
        });
        if allowed == 0 {
            return Ok(None);
        }
        let none = Pads {
            side: 1,
            needs: Vec::new(),
        };
        let mut retained = first.anchors.clone();
        let mut attempted = BTreeSet::new();
        for pass in 0..8 {
            let chosen = solve::solve(
                &model,
                rows,
                &prices,
                &none,
                self.settings.margin,
                pass,
                &retained,
            );
            if !chosen.valid() {
                return Ok(None);
            }
            if !attempted.insert(chosen.anchors.clone()) {
                return Ok(None);
            }
            let cuts = chosen
                .anchors
                .iter()
                .flat_map(|&p| square(p, 3))
                .collect::<BTreeSet<_>>();
            if let Some(bad) = clearance.conflict(&cuts) {
                model.sites.retain(|s| !square(s.pos, 3).any(|q| q == bad));
                retained = chosen.anchors;
                continue;
            }
            let mut draft = b.clone();
            clearance.apply(&mut draft, &cuts)?;
            if pending.is_some() {
                *b = draft;
                return Ok(Some(chosen));
            }
            let result = self.finish(&mut draft, rows, costs, &chosen)?;
            if result.valid() {
                *b = draft;
                return Ok(Some(result));
            }
            retained = result.anchors;
        }
        Ok(None)
    }

    /// The score of a cut accounts for entire affected routes. A shorter
    /// geometric overlap can be costlier if it cuts several independent belts.
    fn reroute(
        &self,
        base: &Board,
        b: &mut Board,
        rows: &[Row],
        costs: &BTreeMap<P, f64>,
        failed: &Solution,
    ) -> Option<usize> {
        let mut candidates = self.model(base, self.links);
        let replay = super::replay::Replay::new(base, b, self.links, self.job, self.size);
        let mut prices = costs.clone();
        for &p in &failed.anchors {
            prices.insert(p, -0.95);
        }
        let mut cuts = BTreeSet::new();
        candidates.sites.retain(|s| {
            let Some(add) = replay.price(s.pos) else {
                return false;
            };
            if add > 0. {
                cuts.insert(s.pos);
                *prices.entry(s.pos).or_default() += add;
            }
            true
        });
        if cuts.is_empty() {
            return None;
        }
        let none = Pads {
            side: 1,
            needs: Vec::new(),
        };
        let mut tried = BTreeSet::new();
        for pass in 0..4 {
            let chosen = solve::solve(&candidates, rows, &prices, &none, 0., pass, &failed.anchors);
            if !chosen.valid() {
                break;
            }
            let missing = chosen
                .anchors
                .intersection(&cuts)
                .copied()
                .collect::<BTreeSet<_>>();
            if missing.is_empty() {
                break;
            }
            for &p in &missing {
                *prices.entry(p).or_default() += 10.;
            }
            if !tried.insert(missing.clone()) {
                continue;
            }
            let reserve = chosen
                .anchors
                .iter()
                .flat_map(|&p| square(p, 3))
                .collect::<BTreeSet<_>>();
            let fees = fees(&chosen, costs, self.settings.price, false, &BTreeMap::new());
            let seed = self.settings.seed.wrapping_add(pass as u32);
            let Some((mut draft, rounds)) = replay.run(&reserve, &fees, seed) else {
                continue;
            };
            let Ok(result) = self.finish(&mut draft, rows, costs, &chosen) else {
                continue;
            };
            if result.valid() {
                *b = draft;
                return Some(rounds);
            }
        }
        None
    }

    fn run(&self, b: &mut Board) -> Answer<usize> {
        let model = self.model(b, self.links);
        let pool = self
            .job
            .design
            .get("pool_capacity")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let rows = solve::rows(
            &model,
            self.cells,
            self.offsets,
            pool,
            false,
            Some((b, self.links)),
        );
        let count = rows.len();
        let mut seed=BTreeSet::new();
        let first = self.route_rows(b, model, rows,&mut seed);
        if first.is_ok() || !pool {
            return first;
        }
        // Independent station targets give margin against uneven feeding.
        // Relax them only when the common outlet can carry the pooled rate.
        let model = self.model(b, self.links);
        let mut pooled = solve::rows(
            &model,
            self.cells,
            self.offsets,
            pool,
            true,
            Some((b, self.links)),
        );
        let before=pooled.len();
        super::delivery::pool(&mut pooled,&model,self.cells,self.offsets,self.plan);
        if pooled.len()==before{seed.clear();}
        if pooled.len() >= count {
            return first;
        }
        self.route_rows(b, model, pooled,&mut seed)
    }

    fn preferences(&self, model: &Model) -> BTreeMap<P, f64> {
        let mut costs = solve::preferences(model, self.settings.share);
        // A retained site is a preference. Routing or power reservations
        // can still force a different coverage solution.
        if let Some(sites) = self
            .job
            .floor
            .get("assignment")
            .and_then(|a| a["pads"].as_array())
        {
            for point in sites {
                let Some((x, y)) = point[0].as_i64().zip(point[1].as_i64()) else {
                    continue;
                };
                if let Some(cost) = costs.get_mut(&P(x as i32, y as i32)) {
                    *cost -= 1.;
                }
            }
        }
        costs
    }

    // The probe and the committed route use the same service reservations
    // and the same set of candidate tower pads.
    fn prepare(&self,b:&Board,mut model:Model,rows:&[Row],seed:&mut BTreeSet<P>) ->
        Answer<(Board,Model,Solution,BTreeMap<P,f64>)>{
        let cfg = &self.settings;
        let mut costs = self.preferences(&model);
        let none = Pads {
            side: 1,
            needs: Vec::new(),
        };
        let mut planned = solve::solve(
            &model,
            rows,
            &costs,
            &none,
            cfg.margin,
            0,
            seed,
        );
        // Independent chains give a useful starting point even when
        // a single stage falls short of an equal share of the demand.
        seed.clone_from(&planned.anchors);
        let mut base = b.clone();
        let sites = guard::protect(
            &mut base,
            self.size,
            self.job,
            self.links,
            &planned.anchors,
            cfg.reserve,
        )?;
        if !sites.is_empty() {
            model = self.model(&base, self.links);
            planned = solve::solve(
                &model,
                rows,
                &costs,
                &none,
                cfg.margin,
                0,
                &BTreeSet::new(),
            );
        }
        if !planned.valid() {
            let clearance = Clearance::salvage(&base, Some(self.links));
            if let Some(other) = self.reclaim(
                &mut base,
                rows,
                &costs,
                &planned,
                clearance,
                Some(self.links),
            )? {
                planned = other;
                model = self.model(&base, self.links);
            }
        }
        if !planned.valid() {
            #[cfg(not(target_arch = "wasm32"))]
            if std::env::var_os("FBG_TRACE_TOWERS").is_some() {
                self.trace(&base, &model, &planned, &planned, 0);
            }
            return Err(format!(
                "预布线前最弱生产组的插件塔覆盖率为 {:.2}%",
                planned.minimum * 100.
            ));
        }
        if crate::power::ports::required(&base, self.job) {
            let mut trial = base.clone();
            for link in self.links {
                trial.reserved.extend([link.from.next(), link.to.before()]);
            }
            for &(p, d, _) in &base.faces {
                trial.reserved.insert(p.step(d, 1));
            }
            if crate::power::ports::place(
                &mut trial,
                self.size,
                &planned.anchors,
                &planned.critical,
                &BTreeSet::new(),
                false,
                crate::power::ports::radius(self.job),
            )
            .is_ok()
            {
                trial.reserved = base.reserved.clone();
                let next = self.model(&trial, self.links);
                let plan =
                    solve::solve(&next, rows, &costs, &none, cfg.margin, 0, &planned.anchors);
                if plan.valid() {
                    base = trial;
                    model = next;
                    planned = plan;
                }
            }
        }
        planned = self.propose(&base, &model, rows, &costs, planned);
        if cfg.lines {
            if let Some(ordered) =
                super::lines::forecast(&base, &model, &planned.anchors, self.job, self.plan)
                    .and_then(|sites| solve::check_anchors(&model, rows, &sites, cfg.margin))
            {
                for &p in &ordered.anchors {
                    let price = costs.entry(p).or_default();
                    *price = (*price + 1.) * 0.7 - 1.;
                }
                planned = ordered;
            }
        }
        Ok((base,model,planned,costs))
    }

    /// Make the pads of a deficient service a placement constraint on the
    /// next complete route. An endpoint of a frozen neighbouring path may
    /// need to move before a local cut can be reconnected.
    fn protect_rows(
        &self,base:&Board,model:&Model,rows:&[Row],costs:&BTreeMap<P,f64>,
        planned:&Solution,failed:&Solution,penalty:&BTreeMap<P,i32>,
    )->Option<(Board,usize)>{
        if !self.job.floor.get("recovery_pack").is_some_and(|v|v==true)
            || self.settings.repairs==0 || failed.weak.is_empty()
            || (failed.weak.len()>2 && failed.minimum<0.8){return None;}
        let mut reserve=BTreeSet::new();
        for s in &model.sites {
            if planned.anchors.contains(&s.pos) &&
              s.ids.iter().any(|&id|failed.weak.contains(&model.clients[id].group)){
                reserve.extend(square(s.pos,3));
            }
        }
        if reserve.is_empty(){return None;}
        let mut draft=base.clone();
        draft.reserved.extend(&reserve);
        let seed=self.settings.seed.wrapping_add(self.settings.repairs as u32).wrapping_add(1);
        let cost=fees(planned,costs,self.settings.price,false,penalty);
        let rounds=fabric::negotiated(&mut draft,self.size,self.links,seed,&cost,self.job).ok()?;
        draft.reserved.retain(|q|!reserve.contains(q) || base.reserved.contains(q));
        let mut result=self.finish(&mut draft,rows,costs,planned).ok()?;
        if !result.valid(){
            let clearance=Clearance::new(&draft);
            result=self.reclaim(&mut draft,rows,costs,&result,clearance,None).ok()??;
        }
        result.valid().then_some((draft,rounds))
    }

    fn route_rows(&self, b: &mut Board, model: Model, rows: Vec<Row>, seed:&mut BTreeSet<P>) -> Answer<usize> {
        let cfg=&self.settings;
        let (base,model,planned,costs)=self.prepare(b,model,&rows,seed)?;
        let mut penalty = BTreeMap::new();
        let mut rounds = 0;
        let mut last = String::new();
        for pass in 0..=cfg.repairs {
            let cost = fees(&planned, &costs, cfg.price, false, &penalty);
            let mut draft = base.clone();
            let seed = cfg.seed.wrapping_add(pass as u32);
            rounds += fabric::negotiated(&mut draft, self.size, self.links, seed, &cost, self.job)?;
            let mut result = self.finish(&mut draft, &rows, &costs, &planned)?;
            if !result.valid() {
                let clearance = Clearance::new(&draft);
                if let Some(restored) =
                    self.reclaim(&mut draft, &rows, &costs, &result, clearance, None)?
                {
                    result = restored;
                }
            }
            if result.valid() {
                *b = draft;
                return Ok(rounds);
            }
            if cfg.repairs > 0 {
                if let Some(extra) = self.reroute(&base, &mut draft, &rows, &costs, &result) {
                    *b = draft;
                    return Ok(rounds + extra);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            if std::env::var_os("FBG_TRACE_TOWERS").is_some() {
                self.trace(&draft, &model, &planned, &result, pass);
            }
            last = format!(
                "布线后最弱生产组的插件塔覆盖率为 {:.2}%，缺少 {} 处供电",
                result.minimum * 100.,
                result.power_missing
            );
            let mut blocked = false;
            for s in &model.sites {
                if !planned.anchors.contains(&s.pos)
                    || !square(s.pos, 3).any(|p| draft.occ.contains_key(&p))
                {
                    continue;
                }
                if result.power_missing > 0
                    || s.ids
                        .iter()
                        .any(|&j| result.weak.contains(&model.clients[j].group))
                {
                    *penalty.entry(s.pos).or_default() += (2. * cfg.price).round() as i32;
                    blocked = true;
                }
            }
            if !blocked || pass == cfg.repairs {
                // Repacking buried stretches changes site order in the
                // covering heuristic. Keep the stable search frontier first.
                let clearance = Clearance::salvage(&draft, None);
                if self
                    .reclaim(&mut draft, &rows, &costs, &result, clearance, None)?
                    .is_some()
                {
                    *b = draft;
                    return Ok(rounds);
                }
                if let Some((repaired,extra))=self.protect_rows(&base,&model,&rows,&costs,&planned,&result,&penalty){
                    *b=repaired;
                    return Ok(rounds+extra);
                }
                break;
            }
        }
        Err(last)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn trace(&self, board: &Board, m: &Model, planned: &Solution, actual: &Solution, pass: usize) {
        eprintln!(
            "route pass={pass} worst={:.6} unpowered={} cost={:.3}",
            actual.minimum, actual.power_missing, actual.cost
        );
        for &k in &actual.weak {
            let group = &m.groups[k];
            let recipe=group.name(self.plan);
            let mut available = 0.;
            for (j, c) in m.clients.iter().enumerate().filter(|(_, c)| c.group == k) {
                let n = c.sites().filter(|p| actual.anchors.contains(p)).count() + m.fixed[j];
                available += c.rate(&m.speeds, n);
            }
            eprintln!(
                "group={k} {recipe} supplied={available:.5} required={:.5} {:?}",
                m.demand[k], group.positions
            );
        }
        for site in &m.sites {
            if !planned.anchors.contains(&site.pos)
                || !site
                    .ids
                    .iter()
                    .any(|&j| actual.weak.contains(&m.clients[j].group))
            {
                continue;
            }
            let blocked = square(site.pos, 3)
                .filter_map(|p| board.get(p).map(|e| (p, &e.name, &e.cargo)))
                .collect::<Vec<_>>();
            if !blocked.is_empty() {
                eprintln!("beacon={:?} conflicts={blocked:?}", site.pos);
            }
        }
    }
}

fn preview(
    job: &Job,
    plan: &Plan,
    trial: usize,
    g: &crate::synthesis::Graph,
    p: &crate::placement::Placement,
) -> (Model, Solution) {
    let cells = g.blocks.iter().map(|b| b.cell.clone()).collect::<Vec<_>>();
    let env = Layout {
        size: p.size,
        links: &p.links,
        job,
        plan,
        cells: &cells,
        offsets: &p.offsets,
        settings: Settings::new(job, trial),
    };
    env.preview(&p.b)
}

impl Layout<'_> {
fn preview(&self, b:&Board) -> (Model,Solution) {
    let model = self.model(b, self.links);
    let pool = self.job
        .design
        .get("pool_capacity")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let rows = solve::rows(
        &model,
        self.cells,
        self.offsets,
        pool,
        false,
        Some((b, self.links)),
    );
    let costs = self.preferences(&model);
    let result = solve::solve(
        &model,
        &rows,
        &costs,
        &Pads {
            side: 1,
            needs: Vec::new(),
        },
        self.settings.margin,
        0,
        &BTreeSet::new(),
    );
    (model, result)
}
}

pub(crate) struct Projection {
    pub routes: fabric::Preview,
    pub cover: Coverage,
    pub initial: f64,
    pub lost: Vec<P>,
}

/// An occupied tile invalidates the entire beacon footprint. Recompute maximal
/// service on the surviving sites, since one site can replace several others.
pub(crate) fn project(job:&Job, plan:&Plan, trial:usize, g:&crate::synthesis::Graph,
                      p:&crate::placement::Placement) -> Answer<Projection> {
    let cells = g.blocks.iter().map(|b| b.cell.clone()).collect::<Vec<_>>();
    let env = Layout { size:p.size, links:&p.links, job, plan, cells:&cells, offsets:&p.offsets, settings:Settings::new(job,trial) };
    let cfg=&env.settings;
    let staged;
    let (board,model,plan,costs)=if job.floor.get("recovery_pack").is_some_and(|v|v==true) {
        let model=env.model(&p.b,&p.links);
        let pool=job.design.get("pool_capacity").and_then(|v|v.as_bool()).unwrap_or(true);
        let rows=solve::rows(&model,&cells,&p.offsets,pool,false,Some((&p.b,&p.links)));
        let (base,m,planned,costs)=env.prepare(&p.b,model,&rows,&mut BTreeSet::new())?;
        staged=base;
        (&staged,m,planned,costs)
    } else {
        let (model,plan)=env.preview(&p.b);
        let costs=env.preferences(&model);
        (&p.b,model,plan,costs)
    };
    let prices=fees(&plan,&costs,cfg.price,false,&BTreeMap::new());
    let routes=fabric::priced_probe(board,p.size,&p.links,cfg.seed,job,&prices)?;
    let lost=plan.anchors.iter().filter(|&&a|square(a,3).any(|q|routes.occupied.contains(&q))).copied().collect::<Vec<_>>();
    let initial=plan.minimum;
    let (model,solution)=if lost.is_empty(){
        (model,plan)
    } else {
        let mut draft=board.clone();
        draft.reserved.extend(&routes.occupied);
        env.preview(&draft)
    };
    Ok(Projection {routes,cover:Coverage::new(&model,&solution),initial,lost})
}

pub(crate) struct Coverage {
    pub minimum: f64,
    pub weak: Vec<P>,
    pub pads: Vec<P>,
}

pub(crate) fn coverage(
    job: &Job,
    plan: &Plan,
    trial: usize,
    graph: &crate::synthesis::Graph,
    p: &crate::placement::Placement,
) -> Coverage {
    let (model, allocation) = preview(job, plan, trial, graph, p);
    Coverage::new(&model,&allocation)
}

impl Coverage {
fn new(model:&Model,allocation:&Solution)->Self{
    let weak = allocation
        .weak
        .iter()
        .flat_map(|&id| model.groups[id].positions.iter().copied())
        .collect();
    Coverage {
        minimum: allocation.minimum,
        weak,
        pads: allocation.anchors.iter().copied().collect(),
    }
}
}

pub(crate) fn estimated_coverage(
    job: &Job,
    plan: &Plan,
    trial: usize,
    graph: &crate::synthesis::Graph,
    p: &crate::placement::Placement,
) -> f64 {
    preview(job, plan, trial, graph, p).1.minimum
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn quote(
    job: &Job,
    plan: &Plan,
    trial: usize,
    g: &crate::synthesis::Graph,
    p: &crate::placement::Placement,
) -> serde_json::Value {
    use serde_json::json;
    let (model, result) = preview(job, plan, trial, g, p);
    let mut owners = BTreeMap::new();
    for (i, c) in g.blocks.iter().map(|b| &b.cell).enumerate() {
        for p0 in c.demands().iter().flat_map(|s| s.centers.iter()) {
            owners.insert(*p0 + p.offsets[i], i);
        }
    }
    let mut totals = vec![0.; model.groups.len()];
    let mut served = vec![Vec::new(); model.groups.len()];
    for (j, c) in model.clients.iter().enumerate() {
        let n = c.sites().filter(|t| result.anchors.contains(t)).count() + model.fixed[j];
        totals[c.group] += c.rate(&model.speeds, n);
        served[c.group].push(json!([c.pos.0, c.pos.1, n, c.limit]));
    }
    let groups=model.groups.iter().enumerate().map(|(i,g)|{
        let recipe=g.name(plan);
        json!({"owner":owners.get(&g.positions[0]),"recipe":recipe,"positions":served[i],"rate":totals[i],"need":model.demand[i],"weak":result.weak.contains(&i)})
    }).collect::<Vec<_>>();
    let sites = model
        .sites
        .iter()
        .map(|s| json!([s.pos.0, s.pos.1]))
        .collect::<Vec<_>>();
    let installed = result
        .anchors
        .iter()
        .map(|p| [p.0, p.1])
        .collect::<Vec<_>>();
    json!({"groups":groups,"sites":sites,"installed":installed,"minimum":result.minimum})
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn route(
    b: &mut Board,
    size: P,
    links: &[Link],
    job: &Job,
    plan: &Plan,
    cells: &[Cell],
    offsets: &[P],
    trial: usize,
) -> Answer<usize> {
    let layout = Layout {
        size,
        links,
        job,
        plan,
        cells,
        offsets,
        settings: Settings::new(job, trial),
    };
    layout.run(b)
}
