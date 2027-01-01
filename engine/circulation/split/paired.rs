//! Opposite production banks share a gas header. One separator also
//! supplies the burner circuit while the delivery belt is stopped.
use super::*;

impl Line<'_> {
    pub(super) fn paired(&self, job:&Job, plan:&Plan, trial:usize, level:u8) -> Answer<Candidate> {
        let pairs = self.source.runs_s / self.source.capacity(0);
        let users = self.consumer.runs_s / self.consumer.capacity(0);
        let needed = ((pairs / job.utilization).max((users/job.utilization+1.)/2.) / 2. - EPS).ceil();
        if needed > 128. || plan.outputs_s[self.product] > plan.belts.output.rate(data(), self.product) + EPS {
            return Err("对置分离区超过单带容量".into());
        }
        let counts = needed.max(1.) as i32;
        let pitch = 12 + ((trial / 2) % 2) as i32;
        let first = 15 + (trial % 2) as i32;
        let mid = 9 + ((trial / 4) % 2) as i32;
        let last = first + pitch * (counts - 1);
        let merge = last + 8;
        let size = P(merge + 2, mid * 2 + 1);
        let mut b=Board::default();
        let fuel = P(3,mid+2);
        supply::attach(&mut b,self.fuel,fuel,N,None,None)?;
        for face in [N,E] {
            crate::heat::self_fueled::install(&mut b, fuel.step(face,4),face^2,0,self.combustible,0)?;
        }
        b.port(P(0,mid-5), self.raw, false)?;
        b.port(P(0,mid+2+(trial/2%3) as i32), self.oil, false)?;
        for s in [-1,1] {
            let out = forward(s);
            let y = mid + 3*s;
            let lane = mid + 6*s;
            for i in 0..counts {
                let x=first+pitch*i;
                supply::attach(&mut b,self.source,P(x,y),out,None,None)?;
                if i>0 {
                    let inlet=P(x+s,y+2*s);
                    let prev=inlet.step(W,pitch);
                    let lead=(pitch-11).max(1);
                    for dx in 1..lead {b.pipe(prev.step(E,dx),self.raw)?;}
                    tube(&mut b,prev.step(E,lead),inlet.step(W,1),E,self.raw)?;
                    b.terminals.get_mut(self.raw).unwrap().retain(|&p|p!=inlet);
                    b.faces.retain(|(p,_,_)|*p!=inlet);
                }
                for side in [-1,1] {
                    let wide=side==s && !(i==0 && s<0);
                    let arm=P(x+side*(2+i32::from(wide && trial/8%2==1)),y);
                    if i==0 && s<0 && side<0 {
                        continue;
                    }
                    let at=P(x+side*(4+i32::from(wide)),y);
                    supply::attach(&mut b,self.consumer,at,out^2,None,None)?;
                    let hand=if wide{crate::inserters::LONG}else{"fast-inserter"};
                    b.add(hand,arm,if side>0{W}else{E},json!({}))?;
                    b.tag(arm,self.solid);
                    let drop=at.step(out,2);
                    b.add("inserter",drop,out^2,json!({}))?;
                    b.tag(drop,self.product);
                }
            }
            let start=if s<0 {first+4} else {first-4};
            for x in start..merge {
                b.belt(P(x,lane),E)?;
                b.tag(P(x,lane), self.product);
            }
        }
        let top = trial % 2 == 0;
        let exit = mid + if top {-6} else {6};
        for y in mid-6..=mid+6 {
            b.belt(P(merge,y),if y==exit {E}else if top {N}else{S})?;
            b.tag(P(merge,y),self.product);
        }
        b.port(P(merge+1,exit),self.product,true)?;
        for side in [-1,1] {
            let y=mid+side;
            let mut buried=std::collections::BTreeSet::new();
            for i in 0..counts {
                let x=first+i*pitch;
                let mut span=|from:i32,to:i32| -> Answer<()> {
                    let a=x+side*from;
                    let z=x+side*to;
                    buried.extend(a.min(z)..=a.max(z));
                    tube(&mut b,P(a.min(z),y),P(a.max(z),y),E,self.vapour)
                };
                span(-3,0)?;
                if side>0 || i>0 {span(2,4)?;}
            }
            for x in first-4..=last+4+i32::from(side>0) {
                if !buried.contains(&x){b.pipe(P(x,y),self.vapour)?;}
            }
        }
        let head=P(first-4,mid);
        b.terminals.get_mut(self.vapour).unwrap().retain(|&p|p.0<=head.0);
        // Keep one thermal path from each ignition source through the fluid headers.
        for y in mid-6..=mid-4 {
            b.add(HEAT,P(fuel.0,y),N,json!({}))?;
        }
        for x in fuel.0+4..first {
            b.add(HEAT,P(x,mid),N,json!({}))?;
        }
        b.faces.retain(|(p,_,k)|k!=self.vapour || p.0<head.0);
        let variants=relief::options(self,&b,plan,job,level,P(first,mid-3),size,trial)?;
        let mut winner=None;
        let mut error=String::from("没有同时满足热网和接管条件的余料处理位置");
        for (draft,arm) in variants {
            let candidate=self.commission(draft,arm,size,job,plan,trial);
            match candidate {
                Ok(c)=>{
                    let n=|key:&str|c.metrics[key].as_u64().unwrap_or_default();
                    let score=(n("area"),n("heat_pipes")+n("pipe_entities"),c.heating["longest_path"].as_u64(),n("routing_tiles"));
                    if winner.as_ref().is_none_or(|(s,_)|&score<s){winner=Some((score,c));}
                }
                Err(why)=>error=why,
            }
        }
        winner.map(|(_,c)|c).ok_or(error)
    }
    fn commission(&self,mut b:Board,drain:P,size:P,job:&Job,plan:&Plan,trial:usize)->Answer<Candidate>{
        let rounds=crate::heat::negotiate_headers(&mut b,size,&[],job,trial)?;
        let id=b.occ[&drain];
        self.sensor(&mut b, id, false)?;
        crate::heat::extend_ports(&mut b)?;
        crate::power::construction(&mut b,size,job)?;
        crate::power::install(&mut b,size,job,&plan.surface)?;
        let heating=crate::heat::self_fueled::commission(&mut b,self.combustible,job)?;
        let mut dispatch=plan.clone();
        let op=dispatch.processes.iter_mut().find(|op|op.recipe==self.fuel.recipe).unwrap();
        let consumed=heating["fuel_per_s"].as_f64().ok_or("缺少热网燃料率")?;
        let target=consumed/op.outputs[self.combustible];
        if target>op.runs_s+EPS || target>op.capacity(0)+EPS{return Err("单区供热超出余气供给".into())}
        dispatch.fluid_void_s.insert(self.vapour.into(), (op.runs_s-target)*op.inputs[self.vapour]);
        dispatch.inputs_s.insert(self.oil.into(),target*op.inputs[self.oil]);
        dispatch.recycle_s.insert(self.combustible.into(),consumed);
        op.runs_s=target;
        let loads=loads(&b,&dispatch)?;
        let metrics=report::estimate(&b,job,&dispatch,&heating);
        let candidate=Candidate{compaction_sites:None,dispatch:Some(std::sync::Arc::new(dispatch)),b,metrics,loads,trial,rounds,heating,replay:Value::Null};
        candidate.check(job,plan)?;
        Ok(candidate)
    }
}
