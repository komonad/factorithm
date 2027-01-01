//! Measure consumption at a finite receiver. Transport-line arrivals remain
//! independent evidence of upstream supply and the instantaneous belt load.
use super::{checks, integer, num, text, Result};
use crate::catalog::data;
use serde_json::{json, Value};
use std::borrow::Cow;

/// An infinity pipe with no filter can still drain the entire network.
/// Disable its native transfer for the measured withdrawal window only.
pub(crate) fn instrument<'a>(
    specs: impl IntoIterator<Item = &'a Value>,
    period: &Value,
) -> Cow<'static, str> {
    let specs = specs.into_iter().collect::<Vec<_>>();
    let fluid = specs.iter().any(|v| {
        v["sinks"]
            .as_array()
            .is_some_and(|a| a.iter().any(|s| s["fluid_products"].is_object()))
    });
    let bins = specs.iter().any(|v| v["storage"].is_array());
    let mixed=specs.iter().any(|s|s["lane_inputs"].is_array());
    let local=specs.iter().any(|s|s["nodes"].is_array());
    let base = control(super::supply::control(specs), period);
    let base=if local{Cow::Owned(super::nodes::instrument(base.into_owned()))}else{base};
    let base=if mixed{
        Cow::Owned(super::supply::apply(base.into_owned(),[
            ("if item.stack.name~=sample.row.a or item.stack.quality.name",
             "if item.stack.name~=(lane==1 and sample.row.a or sample.row.b) or item.stack.quality.name".into())
        ]))
    }else{base};
    let base = if bins {
        Cow::Owned(super::supply::apply(base.into_owned(),[
            ("local function inspect(c,at_start)",format!("{}\nlocal function inspect(c,at_start)\n  inventory_boundary(c,at_start)",include_str!("lua/storage.lua"))),
            ("local function track(c)","local function track(c)\n  if c.bin_arms then track_storage(c) end".into()),
            ("local function measure(c,elapsed)", "local function measure(c,elapsed)\n  if cfg.stall then storage_stall(c,elapsed) end".into()),
            ("buffer_checks=buffer_checks,","storage=c.storage,storage_pressure=c.storage_pressure,buffer_checks=buffer_checks,".into()),
        ]))
    } else {
        base
    };
    if !fluid || period.is_null() {
        return base;
    }
    Cow::Owned(super::supply::apply(
        base.into_owned(),
        [
            (
                "t.e.set_infinity_pipe_filter(nil)",
                "t.e.disabled_by_script=true\n    t.e.set_infinity_pipe_filter(nil)".into(),
            ),
            (
                "t.e.set_infinity_pipe_filter(t.saved_filter)",
                "t.e.set_infinity_pipe_filter(t.saved_filter)\n    t.e.disabled_by_script=false"
                    .into(),
            ),
            (
                "local taken=t.e.remove_fluid(1,n)",
                r#"local closed=cfg.stall and tick>cfg.stall[1]*60 and tick<=cfg.stall[2]*60
      local taken=not closed and t.e.remove_fluid(1,n)"#
                    .into(),
            ),
            (
                "t.e.disabled_by_script=(event.tick==cfg.stall[1]*60)",
                "t.e.disabled_by_script=t.fluid~=nil or (event.tick==cfg.stall[1]*60)".into(),
            ),
        ],
    ))
}

pub(crate) fn control<'a>(base: &'a str, period: &Value) -> Cow<'a, str> {
    if period.is_null() {
        return Cow::Borrowed(base);
    }
    let src = super::supply::apply(
        base.to_owned(),
        [
            (
                "local function commission(i,spec)",
                format!(
                    "{}\nlocal function commission(i,spec)",
                    include_str!("lua/demand.lua")
                ),
            ),
            (
                "t.target=spec.sinks[k].rate",
                "t.target=spec.sinks[k].rate\n    attach_demand(c,t)".to_owned(),
            ),
            (
                "total=t.total,rate=t.total",
                "demand=t.demand,total=t.total,rate=t.total".to_owned(),
            ),
            (
                "target=sink.target,samples=sink.series",
                "target=sink.target,samples=sink.series,demand=sink.demand".to_owned(),
            ),
            (
                "if cfg.array then array_tick(event.tick) return end",
                r#"if not cfg.array or event.tick<=cfg.warmup*60+cfg.array.check then
    for _,c in ipairs(contexts) do
      for _,t in ipairs(c.sinks) do sample_sink(c,t,event.tick) end
    end
  end
  if cfg.array then
    array_tick(event.tick)
    if event.tick==cfg.warmup*60+cfg.array.check then
      for _,c in ipairs(contexts) do
        for _,t in ipairs(c.sinks) do release_sink(t) end
      end
    end
    return
  end"#
                    .to_owned(),
            ),
        ],
    );
    Cow::Owned(src)
}

pub(super) fn validate_period(period: &Value, seconds: u64) -> Result<()> {
    if period.is_null() || period == "continuous" {
        return Ok(());
    }
    if period == "auto" {
        if seconds < 2 {
            return Err("自动识别交付周期至少需要两秒观测，或指定 --period 1".into());
        }
    } else if period.as_u64().is_none_or(|p| p == 0 || p > seconds) {
        return Err("交付周期应为 continuous、auto 或不超过观测时长的正整数秒数".into());
    }
    Ok(())
}

struct History {
    target: f64,
    fluid: bool,
    taken: Vec<f64>,
    stock_delta: f64,
    stock_low: f64,
    stock_high: f64,
    arrivals: f64,
    late_ticks: u64,
    first_debt: u64,
    max_debt: f64,
}

fn tolerance(q: f64) -> f64 {
    1e-6 + q.abs() * 1e-10
}

impl History {
    fn read(o: &Value, seconds: usize, load: f64) -> Result<Self> {
        let name = text(o.get("name").unwrap_or(&o["item"]))?;
        let target = num(&o["target"])? * load;
        let fluid = data().is_fluid(name);
        let d = &o["demand"];
        let mut taken = checks::values(&d["series"], fluid)?;
        let stock = checks::values(&d["stock"], fluid)?;
        if taken.len() != seconds || stock.len() != seconds + 1 || seconds == 0 {
            return Err(format!("{name} 的取货记录长度不符"));
        }
        let withdrawn = num(&d["withdrawn"])?;
        let min = num(&d["tick_stock_min"])?;
        let max = num(&d["tick_stock_max"])?;
        let late = integer(&d["late_ticks"])?;
        let first = integer(&d["first_debt"])?;
        let debt = num(&d["max_debt"])?;
        if (taken[seconds - 1] - withdrawn).abs() > tolerance(withdrawn)
            || min < 0.
            || max < min
            || stock.iter().any(|&v| v < min - 1e-6 || v > max + 1e-6)
            || late > seconds as u64 * 60
            || first > seconds as u64 * 60
            || (late == 0) != (first == 0)
            || (late == 0) != (debt <= 1e-6)
            || debt < 0.
        {
            return Err(format!("{name} 的收货库存或欠货记录不一致"));
        }
        // Cargo stack size describes an inventory slot. Inserter capacity
        // only bounds the number transferred in one swing.
        let capacity = data()
            .cargo
            .get(name)
            .map_or_else(|| data().stack(name) as u64, |c| c.stack);
        if !fluid
            && (integer(&d["capacity"])? != capacity
                || max > capacity as f64
                || (integer(&d["slots"])? != 1 && d["bar"] != true))
        {
            return Err(format!("{name} 的收货缓存超过一个物品栏"));
        }
        taken.insert(0, 0.);
        for (i, w) in taken.windows(2).enumerate() {
            let limit = target * (i + 1) as f64;
            let due = if fluid { limit } else { (limit + 1e-8).floor() };
            if w[0] > w[1] + tolerance(due)
                || w[1] > due + tolerance(due)
                || due - w[1] > debt + tolerance(due)
            {
                return Err(format!("{name} 第 {} 秒累计取货量或欠货量不符", i + 1));
            }
        }
        let arrivals = if let Some(samples) = o.get("samples") {
            checks::values(samples, fluid)?.iter().sum()
        } else {
            num(&o["total"])?
        };
        Ok(Self {
            target,
            fluid,
            taken,
            stock_delta: stock[seconds] - stock[0],
            stock_low: min,
            stock_high: max,
            arrivals,
            late_ticks: late,
            first_debt: first,
            max_debt: debt,
        })
    }

    // Cumulative withdrawals never get ahead of demand. At each period
    // boundary the backlog must therefore be zero, without offsetting
    // missed demand with production from another outlet or another period.
    fn meets(&self, p: usize) -> bool {
        let q = self.target * p as f64;
        if !self.fluid && (q - q.round()).abs() > tolerance(q) {
            return false;
        }
        // The last partial cycle still owes all requests already issued by the
        // receiver. A fractional solid request is not issued until a whole item is due.
        let n = self.taken.len() - 1;
        let target = self.target * n as f64;
        let due = if self.fluid {
            target
        } else {
            (target + 1e-8).floor()
        };
        if due - self.taken[n] > tolerance(due) {
            return false;
        }
        self.taken
            .iter()
            .step_by(p)
            .enumerate()
            .all(|(k, &v)| (v - k as f64 * q).abs() <= tolerance(v))
    }

    fn continuous(&self) -> Result<Value> {
        let seconds = self.taken.len() - 1;
        let amount = self.target * seconds as f64;
        let due = if self.fluid {
            amount
        } else {
            (amount + 1e-8).floor()
        };
        let ticks = seconds as u64 * 60;
        if self.late_ticks > 0 {
            let requested = |tick: u64| {
                let n = self.target * tick as f64 / 60.;
                if self.fluid {
                    n
                } else {
                    (n + 1e-8).floor()
                }
            };
            let mut missing = (1..=seconds).filter(|&i| {
                let due = requested(i as u64 * 60);
                due - self.taken[i] > tolerance(due)
            });
            let sampled_first = missing.next();
            let first = self.first_debt;
            let prior = self.taken[((first - 1) / 60) as usize];
            if self.late_ticks > ticks - first + 1
                || requested(first) - prior <= 1e-6
                || self.max_debt > due - prior + tolerance(due)
                || (!self.fluid && self.max_debt.fract() != 0.)
                || sampled_first.is_some_and(|i| {
                    i as u64 * 60 < first || missing.count() as u64 + 1 > self.late_ticks
                })
            {
                return Err("欠货时刻、持续时间或峰值与取货序列不符".into());
            }
        }
        let taken = self.taken[seconds];
        let mut report = self.describe(None);
        report["target_s"] = json!(self.target);
        report["due"] = json!(due);
        report["end_debt"] = json!((due - taken).max(0.));
        report["late_ticks"] = json!(self.late_ticks);
        report["first_debt"] = json!(self.first_debt);
        report["max_debt"] = json!(self.max_debt);
        report["passed"] = json!(self.late_ticks == 0 && due - taken <= tolerance(due));
        Ok(report)
    }

    fn describe(&self, p: Option<usize>) -> Value {
        let n = self.taken.len() - 1;
        let total = self.taken[n];
        let min = p.map(|p| {
            (p..=n)
                .step_by(p)
                .map(|t| (self.taken[t] - self.taken[t - p]) / p as f64)
                .fold(f64::INFINITY, f64::min)
        });
        json!({"withdrawn":total,"mean_s":total/n as f64,"minimum_cycle_s":min,
            "arrival_rate_s":self.arrivals/n as f64,"stock_change":self.stock_delta,
            "stock_min":self.stock_low,"stock_max":self.stock_high,
            "end_debt":(self.target*n as f64-total).max(0.),
            "passed":p.is_some_and(|p|self.meets(p))})
    }
}

/// Try every repeated whole-second period. An explicit period may also be
/// used for a single cycle. Tail demand is checked at the final sample.
pub(super) fn evaluate(
    outputs: &[Value],
    period: &Value,
    seconds: u64,
) -> Result<(Value, Vec<Value>)> {
    evaluate_at(outputs, period, seconds, 1.)
}

pub(super) fn evaluate_at(
    outputs: &[Value],
    period: &Value,
    seconds: u64,
    load: f64,
) -> Result<(Value, Vec<Value>)> {
    validate_period(period, seconds)?;
    if outputs.is_empty() {
        return Err("缺少交付出口".into());
    }
    let n = seconds as usize;
    let logs = outputs
        .iter()
        .map(|v| History::read(v, n, load))
        .collect::<Result<Vec<_>>>()?;
    // Fractional solids may have a fundamental period longer than the
    // experiment. Exact per-tick withdrawal then supplies a stronger witness.
    let continuous = period=="auto" && logs.iter().all(|h|h.fluid || h.target*n as f64>=1.)
        && !(1..=n/2).any(|p|logs.iter().all(|h|{
            let q=h.target*p as f64;
            h.fluid || (q-q.round()).abs()<=tolerance(q)
        }));
    if period == "continuous" || continuous {
        let ports = logs
            .iter()
            .map(History::continuous)
            .collect::<Result<Vec<_>>>()?;
        let passed = ports.iter().all(|v| v["passed"] == true);
        let first = logs
            .iter()
            .filter_map(|h| (h.first_debt > 0).then_some(h.first_debt))
            .min();
        return Ok((
            json!({"passed":passed,"requested":period,"ports":ports.len(),
            "ticks":seconds*60, "first_debt":first}),
            ports,
        ));
    }
    let fixed = period.as_u64().map(|p| p as usize);
    let common = |p: usize| logs.iter().all(|h| h.meets(p));
    let witness = fixed.or_else(|| (1..=n / 2).find(|&p| common(p)));
    let passed = witness.is_some_and(common);
    let details = logs
        .iter()
        .map(|h| h.describe(witness.or_else(|| (1..=n / 2).find(|&p| h.meets(p)))))
        .collect();
    Ok((
        json!({"passed":passed,"period_s":witness,"cycles":witness.map_or(0,|p|n/p),
        "tail_s":witness.map_or(n,|p|n%p),"requested":period,"ports":logs.len()}),
        details,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(target: f64, taken: &[u64]) -> Value {
        let name = "iron-plate";
        let capacity = data()
            .cargo
            .get(name)
            .map_or_else(|| data().stack(name) as u64, |c| c.stack);
        let due = |i: usize| ((i + 1) as f64 * target + 1e-8).floor() as u64;
        let first = taken.iter().enumerate().position(|(i, &n)| n < due(i));
        let max = taken
            .iter()
            .enumerate()
            .map(|(i, &n)| due(i).saturating_sub(n))
            .max()
            .unwrap();
        let withdrawn = taken.last().unwrap();
        json!({"name":name,"target":target,"total":withdrawn,
            "demand":{"series":taken,"withdrawn":withdrawn,"capacity":capacity,
            "slots":1,"tick_stock_min":0,"tick_stock_max":1,
            "first_debt":first.map_or(0,|i|60*(i+1)),"late_ticks":usize::from(first.is_some()),
            "max_debt":max,"stock":vec![0;taken.len()+1]}})
    }

    #[test]
    fn continuous_records_missed_ticks_even_if_the_same_second_catches_up() {
        let mut row = samples(2., &[2, 4]);
        let d = &mut row["demand"];
        d["first_debt"] = json!(30);
        d["late_ticks"] = json!(1);
        d["max_debt"] = json!(1);
        let rows = [row];
        assert_eq!(evaluate(&rows, &json!(1), 2).unwrap().0["passed"], true);
        let (summary, ports) = evaluate(&rows, &json!("continuous"), 2).unwrap();
        assert_eq!(summary["passed"], false);
        assert_eq!(summary["first_debt"], 30);
        assert_eq!(ports[0]["end_debt"], 0.);
    }

    #[test]
    fn continuous_rejects_impossible_deadline_records() {
        for (tick, late, peak) in [(1, 1, 1.), (120, 2, 1.), (60, 1, 3.), (60, 1, 0.5)] {
            let mut o = samples(1., &[1, 2]);
            o["demand"]["first_debt"] = json!(tick);
            o["demand"]["late_ticks"] = json!(late);
            o["demand"]["max_debt"] = json!(peak);
            assert!(evaluate(&[o], &json!("continuous"), 2).is_err());
        }
        let mut short = samples(1., &[0, 1]);
        short["demand"]["late_ticks"] = json!(61);
        assert_eq!(
            evaluate(&[short], &json!("continuous"), 2).unwrap().0["passed"],
            false
        );
    }

    #[test]
    fn continuous_supports_fractional_rates_and_idle_ports() {
        let outputs = [samples(0.3, &[0, 0, 0, 1]), samples(0., &[0, 0, 0, 0])];
        let (summary, ports) = evaluate(&outputs, &json!("continuous"), 4).unwrap();
        assert_eq!(summary["passed"], true);
        assert_eq!(ports[0]["due"], 1.);
        assert_eq!(ports[0]["end_debt"], 0.);
        assert_eq!(ports[1]["due"], 0.);
    }

    #[test]
    fn non_integral_period_uses_observed_deadlines(){
        let timely=samples(0.334,&[0,0,1,1,1,2]);
        let delayed=samples(0.334,&[0,0,0,1,1,2]);
        let auto=json!("auto");
        let (summary,results)=evaluate(&[timely.clone()],&auto,6).unwrap();
        assert_eq!(summary["ticks"],360);
        assert_eq!(results[0]["passed"],true);
        assert_eq!(evaluate(&[delayed],&auto,6).unwrap().0["passed"],false);
        assert_eq!(evaluate(&[timely],&json!(3),6).unwrap().0["passed"],false);
    }

    #[test]
    fn regular_bursts_clear_the_backlog_at_each_period_boundary() {
        let ports = [samples(3., &[2, 6, 8, 12, 14, 18])];
        assert_eq!(evaluate(&ports, &json!(1), 6).unwrap().0["passed"], false);
        let (summary, records) = evaluate(&ports, &json!("auto"), 6).unwrap();
        assert_eq!(summary["period_s"], 2);
        assert_eq!(summary["cycles"], 3);
        assert_eq!(records[0]["minimum_cycle_s"], 3.);
        assert_eq!(records[0]["end_debt"], 0.);
    }
    #[test]
    fn outlets_must_have_a_common_repeated_period() {
        let two = samples(1., &[0, 2, 2, 4, 4, 6]);
        let three = samples(1., &[0, 0, 3, 3, 3, 6]);
        let (summary, records) = evaluate(&[two, three], &json!("auto"), 6).unwrap();
        assert_eq!(summary["passed"], false);
        assert!(records.iter().all(|v| v["passed"] == true));
    }
    #[test]
    fn later_surplus_cannot_repair_an_earlier_cycle() {
        let ports = [samples(1., &[1, 1, 3, 4])];
        let (s, d) = evaluate(&ports, &json!(2), 4).unwrap();
        assert_eq!(s["passed"], false);
        assert_eq!(d[0]["mean_s"], 1.);
        assert_eq!(d[0]["minimum_cycle_s"], 0.5);
    }
    #[test]
    fn an_unserved_last_request_invalidates_complete_prefixes() {
        let ports = [samples(1., &[0, 2, 2, 4, 4])];
        for period in [json!("auto"), json!(2)] {
            let (s, d) = evaluate(&ports, &period, 5).unwrap();
            assert_eq!(s["passed"], false);
            assert_eq!(d[0]["passed"], false);
            assert_eq!(d[0]["end_debt"], 1.);
        }
    }

    #[test]
    fn integer_demand_keeps_the_unfinished_tail_visible() {
        let ports = [samples(0.5, &[0, 1, 1, 2, 2])];
        let (s, d) = evaluate(&ports, &json!("auto"), 5).unwrap();
        assert_eq!(s["period_s"], 2);
        assert_eq!(s["tail_s"], 1);
        assert_eq!(d[0]["minimum_cycle_s"], 0.5);
        assert_eq!(d[0]["end_debt"], 0.5);
    }
    #[test]
    fn a_metered_fluid_port_has_only_one_active_drain() {
        let solid = json!({"sinks":[{"name":"iron-plate"}]});
        let liquid = json!({"sinks":[{"name":"water","fluid_products":{}}]});
        let unmetered = instrument([&liquid], &Value::Null);
        assert!(!unmetered.contains("attach_demand(c,t)"));
        let original = instrument([&solid], &json!(1));
        assert_eq!(
            original,
            control(crate::validation::supply::control([&solid]), &json!(1))
        );
        let mixed = instrument([&solid, &liquid], &json!(1));
        assert!(mixed.contains("t.e.disabled_by_script=true"));
        assert!(mixed.contains("local taken=not closed and t.e.remove_fluid(1,n)"));
        assert!(mixed.contains("t.e.disabled_by_script=false"));
    }
    #[test]
    fn audits_reject_impossible_receivers() {
        for (field, value) in [
            ("withdrawn", json!(5)),
            ("slots", json!(2)),
            ("late_ticks", json!(1)),
            ("series", json!([2, 2])),
            ("stock", json!([0, 2, 0])),
        ] {
            let mut o = samples(1., &[1, 2]);
            o["demand"][field] = value;
            assert!(evaluate(&[o], &json!(1), 2).is_err(), "{field}");
        }
        for p in [json!(0), json!(3), json!(1.5), json!("3")] {
            assert!(validate_period(&p, 2).is_err());
        }
    }
}
