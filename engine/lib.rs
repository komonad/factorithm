//! Factorithm. All exported operations take UTF-8 JSON.
mod allocation;
mod belts;
mod board;
mod catalog;
mod catalyst;
mod cell;
mod circulation;
mod contacts;
mod discharge;
pub mod exchange;
mod fabric;
mod floor;
mod flow;
pub mod geometry;
mod heat;
mod import;
mod inserters;
mod linear;
pub mod normalize;
mod pack;
mod pipeline;
mod placement;
mod plan;
mod power;
mod progress;
mod quality;
#[cfg(not(target_arch = "wasm32"))]
pub mod ranking;
mod recovery;
#[cfg(any(test, target_arch = "wasm32"))]
mod redraw;
pub mod regularity;
mod report;
mod router;
mod salvage;
mod search;
mod solver;
mod switching;
mod synthesis;
mod towers;
#[cfg(not(target_arch = "wasm32"))]
pub mod validation;
#[cfg(target_arch = "wasm32")]
mod wasm;
mod weave;

pub use catalog::recipes;
pub use router::fixed::route_belts;
#[cfg(not(target_arch = "wasm32"))]
pub use search::{capacity_bands, portfolio, replay_search, survey, survey_grid, sweep};
#[cfg(not(target_arch = "wasm32"))]
pub use solver::assembly::space;
#[cfg(not(target_arch = "wasm32"))]
pub use solver::backend::ProposalWorker;
pub const GENERATOR_VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(not(target_arch = "wasm32"))]
pub use import::inspect_geometry;
#[cfg(not(target_arch = "wasm32"))]
pub use placement::study::{compose, direct_cells, floor_banks, floor_model, floor_permutations, floor_probe, floor_quote, floor_screen, outlets};
pub use plan::{network, payload};
use plan::{Answer, Job};
#[cfg(not(target_arch = "wasm32"))]
pub use salvage::study::recovery_study;
#[cfg(not(target_arch = "wasm32"))]
pub use salvage::sweep as recovery_sweep;

pub fn catalog() -> String {
    catalog::data().display().to_string()
}

/// Feasible equipment for the active production plan and site.
pub fn equipment(config: &str) -> Answer<String> {
    let job = Job::parse(config)?;
    plan::equipment(&job).map(|settings| settings.to_string())
}

pub fn plan(config: &str) -> Answer<String> {
    let job = Job::parse(config)?;
    let p = plan::solve(&job)?;
    let mut summary = plan::overview(&p);
    if job.recycle_overflow
        && p.processes.iter().any(|op| op.machine == "recycler")
        && p.layout_limitations.is_empty()
    {
        summary["recovery"] = salvage::estimate(&job, &p)
            .unwrap_or_else(|reason| serde_json::json!({"unavailable":reason}));
    }
    Ok(summary.to_string())
}

pub fn inspect(blueprint: &str) -> Answer<String> {
    Ok(import::inspect(blueprint)?.to_string())
}

pub fn generate(config: &str) -> Answer<String> {
    let mut task = search::Search::new(config)?;
    task.run_serial()?;
    task.finish()
}

/// Native search observers run on the coordinator. Setting the stop flag
/// drains all issued trials before ranking the accepted candidates.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub struct SearchControl<'a> {
    pub worker: Option<ProposalWorker>,
    pub progress: Option<&'a mut dyn FnMut(serde_json::Value)>,
    pub stop: Option<&'a std::sync::atomic::AtomicBool>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SearchControl<'_> {
    fn stopped(&self) -> bool {
        self.stop
            .is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed))
    }
}

/// Run at most `threads` native workers. A fixed-length search ranks the
/// same trials regardless of worker completion order.
#[cfg(not(target_arch = "wasm32"))]
pub fn generate_parallel(config: &str, threads: usize) -> Answer<String> {
    generate_with_progress(config, threads, None)
}

/// Invoke the observer on the coordinator after each trial, including failures.
/// The step counts completed trials. Parallel workers may finish out of order.
#[cfg(not(target_arch = "wasm32"))]
pub fn generate_with_progress(
    config: &str,
    threads: usize,
    progress: Option<&mut dyn FnMut(serde_json::Value)>,
) -> Answer<String> {
    generate_controlled(
        config,
        threads,
        SearchControl {
            worker: None,
            progress,
            stop: None,
        },
    )
}

/// Run until a stopping condition, a hard budget, or a stop signal.
#[cfg(not(target_arch = "wasm32"))]
pub fn generate_controlled(
    config: &str,
    threads: usize,
    control: SearchControl<'_>,
) -> Answer<String> {
    let mut task = search::Search::new(config)?;
    task.run(threads, control)?;
    task.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lower_reference_goals() {
        for (name, s) in [
            ("duo", include_str!("../examples/duo.json")),
            ("circuit", include_str!("../examples/circuit.json")),
            ("science", include_str!("../examples/science.json")),
            ("steel", include_str!("../examples/steel.json")),
            ("aquilo", include_str!("../examples/aquilo.json")),
            ("fulgora", include_str!("../examples/fulgora.json")),
            ("vulcanus", include_str!("../examples/vulcanus.json")),
            ("gleba", include_str!("../examples/gleba.json")),
            ("propellants", include_str!("../examples/propellants.json")),
        ] {
            let job = Job::parse(s).unwrap();
            let plan = plan::for_layout(&job).unwrap();
            let cells = cell::build(&job, &plan, 0).unwrap_or_else(|msg| panic!("{name}: {msg}"));
            assert!(!cells.is_empty());
            println!(
                "{name}: {} cells, {} machines",
                cells.len(),
                cells.iter().map(|c| c.count).sum::<usize>()
            );
            if name != "science" {
                let mut last = String::new();
                for trial in 0..6 {
                    let mut draft = floor::place(&job, &plan, &cells, trial)
                        .unwrap_or_else(|e| panic!("{name} {e}"));
                    last = match fabric::route(
                        &mut draft.b,
                        draft.size,
                        &draft.links,
                        job.seed + trial as u32,
                    ) {
                        Err(msg) => msg,
                        Ok(rounds) => {
                            println!(
                                "{name}: {} nets {rounds} rounds {:?} trial {trial}",
                                draft.links.len(),
                                draft.size
                            );
                            String::new()
                        }
                    };
                    if last.is_empty() {
                        break;
                    }
                }
                assert_eq!(last, "", "{name}");
            }
        }
    }
}
