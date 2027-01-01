//! Stable downstream-first traversal. The order of ingredients in a recipe
//! and the order of product requests break equal-cost placement ties.
use super::*;

pub(super) fn targets<'a>(job: &Job, plan: &'a Plan) -> Vec<&'a str> {
    let mut names = Vec::new();
    for item in &job.target_order {
        if let Some((key, _)) = plan.outputs_s.get_key_value(item) {
            names.push(key.as_str());
        }
    }
    for key in plan.outputs_s.keys() {
        if !names.contains(&key.as_str()) {
            names.push(key.as_str())
        }
    }
    names
}

pub(super) fn processes(job: &Job, plan: &Plan) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    let mut order = Vec::new();
    let joint = plan
        .processes
        .iter()
        .filter(|r| r.outputs.len() > 1)
        .flat_map(|op| op.outputs.keys().map(String::as_str))
        .collect::<BTreeSet<_>>();
    let mut pending = targets(job, plan);
    pending.reverse();
    while let Some(k) = pending.pop() {
        if joint.contains(k) {
            continue;
        }
        for (i, op) in plan.processes.iter().enumerate() {
            if op.outputs.contains_key(k) && seen.insert(i) {
                order.push(i);
                for (name, _) in job.rules().recipes[&op.recipe].inputs.iter().rev() {
                    if op.inputs.contains_key(name) {
                        pending.push(name);
                    }
                }
            }
        }
    }
    let mut rest = (0..plan.processes.len())
        .filter(|i| !seen.contains(i))
        .collect::<Vec<_>>();
    rest.sort_by_key(|&i| {
        (
            plan.processes[i].outputs.len() == 1,
            &plan.processes[i].recipe,
        )
    });
    order.extend(rest);
    order
}

pub(super) fn solids(job: &Job, plan: &Plan, operations: &[usize]) -> Answer<Vec<String>> {
    fn visit(
        job: &Job,
        plan: &Plan,
        k: &str,
        marks: &mut BTreeMap<String, bool>,
        result: &mut Vec<String>,
    ) -> Answer<()> {
        if data().is_fluid(k)
            || ((plan.inputs_s.contains_key(k) || plan.nodes.iter().any(|n|n.outputs_s.contains_key(k)))
                && providers(plan, k).next().is_none())
        {
            return Ok(());
        }
        if let Some(&done) = marks.get(k) {
            return if done {
                Ok(())
            } else {
                Err(format!("{k} 的固体供料需要反馈回路"))
            };
        }
        marks.insert(k.into(), false);
        let mut sources = providers(plan, k).peekable();
        if sources.peek().is_none() {
            return Err(format!("{k} 缺少生产工序"));
        }
        for i in sources {
            let op = &plan.processes[i];
            for (name, _) in &job.rules().recipes[&op.recipe].inputs {
                if op.inputs.contains_key(name) {
                    visit(job, plan, name, marks, result)?;
                }
            }
        }
        marks.insert(k.into(), true);
        result.push(k.into());
        Ok(())
    }
    let mut marks = BTreeMap::new();
    let mut result = Vec::new();
    for &i in operations {
        let op = &plan.processes[i];
        if op.outputs.keys().filter(|k| !data().is_fluid(k)).count() > 1 {
            return Err(format!("{} 有多个固体输出", op.recipe));
        }
        if let Some((k, _)) = op.solid_output() {
            visit(job, plan, k, &mut marks, &mut result)?;
        }
    }
    result.reverse();
    Ok(result)
}
