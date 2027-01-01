//! Rebuild a routed floor with tighter spacing. Each spacing reopens
//! the choice between a surface trunk and underground spans between taps.
use super::*;

pub(in crate::search) fn aisles(base: &Job, replay: &Value, steps: usize) -> Vec<Job> {
    if steps == 0
        || !base.floor.is_empty()
        || base.joint_compaction == Some(false)
        || replay["floor"]["regions"].is_object()
        || replay["floor"]["assignment"].is_object()
    {
        return vec![];
    }
    let Some(gap) = replay["floor"]["aisle"].as_u64() else {
        return vec![];
    };
    let Ok(parent) = super::super::resolve(base, replay) else {
        return vec![];
    };
    let mut variants = Vec::new();
    let switch = parent.design.get("sink_contacts") == Some(&json!(true))
        && !base.design.contains_key("buried_feeds");
    // Routing feasibility need not be monotone in strip spacing. Include
    // the zero-clearance endpoint even if a larger spacing cannot route.
    let mut changes = (1..=gap.min(steps as u64)).collect::<Vec<_>>();
    if steps > 1 && gap > steps as u64 {
        changes.push(gap);
    }
    for delta in changes {
        let mut next = parent.clone();
        next.floor.insert("aisle".into(), json!(gap - delta));
        if switch {
            let mut alternate = next.clone();
            let buried = parent
                .design
                .get("buried_feeds")
                .or_else(|| parent.design.get("infill"))
                .is_some_and(|v| v == true);
            alternate
                .design
                .insert("buried_feeds".into(), json!(!buried));
            if delta == gap && delta >= 2 {
                // One tile on both outer edges can reconnect a trunk
                // while keeping the inner rows in contact.
                let mut edge = alternate.clone();
                let margin = parent
                    .floor
                    .get("border")
                    .and_then(Value::as_u64)
                    .unwrap_or(3);
                edge.floor.insert("border".into(), json!(margin + 1));
                variants.push(edge);
            }
            variants.push(alternate);
        }
        variants.push(next);
    }
    variants
}

/// A routed floor can have different amounts of slack along each row.
/// Rank the alternative margins at each cut before paying for a full route.
pub(in crate::search) fn refine(
    base: &Job,
    demand: &Plan,
    replay: &Value,
    round: usize,
    steps: usize,
    retry: Option<usize>,
) -> Vec<Job> {
    if steps == 0
        || !base.floor.is_empty()
        || base.joint_compaction == Some(false)
        || base.recycle_overflow
        || !replay["floor"].is_object()
        || ["assignment", "refit", "regions", "sequence"]
            .iter()
            .any(|k| !replay["floor"][k].is_null())
    {
        return vec![];
    }
    if let Some(next) = retry.filter(|_| replay["floor"]["flow_rows"] != true) {
        return super::rematch(base, demand, next, steps);
    }
    let Ok(cfg) = super::super::resolve(base, replay) else {
        return vec![];
    };
    let Ok(plan) = plan::for_layout(&cfg) else {
        return vec![];
    };
    let Ok(trial) = super::super::variant(&cfg, 0) else {
        return vec![];
    };
    cfg.inserters
        .scope(|| {
            cfg.quality.build(cfg.modules, || {
                crate::inserters::dispatch(&cfg, &plan, || {
                    let groups =
                        crate::placement::density::seams(&cfg, &plan, trial, round, steps)?;
                    let count = groups.len();
                    let mut choices = Vec::new();
                    for (i, group) in groups.into_iter().enumerate() {
                        crate::progress::batch("比较生产排边界", i + 1, count);
                        let best = group
                            .into_iter()
                            .filter_map(|job| {
                                let (rank, _) = super::payload::quote(&job, &plan, trial).ok()?;
                                Some((rank, job))
                            })
                            .min_by_key(|(rank, _)| *rank);
                        if let Some((_, job)) = best {
                            choices.push(job);
                        }
                    }
                    Ok(choices)
                })
            })
        })
        .unwrap_or_default()
}

/// Move one aisle of routing space to the ends of a bank. Closing both
/// gaps is a separate proposal: perpendicular pipes can still pass under
/// a receiver when the adjacent feed uses buried spans.
pub(super) fn adjoining(base: &Job, row: &Job) -> Vec<Job> {
    if !base.floor.is_empty()
        || base.joint_compaction == Some(false)
        || row.floor.contains_key("assignment")
        || row.floor.contains_key("regions")
        || row.floor.contains_key("sequence")
    {
        return Vec::new();
    }
    let Some(aisle) = row.floor.get("aisle").and_then(Value::as_u64) else {
        return Vec::new();
    };
    let Some(gap) = row.floor.get("gap").and_then(Value::as_u64) else {
        return Vec::new();
    };
    let mut variants = Vec::new();
    for width in [gap + aisle, 0] {
        let mut cfg = row.clone();
        cfg.floor.remove("border");
        cfg.floor.insert("aisle".into(), json!(0));
        cfg.floor.insert("gap".into(), json!(width));
        cfg.design
            .entry("buried_feeds".into())
            .or_insert(json!(true));
        let lateral = cfg.design.get("dense").is_some_and(|v| v == true);
        if base.beacons && !base.allocation.contains_key("regular") && (width > 0 || lateral) {
            let mut straight = cfg.clone();
            straight.allocation.insert("regular".into(), json!(true));
            variants.push(straight);
        }
        if width > 0 && base.beacons {
            // A beacon-width margin and a margin one tile narrower
            // compete with the same interior pitch.
            let mut narrow = cfg.clone();
            narrow.floor.insert("border".into(), json!(2));
            if !lateral {
                narrow
                    .allocation
                    .entry("regular".into())
                    .or_insert(json!(true));
            }
            variants.push(narrow);
        }
        variants.push(cfg);
    }
    variants
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_an_aisle_preserves_the_chosen_feed_and_respects_pinned_floors() {
        let mut job = Job::parse(r#"{"per_min":{"iron-plate":60}}"#).unwrap();
        let mut row = job.clone();
        row.floor.insert("aisle".into(), json!(2));
        row.floor.insert("gap".into(), json!(1));
        let cases = adjoining(&job, &row);
        assert!(cases.iter().any(|v| v.floor["gap"] == 3));
        assert!(cases.iter().any(|v| v.floor["gap"] == 0));
        assert!(cases
            .iter()
            .all(|v| v.floor["aisle"] == 0 && v.design["buried_feeds"] == true));
        row.design.insert("buried_feeds".into(), json!(false));
        assert!(adjoining(&job, &row)
            .iter()
            .all(|v| v.design["buried_feeds"] == false));
        job.floor.insert("aisle".into(), json!(2));
        assert!(adjoining(&job, &row).is_empty());
    }

    #[test]
    fn a_selected_sequence_keeps_its_order_when_reopening_supplier_contacts() {
        let job = Job::parse(include_str!(
            "../../../examples/facilities/orbital-metallurgy.json"
        ))
        .unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let replay = json!({"floor":{"sequence":[[0],[1]]},"design":{},"allocation":{}});
        assert!(refine(&job, &plan, &replay, 0, 2, Some(1)).is_empty());
    }

    #[test]
    fn narrower_aisles_reopen_routing_and_keep_explicit_choices() {
        let mut job = Job::parse(r#"{"per_min":{"iron-plate":60}}"#).unwrap();
        let mut replay =
            json!({"floor":{"aisle":3},"design":{"sink_contacts":true},"allocation":{}});
        let variants = aisles(&job, &replay, 2);
        assert_eq!(variants.len(), 7);
        assert_eq!(variants[4].floor["aisle"], 0);
        assert_eq!(variants[4].floor["border"], 4);
        assert_eq!(variants[0].floor["aisle"], 2);
        assert_eq!(variants[3].floor["aisle"], 1);
        assert_eq!(variants[0].design["buried_feeds"], true);
        assert!(!variants[1].design.contains_key("buried_feeds"));
        job.design.insert("buried_feeds".into(), json!(false));
        replay["design"]["buried_feeds"] = json!(false);
        let pinned = aisles(&job, &replay, 8);
        assert_eq!(pinned.len(), 3);
        assert!(pinned.iter().all(|v| v.design["buried_feeds"] == false));
        assert_eq!(pinned[2].floor["aisle"], 0);
        job.floor.insert("aisle".into(), json!(3));
        assert!(aisles(&job, &replay, 4).is_empty());
    }
}
