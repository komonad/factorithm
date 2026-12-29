//! Candidate discharge networks from terminal demands. Splitting one
//! population and joining different populations are distinct decisions.
use super::*;
use serde::Serialize;
use std::cmp::Reverse;
mod groups;

#[derive(Clone, Serialize)]
struct Bank {
    item: String,
    count: usize,
    pitch: i32,
    rate: f64,
    towers:usize,
    depth:i32,
}

#[derive(Clone, Serialize)]
struct Family {
    rows: [(String, usize); 2],
    overlap: i32,
    widths: [i32; 2],
    towers:[usize;2],
    depth:i32,
}

#[derive(Default, Serialize)]
pub(crate) struct Catalog {
    eligible: Vec<Bank>,
    pub rejected: BTreeMap<String, &'static str>,
    families: Vec<Family>,
}

fn footprint(op: &Process, q: f64, hands: &[Hand], n: usize) -> Option<i32> {
    let mut flow = op.clone();
    flow.runs_s = q;
    let mut depth=None;
    let mut line=faces::Domain::new(&flow,hands,n);
    let height=line.height;
    line.enumerate(|ports| {
        if faces::exposed(ports,S) {
            let value=height+faces::depth(ports,S)+faces::depth(ports,N);
            depth=Some(depth.map_or(value,|best:i32|best.min(value)));
        }
    });
    depth
}

/// Centers of beacons influencing a machine form a rectangle. Each 3×3
/// partition of that rectangle can hold at most one beacon center.
pub(super) fn upper_beacons(op:&Process) -> usize {
    if !op.beacons {return 0;}
    let grid=&data().beacon;
    let P(w,h)=data().machines[&op.machine].size_at(N);
    let blocks=|width:i32| ((width+2*(grid.reach+1))as usize).div_ceil(3);
    (blocks(w)*blocks(h)).min(grid.profile.len())
}

fn populations(op:&Process, runs:f64, rate:f64, cap:f64)->BTreeMap<usize,usize>{
    let mut choices=BTreeMap::new();
    for towers in 0..=upper_beacons(op){
        let n=((runs/op.capacity(towers)-EPS).ceil() as usize).max(1);
        choices.entry(n).or_insert(towers);
        // Equal lane loads at full belt rate can require rounding an odd
        // minimum machine population up by one.
        if rate>cap && n%2==1 && rate*(n/2+1)as f64/n as f64>cap {
            choices.entry(n.saturating_add(1)).or_insert(towers);
        }
    }
    choices
}

impl Catalog {
    pub fn new(plan: &Plan) -> Self {
        Self::from_rates(plan,&plan.outputs_s)
    }

    /// Reconstruct the exposed demand after materializing a disjoint set of
    /// output rows. A split population consumes its recipe inputs only once.
    pub(crate) fn suppliers(plan:&Plan,programs:&[Program])->Self {
        let connected=programs.iter().flat_map(|p|p.rows.iter().map(|r|&r.0))
            .collect::<std::collections::BTreeSet<_>>();
        let mut inputs=BTreeMap::new();
        for item in &connected {
            let Some(&rate)=plan.outputs_s.get(*item) else {continue;};
            let Some(op)=plan.processes.iter().find(|p|p.outputs.contains_key(*item)) else {continue;};
            for (k,&qty) in &op.inputs {
                if !connected.contains(k) && !plan.outputs_s.contains_key(k) {
                    *inputs.entry(k.clone()).or_insert(0.)+=rate*qty/op.outputs[*item];
                }
            }
        }
        Self::from_rates(plan,&inputs)
    }

    fn from_rates(plan:&Plan,rates:&BTreeMap<String,f64>) -> Self {
        let mut space = Self::default();
        let hands = hands();
        for (item, &rate) in rates {
            let mut owners = plan
                .processes
                .iter()
                .filter(|op| op.outputs.contains_key(item));
            let Some(op) = owners.next() else { continue };
            let proto = &data().machines[&op.machine];
            let size = proto.size_at(N);
            let reason = if data().is_fluid(item) || op.inputs.keys().any(|k| data().is_fluid(k)) {
                Some("fluid_ports")
            } else if owners.next().is_some() || op.outputs.len() != 1 {
                Some("coupled_outputs")
            } else if proto.vector_to_place_result.is_some() {
                Some("automatic_drop")
            } else if rate > data().belt_rate(item) + EPS {
                Some("multiple_discharge_belts")
            } else {
                None
            };
            if let Some(k) = reason {
                space.rejected.insert(item.clone(), k);
                continue;
            }
            let runs = rate / op.outputs[item];
            let cap=data().belt_rate(item)*0.5+EPS;
            let mut available=false;
            let mut in_grid=false;
            for (n,towers) in populations(op,runs,rate,cap) {
                if n>crate::fabric::GRID_TILES as usize/(size.0*size.1)as usize {continue;}
                in_grid=true;
                let single=(rate<=cap).then(||footprint(op,runs,&hands,n)).flatten();
                if let Some(depth)=single {
                    available=true;
                    space.eligible.push(Bank{item:item.clone(),count:n,pitch:size.0,rate,towers,depth});
                }
                let mut lengths=BTreeMap::new();
                let max_bank=((cap/rate*n as f64).floor() as usize).min(n-1);
                for k in (n-max_bank)..=max_bank {
                    let sizes=[k,n-k];
                    let [Some(left),Some(right)]=sizes.map(|v|*lengths.entry(v)
                        .or_insert_with(||footprint(op,runs*v as f64/n as f64,&hands,v))) else {continue;};
                    available=true;
                    space.families.push(Family {
                        rows:sizes.map(|v|(item.clone(),v)),
                        overlap:size.0*k.min(n-k) as i32,
                        widths:sizes.map(|v|size.0*v as i32),
                        towers:[towers;2],
                        depth:left+right-1,
                    });
                }
            }
            if !in_grid {
                space.rejected.insert(item.clone(), "grid_limit");
                continue;
            }
            if !available {
                space.rejected.insert(item.clone(), "no_common_face");
            }
        }
        for (i, a) in space.eligible.iter().enumerate() {
            for b in &space.eligible[i + 1..] {
                if a.item==b.item {continue;}
                let widths = [a, b].map(|s| s.pitch * s.count as i32);
                space.families.push(Family {
                    rows: [a,b].map(|s|(s.item.clone(),if s.towers==0 {0} else {s.count})),
                    towers:[a.towers,b.towers],
                    depth:a.depth+b.depth-1,
                    overlap: widths[0].min(widths[1]),
                    widths,
                });
            }
        }
        space
            .families
            .sort_by_key(|r| (Reverse(r.overlap),r.depth,r.widths[0].abs_diff(r.widths[1])));
        space
    }
    pub fn fit(&mut self,job:&Job) {
        // A quarter-turn may exchange depth and interface width.
        if let (Some(w),Some(h))=(job.max_depth,job.max_interface){
            self.families.retain(|f| f.widths.iter().all(|&n|n<=w.max(h)));
            self.eligible.retain(|row|row.pitch*row.count as i32<=w.max(h));
        }
        if job.beacons && self.families.iter().any(|f|f.towers!=[0,0]) {
            // The longest shared run can belong to a population sized at
            // zero speed bonus. Estimate the footprint of the bank and its
            // surrounding beacon rows before scheduling expensive routes.
            let pitch=crate::board::dimensions(crate::board::BEACON,N).1;
            self.families.sort_by_key(|f|{
                let width=f.widths[0].max(f.widths[1]);
                let depth=f.depth+pitch*f.towers.iter().sum::<usize>() as i32;
                (i64::from(width)*i64::from(depth),f.widths[0].abs_diff(f.widths[1]),Reverse(f.overlap))
            });
        }
    }

    pub fn len(&self) -> usize {
        self.families.len()
    }
    pub fn choice(&self, index: usize, epoch: usize) -> Program {
        if index>=self.len(){
            let row=&self.eligible[index-self.len()];
            return Program{
                rows:vec![(row.item.clone(),if row.towers==0{0}else{row.count})],
                faces:vec![epoch/4],
                lanes:epoch%4,
                ..Program::default()
            };
        }
        let family = &self.families[index];
        let mut p = Program {
            rows: family.rows.to_vec(),
            ..Program::default()
        };
        let [a, b] = family.widths;
        let shift = match (epoch / 2) % 4 {
            0 => 0,
            1 => a - b,
            2 => (a - b) / 2,
            _ => ((epoch / 8) % (a + b - 1) as usize) as i32 - b + 1,
        };
        p.side = epoch % 2 == 1;
        p.offset = shift;
        p.lanes = (epoch / 4) % 4;
        p.phase = epoch / 16;
        // Enumerate the two geometric choices independently of arm offsets.
        let pair = epoch / 8;
        let order=pair.isqrt();
        let index=pair-order*order;
        p.faces=if index<=order {vec![index,order]} else {vec![order,2*order-index]};
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_materialized_pair_has_an_exposed_discharge_on_either_side() -> Answer<()> {
        let job=Job::parse(include_str!("../../../examples/early-trio.json"))?;
        let plan=crate::plan::for_layout(&job)?;
        job.inserters.scope(||job.quality.build(job.modules,||inserters::dispatch(&job,&plan,||{
            let space=Catalog::new(&plan);
            let mut back_feeds=0;
            for i in 0..space.len() {
                for orientation in 0..=1 {
                    let pr=space.choice(i,orientation);
                    let block=compile(&plan,&pr,&plan.outputs_s)?;
                    let bound=block.details["assembly"].clone();
                    for row in bound["contacts"].as_array().unwrap(){
                        let row=row.as_array().unwrap();
                        let output=row.iter().find(|p|p["feed"]==false).unwrap();
                        for pin in row.iter().filter(|p|p["feed"]==true) {
                            if pin["side"]==output["side"] {
                                assert!(pin["track"].as_i64()<output["track"].as_i64());
                            }else{
                                back_feeds+=1;
                            }
                        }
                    }
                    let mut locked:Program=serde_json::from_value(bound.clone()).unwrap();
                    locked.faces=vec![17,23];
                    let same=compile(&plan,&locked,&plan.outputs_s)?;
                    assert_eq!(bound["contacts"],same.details["assembly"]["contacts"]);
                }
            }
            assert!(back_feeds>0);
            Ok(())
        })))
    }
}
