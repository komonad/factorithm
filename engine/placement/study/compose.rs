//! Assemble a native placement experiment from typed machine sites, fixed
//! corridors and unresolved links. The regular physical router, power grid
//! and native measurement format apply to the complete candidate.
use super::*;
use crate::{
    board::*,
    fabric::{self, Link},
    power, report,
};
use serde::Deserialize;
use std::collections::BTreeMap;

type Point = (i32, i32);
type Port = (i32, i32, u8);
type Track = (i32, i32, u8, String, String, Value);
type Span = (Point, Point, u8, usize, String);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Design {
    job: Value,
    size: Point,
    ports: Vec<(i32, bool, String)>,
    machines: Vec<(i32, i32, u8, String)>,
    tracks: Vec<Track>,
    spans: Vec<Span>,
    links: Vec<(Port, Port, String, f64)>,
    #[serde(default)]
    power_pads: Vec<Point>,
    #[serde(default)]
    protected: Vec<Point>,
    #[serde(default)]
    prices: Vec<(i32, i32, i32)>,
    #[serde(default)]
    headers: Vec<(Point, Point, String)>,
    #[serde(default)]
    grid: Vec<Point>,
}

fn pin((x, y, d): Port, size: P) -> Answer<Pin> {
    if d > 3 || !P(x, y).inside(size) {
        return Err(format!("端口超出范围 ({x},{y})"));
    }
    Ok(Pin::new(P(x, y), d))
}
fn render(spec: Design, job: &Job, plan: &Plan) -> Answer<String> {
    let mut b = Board::default();
    let size = P(spec.size.0, spec.size.1);
    fabric::check_grid(size)?;
    let mut rates = BTreeMap::new();
    for (x, y, d, name) in spec.machines {
        let index = plan
            .processes
            .iter()
            .position(|p| p.recipe == name)
            .ok_or_else(|| format!("未规划的工序 {name}"))?;
        let op = &plan.processes[index];
        if d > 7 || op.beacons {
            return Err(format!("无效的设备方向或插件塔设置 {name}"));
        }
        synthesis::oriented_machine(&mut b, plan, index, P(x, y), d % 4, d >= 4, true)
            .ok_or_else(|| format!("设备或管口冲突 {name} ({x},{y})"))?;
        *rates.entry(name).or_insert(0.) += op.capacity(0);
    }
    for op in &plan.processes {
        if rates.get(&op.recipe).copied().unwrap_or_default() + plan::EPS < op.runs_s {
            return Err(format!("{} 的装机产量不足", op.recipe));
        }
    }
    for ((x, y), (u, v), item) in spec.headers {
        let (a, z) = (P(x, y), P(u, v));
        if !a.inside(size)
            || !z.inside(size)
            || (x != u && y != v)
            || !crate::catalog::data().is_fluid(&item)
        {
            return Err(format!("无效管道 {a:?}→{z:?}"));
        }
        for i in 0..=a.distance(z) {
            b.pipe(P(x + (u - x).signum() * i, y + (v - y).signum() * i), &item)?;
        }
    }
    for (y, output, k) in spec.ports {
        let p = P(if output { size.0 - 1 } else { 0 }, y);
        let manifest = if output {
            &plan.outputs_s
        } else {
            &plan.inputs_s
        };
        if !manifest.contains_key(&k) {
            return Err(format!("未声明的接口 {k}"));
        }
        b.port(p, &k, output)?;
    }
    for (x, y, d, name, items, attrs) in spec.tracks {
        if d > 3
            || !attrs.is_object()
            || !(BeltTier::component(&name).is_some() || name.ends_with("inserter"))
        {
            return Err(format!("无效的物流组件 {name}"));
        }
        let p = P(x, y);
        b.add(&name, p, d, attrs)?;
        for k in items.split('|').filter(|k| !k.is_empty()) {
            b.tag(p, k);
        }
    }
    for ((x, y), (u, v), d, layer, k) in spec.spans {
        if ![1, 7].contains(&layer) {
            return Err("未知的传送带层".into());
        }
        b.underground(P(x, y), P(u, v), d, layer)?;
        for p in [P(x, y), P(u, v)] {
            for item in k.split('|') {
                b.tag(p, item);
            }
        }
    }
    for (x, y) in spec.power_pads {
        b.reserved.insert(P(x, y));
        b.power_reserve.push(P(x, y));
    }
    b.reserved
        .extend(spec.protected.into_iter().map(|(x, y)| P(x, y)));
    if let Some(p) = b.occ.keys().chain(&b.reserved).find(|p| !p.inside(size)) {
        return Err(format!("边界外的设备或保留格 {p:?}"));
    }
    let mut links = Vec::new();
    for (a, z, item, rate) in spec.links {
        let (from, to) = (pin(a, size)?, pin(z, size)?);
        if b.get(from.p).is_none() || b.get(to.p).is_none() || rate <= 0. {
            return Err(format!("无效连接 {item} {a:?} {z:?}"));
        }
        links.push(Link {
            from,
            to,
            item,
            rate,
        });
    }
    let prices = spec
        .prices
        .into_iter()
        .map(|(x, y, c)| (P(x, y), c))
        .collect();
    let rounds = fabric::negotiated(&mut b, size, &links, job.seed, &prices, job)?;
    b.open_spans()?;
    power::install(&mut b, size, job, &plan.surface)?;
    fabric::access::shorten(&mut b, size, &job.build_prices);
    plan.belts.install(&mut b, plan)?;
    if !spec.grid.is_empty() {
        power::regrid(&mut b, size, job, &spec.grid)?;
    }
    b.check_belt_spans()?;
    crate::pipeline::check(&b, crate::pipeline::LIMIT)?;
    let heating = Value::Null;
    let metrics = report::estimate(&b, job, plan, &heating);
    let mut result = report::Candidate {
        b,
        trial: 0,
        rounds,
        metrics,
        loads: json!({}),
        heating,
        replay: Value::Null,
        compaction_sites: None,
        dispatch: None,
    };
    result.check(job, plan)?;
    result.metrics["planned_capacity"] = json!(rates);
    Ok(result.report(plan, 1, 1).to_string())
}

pub fn compose(input: &str) -> Answer<String> {
    let spec: Design = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let job = Job::parse(&spec.job.to_string())?;
    let plan = plan::for_layout(&job)?;
    if plan.surface != "nauvis" || job.beacons {
        return Err("需要新地星无塔配置".into());
    }
    job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            crate::inserters::supply(&plan, || render(spec, &job, &plan))
        })
    })
}
