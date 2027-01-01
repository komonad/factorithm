//! A separator with coupled solid and fluid products. A pair of consumers
//! takes the solid directly. Excess fluid becomes fuel for the local heat grid.
use super::*;

mod paired;
mod relief;

pub(super) struct Line<'a> {
    source: &'a Process,
    consumer: &'a Process,
    fuel: &'a Process,
    solid: &'a str,
    product: &'a str,
    vapour: &'a str,
    raw: &'a str,
    oil: &'a str,
    combustible: &'a str,
}

impl<'a> Line<'a> {
    pub(super) fn recognize(plan: &'a Plan) -> Option<Self> {
        let db = data();
        if plan.processes.len() != 3 || plan.inputs_s.len() != 2
            || !db.heating.contains(&plan.surface)
            || !plan.inputs_s.keys().all(|k| db.is_fluid(k)) {
            return None;
        }
        let product = one(plan.outputs_s.keys())?;
        let combustible = one(plan.recycle_s.keys())?;
        let make = |k: &str| plan.processes.iter().find(|op| op.outputs.contains_key(k));
        let consumer = make(product)?;
        let solid = feed(consumer).ok()?;
        let vapour = one(consumer.inputs.keys().filter(|k| db.is_fluid(k)))?;
        let source = make(solid)?;
        let raw = one(source.inputs.keys())?;
        let fuel = make(combustible)?;
        let oil = one(fuel.inputs.keys().filter(|k| k.as_str() != vapour))?;
        if db.is_fluid(product) || !db.thermal.fuels.contains_key(combustible)
            || !source.outputs.contains_key(vapour) || source.outputs.len() != 2
            || !fuel.inputs.contains_key(vapour) || !plan.inputs_s.contains_key(raw)
            || !plan.inputs_s.contains_key(oil) || raw == oil
            || [source, consumer, fuel].iter().any(|op| db.machines[&op.machine].size != 3)
            || !db.recipes.get(&format!("{solid}-recycling")).is_some_and(|r|
                r.outputs.len() == 1 && r.outputs[0].0 == solid)
        {
            return None;
        }
        Some(Self {source,consumer,fuel,solid,product,vapour,raw,oil,combustible})
    }

    fn route_headers(&self, b: &mut Board, size: P, job: &Job, trial: usize) -> Answer<usize> {
        let rounds = crate::heat::negotiate_headers(b, size, &[], job, trial)?;
        // A sensor wire pins its reader. Select the tap on the live header
        // after redundant paths from the joint heat and fluid solve are gone.
        if let Some((routed, _)) = crate::normalize::pipes::resolved(b) {
            *b = routed;
        }
        Ok(rounds)
    }

    fn sensor(&self, b: &mut Board, arm: usize, high: bool) -> Answer<()> {
        let at = b.entities[arm].pos;
        let reader = b.entities.iter().enumerate()
            .filter(|(_, e)| e.name == "pipe" && e.cargo.iter().any(|k| k == self.vapour))
            .filter(|(_, e)| e.pos.distance(at) <= 9)
            .filter(|(id,_)| !b.wires.iter().any(|w|w[0]==id+1 || w[2]==id+1))
            .min_by_key(|(_, e)| (e.pos.distance(at), e.pos))
            .map(|(id, _)| id).ok_or("缺少邻近的气体测量管段")?;
        let (cmp, limit) = if high { (">", 75) } else { ("<", 20) };
        b.entities[arm].attrs["control_behavior"] = json!({"circuit_enabled":true,
            "circuit_condition":{"first_signal":{"type":"fluid","name":self.vapour},
            "comparator":cmp,"constant":limit}});
        b.wire(reader, arm, 2);
        Ok(())
    }

    fn rows(&self, job: &Job, plan: &Plan, trial: usize) -> Answer<(i32, i32)> {
        let db = data();
        let pairs = (self.source.runs_s / self.source.capacity(0))
            .max(self.consumer.runs_s / (2. * self.consumer.capacity(0)));
        let units = (pairs / job.utilization - EPS).ceil().max(1.);
        let heat = db.thermal.fuels[self.combustible] * db.thermal.effectivity;
        let burn = plan.recycle_s[self.combustible] * heat;
        let minimum = (self.fuel.runs_s / self.fuel.capacity(0))
            .max(burn / (2. * crate::heat::tower_watts()))
            .max(units / 128.);
        let lane = plan.belts.output.rate(db, self.product) / 2.;
        if plan.outputs_s[self.product] > lane + EPS {
            return Err(format!("{} 超出汇流单车道能力", self.product));
        }
        if units.max(minimum) > crate::fabric::GRID_TILES as f64 {
            return Err("分离单元超出布线网格".into());
        }
        let units = units as i32;
        let mut rows = (minimum - EPS).ceil().max(1.) as i32;
        if let Some(depth) = job.max_depth {
            let pitch = 12 + (trial % 2) as i32;
            let usable = ((depth - 16) / pitch).max(1);
            rows = rows.max((units + usable - 1) / usable);
        }
        if trial / 16 % 2 == 1 {
            if let Some(divisor) = (rows+1..=units).find(|n| units % n == 0) {
                rows = divisor;
            }
        }
        Ok((rows, (units + rows - 1) / rows))
    }

    pub(super) fn build(&self, job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
        if let Some(level) = job.fluid_overflow.get(self.vapour).copied().filter(|&v|v>0) {
            if self.consumer.runs_s > 2.*self.consumer.capacity(0)+EPS {
                return self.paired(job, plan, trial, level);
            }
        }
        let (rows, n) = self.rows(job, plan, trial)?;
        let db = data();
        let heat = db.thermal.fuels[self.combustible] * db.thermal.effectivity;
        let starter = n > 1 || plan.recycle_s[self.combustible] * heat >
            rows as f64 * crate::heat::tower_watts() + EPS;
        let mut b = Board::default();
        let y = 5 + ((trial / 2) % 2) as i32;
        let reach = i32::from(n>1);
        let pitch = 11 + reach + (trial % 2) as i32;
        let first = 14 + reach + ((trial / 4) % 2) as i32;
        let last = first + pitch * (n - 1);
        let width = last + 8;
        let spill=job.fluid_overflow.get(self.vapour).copied().filter(|&level|level>0);
        let turn = spill.is_some() && n > 1 && trial % 4 < 2;
        let fuel_center = P(3,y);
        supply::attach(&mut b, self.fuel, fuel_center, S, None, None)?;
        let oil_y = y + 3;
        if rows == 1 {
            b.port(P(0, oil_y), self.oil, false)?;
            b.port(P(0, y - 2), self.raw, false)?;
        }
        crate::heat::self_fueled::install(&mut b, P(7,y), W, 0, self.combustible, 0)?;
        if starter {
            // Both ignition loads can feed directly from the fuel plant.
            // Keep the first separator reachable across the intake header.
            crate::heat::self_fueled::install(&mut b, P(3,y-4), S, 0, self.combustible, 0)?;
        }
        let dump = P(5,y-1);
        let mut controls = Vec::new();
        if let Some(level)=spill {
            let mut drain = Board::default();
            crate::synthesis::overflow::install(&mut drain,job,&plan.surface,self.vapour,level,P(0,0),-1)?;
            if turn {
                drain.rotate_cw();
                let (lo, _) = drain.bounds();
                b.append(&drain, P(2, y+3) - lo)?;
            } else {
                b.append(&drain, P(4, y+7))?;
            }
        } else {
            controls.push((dump,true));
            b.add("fast-inserter", dump, W, json!({}))?;
            b.tag(dump,self.combustible);
        }
        let lane = y-3;
        for x in first-4-reach..width-1 {
            b.belt(P(x,lane), E)?;
            b.tag(P(x,lane), self.product);
        }
        if rows == 1 {
            b.port(P(width-1,lane), self.product,true)?;
        }
        for i in 0..n {
            let x = first + i*pitch;
            supply::attach(&mut b, self.source,P(x,y), N,None,None)?;
            if i>0 {
                let head=P(x-1,y-2);
                let prev=head.step(W,pitch);
                let lead=(pitch-11).max(1);
                for j in 1..lead {b.pipe(prev.step(E,j),self.raw)?;}
                tube(&mut b,prev.step(E,lead),head.step(W,1),E,self.raw)?;
                b.terminals.get_mut(self.raw).ok_or("缺少分离器进液口")?.retain(|&p|p!=head);
                b.faces.retain(|(p,_,_)|*p!=head);
            }
            for s in [-1,1] {
                let wide=reach * i32::from(s<0);
                let at = P(x+(4+wide)*s,y);
                supply::attach(&mut b,self.consumer,at,S,None,None)?;
                let grab=P(x+(2+wide)*s,y);
                let arm=if wide==1 {crate::inserters::LONG} else {"fast-inserter"};
                b.add(arm,grab,if s>0 {W} else {E},json!({}))?;
                b.tag(grab,self.solid);
                let drop=at.step(N,2);
                b.add("inserter",drop,S,json!({}))?;
                b.tag(drop,self.product);
            }
            // With the product belt stopped, a full solid output would
            // also stop production of the gas used for heating.
            let drain=P(x+i32::from(n>1),y+2);
            b.add(crate::inserters::LONG,drain,N,json!({}))?;
            b.tag(drain,self.solid);
            controls.push((drain,false));
            let s=if trial%4<2 {1} else {-1};
            let track=x+i32::from(n>1);
            b.add("recycler",P(track,y+5),if s>0{E}else{W},json!({}))?;
            b.add("recycler",P(track+4*s,y+5),if s>0{W}else{E},json!({}))?;
        }
        if n > 1 {
            let supply=y-2;
            b.pipe(P(1,supply),self.raw)?;
            let join=7+(trial%2) as i32;
            tube(&mut b,P(2,supply),P(join-1,supply),E,self.raw)?;
            b.pipe(P(join,supply),self.raw)?;
            tube(&mut b,P(join+1,supply),P(first-2,supply),E,self.raw)?;
            b.terminals.remove(self.raw);
            b.faces.retain(|(_,_,k)|k!=self.raw);
            let row=y+2;
            // The vapour header crosses only the excess-solid arm. Each
            // consumer keeps a surface connection at its own fluid socket.
            for i in 0..n {
                let x=first+i*pitch;
                if i>0 {
                    for a in x-pitch+5..x-4-reach { b.pipe(P(a,row),self.vapour)?; }
                }
                for a in x-3-reach..x-1 { b.pipe(P(a,row),self.vapour)?; }
                tube(&mut b,P(x,row),P(x+3,row),E,self.vapour)?;
            }
            let head=P(first-4-reach,row);
            b.terminals.get_mut(self.vapour).ok_or("缺少分离器出液口")?
                .retain(|&p|p.0<=head.0);
            b.faces.retain(|(p,_,k)|k!=self.vapour || p.0<head.0);
        }
        let height = b.bounds().1.1 + 1 + ((trial / 8) % 2) as i32;
        let size = if rows == 1 {
            P(width, height)
        } else {
            // Each row keeps its ignition circuit. The fluid router joins the
            // raw intakes and a single vertical belt collects all products.
            let margin = 2 + ((trial / 4) % 2) as i32;
            let collector = margin + width - 1;
            let size = P(collector + 2, height * rows);
            crate::fabric::check_grid(size)?;
            if n > 1 {
                b.pipe(P(0, y-2), self.raw)?;
            }
            let row = std::mem::take(&mut b);
            let local = std::mem::take(&mut controls);
            let mid = ((rows - 1) / 2) * height;
            b.port(P(0, mid+y-2), self.raw, false)?;
            b.port(P(0, mid+oil_y), self.oil, false)?;
            for i in 0..rows {
                let delta = P(margin, i * height);
                b.append(&row, delta)?;
                controls.extend(local.iter().map(|&(p, high)| (p+delta,high)));
            }
            let last = lane + (rows - 1) * height;
            let (end, dir) = if trial % 2 == 0 { (lane, N) } else { (last, S) };
            for row in lane..=last {
                let p = P(collector,row);
                b.belt(p, if row == end { E } else { dir })?;
                b.tag(p, self.product);
            }
            b.port(P(collector+1, end), self.product, true)?;
            size
        };
        let rounds = self.route_headers(&mut b, size, job, trial)?;
        for (p,high) in controls { let id=b.occ[&p]; self.sensor(&mut b,id,high)?; }
        crate::power::construction(&mut b,size,job)?;
        crate::power::install(&mut b,size,job,&plan.surface)?;
        let heating=crate::heat::self_fueled::commission(&mut b,self.combustible,job)?;
        let loads=loads(&b,plan)?;
        let metrics=report::estimate(&b,job,plan,&heating);
        let candidate=Candidate{compaction_sites:None,dispatch:None,b,metrics,loads,trial,rounds,heating,replay:Value::Null};
        candidate.check(job,plan)?;
        Ok(candidate)
    }
}
