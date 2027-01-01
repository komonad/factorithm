//! Integer populations for opposing chains. Enumerate both a dedicated
//! producer and one whose output can reach two neighbouring receivers.
use super::*;

fn provider(plan: &Plan, item: &str) -> Option<usize> {
    if data().is_fluid(item) || plan.inputs_s.contains_key(item) {
        return None;
    }
    let mut it = plan
        .processes
        .iter()
        .enumerate()
        .filter(|(_, p)| p.outputs.contains_key(item));
    let (i, p) = it.next()?;
    (it.next().is_none() && p.outputs.len() == 1).then_some(i)
}

pub(super) fn inlets(cfg: &mut Job, plan: &Plan, panels: u32, reserve: f64) {
    let mut ports = BTreeMap::new();
    for (k, &q) in &plan.inputs_s {
        if data().is_fluid(k) {
            continue;
        }
        let cap = plan.belts.input.rate(data(), k) * f64::from(panels);
        if cap <= 0. {
            continue;
        }
        let n = (q * (1. + reserve) / cap - plan::EPS).ceil().max(1.) as u32;
        ports.insert(k, n);
    }
    if !ports.is_empty() {
        cfg.floor.insert("inlets".into(), json!(ports));
    }
}

/// A separate by-product line can use the same short feed and pipe
/// arrangements as one embedded between receivers. Recompute the outer
/// spacing for the chosen placement, keeping explicit floor constraints.
fn supply_variants(base: &Job, candidate: &Job, has_fluid: bool) -> Vec<Job> {
    if candidate.design.get("infill") == Some(&json!(true))
        || base.allocation.get("movable_inputs") == Some(&json!(false))
    {
        return vec![];
    }
    let mut compact = candidate.clone();
    for key in ["border", "gap", "aisle"] {
        if !base.floor.contains_key(key) {
            compact.floor.remove(key);
        }
    }
    compact
        .allocation
        .insert("movable_inputs".into(), json!(true));
    let mut variants = Vec::new();
    if has_fluid && !base.design.contains_key("opposed_pipes") {
        let mut other = compact.clone();
        let opposed = other.design.get("opposed_pipes") == Some(&json!(true));
        other.design.insert("opposed_pipes".into(), json!(!opposed));
        variants.push(other);
    }
    if compact.floor != candidate.floor || compact.allocation != candidate.allocation {
        variants.push(compact);
    }
    variants
}

fn side_rows(
    out: &mut Vec<Job>,
    job: &Job,
    candidate: &Job,
    plan: &Plan,
    resize: bool,
    phase: usize,
    channel: bool,
) {
    let revised;
    let actual = if resize {
        let Ok(p) = crate::plan::for_layout(candidate) else {
            return;
        };
        revised = p;
        &revised
    } else {
        plan
    };
    let mut side = candidate.clone();
    side.design
        .entry("buried_feeds".into())
        .or_insert(json!(true));
    let pad = crate::board::dimensions(crate::board::BEACON, 0).0;
    let gap = if channel && job.beacons { pad } else { 1 };
    let border = if channel { gap } else { pad - 1 };
    side.floor.insert("aisle".into(), json!(0));
    side.floor.insert("gap".into(), json!(gap));
    side.floor.insert("border".into(), json!(border));
    for option in adaptive::support_turns(&side, actual, phase) {
        let seq = &option.floor["sequence"];
        if channel
            && gap > 1
            && seq["forward"] != seq["reverse"]
            && job.joint_compaction != Some(false)
        {
            // A sink under a short strip can leave enough depth for
            // beacon pads at the ends, even with a narrower aisle.
            let mut narrow = option.clone();
            narrow.floor.insert("gap".into(), json!(gap - 1));
            if !job.allocation.contains_key("regular") {
                let mut ordered = narrow.clone();
                ordered.allocation.insert("regular".into(), json!(true));
                out.push(ordered);
            }
            out.push(narrow);
        }
        if !job.allocation.contains_key("regular") {
            let mut ordered = option.clone();
            ordered.allocation.insert("regular".into(), json!(true));
            if !channel {
                ordered.floor.insert("border".into(), json!(1));
            }
            out.push(ordered);
        }
        out.push(option);
    }
}

pub(super) fn offers(
    job: &Job,
    plan: &Plan,
    item: &str,
    step: usize,
    trial: usize,
    steps: usize,
) -> Vec<Job> {
    let sink = &job.sinks[0];
    let n = &plan.nodes[0];
    let op = &plan.processes[step];
    if job.design.contains_key("choices")
        || ["direct", "sink_contacts", "shared"]
            .iter()
            .any(|&k| job.design.get(k) == Some(&Value::Bool(false)))
        || provider(plan, item) != Some(step)
        || n.count < 2
    {
        return vec![];
    }
    let feet = op
        .inputs
        .keys()
        .filter(|k| !data().is_fluid(k))
        .map(|k| provider(plan, k))
        .collect::<Option<Vec<_>>>();
    let Some(feet) = feet.filter(|v| v.len() == 2) else {
        return vec![];
    };
    let shared = feet.iter().any(|&i| {
        plan.processes[i]
            .inputs
            .keys()
            .any(|k| provider(plan, k).is_some())
    });
    let bank_width = crate::board::dimensions(&n.entity, 0).0;
    let radius = data().machines[&op.machine].size;
    let feeders = feet
        .iter()
        .map(|&i| data().machines[&plan.processes[i].machine].size)
        .max()
        .unwrap();
    let height = 2 * (bank_width + radius + feeders + 3);
    let fixed = sink.count.is_some()
        || job.design.contains_key("sink_population")
        || sink.per_min.is_none() && sink.cargo_per_min.is_empty();
    let margin = job
        .design
        .get("reserve")
        .and_then(Value::as_f64)
        .unwrap_or(0.06);
    let minimum = n.count;
    let work = op.runs_s / op.capacity(job.towers);
    if !work.is_finite() || work > 256. {
        return vec![];
    }
    let mut populations = Vec::new();
    for fan in [1u32, 2] {
        let pitch = (radius + feeders + 2).max(bank_width * fan as i32);
        let groups = work.max(f64::from(minimum) / f64::from(fan)) / 2.;
        let span = groups * f64::from(pitch);
        let estimated = (span / f64::from(height)).sqrt().round().max(1.) as u32;
        let least = (span / f64::from(crate::pipeline::LIMIT)).ceil() as u32;
        let required = work * f64::from(fan);
        for spare in [margin, 0.] {
            let needed = ((required * (1. + spare) - plan::EPS).ceil() as u32).max(minimum);
            // A different divisor can open a new row topology even when
            // the external flow and the number of receivers stay fixed.
            let ideal = estimated.max(least);
            let modules = needed.div_ceil(2 * fan);
            let max_panels = modules.min(256);
            let mut partitions = (least.max(1)..=max_panels)
                .filter(|&p| p == ideal || modules.is_multiple_of(p))
                .collect::<Vec<_>>();
            partitions.sort_by_key(|&p| p.abs_diff(ideal));
            for panels in partitions.into_iter().take(steps.saturating_add(1)) {
                let multiple = 2 * fan * panels;
                let total = needed.div_ceil(multiple) * multiple;
                if total > 256
                    || fixed && total != minimum
                    || total > minimum.saturating_mul(2).max(4)
                {
                    continue;
                }
                let length = f64::from(total) * f64::from(pitch) / f64::from(2 * fan);
                let breadth = f64::from(height) * f64::from(panels);
                let overflow = job
                    .max_interface
                    .map_or(0., |limit| (breadth - f64::from(limit)).max(0.));
                let effort = (length / f64::from(panels) + breadth + 4. * overflow).powi(2);
                populations.push((total, panels, spare, effort));
            }
        }
    }
    populations.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.3.total_cmp(&b.3)));
    // Different fan-outs can require the same population but have very
    // different lengths. Keep the best attainable geometry for each.
    let mut seen = BTreeSet::new();
    populations.retain(|&(count, panels, _, _)| seen.insert((count, panels)));
    if populations.is_empty() {
        return vec![];
    }
    let mut out = Vec::new();
    let casting = crate::synthesis::stone_loop(plan);
    let strict =
        job.constraints.get("minimum_input_belts") == Some(&json!(true)) && !job.best_effort;
    let mut shapes = vec![(false, false)];
    if casting {
        shapes.push((true, false));
    }
    if shared {
        shapes.push((false, true));
        if casting {
            shapes.push((true, true));
        }
    }
    let spread = plan
        .inputs_s
        .iter()
        .any(|(k, q)| !data().is_fluid(k) && *q > plan.belts.input.rate(data(), k) + plan::EPS);
    let has_fluid = feet
        .iter()
        .any(|&i| plan.processes[i].inputs.keys().any(|k| data().is_fluid(k)));
    // Cycle through independent topological decisions before varying the
    // orientation. Each family gets the same geometry sequence.
    let count_per_trial = steps.max(1).saturating_mul(2).min(shapes.len() + 1);
    // Interleave topology and population. An exploratory proposal holds
    // the orientation fixed while testing a different partition.
    let extra = steps
        .saturating_sub(1)
        .min(populations.len().saturating_sub(1));
    let bounded = job.max_interface.is_some() || job.objective == "cohesion_cost";
    // A different receiver count can make opposing chains feasible. Give
    // the first such population both embedded and detached suppliers.
    let paired = populations
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, (n, panels, _, _))| *panels == 1 && n.is_multiple_of(4))
        .map(|(i, _)| i)
        .filter(|_| {
            bounded
                && casting
                && steps > 1
                && (populations[0].1 != 1 || !populations[0].0.is_multiple_of(4))
        });
    let budget = count_per_trial + extra;
    for i in 0..budget + usize::from(paired.is_some()) {
        let exploratory = i >= count_per_trial;
        let alt = i.saturating_sub(count_per_trial);
        let family = if i == budget {
            0
        } else if exploratory {
            let branch = (trial / 2 + alt) % shapes.len();
            if casting {
                (2 * branch + 1) % shapes.len()
            } else {
                branch
            }
        } else {
            (i + trial / shapes.len()) % shapes.len()
        };
        let (interior, cross) = shapes[family];
        let pick = if i == budget {
            paired.unwrap()
        } else if exploratory {
            1 + (trial / shapes.len().min(2) + alt) % (populations.len() - 1)
        } else if i < shapes.len() && trial < shapes.len() * 2 {
            0
        } else {
            (trial + i) % populations.len()
        };
        let (count, panels, spare, _) = populations[pick];
        let phase = trial;
        let mut cfg = job.clone();
        if count != minimum {
            cfg.design.insert("sink_population".into(), json!(count));
        }
        let share = shared && (exploratory || i < shapes.len() || !trial.is_multiple_of(2));
        let combinations = (trial / shapes.len()) ^ (trial / shapes.len() >> 1);
        let flags = [
            ("sink_contacts", true),
            ("individual", false),
            ("shared_bank", true),
            ("share_suppliers", share),
            ("infill", interior),
            ("shared_casting", casting),
            ("dense", cross),
            ("reverse_chain", combinations & 4 != 0),
            ("parallel_feeds", spread && combinations & 2 != 0),
            (
                "opposed_pipes",
                has_fluid && (interior ^ (combinations & 1 != 0)),
            ),
        ];
        for (k, v) in flags {
            cfg.design.entry(k.into()).or_insert(json!(v));
        }
        if n.loading_fraction(item) < 1. {
            let groups = work.ceil().max(1.);
            let can_share = f64::from(count) >= groups * 2. && n.loading_fraction(item) >= 0.5;
            cfg.design
                .entry("buffers".into())
                .or_insert(json!(!can_share || phase % 3 != 0));
        }
        let lane = plan.belts.input.rate(data(), item) / 2.;
        cfg.design.entry("lane".into()).or_insert(json!(lane));
        cfg.design.entry("reserve".into()).or_insert(json!(spare));
        let depth = if share && cfg.design.get("shared_branches") != Some(&json!(true)) {
            3
        } else {
            2
        };
        cfg.design
            .insert("choices".into(), json!([[item, "island_depth", depth]]));
        cfg.floor.insert("variant".into(), json!(phase));
        let embedded = cfg.design.get("infill") == Some(&json!(true));
        if casting && !embedded {
            cfg.floor.insert("border".into(), json!(feeders.max(3) - 1));
            cfg.floor.insert("aisle".into(), json!(1 + trial % 2));
            cfg.floor.insert("gap".into(), json!(2));
        }
        if spread {
            cfg.floor.insert("residual".into(), json!("optimize_all"));
            cfg.allocation
                .entry("group_inputs".into())
                .or_insert(json!(true));
        }
        let reserve = if strict || !exploratory && i >= shapes.len() && trial % 2 == 0 {
            0.
        } else {
            margin
        };
        inlets(&mut cfg, plan, panels, reserve);
        if panels > 1 {
            cfg.floor.insert("regions".into(),json!({"count":panels,"columns":1,
                "span":crate::pipeline::LIMIT,"aisle":1,"trial":0,"utilization":job.utilization,"transverse":false}));
        }
        let opposing = panels == 1
            && count.is_multiple_of(4)
            && (!exploratory || bounded)
            && !job.design.contains_key("opposed_banks")
            && !job.design.get("repeat_bays").is_some_and(|v| v == true);
        if steps > 1
            && i == 0
            && !job.design.contains_key("shared_branches")
            && panels == 1
            && feet.iter().any(|&id| {
                let source = &plan.processes[id];
                source.runs_s * 2. * (1. + spare)
                    <= source.capacity(job.towers) * f64::from(count) + plan::EPS
            })
        {
            let mut common = cfg.clone();
            common.design.insert("shared_branches".into(), json!(true));
            common
                .design
                .insert("choices".into(), json!([[item, "island_depth", 2]]));
            if !embedded && !job.floor.contains_key("gap") {
                common.floor.insert("gap".into(), json!(0));
            }
            out.push(common);
        }
        if casting && !embedded && !exploratory && i < shapes.len() && steps > 1 {
            out.extend(supply_variants(job, &cfg, has_fluid));
        }
        if !embedded
            && !exploratory
            && panels == 1
            && !cross
            && share
            && steps > 1
            && (job.max_interface.is_some() || job.design.get("single_bank") == Some(&json!(true)))
            && job.design.get("single_bank") != Some(&json!(false))
            && ["opposed_banks", "opposed_pipes"]
                .iter()
                .all(|&k| job.design.get(k) != Some(&json!(true)))
        {
            let mut line = cfg.clone();
            line.design.insert("single_bank".into(), json!(true));
            line.design.insert("opposed_banks".into(), json!(false));
            line.design.insert("opposed_pipes".into(), json!(false));
            line.design
                .entry("align_receivers".into())
                .or_insert(json!(true));
            line.design
                .entry("buried_feeds".into())
                .or_insert(json!(true));
            if !job.design.contains_key("buffers") && n.loading_fraction(item) < 1. {
                line.design.insert("buffers".into(), json!(true));
            }
            line.floor.insert("border".into(), json!(3));
            line.floor.insert("gap".into(), json!(trial / 3 % 2 * 2));
            out.push(line.clone());
            if job.max_interface.is_some()
                && !job.design.contains_key("choices")
                && !job.design.contains_key("share_suppliers")
            {
                // Moving the common supplier off the bank lets its inputs
                // and the casting support occupy independent rows.
                let mut detached = line.clone();
                detached
                    .design
                    .insert("choices".into(), json!([[item, "island_depth", 2]]));
                detached
                    .design
                    .insert("share_suppliers".into(), json!(false));
                detached.floor.insert("border".into(), json!(1));
                detached.floor.insert("gap".into(), json!(2));
                detached.floor.insert("aisle".into(), json!(0));
                if !job.allocation.contains_key("regular") {
                    detached.allocation.insert("regular".into(), json!(true));
                }
                out.push(detached.clone());
                detached.floor.insert("aisle".into(), json!(1));
                if let Some(end) = adaptive::support_end(&detached, plan, trial) {
                    out.push(end);
                }
            }
            if !job.design.contains_key("dense") {
                line.design.insert("dense".into(), json!(true));
                out.push(line);
            }
        }
        // A lateral supplier can serve a straight row or either half of
        // an inward-facing pair. The second bank has its own feed taps.
        if opposing && !embedded && (!cross || share) {
            let mut pair = cfg.clone();
            pair.design.insert("opposed_banks".into(), json!(true));
            if steps > 1 && job.design.get("align_receivers") != Some(&json!(false)) {
                let mut aligned = pair.clone();
                if f64::from(count) >= 2. * work {
                    aligned.design.insert("align_receivers".into(), json!(true));
                }
                if share && casting && bounded {
                    side_rows(
                        &mut out,
                        job,
                        &aligned,
                        plan,
                        count != minimum,
                        trial,
                        false,
                    );
                }
                if aligned.design.contains_key("align_receivers") || job.max_interface.is_some() {
                    out.extend(super::spacing::adjoining(job, &aligned));
                    out.push(aligned.clone());
                }
                if has_fluid
                    && !job.design.contains_key("opposed_pipes")
                    && (job.max_interface.is_some() || job.objective == "cohesion_cost")
                {
                    // Each pitch phase has several fluid socket orientations.
                    // Vary the orientation independently of receiver alignment.
                    let opposed = aligned.design.get("opposed_pipes") == Some(&json!(true));
                    let mut other = aligned;
                    other.design.insert("opposed_pipes".into(), json!(!opposed));
                    other
                        .design
                        .entry("buried_feeds".into())
                        .or_insert(json!(true));
                    other.floor.insert("variant".into(), json!(phase + 3));
                    other.floor.remove("border");
                    if job.joint_compaction != Some(false) {
                        other.floor.insert("aisle".into(), json!(0));
                    }
                    if casting && share && !cross {
                        side_rows(
                            &mut out,
                            job,
                            &other,
                            plan,
                            count != minimum,
                            phase + 3,
                            true,
                        );
                    }
                    other
                        .allocation
                        .entry("regular".into())
                        .or_insert(json!(true));
                    out.push(other.clone());
                    if !job.allocation.contains_key("regular") {
                        other.allocation.remove("regular");
                        out.push(other);
                    }
                }
            }
            out.push(pair);
        }
        if embedded && !cfg.design.contains_key("shared_inlets") {
            let mut joined = cfg.clone();
            joined.design.insert("shared_inlets".into(), json!(true));
            joined
                .allocation
                .entry("movable_inputs".into())
                .or_insert(json!(true));
            if exploratory {
                if trial % 2 == 0 && !joined.design.contains_key("outer_rails") {
                    joined.design.insert("outer_rails".into(), json!(true));
                }
                out.push(joined);
                continue;
            }
            if opposing {
                let mut pair = joined.clone();
                pair.design.insert("opposed_banks".into(), json!(true));
                if trial % 2 == 0 {
                    pair.design
                        .entry("outer_rails".into())
                        .or_insert(json!(true));
                }
                out.push(pair);
            }
            let periodic = panels == 1
                && !joined.design.contains_key("repeat_bays")
                && crate::synthesis::repeatable_bays(&joined, plan, trial, (count / 2) as usize);
            if steps > 1
                && !cross
                && !joined.design.contains_key("variable_pitch")
                && !joined.design.get("repeat_bays").is_some_and(|v| v == true)
            {
                let mut compact = joined.clone();
                compact.design.insert("variable_pitch".into(), json!(true));
                out.push(compact);
            }
            let mut submit = |c: Job| {
                if periodic {
                    let mut repeated = c.clone();
                    repeated.design.insert("repeat_bays".into(), json!(true));
                    out.push(repeated);
                }
                out.push(c);
            };
            if !joined.design.contains_key("outer_rails") {
                let mut outer = joined.clone();
                outer.design.insert("outer_rails".into(), json!(true));
                submit(outer);
            }
            submit(joined);
        }
        out.push(cfg);
    }
    // Explicit design choices can collapse several shape hypotheses.
    let mut seen = BTreeSet::new();
    out.retain(|j| seen.insert(json!([j.design, j.floor, j.allocation]).to_string()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_lines_are_not_tied_to_one_pipe_face_or_one_border() {
        let job = Job::parse(include_str!(
            "../../../examples/facilities/orbital-metallurgy.json"
        ))
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let step = provider(&plan, "metallurgic-science-pack").unwrap();
        let proposals = offers(&job, &plan, "metallurgic-science-pack", step, 0, 2);
        for side in [false, true] {
            assert!(proposals.iter().any(|p| p.design["infill"] == false
                && p.design["opposed_pipes"] == side
                && !p.floor.contains_key("border")
                && p.allocation.get("movable_inputs") == Some(&json!(true))));
        }
        assert!(proposals
            .iter()
            .any(|p| p.design["infill"] == false && p.floor.contains_key("border")));
        assert!(proposals.iter().any(|p| p.design["infill"] == true));
        let mut pinned = job;
        pinned.design.insert("infill".into(), json!(false));
        pinned.design.insert("opposed_pipes".into(), json!(false));
        let limited = offers(&pinned, &plan, "metallurgic-science-pack", step, 0, 2);
        assert!(!limited.is_empty());
        assert!(limited.iter().all(|p| p.design["opposed_pipes"] == false
            && p.design["infill"] == false
            && !p.design.contains_key("repeat_bays")));
    }

    fn partitions(rate: f64, quality: &str) -> Vec<usize> {
        let mut source: Value = serde_json::from_str(include_str!(
            "../../../examples/facilities/orbital-metallurgy.json"
        ))
        .unwrap();
        let sink = &mut source["sinks"][0];
        sink["count"] = json!(16);
        sink["quality"] = json!(quality);
        sink["cargo_per_min"]["metallurgic-science-pack"] = json!(rate);
        let job = Job::parse(&source.to_string()).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let step = provider(&plan, "metallurgic-science-pack").unwrap();
        offers(&job, &plan, "metallurgic-science-pack", step, 0, 2)
            .iter()
            .map(|cfg| {
                cfg.floor
                    .get("regions")
                    .and_then(|r| r["count"].as_u64())
                    .unwrap_or(1) as usize
            })
            .collect()
    }

    #[test]
    fn balanced_partitions_include_the_closest_alternative_at_a_fixed_count() {
        let small = partitions(22500., "normal");
        let large = partitions(36099., "legendary");
        assert_eq!(small[0], 1);
        assert!(small.contains(&2));
        assert_eq!(large[0], 2);
        assert!(large.contains(&1));
    }
}
