//! Each measured example is independent. The gallery order is the input
//! order, including when an expensive example finishes last.
use super::{parse_config, Example};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

pub(super) struct Cache {
    directory: PathBuf,
    engine: Sha256,
}

impl Cache {
    /// Native-only changes can affect a replay even with identical Wasm.
    /// The two binaries and the individual job identify a reusable result.
    pub(super) fn new(dir: &Path, wasm: &[u8]) -> std::io::Result<Self> {
        let binary = fs::read(std::env::current_exe()?)?;
        let engine = Sha256::new()
            .chain_update(Sha256::digest(&binary))
            .chain_update(Sha256::digest(wasm));
        fs::create_dir_all(dir)?;
        Ok(Self {
            directory: dir.to_owned(),
            engine,
        })
    }

    fn path(&self, digest: &str, run: &Value) -> PathBuf {
        let key = self
            .engine
            .clone()
            .chain_update(digest)
            .chain_update(run.to_string())
            .finalize();
        self.directory.join(format!("{key:x}.json"))
    }
}

// The checksum detects interrupted writes. Regeneration and game evidence
// checks remain independent of whether the local cache is readable.
fn decode(bytes: &[u8]) -> Option<Value> {
    let (hash, payload) = bytes.split_at_checked(65)?;
    if hash != format!("{:x}\n", Sha256::digest(payload)).as_bytes() {
        return None;
    }
    serde_json::from_slice(payload).ok()
}

fn encode(value: &Value) -> Result<Vec<u8>, serde_json::Error> {
    let payload = serde_json::to_vec(value)?;
    let mut bytes = format!("{:x}\n", Sha256::digest(&payload)).into_bytes();
    bytes.extend(payload);
    Ok(bytes)
}

fn matches(result: &Value, record: &Value) -> bool {
    let hash = |k: &str| {
        result[k]
            .as_str()
            .map(|s| format!("{:x}", Sha256::digest(s)))
    };
    result["generator_version"] == fbg_core::GENERATOR_VERSION
        && record.is_object()
        && record["levels"] == result["levels"]
        && result.get("inserter_capacity_level").is_none_or(|level| {
            record["hand_limits"]["level"] == *level
                && record["hand_limits"]["layers"]
                    == result["belt_stack_size"].as_u64().unwrap_or(1)
        })
        && hash("blueprint").is_some_and(|s| record["blueprint_sha256"] == s)
        && record["construction_sha256"] == json!(hash("construction_blueprint"))
}

fn one(
    item: &Example,
    run: &Value,
    record: &Value,
    cache: Option<&Cache>,
) -> Result<Value, Box<dyn Error>> {
    let start = Instant::now();
    let id = &item.id;
    let source = fs::read_to_string(format!("examples/{id}.json"))?.replace("\r\n", "\n");
    let config = parse_config(&source)?;
    let digest = format!("{:x}", Sha256::digest(&source));
    let replay = run["config_sha256"] == digest
        && run["blueprint_sha256"] == record["blueprint_sha256"]
        && run["construction_sha256"] == record["construction_sha256"];
    let file = cache.filter(|_| replay).map(|c| c.path(&digest, run));
    let hit = file
        .as_ref()
        .and_then(|p| decode(&fs::read(p).ok()?))
        .filter(|r| matches(r, record));
    let (mut result, mode) = if let Some(stored) = hit {
        (stored, "cached")
    } else {
        let raw = if replay {
            fbg_core::replay_search(&config.to_string(), &run["search"])?
        } else {
            serde_json::from_str(&fbg_core::generate_parallel(&config.to_string(), 1)?)?
        };
        if !matches(&raw, record) {
            return Err("no matching game measurement for this search result".into());
        }
        if let Some(p) = &file {
            if let Err(e) = fs::write(p, encode(&raw)?) {
                eprintln!("{id} · cache write failed · {e}");
            }
        }
        (raw, if replay { "replayed" } else { "generated" })
    };
    result["measurement"] = record.clone();
    result["verified"] = json!(true);
    eprintln!("{id} · {mode} · {:.2} s", start.elapsed().as_secs_f64());
    Ok(json!({
        "id":id, "title":item.title, "focus":item.focus, "hidden":item.stage.is_none(),
        "stage":item.stage, "comparison":item.comparison, "comparison_axis":item.comparison_axis, "config":config, "result":result
    }))
}

fn ordered<T: Send>(
    weights: &[usize],
    threads: usize,
    build: impl Fn(usize) -> Result<T, String> + Sync,
) -> Result<Vec<T>, String> {
    let mut order = (0..weights.len()).collect::<Vec<_>>();
    order.sort_by_key(|&i| std::cmp::Reverse(weights[i]));
    let cursor = AtomicUsize::new(0);
    let mut output = std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for _ in 0..threads.max(1).min(order.len()) {
            let (order, cursor, build) = (&order, &cursor, &build);
            let worker = std::thread::Builder::new()
                .stack_size(8 << 20)
                .spawn_scoped(scope, move || {
                    let mut rows = Vec::new();
                    while let Some(&id) = order.get(cursor.fetch_add(1, Ordering::Relaxed)) {
                        let row = build(id);
                        if row.is_err() {
                            cursor.store(order.len(), Ordering::Relaxed);
                        }
                        rows.push((id, row));
                    }
                    rows
                })
                .map_err(|e| e.to_string())?;
            workers.push(worker);
        }
        let mut output = Vec::new();
        for handle in workers {
            output.extend(
                handle
                    .join()
                    .map_err(|_| "example worker failed".to_string())?,
            );
        }
        Ok::<_, String>(output)
    })?;
    output.sort_by_key(|r| r.0);
    output.into_iter().map(|(_, r)| r).collect()
}

pub(super) fn build(
    gallery: &[Example],
    threads: usize,
    cache: Option<&Cache>,
) -> Result<Vec<Value>, Box<dyn Error>> {
    let records: Value = serde_json::from_slice(&fs::read("web/measurements.json")?)?;
    let runs: Value = serde_json::from_slice(&fs::read("web/sample-runs.json")?)?;
    // Larger replay plans tend to contain more production cells. This
    // affects scheduling only, never the search budget or output order.
    let weights = gallery
        .iter()
        .map(|item| runs[&item.id].to_string().len())
        .collect::<Vec<_>>();
    Ok(ordered(&weights, threads, |i| {
        let item = &gallery[i];
        one(item, &runs[&item.id], &records[&item.id], cache)
            .map_err(|e| format!("{} · {e}", item.id))
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completion_order_does_not_change_the_gallery() {
        for n in [1, 2, 8] {
            assert_eq!(ordered(&[2, 7, 1, 10], n, |i| Ok(i)).unwrap(), [0, 1, 2, 3]);
            assert_eq!(
                ordered(&[1, 3, 5], n, |i| if i == 1 {
                    Err("invalid".into())
                } else {
                    Ok(i)
                })
                .unwrap_err(),
                "invalid"
            );
            assert!(ordered(&[], n, |i| Ok(i)).unwrap().is_empty());
        }
    }
    #[test]
    fn integrity_and_current_measurements_are_both_required() {
        let value = json!({"generator_version":fbg_core::GENERATOR_VERSION,"blueprint":"fixture","construction_blueprint":"plain","levels":{},"inserter_capacity_level":5,"belt_stack_size":1});
        let sum = |s: &str| format!("{:x}", Sha256::digest(s));
        let proof = json!({"levels":{},"blueprint_sha256":sum("fixture"),"construction_sha256":sum("plain"),"hand_limits":{"level":5,"layers":1}});
        let mut bytes = encode(&value).unwrap();
        let raw = decode(&bytes).unwrap();
        assert_eq!(value.to_string(), raw.to_string());
        assert!(matches(&raw, &proof));
        for field in [
            "levels",
            "blueprint_sha256",
            "construction_sha256",
            "hand_limits",
        ] {
            let mut wrong = proof.clone();
            wrong[field] = Value::Null;
            assert!(!matches(&raw, &wrong))
        }
        bytes.pop();
        assert!(decode(&bytes).is_none() && decode(&[]).is_none());
    }
}
