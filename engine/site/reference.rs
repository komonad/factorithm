//! Build a read-only example from the exchange string and its measured runs.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::error::Error;

const LAYOUT: &str = include_str!("../../docs/figures/compact.txt");
const SUMMARY: &str = include_str!("../../docs/figures/paper-six.csv");
const OUTPUT: &str = include_str!("../../docs/figures/paper-output.csv");
const TIMING: &str = include_str!("../../docs/figures/paper-reference-timing.csv");

// These tables use comma-separated scalar columns without quoting.
fn records(table: &str) -> impl Iterator<Item = BTreeMap<&str, &str>> {
    let mut lines = table.lines();
    let keys = lines.next().unwrap_or_default().split(',');
    lines
        .map(move |line| {
            keys.clone()
                .zip(line.split(','))
                .collect::<BTreeMap<_, _>>()
        })
        .filter(|row| row.get("name") == Some(&"compact"))
}

pub(super) fn entry() -> Result<Value, Box<dyn Error>> {
    let blueprint = LAYOUT.trim();
    let digest = format!("{:x}", Sha256::digest(blueprint));
    let summary = records(SUMMARY).next().ok_or("missing compact summary")?;
    if summary["sha256"] != digest {
        return Err("archive blueprint differs from measured layout".into());
    }
    let mut inputs = BTreeMap::new();
    for (key, value) in summary {
        if let Some(name) = key
            .strip_prefix("consumed_")
            .and_then(|k| k.strip_suffix("_s"))
        {
            inputs.insert(name, value.parse::<f64>()?);
        }
    }
    let mut timings = Vec::new();
    for row in records(TIMING) {
        if row["blueprint_sha256"] != digest {
            return Err("archive blueprint differs from timed layout".into());
        }
        timings.push(row["whole_update_us"].parse::<f64>()?);
    }
    if timings.is_empty() {
        return Err("missing archive timing records".into());
    }
    timings.sort_by(f64::total_cmp);
    let n = timings.len();
    let tick_ms = (timings[n / 2] + timings[(n - 1) / 2]) / 2000.0;
    let mut observations = Vec::new();
    let mut outputs = BTreeMap::new();
    let mut settings = None;
    let config: Value = serde_json::from_str(include_str!("../../examples/science.json"))?;
    for row in records(OUTPUT) {
        let copies = row["copies"].parse::<u64>()?;
        let warmup = row["warmup_s"].parse::<u64>()?;
        let window = row["window_s"].parse::<u64>()?;
        let target = row["target"].parse::<u64>()?;
        let minimum = row["minimum"].parse::<u64>()?;
        let samples = row["samples"].parse::<u64>()?;
        let total = row["total"].parse::<u64>()?;
        let product = row["product"];
        let run = (copies, warmup, window);
        if *settings.get_or_insert(run) != run
            || samples != copies * window
            || samples == 0
            || row["failures"] != "0"
            || minimum < target
            || config["spm"] != target * 60
        {
            return Err(format!("archive output does not match target for {product}").into());
        }
        outputs.insert(product, total as f64 / samples as f64);
        observations.push(json!({"product":product, "minimum":minimum, "target":target}));
    }
    let (copies, warmup, window) = settings.ok_or("missing archive delivery records")?;
    if outputs.len() != 6 || observations.len() != outputs.len() {
        return Err("incomplete archive delivery records".into());
    }
    Ok(json!({
        "id":"compact", "hidden":true, "title":"六色科技包", "config":config, "blueprint":blueprint,
        "evidence":{
            "inputs_s":inputs, "outputs_s":outputs, "products":observations,
            "copies":copies, "warmup_s":warmup, "window_s":window,
            "tick_ms":tick_ms, "blocks":n
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_keeps_measurements_separate_from_search_config() {
        let archive = entry().unwrap();
        assert!(archive["config"].get("seed_blueprint").is_none());
        let evidence = &archive["evidence"];
        assert_eq!(evidence["blocks"], 24);
        assert_eq!(evidence["inputs_s"]["coal"], 720.275);
        assert_eq!(evidence["outputs_s"]["automation-science-pack"], 240.0);
        assert_eq!(evidence["window_s"], 785);
    }
}
