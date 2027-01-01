//! Explore production scales from integer populations. A unit LP identifies
//! the marginal crafting load of the selected output. The bounds are for
//! that supplier and its receivers. They do not certify an installed layout.
use super::{plan, Answer, Job};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(PartialOrd, Ord, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bank {
    producers: u32,
    receivers: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    job: Value,
    product: String,
    banks: BTreeSet<Bank>,
    coverage: Option<BTreeSet<usize>>,
}

fn demand(job: &mut Value, product: &str, rate: f64, receivers: Option<u32>) -> Answer<()> {
    let rates = if let Some(n) = receivers {
        let sinks = job
            .get_mut("sinks")
            .and_then(Value::as_array_mut)
            .ok_or("需要一组发射设备")?;
        let [sink] = sinks.as_mut_slice() else {
            return Err("需要一组发射设备".into());
        };
        let sink = sink.as_object_mut().ok_or("发射设备配置无效")?;
        if let Some(old) = sink.get("count") {
            if old.as_u64() != Some(n.into()) {
                return Err("发射设备数量与枚举值冲突".into());
            }
        }
        sink.insert("count".into(), json!(n));
        sink.entry("cargo_per_min").or_insert(json!({}))
    } else {
        job.as_object_mut()
            .ok_or("job 需要生产配置")?
            .entry("per_min")
            .or_insert(json!({}))
    };
    let values = rates.as_object_mut().ok_or("产量需为物品到速率的映射")?;
    if values.keys().any(|k| k != product) {
        return Err("产能扫描需要单一成品".into());
    }
    values.insert(product.to_owned(), json!(rate));
    Ok(())
}

/// Return production bands and self-contained generation inputs for each
/// requested population. The interior probe uses half of a coverage step
/// as reserve. Actual machine counts and capacities come from generation.
pub fn capacity_bands(input: &str) -> Answer<String> {
    let request: Request =
        serde_json::from_str(input).map_err(|e| format!("产能扫描参数无效 {e}"))?;
    let product = &request.product;
    if request.banks.is_empty() || request.banks.len() > 256 || product.trim().is_empty() {
        return Err("产能扫描需要成品和 1 至 256 组设备数量".into());
    }
    let mut bands = Vec::new();
    for bank in &request.banks {
        if bank.producers == 0 || bank.receivers == Some(0) {
            return Err("设备数量必须为正数".into());
        }
        let mut unit = request.job.clone();
        demand(&mut unit, product, 1., bank.receivers)?;
        let job = Job::parse(&unit.to_string())?;
        if job.sinks.len() != usize::from(bank.receivers.is_some())
            || job.power_mw.is_some()
            || !job.sources.is_empty()
            || job.per_min.len() != usize::from(bank.receivers.is_none())
        {
            return Err("产能扫描需要独立的单一成品或单舱发货任务".into());
        }
        let plan = plan::for_layout(&job)?;
        let mut makers = plan
            .processes
            .iter()
            .filter(|p| p.outputs.contains_key(product));
        let op = makers.next().ok_or("目标物品缺少图内生产工序")?;
        if makers.next().is_some() || op.runs_s <= plan::EPS || plan.inputs_s.contains_key(product)
        {
            return Err("目标物品需要唯一的图内生产工序".into());
        }
        let receiver_limit = if let Some(n) = bank.receivers {
            let node = plan.nodes.first().ok_or("缺少接收设备")?;
            let payload = node.details["cargo"][product]
                .as_f64()
                .ok_or("缺少单次运载量")?;
            let cap = node
                .profile
                .as_ref()
                .map_or(node.capacity_s, |p| p.capacity[p.limit]);
            Some(cap * payload * f64::from(n) * 60.)
        } else {
            None
        };
        let max = if op.beacons { job.towers } else { 0 };
        if request
            .coverage
            .as_ref()
            .is_some_and(|v| v.is_empty() || v.iter().any(|&k| k > max))
        {
            return Err(format!("插件塔覆盖数量须在 0 至 {max} 之间"));
        }
        let mut lower = 0.;
        for k in 0..=max {
            let peak = op.capacity(k) * f64::from(bank.producers) / op.runs_s;
            let ceiling = peak.min(receiver_limit.unwrap_or(peak));
            if !ceiling.is_finite() || ceiling <= lower + plan::EPS {
                continue;
            }
            let probe = (lower + ceiling) * 0.5;
            if request.coverage.as_ref().is_none_or(|set| set.contains(&k)) {
                let mut config = unit.clone();
                demand(&mut config, product, probe, bank.receivers)?;
                bands.push(json!({"producers":bank.producers,"receivers":bank.receivers,
                    "recipe":op.recipe,"machine":op.machine,"coverage":k,
                    "producer_limit_per_min":peak,"receiver_limit_per_min":receiver_limit,
                    "lower_per_min":lower,"upper_per_min":ceiling,"probe_per_min":probe,"job":config}));
            }
            lower = ceiling;
        }
    }
    Ok(json!({"product":product,"bands":bands}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_rate_can_be_derived_from_the_output_machine() {
        let input = json!({"product":"iron-gear-wheel","banks":[{"producers":2},{"producers":4}],
            "job":{"raw":["iron-plate"],"beacons":false}});
        let out: Value =
            serde_json::from_str(&capacity_bands(&input.to_string()).unwrap()).unwrap();
        let rows = out["bands"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["upper_per_min"], rows[1]["probe_per_min"]);
        assert_eq!(
            rows[0]["job"]["per_min"]["iron-gear-wheel"],
            rows[0]["probe_per_min"]
        );
    }

    #[test]
    fn cargo_bands_are_capped_by_launch_capacity() {
        let job = json!({"surface":"vulcanus","raw":["iron-plate","low-density-structure","processing-unit","rocket-fuel"],
            "sinks":[{"entity":"rocket-silo"}]});
        let input = json!({"product":"iron-gear-wheel","banks":[{"producers":1000,"receivers":1}],"job":job});
        let out: Value =
            serde_json::from_str(&capacity_bands(&input.to_string()).unwrap()).unwrap();
        let bands = out["bands"].as_array().unwrap();
        let last = bands.last().unwrap();
        assert_eq!(last["upper_per_min"], last["receiver_limit_per_min"]);
        for b in bands {
            assert!(b["probe_per_min"].as_f64().unwrap() < b["upper_per_min"].as_f64().unwrap());
            let j = Job::parse(&b["job"].to_string()).unwrap();
            assert_eq!(j.sinks[0].count, Some(1));
            assert!(!plan::for_layout(&j).unwrap().nodes.is_empty());
        }
    }
}
