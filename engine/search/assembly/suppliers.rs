//! A common intermediate can be made next to each of its consumers.
//! Enumerate that assignment as a graph alternative before placing the
//! shared discharge row. Input belts are assigned after placement.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn alternatives(plan:&Plan, program:&Program) -> Vec<Vec<Value>> {
    let source=|k:&str|{
        let mut owners=plan.processes.iter().filter(|op|op.outputs.contains_key(k));
        let op=owners.next()?;
        (owners.next().is_none() && op.outputs.len()==1
            && !plan.inputs_s.contains_key(k) && !plan.outputs_s.contains_key(k)).then_some(op)
    };
    let parents=program.rows.iter().filter_map(|(k,_)|
        plan.processes.iter().find(|op|op.outputs.contains_key(k)))
        .flat_map(|op|op.inputs.keys()).collect::<BTreeSet<_>>();
    let mut shared=BTreeMap::<_,Vec<_>>::new();
    for parent in parents {
        let Some(op)=source(parent) else {continue};
        for item in op.inputs.keys() {
            if source(item).is_some() {
                shared.entry(item).or_default().push(parent);
            }
        }
    }
    let mut result=shared.into_iter().filter(|(_,users)|users.len()>1)
        .map(|(k,users)|users.into_iter().map(|owner|json!([owner,"contact",k]))
            .collect::<Vec<_>>()).collect::<Vec<_>>();
    result.sort_by_key(|q|std::cmp::Reverse(q.len()));
    result
}

pub(super) fn branches(plan:&Plan, base:&[Job], round:usize) -> Vec<Job> {
    let mut result=Vec::new();
    for job in base {
        let Some(program)=job.design.get("assembly").and_then(|v|v.get(0))
            .and_then(|v|serde_json::from_value::<Program>(v.clone()).ok()) else {continue};
        let edits=alternatives(plan,&program);
        if edits.is_empty(){continue;}
        let mut branch=job.clone();
        branch.design.insert("choices".into(),json!(edits[round%edits.len()]));
        branch.floor.insert("residual".into(),json!("optimize_all"));
        result.push(branch);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_components_are_available_to_each_consumer() {
        let job=Job::parse(include_str!("../../../examples/early-trio.json")).unwrap();
        let plan=crate::plan::for_layout(&job).unwrap();
        let mut program=Program::default();
        program.rows=vec![("automation-science-pack".into(),0),("logistic-science-pack".into(),0)];
        let branches=alternatives(&plan,&program);
        assert!(branches.iter().any(|set| ["transport-belt","inserter"].iter().all(|item|
            set.contains(&json!([item,"contact","iron-gear-wheel"])))));
        assert!(branches.iter().flatten().all(|v|!plan.inputs_s.contains_key(v[2].as_str().unwrap())));
        program.rows.pop();
        assert!(alternatives(&plan,&program).is_empty());
    }
}
