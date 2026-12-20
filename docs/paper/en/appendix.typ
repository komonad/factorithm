#import "template.typ": section, formula

= Experimental materials <sec:replication>

== Six-product blueprints <sec:import>

The PDF attachment `compact.txt` and its #link("https://gist.github.com/komonad/3984f7f1a3d9a670b922611f96785047")[public copy] contain the exchange string for Compact. The game’s _Import string_ dialog accepts the full line beginning with `0`. At the research levels in #section(<sec:scope>) and versions in #section(<sec:protocol>), Compact targets 14,400 of each pack per minute. It occupies $216 times 78$ tiles including interfaces. Three coal belts, nine stone belts and four fluid inlets supply the factory.

#block(text(size: 6.6pt, "gist.github.com/komonad/3984f7f1a3d9a670b922611f96785047"))

The three designs in #ref(<tab:narrow>) are `science-narrow.txt`, `science-61.txt` and `science-compact.txt`. Including ports, their dimensions are $237 times 70$, $284 times 61$ and $277 times 59$. `paper-narrow-plan.csv` lists effective yields and crafts per second. `paper-narrow.csv` gives area and entity counts. In `paper-narrow-series.csv` seconds 1–960 cover warm-up. Fields prefixed `open` count arrivals under continuous drainage. For rate-limited runs, `inbound` counts arrivals, `taken` counts withdrawals and `stock` gives closing inventory.

== Fixed budgets and feedback <sec:reproduce>

`paper-search-jobs.json` contains the inputs to #section(<sec:release>), keyed by task. Save one object as the job file for `fbg generate` in #link("https://github.com/komonad/factorithm/tree/d329ca25cbc1effb7aa11b37a1d48d40b9ec0bdc")[version 0.2.0-beta.2]. Compare the SHA-256 digest of the trimmed exchange string with `paper-search.csv`. The winning trial index starts at zero. The `science-75` job specifies 39,560 annealing iterations, edge settings and the bend penalty. The outlet records in `paper-search-ports.csv` distinguish arrivals from withdrawals.

The three jobs, blueprint digests and six runs in #section(<sec:adaptive>) appear in `paper-adaptive.json`. Pass the `config` field of each job to `factorithm generate`. The pickup experiment varies only the bulk inserter at $(47.5, 14.5)$ in the depth-limited layout.

In `paper-feedback.csv`, `independent` disables feedback between trials, `matched` adds independent builds and `feedback` uses the default feedback mechanism. The field `builds` counts candidate builds during search. Join these rows with `paper-feedback-delivery.csv` by exchange string digest. Seeds that produce the same blueprint share a delivery observation.

== Whole-factory tasks and independent trials <sec:tasks-data>

`paper-generator-discharge.csv` records the initial Q03 layout and five controls. Hand sizes and warm-up distinguish the runs. Cable and circuit shortage totals in machine-ticks repeat across the three outlet rows.

The rates in `paper-generator-tasks.csv` are per minute. The paired inputs and trials are in `paper-generator-inputs.csv` and `paper-generator-trials.csv`. Follow-up results appear in `paper-generator-demand.csv` and `paper-generator-blocks.csv`. The latter includes the paired plans and flows. Unsuffixed delivery fields describe SeezoCode after 120 seconds of warm-up. The `_960` suffix marks the longer warm-up for both generators.

In `paper-generator-periods.csv`, the integer quota less cumulative `withdrawn` gives `due_gap` for each task, generator, warm-up and port. Summing withdrawals over time and ports gives the numerators in #ref(<tab:block-results>). The sum of port deficits at second 120 gives the outstanding demand. Summing deficits over time would count unpaid items repeatedly.

Group `paper-controlled.csv` by `row_loads` and `calibrate` to recover #ref(<tab:controlled>). Each pair measures the same blueprint after two warm-up periods. Product withdrawals sum to `total_withdrawn`. Two outlets in arrears on one tick add two to `total_late_port_ticks`.

In `paper-holdout.csv`, each row identifies an order in #section(<sec:holdout>), a warm-up period and an outlet. The `config` field gives the complete input. Subtract `withdrawn_series_cumulative` from `quota_series` at each second boundary. The maximum difference gives `due_gap_max_s` and the final difference gives `end_debt`. The tick-level maximum `max_debt` also captures peaks between boundaries. The count `late_ticks` covers every tick with outstanding demand at that outlet.

== Paired discharge experiment <sec:replay>

The four strings in `paper-duo-designs.csv` vary two discharge paths with machines and wires fixed. Each outlet targets 120 items/s. After a 120-second warm-up we observed one copy for 70 seconds and, in a separate run, 32 copies for 166 seconds. Counts were either 116 or 120, so the indices of the lower counts in `paper-duo.csv` determine the series.

Tick zero marks the end of warm-up. The preceding 1,200 ticks identify stacks in transit. The count covers ticks 1–4,200. Stack identifiers are local to a run. Each gap belongs to the window of its second endpoint. The insertion test probes space for one item at the far lane’s midpoint.

`paper-discharge.csv` summarizes observations. Hand positions in `paper-discharge-gaps.csv` use 1/256 tile relative to the inserter base. `paper-discharge-example.csv` records crossing times in #ref(<fig:discharge>).

== Six-product layout and delivery <sec:data>

`paper-six.csv` excludes test interfaces. For Compact, `paper-loads.csv` gives the quantities needed to recover processing time by machine and recipe over 120 seconds.

The 32-copy array has four columns and eight rows. After 665 seconds of warm-up, each outlet records new stacks on both lanes. For Compact, 785 seconds yield $32 times 785=25","120$ observations per product. In `paper-output.csv`, `failures` counts observations below 240 and `missing` sums deficits. The four-design replication appears in `paper-reference-output.csv`.

== Generation and update times <sec:reanalysis>

Each row of `paper-generation-time.csv` records one single-threaded run. The fields `block` and `order` identify the repetition and the position within it. Take the median of the three `elapsed_s` values per task. Each `science-compact` run makes one attempt with selected settings. Each Q01–Q07 run makes 128 attempts.

#ref(<tab:interface-time>) uses only set A in `interface-timing.csv`. Subtract `empty_tick_us` from `mean_tick_us` and divide by 32 to obtain `net_per_copy_us`. Set B contains two blocks that overlapped compilation or other simulations. We retain the raw data for inspection.

Each earlier reload study used 24 blocks. We discarded six seconds after loading, then averaged three ten-second windows. In `paper-timing.csv` a Williams design #cite(<williams>) balances ten generated layouts and two extra entries repeating identical saves. Under #formula(<eq:contrast>) and #formula(<eq:sign-test>), the transformed 90th percentile of the 48 absolute control differences was 15.44%. All 45 paired intervals intersected that noise band. In the four-layout study with the human reference (`paper-reference-timing.csv`), background computations overlapped measurement and the corresponding control percentile reached 19.67%. We use neither study to rank layouts. The independent delivery retest appears in `paper-reference-output.csv`.

== Material and measurement audit <sec:input-audit>

In `paper-six-inputs.csv`, multiply required output per second by material per craft and divide by output per craft including productivity to recover steady-state consumption. Each material has two rows. Count the repeated factory totals once. For Compact we infer grenade and rail inputs from recorded output and assign the remaining coal and stone consumption to plastic and bricks, respectively. Missing process counts for the reference are blank.

`paper-narrow-routes.csv` reports cell settings, the horizontal distances from grenade assembler centers to the inlet column and coal network counts. Each underground pair contributes two endpoints and each splitter occupies two tiles.

Join the initial `paper-coverage.csv` and repeat `paper-coverage-rust.csv` records to `paper-coverage-audit.csv` by surface, recipe and product. Initial series appear in the first file and repeat series in the audit. Apply the categories in #ref(<tab:diagnostics>) in order. Two initial tasks and one repeat task had shortfalls on both solid and fluid outlets. Count these once under solids. Machine-tick counts repeat on each outlet of a task and enter totals once. Full thaw time starts at network creation. Frozen ticks cover only the observation window.

== Additional cases <sec:additional>

`mixed-supply.txt` contains the factory in #ref(<fig:cable>). `paper-cable.csv` gives outlet and branch counts. `paper-cable-balance.csv` gives process flows and production and consumption counts.

Both heat networks initially have 22 units of solid fuel in the starter tower. The designs are `cryogenic-baseline.txt` and `cryogenic-14400.txt`. Each matching `-validation.json` file covers 3,690 seconds of warm-up and 180 seconds of measurement. `heating.ready_tick` gives thaw time in ticks, `heating.fuel_used` counts fuel and `heating.stored_delta_j` gives the change in stored heat in joules.
