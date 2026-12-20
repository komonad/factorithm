#import "en/template.typ": article, appendix

#show: article.with(
  title: "Placement and Routing for Multi-Product Factories in Factorio",
  display-title: [Placement and Routing#linebreak()for Multi-Product Factories in Factorio],
  keywords: ("facility layout", "material balance", "routing", "discrete-time simulation", "Factorio"),
  abstract: include "en/abstract.typ",
)

#include "en/introduction.typ"
#include "en/model.typ"
#include "en/physical.typ"
#include "en/verification.typ"
#include "en/experiments.typ"
#include "en/discussion.typ"

#let references = {
  read("references.bib")
    .replace("切向量（cyx2015s）", "cyx2015s")
    .replace("切向量化工具 {Metatorio}", "{Metatorio}")
}
#bibliography(bytes(references), title: [References])

#pagebreak(weak: true)
#show: appendix
#include "en/appendix.typ"

#for (file, description) in (
  ("compact.txt", "Compact blueprint for six science packs at 14,400 items per minute each"),
  ("science-narrow.txt", "Six-product blueprint, 235 × 70 tiles"),
  ("science-61.txt", "Six-product blueprint, 282 × 61 tiles"),
  ("science-compact.txt", "Six-product blueprint, 275 × 59 tiles"),
  ("paper-search-jobs.json", "Full configurations for the 19 fixed-budget jobs"),
  ("paper-search.csv", "Jobs, seeds, winning trials, geometry and blueprint digests"),
  ("paper-search-ports.csv", "Warm-up, arrivals, withdrawals and backlog at 63 outlets"),
  ("paper-adaptive.json", "Site bounds, pickup limits and one-hour withdrawals"),
  ("paper-feedback.csv", "Paired electronic circuit searches and build counts for 64 seeds"),
  ("paper-recycler-pairs.csv", "Intake, completions and stocks for 144 recycler pairs"),
  ("paper-feedback-delivery.csv", "In-game withdrawals from 43 distinct circuit layouts"),
  ("paper-narrow.csv", "Interface limits, layout inventories, areas and delivery results"),
  ("interface-timing.csv", "Array timings and paired empty baselines for 32 copies"),
  ("paper-narrow-plan.csv", "Common plan for 38 processes in the interface experiment"),
  ("paper-narrow-series.csv", "Arrivals from startup, withdrawals and receiving stock under interface limits"),
  ("mixed-supply.txt", "Copper cable factory with two production routes"),
  ("cryogenic-baseline.txt", "Individual heat contacts on Aquilo"),
  ("cryogenic-baseline-validation.json", "Cold start and delivery with individual heat contacts"),
  ("cryogenic-14400.txt", "Cryogenic science at 14,400 per minute with grouped heat contacts"),
  ("cryogenic-14400-validation.json", "Cold start and arrivals with grouped contacts at 14,400 per minute"),
  ("paper-duo-designs.csv", "Four exchange strings and probe settings for the paired experiment"),
  ("paper-duo.csv", "Deliveries for one copy and for the array"),
  ("paper-discharge.csv", "End inserter and belt statistics"),
  ("paper-discharge-gaps.csv", "Inserter cycles and inventories preceding long intervals"),
  ("paper-discharge-example.csv", "Observations in the discharge timing diagram"),
  ("paper-regularity.csv", "Substation placement, power connections and continuous beacon rows"),
  ("paper-six.csv", "Geometry, cost and single-run update times"),
  ("paper-loads.csv", "Machine utilization in Compact"),
  ("paper-timing.csv", "Paired update times for ten generated layouts"),
  ("paper-output.csv", "Per-product delivery statistics for the six-product layouts"),
  ("paper-reference-timing.csv", "Paired timing experiment including the hand-built reference"),
  ("paper-reference-output.csv", "Delivery checks for the four-layout comparison"),
  ("paper-cable.csv", "Metered cable supply and outlet counts"),
  ("paper-cable-balance.csv", "Material balance of the cable factory"),
  ("paper-switch.csv", "Sixteen tasks with circuit-controlled switching"),
  ("paper-switch-designs.csv", "Factory designs, research and probe settings"),
  ("paper-switch-machines.csv", "Completions per machine and recipe"),
  ("paper-switch-outputs.csv", "One-second delivery counts by outlet and copy"),
  ("paper-switch-guards.csv", "Minimum buffer stocks and ingredient checks"),
  ("paper-coverage-rust.csv", "Single-step replication by recipe and surface"),
  ("paper-generator-discharge.csv", "Processing unit discharge settings and per-outlet observations"),
  ("paper-holdout.csv", "New orders, selected layouts and outlet withdrawals under both warm-ups"),
  ("paper-controlled.csv", "Crossed interventions on branch loads and inserter hand size"),
  ("paper-generation-time.csv", "Single-threaded wall times and selected layouts"),
  ("paper-generator-demand.csv", "Output layouts, withdrawal checks and single-block search"),
  ("paper-generator-variants.csv", "Supply strategy comparison"),
  ("paper-generator-periods.csv", "Outlet arrivals, withdrawals and stocks by second"),
  ("paper-generator-blocks.csv", "Block layouts of the reference generator"),
  ("paper-generator-patterson.csv", "Seven published models, three objective checks and routed plans"),
  ("paper-generator-tasks.csv", "Fixed tasks, materials, recipe counts and planned beacons"),
  ("paper-generator-inputs.csv", "Frozen inputs and process rates for both generators"),
  ("paper-generator-trials.csv", "Run order, budgets, exit states and diagnostic records"),
  ("paper-generator-metrics.csv", "Geometry, costs and outcomes of all fourteen generation attempts"),
  ("paper-generator-flows.csv", "Product deliveries on the seven fixed tasks"),
  ("paper-generator-ports.csv", "Per-outlet acceptance statistics for the fixed tasks"),
  ("paper-generator-series.csv", "One-second delivery histories by outlet for the fixed tasks"),
  ("paper-generator-development-plans.csv", "Development configurations and planned material flows"),
  ("paper-generator-development.csv", "Development layouts, costs, failures and supplementary settings"),
  ("paper-generator-development-flows.csv", "Product deliveries and outlet shortfalls in development"),
  ("paper-six-inputs.csv", "Coal and stone consumption by process in single-factory runs"),
  ("paper-narrow-routes.csv", "Cell choices and coal transport under interface limits"),
  ("paper-coverage-audit.csv", "Machine states and delivery records in both single-step experiments"),
  ("paper-coverage.csv", "Per-outlet records for single-step production on six surfaces"),
) {
  let extension = file.split(".").last()
  let types = (txt: "text/plain", csv: "text/csv", json: "application/json")
  pdf.attach(
    "/" + file, read("../figures/" + file, encoding: none),
    mime-type: types.at(extension), description: description,
    relationship: if extension == "txt" { "supplement" } else { "data" },
  )
}
