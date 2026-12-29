//! Rank intermediates by removable belt demand, then solve the contact
//! geometry again for each equal-rate group. The residual graph always
//! owns the remaining inputs and every external outlet.
use super::*;
use crate::board::{BeltTier,Board};
use crate::catalog::data;

fn spans(b:&Board)->BTreeMap<&str,usize> {
    let mut length=BTreeMap::new();
    let on_surface=b.entities.iter().filter(|e|BeltTier::component(&e.name).is_some())
        .map(|e|(e,e.size.area()));
    let buried=b.tunnels.iter().filter(|t|t.layer!=3).filter_map(|t|Some((b.get(t.a)?,t.a.distance(t.b)-1)));
    for (e,n) in on_surface.chain(buried) {
        let flows=e.cargo.iter().flat_map(|v|v.split('|')).collect::<BTreeSet<_>>();
        for &k in &flows {
            *length.entry(k).or_default()+=(n as usize).div_ceil(flows.len());
        }
    }
    length
}

pub(super) fn offer(job:&Job,demand:&Plan,trial:usize,base:&Candidate,round:usize)->Vec<Job> {
    let lengths=spans(&base.b);
    let mut edges=Vec::new();
    for op in &demand.processes {
        let Some((out,amount))=op.solid_output() else {continue};
        if op.outputs.len()!=1 || data().is_fluid(out) { continue }
        let fixed=job.design.get("choices").and_then(Value::as_array).is_some_and(|a|a.iter().any(|v|
            v[0]==out && matches!(v[1].as_str(),Some("contact"|"direct"|"island_depth"|"row_limit"))));
        if fixed { continue }
        for (k,&qty) in &op.inputs {
            let Some(&distance)=lengths.get(k.as_str()) else {continue};
            if distance<4 || demand.inputs_s.contains_key(k) || k==out {continue}
            let Some(producer)=demand.processes.iter().find(|p|p.outputs.len()==1 && p.outputs.contains_key(k)) else {continue};
            let rate=op.runs_s*qty;
            let produced=producer.runs_s*producer.outputs[k];
            let share=(rate/produced.max(crate::plan::EPS)).min(1.);
            let score=share*(distance as f64)*(1.+rate/data().belt_rate(k));
            let output=op.runs_s*amount;
            let groups=(output/(0.5*data().belt_rate(out))).ceil().max(1.);
            let sections=base.b.entities.iter().filter(|e|e.recipe==op.recipe).count().div_ceil(4);
            let limit=output/groups.max(sections as f64);
            let second=producer.inputs.keys().any(|v|!demand.inputs_s.contains_key(v) && !data().is_fluid(v));
            edges.push((score,k.as_str(),out,limit,second));
        }
    }
    edges.sort_by(|a,b|b.0.total_cmp(&a.0));
    let mut result=vec![];
    let count=edges.len();
    let large=base.b.entities.len()>3000;
    for (_,input,out,limit,second) in edges.iter().cycle().skip(round%count.max(1)).take(count.min(if large {1}else{2})) {
        if *limit<=crate::plan::EPS {continue}
        let mut changes=vec![
            vec![json!([out,"contact",input])],
            vec![json!([out,"island_depth",if *second {2}else{1}]),json!([out,"row_limit",limit])]
        ];
        if large {
            changes.rotate_left(round%2);
            changes.truncate(1);
        }
        for edits in changes {
            let mut cfg=job.clone();
            // Block numbers and supply reservations are local to a decomposition.
            for key in ["assignment","compaction","refit","sequence","rotations","repair","tighten",
                        "inlet_faces","row_counts","route_pressure","contact_rows","packing"] {
                cfg.floor.remove(key);
            }
            cfg.design.remove("return_lanes");
            cfg.floor.insert("variant".into(),json!(trial));
            cfg.floor.insert("crop".into(),json!([0,0,0,0]));
            let choices=cfg.design.entry("choices".into()).or_insert_with(||json!([]));
            if let Some(list)=choices.as_array_mut() {
                list.extend(edits);
                result.push(cfg);
            }
        }
    }
    result
}
