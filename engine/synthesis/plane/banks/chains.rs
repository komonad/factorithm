//! Factor material demand into repeated downstream paths and shared producers.
use super::*;
use crate::catalog::Rates;
use upstream::{Edge, Unit};

#[derive(Clone, Debug)]
pub(super) struct Chain {
    /// Output first. Every downstream arm has one local predecessor on this path.
    pub path: Vec<usize>,
    /// A single shared producer or two interleaved producers.
    pub roots: Vec<usize>,
}

fn product(plan: &Plan, step: usize) -> Option<&str> {
    let op = plan.processes.get(step)?;
    if op.outputs.len() != 1 || data().machines[&op.machine].vector_to_place_result.is_some() {
        return None;
    }
    let item = op.outputs.keys().next()?;
    (!data().is_fluid(item) && provider(plan, item) == Some(step)).then_some(item)
}

fn grow(plan: &Plan, path: &mut Vec<usize>, out: &mut Vec<Chain>, depth: usize) {
    let op = &plan.processes[*path.last().unwrap()];
    let mut leaves = Vec::new();
    let mut branches = Vec::new();
    let mut feeds = 0;
    for item in op.inputs.keys().filter(|k| !data().is_fluid(k)) {
        feeds += 1;
        let Some(i) = provider(plan, item) else { continue };
        if path.contains(&i) || product(plan, i).is_none() {
            continue;
        }
        if plan.processes[i].inputs.keys().all(|k| data().is_fluid(k)) {
            leaves.push(i);
        } else {
            branches.push(i);
        }
    }
    for &i in &leaves {
        if feeds <= 3 {
            out.push(Chain { path: path.clone(), roots: vec![i] });
        }
        for &j in &leaves {
            if i != j && feeds <= 4 {
                out.push(Chain { path: path.clone(), roots: vec![i,j] });
            }
        }
    }
    if feeds <= 3 && path.len() < depth {
        for step in branches {
            path.push(step);
            grow(plan, path, out, depth);
            path.pop();
        }
    }
}

pub(super) fn paths(plan: &Plan, step: usize, depth: usize) -> Vec<Chain> {
    let mut options = Vec::new();
    if product(plan, step).is_some() && depth > 0 {
        grow(plan, &mut vec![step], &mut options, depth);
    }
    options
}

fn unit(plan: &Plan, step: usize, rate: f64) -> Option<Unit> {
    let op = &plan.processes[step];
    let item = product(plan, step)?;
    let work = rate / op.outputs[item];
    let (fluids, feed): (Rates,Rates) = op.inputs.iter().map(|(k, &q)| (k.clone(), q * work))
        .partition(|(k, _)| data().is_fluid(k));
    Some(Unit { step, work, item:item.into(), rate, feed, fluids })
}

impl Chain {
    pub(super) fn demand(&self, plan:&Plan, rate:f64) -> Option<Vec<Unit>> {
        let mut rows = Vec::new();
        let mut q = rate;
        for (level, &step) in self.path.iter().enumerate() {
            let mut u = unit(plan, step, q)?;
            if let Some(&i) = self.path.get(level+1) {
                q = u.feed.remove(product(plan, i)?)?;
            }
            rows.push(u);
        }
        Some(rows)
    }

    pub(super) fn allocation(&self, plan:&Plan, q:f64, n:usize, span:usize, branch:usize) -> Option<Allocation> {
        if n==0 || span==0 || branch==0 || !n.is_multiple_of(branch*span)
            || self.path.len()<2 && branch>1 {return None}
        let m=n/branch;
        let count=2*n;
        let mut rows=self.demand(plan, q/count as f64)?;
        let last=rows.last_mut()?;
        let supplies=self.roots.iter().map(|&step|{
            let rate=last.feed.remove(product(plan,step)?)?;
            Some((step,rate*branch as f64))
        }).collect::<Option<Vec<_>>>()?;
        let mut units=Vec::new();
        let mut edges=Vec::new();
        let mut head=0;
        for (level,mut u) in rows.into_iter().enumerate(){
            if level==0 {
                units.resize(count,u);
                continue
            }
            let prior=head;
            head=units.len();
            let targets=if level==1 {branch}else{1};
            let reach=branch as f64;
            u.rate*=reach;
            u.work*=reach;
            for q in u.feed.values_mut().chain(u.fluids.values_mut()) {*q*=reach}
            for j in 0..2*m {
                let src=units.len();
                units.push(u.clone());
                for i in 0..targets {
                    edges.push(Edge { src, dst: prior+j*targets+i, rate:u.rate/targets as f64 });
                }
            }
        }
        let stations=if supplies.len()==1 {m/span}else{m+1};
        for station in 0..stations {
            let (step,rate)=supplies[station%supplies.len()];
            let src=units.len();
            let receivers=if supplies.len()==1 {
                (station*span)..((station+1)*span)
            }else{
                station.saturating_sub(1)..(station+1).min(m)
            };
            units.push(unit(plan,step,rate*2.*receivers.len() as f64)?);
            for i in receivers {
                for dst in [head+i,head+m+i] {
                    edges.push(Edge{src,dst,rate});
                }
            }
        }
        Some(Allocation{units,edges,outputs:count})
    }
}
