//! Uniform demand fractions run from the same rated warm-up in separate
//! simulations. Each witness keeps its own tick deadlines and raw counters.
use super::{audit, checks, near, num, rows, text, Options, Result};
use crate::catalog::{data, Map};
use serde::Deserialize;
use serde_json::{json, Value};
use std::borrow::Cow;

pub(super) fn requested(options: &Value) -> bool {
    options.get("loads").is_some() || options.get("input_budgets").is_some()
}

pub(super) fn instrument(base: Cow<'static, str>, load: Option<f64>) -> Cow<'static, str> {
    let Some(scale) = load else {
        return base;
    };
    Cow::Owned(super::supply::apply(
        base.into_owned(),
        [
            (
                "local due=t.target*elapsed/60",
                format!("local due=t.target*(tick>warm and {scale:?} or 1)*elapsed/60"),
            ),
            (
                "local function measure(c,elapsed)",
                format!("{}\nlocal function measure(c,elapsed)", include_str!("lua/demand_load.lua")),
            ),
            (
                "    measure(c,event.tick)",
                "    measure(c,event.tick)\n    survey_load(c,event.tick)".into(),
            ),
            (
                "inputs=c.sources,outputs=results",
                "inputs=c.sources,load_series=c.load_series,stall_load=c.stall_load,outputs=results".into(),
            ),
            (
                "if cfg.activity then\n            source.lanes=",
                "do\n            source.lanes=".into(),
            ),
            (
                "item.stack.name~=sample.row.a",
                "item.stack.name~=(lane==2 and sample.row.b or sample.row.a)".into(),
            ),
            (
                "if (cfg.activity or #c.regulators>0) and event.tick>=60*cfg.warmup then track_input",
                "if event.tick>=60*cfg.warmup then track_input".into(),
            ),
        ],
    ))
}

pub(super) fn shortages(
    base: Cow<'static, str>,
    enabled: bool,
    load: Option<f64>,
) -> Cow<'static, str> {
    let control = super::observations::shortages(base, enabled);
    if !enabled || load.is_none() {
        return control;
    }
    // The same rounded obligation drives both the withdrawal and any
    // overlapping shortage diagnostics, including a zero-demand window.
    Cow::Owned(super::supply::apply(
        control.into_owned(),
        [
            ("local due=sink.target*t/60", "local due=d.due".into()),
            (
                "local debt=due-d.withdrawn",
                "d.due=due\n    local debt=due-d.withdrawn".into(),
            ),
        ],
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    buffer: f64,
    rate_s: Option<f64>,
}

struct Grid {
    rates: Vec<f64>,
    settings: Value,
    budgets: Map<Budget>,
    stall: Vec<u64>,
}

impl Grid {
    fn parse(options: &Value, layouts: &[Value]) -> Result<Self> {
        let mut settings = options.clone();
        let obj = settings.as_object_mut().ok_or("需要负载测试参数")?;
        let rates: Vec<f64> = serde_json::from_value(obj.remove("loads").unwrap_or_default())
            .map_err(|_| "loads 需要给出明确的取货负载比例列表")?;
        if rates.is_empty()
            || rates
                .iter()
                .enumerate()
                .any(|(i, q)| !(0.0..=1.).contains(q) || rates[..i].contains(q))
        {
            return Err("取货负载应为 0 至 1 的不重复数值".into());
        }
        let budgets: Map<Budget> =
            serde_json::from_value(obj.remove("input_budgets").unwrap_or(json!({})))
                .map_err(|e| format!("输入预算格式无效 · {e}"))?;
        if obj.contains_key("strict") || obj.get("period").is_some_and(|v| v != "continuous") {
            return Err("负载测试按取货到期刻验收，不能指定其他交付方式".into());
        }
        obj.insert("period".into(), json!("continuous"));
        let cfg = Options::parse(&settings)?;
        if cfg.copies != 1 {
            return Err("负载测试需要独立地表，不能共用副本的生产统计".into());
        }
        for layout in layouts {
            let inputs = layout["inputs_s"]
                .as_object()
                .ok_or("负载测量需要布局的 inputs_s")?;
            for (item, v) in inputs {
                if num(v)? < 0. || !(data().is_fluid(item) || data().stack_sizes.contains_key(item))
                {
                    return Err(format!("物料或输入速率无效 · {item}"));
                }
            }
            for (key, budget) in &budgets {
                if !inputs.contains_key(key)
                    || budget.buffer < 0.
                    || budget.rate_s.is_some_and(|n| n < 0.)
                {
                    return Err(format!("输入预算需要有效原料和非负数值 · {key}"));
                }
            }
        }
        Ok(Self {
            rates,
            settings,
            budgets,
            stall: cfg.stall,
        })
    }
}

fn series(row: &Value, count: usize, fluid: bool) -> Result<Vec<f64>> {
    let values = checks::values(row, fluid)?;
    if values.len() != count + 1 || values[0] != 0. || values.windows(2).any(|w| w[1] < w[0]) {
        return Err("原料累计计数时窗或顺序不符".into());
    }
    Ok(values)
}

// D(t) is the number of nominal production seconds withdrawn as complete
// bundles. A late port cannot borrow delivery credit from another output.
fn delivered(case: &Value, seconds: usize) -> Result<Vec<f64>> {
    let mut result = vec![f64::INFINITY; seconds + 1];
    result[0] = 0.;
    let ports = rows(&case["outputs"])?;
    if ports.is_empty() {
        return Err("缺少取货记录".into());
    }
    for port in ports {
        let rate = num(&port["target"])?;
        if rate <= 0. {
            return Err("无效的额定出口流量".into());
        }
        let taken = rows(&port["demand"]["series"])?;
        if taken.len() != seconds {
            return Err("取货时窗不符".into());
        }
        for (q, n) in result[1..].iter_mut().zip(taken) {
            *q = q.min(num(n)? / rate);
        }
    }
    Ok(result)
}

/// Maximum rise of I(t) - rate * D(t) over all observed subintervals.
/// A surplus at the start of a window cannot finance unbounded idle use.
fn burst(usage: &[f64], work: &[f64], rate: f64) -> (f64, [usize; 2]) {
    let (mut low, mut index) = (0., 0);
    let mut largest = (0., [0, 0]);
    for (i, (used, done)) in usage.iter().zip(work).enumerate() {
        let balance = used - rate * done;
        if balance - low > largest.0 {
            largest = (balance - low, [index, i]);
        }
        if balance < low {
            low = balance;
            index = i;
        }
    }
    largest
}

fn summarize_inputs(
    layout: &Value,
    case: &Value,
    work: &[f64],
    budgets: &Map<Budget>,
) -> Result<(Value, bool)> {
    let n = work.len() - 1;
    let rates = layout["inputs_s"].as_object().ok_or("缺少计划输入")?;
    let mut totals = Map::<f64>::new();
    for source in rows(&case["inputs"])? {
        if source["kind"] != "item" {
            continue;
        }
        let lanes = checks::values(&source["lanes"], false)?;
        if lanes.len() != 2 {
            return Err("缺少入口车道计数".into());
        }
        for (side, count) in ["a", "b"].into_iter().zip(lanes) {
            *totals.entry(text(&source[side])?.to_owned()).or_default() += count;
        }
    }
    let mut inputs = json!({});
    let mut accepted = true;
    for (key, nominal) in rates {
        let log = &case["load_series"][key];
        let fluid = data().is_fluid(key);
        let used = series(&log["consumed"], n, fluid)?;
        let made = series(&log["produced"], n, fluid)?;
        let flows = &case["flows"][key];
        if !near(used[n], num(&flows["used"])?) || !near(made[n], num(&flows["produced"])?) {
            return Err(format!("原料消耗或产量与生产统计不符 · {key}"));
        }
        let net = used
            .iter()
            .zip(&made)
            .map(|(a, b)| a - b)
            .collect::<Vec<_>>();
        let inlet = if let Some(&count) = totals.get(key) {
            let tracked = series(&log["inlet"], n, false)?;
            if tracked[n] != count {
                return Err(format!("累计进料与车道计数不符 · {key}"));
            }
            Some(tracked)
        } else {
            if log.get("inlet").is_some() {
                return Err(format!("缺少进料带计数 · {key}"));
            }
            None
        };
        let (usage, basis) = inlet
            .as_ref()
            .map_or((&net, "net_consumption"), |row| (row, "inlet"));
        let budget = budgets.get(key);
        let rate = budget.and_then(|b| b.rate_s).unwrap_or(num(nominal)?);
        // The inlet can stop while machines still draw from stock. Conversely,
        // a stopped machine can accumulate incoming material on its belts.
        let net_burst = burst(&net, work, rate);
        let inlet_burst = inlet.as_ref().map(|v| burst(v, work, rate));
        let (extra, interval, limiting) = match inlet_burst {
            Some((value, at)) if value > net_burst.0 => (value, at, "inlet"),
            _ => (net_burst.0, net_burst.1, "net_consumption"),
        };
        let pass = budget.map(|b| extra <= b.buffer + 1e-6);
        accepted &= pass != Some(false);
        let half = n / 2;
        let last = |samples: &[f64]| {
            samples
                .windows(2)
                .rposition(|w| w[1] > w[0] + 1e-6)
                .map(|i| i + 1)
        };
        inputs[key] = json!({"basis":basis,"consumed":used[n],"produced":made[n],
            "quantity":usage[n],"mean_s":usage[n]/n as f64,"last_increase_s":last(usage),"last_net_increase_s":last(&net),
            "net_consumption":net[n],"net_second_half_s":(net[n]-net[half])/(n-half) as f64,
            "inlet":inlet.as_ref().map(|v|v[n]),"inventory_change":inlet.as_ref().map(|v|v[n]-net[n]),
            "inlet_buffer":inlet_burst.map(|v|v.0),"consumption_buffer":net_burst.0,
            "limiting_counter":limiting,
            "second_half_s":(usage[n]-usage[half])/(n-half)as f64,"nominal_s":nominal,
            "per_nominal_second":(work[n]>0.).then(||usage[n]/work[n]),
            "rate_s":rate,"required_buffer":extra,"critical_interval_s":interval,
            "budget":budget.map(|b|b.buffer),"passed":pass});
    }
    Ok((inputs, accepted))
}

fn summarize(
    layout: &Value,
    case: &Value,
    n: usize,
    budgets: &Map<Budget>,
    stall: &[u64],
) -> Result<Value> {
    let work = delivered(case, n)?;
    let (inputs, mut accepted) = summarize_inputs(layout, case, &work, budgets)?;
    let mut closed = None;
    if let [start, end] = stall {
        let live = rows(&case["inputs"])?
            .iter()
            .filter(|r| r["kind"] == "item");
        let closed_inputs = rows(&case["stall_load"]["inputs"])?;
        let identity = |v: &Value| json!([v["position"], v["a"], v["b"]]);
        if !live.map(identity).eq(closed_inputs.iter().map(identity))
            || closed_inputs.iter().any(|r| r["kind"] != "item")
        {
            return Err("停机与取货窗口的进料带不一致".into());
        }
        let duration = (end - start) as usize;
        let (feed, ok) = summarize_inputs(
            layout,
            &case["stall_load"],
            &vec![0.; duration + 1],
            budgets,
        )?;
        accepted &= ok;
        closed = Some(json!({"seconds":duration,"inputs":feed,
            "input_passed":(!budgets.is_empty()).then_some(ok)}));
    } else if case.get("stall_load").is_some() {
        return Err("未声明停机窗口却有停机进料记录".into());
    }
    let ports = rows(&case["outputs"])?
        .iter()
        .map(|p| json!({"name":p["name"],"delivery":p["delivery"]}))
        .collect::<Vec<_>>();
    Ok(
        json!({"id":case["id"],"blueprint_sha256":case["blueprint_sha256"],
        "delivered_nominal_seconds":work[n],"inputs":inputs,"outputs":ports, "stall":closed,
        "delivery_passed":case["delivery"]["passed"],"input_passed":(!budgets.is_empty()).then_some(accepted),
        "passed":case["passed"]==true && accepted}),
    )
}

pub(super) fn run(layouts: &[Value], options: &Value, archive: Option<&Value>) -> Result<Value> {
    let grid = Grid::parse(options, layouts)?;
    let mut settings = grid.settings;
    let mut results = Vec::new();
    let mut summaries = Vec::new();
    let mut passed = true;
    if let Some(saved) = archive {
        if saved["loads"] != json!(grid.rates)
            || saved["input_budgets"] != options["input_budgets"]
            || rows(&saved["runs"])?.len() != grid.rates.len()
        {
            return Err("归档负载或输入预算不符".into());
        }
    }
    for (i, &rate) in grid.rates.iter().enumerate() {
        if i > 0 {
            settings["fresh"] = json!(false);
        }
        let result = if let Some(saved) = archive {
            let sample = &saved["runs"][i];
            audit::review_at(layouts, sample, &settings, Some(rate))?;
            sample
        } else {
            results.push(super::measure_at(layouts, &settings, Some(rate))?);
            &results[i]
        };
        let n = super::integer(&result["seconds"])? as usize;
        let reports = layouts
            .iter()
            .zip(rows(&result["cases"])?)
            .map(|(input, case)| summarize(input, case, n, &grid.budgets, &grid.stall))
            .collect::<Result<Vec<_>>>()?;
        let ok = reports.iter().all(|r| r["passed"] == true);
        passed &= ok;
        summaries.push(json!({"load":rate,"cases":reports,"passed":ok}));
    }
    let mut value = json!({"loads":grid.rates,"input_budgets":options["input_budgets"],
        "coverage":"sampled","summary":summaries,"passed":passed});
    if let Some(saved) = archive {
        if !audit::consistent(&value["summary"], &saved["summary"])
            || saved["passed"] != passed
            || saved["coverage"] != value["coverage"]
        {
            return Err("归档负载结论与逐档测量不一致".into());
        }
    } else {
        value["runs"] = Value::Array(results);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_window_owns_its_buffer_allowance() {
        let input = [0., 0., 0., 3., 6., 6.];
        let taken = [0., 1., 2., 2., 2., 3.];
        assert_eq!(burst(&input, &taken, 2.), (6., [2, 4]));
        assert_eq!(burst(&[0., 14., 14.], &[0., 0., 0.], 10.), (14., [0, 1]));
    }

    #[test]
    fn exact_rates_and_finite_idle_fill_have_bounded_excess() {
        for n in [10, 100] {
            let ticks = (0..=n).map(|q| q as f64).collect::<Vec<_>>();
            let input = ticks.iter().map(|v| 4. * v).collect::<Vec<_>>();
            assert_eq!(burst(&input, &ticks, 4.).0, 0.);
            assert_eq!(burst(&input, &vec![0.; n + 1], 4.).0, n as f64 * 4.);
        }
    }

    #[test]
    fn multiple_ports_require_complete_bundles() -> Result<()> {
        let sample = json!({"outputs":[{"target":2,"demand":{"series":[2,4,6]}},
            {"target":1,"demand":{"series":[1,1,3]}}]});
        assert_eq!(delivered(&sample, 3)?, [0., 1., 1., 3.]);
        Ok(())
    }

    #[test]
    fn input_records_include_a_separate_counter_for_inventory_changes() -> Result<()> {
        let layout = json!({"inputs_s":{"iron-plate":2.}});
        let mut case = json!({"id":"fixture","passed":true,"delivery":{"passed":true},
            "outputs":[{"target":1,"demand":{"series":[0,0,0]}}],
            "inputs":[{"kind":"item","a":"iron-plate","b":"iron-plate","lanes":[2,3]}],
            "flows":{"iron-plate":{"used":4,"produced":0}},
            "load_series":{"iron-plate":{"inlet":[0,2,5,5],"consumed":[0,1,3,4],"produced":[0,0,0,0]}}});
        let summary = summarize(&layout, &case, 3, &Map::new(), &[])?;
        assert_eq!(summary["inputs"]["iron-plate"]["consumed"], 4.);
        assert_eq!(summary["inputs"]["iron-plate"]["quantity"], 5.);
        assert_eq!(summary["inputs"]["iron-plate"]["last_increase_s"], 2);
        assert!(summary["input_passed"].is_null());
        let mut bounds = Map::from([(
            "iron-plate".into(),
            Budget {
                buffer: 4.,
                rate_s: None,
            },
        )]);
        assert_eq!(summarize(&layout, &case, 3, &bounds, &[])?["passed"], false);
        bounds.get_mut("iron-plate").unwrap().buffer = 5.;
        assert_eq!(summarize(&layout, &case, 3, &bounds, &[])?["passed"], true);
        let mut draining = case.clone();
        draining["inputs"][0]["lanes"] = json!([0, 0]);
        draining["load_series"]["iron-plate"]["inlet"] = json!([0, 0, 0, 0]);
        bounds.get_mut("iron-plate").unwrap().buffer = 3.;
        let idle = summarize(&layout, &draining, 3, &bounds, &[])?;
        let status = &idle["inputs"]["iron-plate"];
        assert_eq!(idle["delivery_passed"], true);
        assert_eq!(idle["input_passed"], false);
        assert_eq!(status["inventory_change"], -4.);
        assert_eq!(status["limiting_counter"], "net_consumption");
        assert_eq!(status["required_buffer"], 4.);
        draining["flows"]["iron-plate"] = json!({"used":5,"produced":1});
        assert!(summarize(&layout, &draining, 3, &bounds, &[]).is_err());
        case["load_series"]["iron-plate"]["inlet"] = json!([0, 2, 4, 4]);
        assert!(summarize(&layout, &case, 3, &bounds, &[]).is_err());
        case["load_series"]["iron-plate"]["inlet"] = json!([0, 3, 2, 5]);
        assert!(summarize(&layout, &case, 3, &bounds, &[]).is_err());
        Ok(())
    }

    #[test]
    fn a_closed_port_cannot_borrow_from_a_later_full_load() -> Result<()> {
        let layout = json!({"inputs_s":{"water":2.0}});
        let mut case = json!({"id":"meter","passed":true,"delivery":{"passed":true},
            "outputs":[{"target":1,"demand":{"series":[1,2]}}],
            "inputs":[],"flows":{"water":{"used":4,"produced":0}},
            "load_series":{"water":{"consumed":[0,2,4],"produced":[0,0,0]}}});
        let bounds = Map::from([(
            "water".into(),
            Budget {
                buffer: 2.,
                rate_s: None,
            },
        )]);
        assert!(summarize(&layout, &case, 2, &bounds, &[2, 5]).is_err());
        case["stall_load"] = json!({"inputs":[],"flows":{"water":{"used":3.5,"produced":0}},
            "load_series":{"water":{"consumed":[0,1,3.5,3.5],"produced":[0,0,0,0]}}});
        let report = summarize(&layout, &case, 2, &bounds, &[2, 5])?;
        assert_eq!(report["inputs"]["water"]["passed"], true);
        let stall = &report["stall"]["inputs"]["water"];
        assert_eq!(stall["last_net_increase_s"], 2);
        assert_eq!(stall["required_buffer"], 3.5);
        assert_eq!(report["input_passed"], false);
        assert_eq!(report["passed"], false);
        assert!(summarize(&layout, &case, 2, &bounds, &[]).is_err());
        case["stall_load"]["inputs"] =
            json!([{"kind":"item","a":"iron-plate","b":"iron-plate","lanes":[0,0]}]);
        assert!(summarize(&layout, &case, 2, &bounds, &[2, 5]).is_err());
        Ok(())
    }

    #[test]
    fn burst_matches_an_exhaustive_interval_scan() {
        for len in 1..=32 {
            let input = (0..len)
                .map(|i| (17 * i % 13) as f64 - 2.)
                .scan(0., |a, x| {
                    *a += x;
                    Some(*a)
                })
                .collect::<Vec<_>>();
            let work = (0..len).map(|i| (i / 3) as f64).collect::<Vec<_>>();
            let mut usage = vec![0.];
            let mut done = vec![0.];
            usage.extend(input);
            done.extend(work);
            for rate in [0., 0.125, 2., 100.] {
                let mut best = 0f64;
                for i in 0..=len {
                    for j in i..=len {
                        best = best.max(usage[j] - usage[i] - rate * (done[j] - done[i]));
                    }
                }
                let (extra, [a, b]) = burst(&usage, &done, rate);
                assert_eq!(extra, best);
                assert_eq!(extra, usage[b] - usage[a] - rate * (done[b] - done[a]));
            }
        }
    }

    #[test]
    fn load_grids_are_distinct_and_budgets_name_actual_materials() {
        let configs = [json!({"inputs_s":{"iron-plate":1.}})];
        assert!(Grid::parse(&json!({"loads":[0,0.5,1]}), &configs).is_ok());
        for invalid in [
            json!({"loads":[]}),
            json!({"loads":[-0.01]}),
            json!({"loads":[1.01]}),
            json!({"loads":[0,0]}),
            json!({"loads":[1],"period":1}),
            json!({"loads":[1],"input_budgets":{"water":{"buffer":2}}}),
            json!({"loads":[0],"input_budgets":{"iron-plate":{"buffer":-1}}}),
        ] {
            assert!(Grid::parse(&invalid, &configs).is_err(), "{invalid}");
        }
    }
}
