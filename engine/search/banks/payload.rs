//! Price whole supply rows after matching the payload producer to a receiver.
//! The component inputs stay independent of this contact. A common supply
//! belt can therefore feed a line of receivers, or two opposing lines.
use super::*;

type Rank = (bool, i64, i64, i32);

fn populations(job: &Job, plan: &Plan, product: usize) -> Vec<u32> {
    let node = &plan.nodes[0];
    if job.sinks[0].count.is_some() {
        return vec![node.count];
    }
    let op = &plan.processes[product];
    let work = op.runs_s / op.capacity(job.towers);
    let receiver = node.rate_s / node.capacity_s;
    let lower = node.count;
    let paired = lower.div_ceil(2) * 2;
    let even = |f: f64| {
        ((f - plan::EPS).ceil() as u32)
            .max(lower)
            .div_ceil(2)
            .saturating_mul(2)
    };
    let mut sizes = vec![
        paired,
        lower,
        even(receiver / job.utilization),
        even(work / job.utilization),
        paired.div_ceil(4) * 4,
    ];
    let mut seen = BTreeSet::new();
    sizes.retain(|&n| n <= 256 && n <= 2 * lower && seen.insert(n));
    sizes
}

pub(super) fn quote(cfg: &Job, plan: &Plan, trial: usize) -> Answer<(Rank, [i32; 2])> {
    let mut g = crate::synthesis::lower(cfg, plan, trial)?;
    crate::placement::adaptive::apply(cfg, &mut g)?;
    let p = crate::placement::layout(cfg, plan, &mut g, trial)?;
    let projection = crate::towers::project(cfg, plan, trial, &g, &p)?;
    let x = (p.size.0 - 2).max(1);
    let y = p.size.1;
    let overflow =
        (y - cfg.max_interface.unwrap_or(y)).max(0) + (x - cfg.max_depth.unwrap_or(x)).max(0);
    let area = i64::from(x) * i64::from(y);
    let pitch = (area as f64).sqrt().ceil() as i64;
    let contact = projection.routes.hot.len() as i64;
    let lost = projection.lost.len() as i64;
    let mut transport = json!({});
    crate::report::physical::transport(&p.b, &mut transport);
    let length = projection
        .routes
        .belts
        .iter()
        .map(|run| run[0])
        .sum::<usize>() as i64
        + projection.routes.pipe_tiles as i64
        + transport["routing_tiles"].as_i64().unwrap_or_default();
    let risk = pitch * (contact + 2 * lost) + 9 * lost * lost;
    let risk = risk + (area as f64 * (1. - projection.cover.minimum).clamp(0., 0.25)) as i64;
    let excess = i64::from(overflow);
    let cost = area + length + risk + pitch * excess * 3;
    Ok((
        (projection.initial + plan::EPS < 1., cost, length, overflow),
        [x, y],
    ))
}

pub(super) fn offers(
    job: &Job,
    plan: &Plan,
    item: &str,
    product: usize,
    trial: usize,
    steps: usize,
) -> Vec<Job> {
    let node = &plan.nodes[0];
    if steps == 0
        || !job.beacons
        || !job.design.is_empty()
        || !job.sinks[0].cargo_per_min.contains_key(item)
        || node.details.get("cargo").is_none()
        || plan.processes[product].outputs.len() != 1
    {
        return vec![];
    }
    // A band has two faces, three clearance choices and a repeating
    // orientation cycle. Explore their product for bounded layouts.
    let phases = steps.min(4) * if job.max_interface.is_some() { 36 } else { 12 };
    let populations = populations(job, plan, product);
    if populations.is_empty() {
        return vec![];
    }
    let boost = node.details["planned_beacons"].as_u64().unwrap_or(0);
    let margin = (job.utilization.recip() - 1.).clamp(0., 0.5);
    let mut sizes = plan
        .processes
        .iter()
        .filter_map(|p| data().machines.get(&p.machine).map(|m| m.size))
        .collect::<Vec<_>>();
    sizes.sort_unstable();
    let machine = sizes.get(sizes.len() / 2).copied().unwrap_or(3);
    let mut plans = BTreeMap::new();
    let mut ranked = Vec::new();
    let mut seen = BTreeSet::new();
    // With a buried feeder the two opposing faces can share the same
    // boundary. Sample one such pose per orientation before a full sweep.
    let samples = (0..phases)
        .filter(|phase| job.first_route.is_none() || phase % 6 == 3)
        .collect::<Vec<_>>();
    for (index, &phase) in samples.iter().enumerate() {
        crate::progress::batch("比较装货面与供料排", index + 1, samples.len());
        let i = trial.wrapping_mul(phases).wrapping_add(phase);
        let variant = (3 * (i % 8) + i / 8) % 24;
        let paired = (i / 3) % 2 == 1;
        let block = i / 6;
        let count = if block % 3 == 2 && i % 3 != 0 {
            populations[(block / 3 + 1) % populations.len()]
        } else {
            populations[0]
        };
        if paired && !count.is_multiple_of(2) {
            continue;
        }
        let mut cfg = job.clone();
        cfg.allocation
            .entry("arrival_limit".into())
            .or_insert(json!(0));
        for (k, flag) in [("source_turns", i % 2 == 0), ("movable_inputs", i % 4 != 3)] {
            cfg.allocation.entry(k.into()).or_insert(json!(flag));
        }
        let design = &mut cfg.design;
        let lower = if i % 3 == 2 {
            [0, 2, 1, 0][block % 4]
        } else {
            0
        };
        design.insert(
            "towers".into(),
            json!(job.towers.saturating_sub(lower).max(1)),
        );
        design.insert("device_towers".into(), json!(boost));
        design.insert("sink_population".into(), json!(count));
        design.insert(
            "lane".into(),
            json!(plan.belts.input.rate(data(), item) / 2.),
        );
        design.insert(
            "reserve".into(),
            json!(if i % 5 < 3 { margin } else { 0.06 }),
        );
        for (key, value) in [
            ("shared", true),
            ("sink_contacts", true),
            ("align_receivers", true),
            ("individual", false),
            ("share_suppliers", true),
            ("mixed_inlets", false),
            ("buffers", node.loading_fraction(item) < 1.),
            ("dense", i % 3 != 1 || block % 2 == 0),
            ("buried_feeds", i % 3 == 0),
        ] {
            design.insert(key.to_owned(), json!(value));
        }
        let Some(actual) = plans
            .entry(count)
            .or_insert_with(|| plan::for_layout(&cfg).ok())
            .as_ref()
        else {
            continue;
        };
        super::chains::inlets(&mut cfg, actual, 1, 0.);
        {
            let mut shape = cfg;
            shape.design.insert("shared_bank".into(), json!(paired));
            let f = &mut shape.floor;
            let mut seed = job
                .seed
                .wrapping_add(i as u32)
                .wrapping_add(1)
                .wrapping_mul(0x9e3779b9);
            seed ^= seed >> 16;
            f.insert("seed".into(), json!(seed & 0x7fffffff));
            let aisle = 3 + (i + i / 3) % 3;
            let gap = 2 + usize::from((i / 2) % 3 != 1);
            let border = if paired {
                1 + (i + block) % 3
            } else {
                1 + usize::from(i % 4 == 2)
            };
            for (key, value) in [
                ("variant", variant),
                ("gap", gap),
                ("aisle", aisle),
                ("border", border),
            ] {
                f.insert(key.into(), json!(value));
            }
            for key in ["flow_rows", "align_rows", "align", "squeeze", "stitch"] {
                f.insert(key.into(), json!(true));
            }
            if let Some(limit) = job.max_interface.filter(|_| !paired) {
                let pitch = machine + 4 + 3;
                let rows = limit.saturating_sub(2 * border as i32).max(1);
                let n = rows.saturating_add(if i % 3 == 1 { pitch / 2 } else { 2 }) / pitch;
                f.insert(
                    "rows".into(),
                    json!(n.clamp(1, actual.processes.len() as i32)),
                );
            }
            let Ok((rank, size)) =
                crate::inserters::dispatch(&shape, actual, || quote(&shape, actual, variant))
            else {
                continue;
            };
            if seen.insert((size, rank, paired, count)) {
                ranked.push((rank, size, paired, shape));
            }
        }
    }
    ranked.sort_by_key(|r| {
        let (short, cost, length, overflow) = r.0;
        (short, overflow > 2, cost, length)
    });
    let keep = steps.min(4) * 3;
    let mut spans = BTreeSet::new();
    let mut shortlist = vec![];
    let mut repeat = vec![];
    for (_, size, paired, cfg) in ranked {
        if spans.insert((size[1], paired)) {
            shortlist.push(cfg);
        } else {
            repeat.push(cfg);
        }
    }
    shortlist.into_iter().chain(repeat).take(keep).collect()
}
