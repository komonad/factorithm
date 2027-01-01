//! Parse command-line overrides before merging them into the JSON input.
use super::{json, Result, Value};
use std::path::PathBuf;

const PLAN: &[&str] = &[
    "game",
    "surface",
    "expected",
    "byproducts",
    "demand_control",
    "spm",
    "power_mw",
    "target",
    "raw",
    "objective",
    "planner",
    "oil",
    "discharge",
    "surplus_strategy",
    "attempts",
    "keep",
    "sample",
    "seed",
    "max_interface",
    "max_depth",
    "max_arms",
    "max_entities",
    "max_cost",
    "switches",
    "utilization",
    "towers",
];
const QUERY: &[&str] = &[
    "game", "surface", "query", "produces", "uses", "expected", "all",
];
const NETWORK: &[&str] = &["objective", "byproducts", "expected", "attempts"];
const FEEDBACK: &[&str] = &["candidates", "repair"];
const MEASUREMENT: &[&str] = &[
    "warmup",
    "seconds",
    "period",
    "strict",
    "copies",
    "native",
    "fresh",
    "job",
    "orbit",
    "clear_asteroids",
    "activity",
    "arm_activity",
    "surface_activity",
    "lane_gaps",
    "transport_load",
    "stall",
    "id",
];
const MATRIX: &[&str] = &[
    "surface",
    "recipes",
    "attempts",
    "offline",
    "evidence",
    "seed",
    "objective",
    "towers",
];
const ARRAY: &[&str] = &[
    "cols",
    "rows",
    "dx",
    "dy",
    "rounds",
    "timed",
    "consecutive_s",
    "repeats",
    "profile",
    "diagnose",
    "baseline",
    "seed",
];
const FIXTURE: &[&str] = &[
    "methods", "side", "start", "ticks", "repeats", "profiles", "seed", "job", "fresh",
];
const ARMS: &[&str] = &["warmup", "seconds", "fresh", "job"];
const RANK_INPUT: &[&str] = &["timing", "policy", "repetitions", "reference"];

pub const HELP: &str = r#"Factorithm · 异星工厂蓝图生成器
  factorithm --version | changelog
  factorithm catalog | doctor | payload ITEM
  factorithm prototypes -o DIR [--fresh]
  factorithm recipes [QUERY|FILE] [--game GAME] [--surface SITE] [--produces ITEM] [--uses ITEM] [--all]
  factorithm plan [FILE] [--target ITEM=RATE ...] [--power-mw MW] [--planner fixed|auto|milp] [--objective NAME]
  factorithm sweep [FILE] [--threads N] [-o DIR]
  factorithm generate [FILE] [--effort LEVEL] [--attempts N] [--threads N] [--solver-worker FILE] [--progress] [--verify [--candidates N] [--sample N] [--no-repair]] [-o DIR]
  factorithm network FILE [--generate] [--verify] [-o DIR]
  factorithm inspect BLUEPRINT [--beacon-choices]   Geometry and optional one-tile comparisons
  factorithm regularize LAYOUT|BLUEPRINT [--radius N] [--verify] [-o DIR]
  factorithm book ARCHIVE ... [--label TEXT] [--offline] [-o BOOK.txt]
  factorithm rank ARCHIVE ... [--objective NAME|time] [--area-slack 0.05] [--policy JOB]
           [--timing BENCHMARK] [--repetitions FILE] [--reference FILE] [--catalog FILE.html]
  factorithm validate LAYOUT | factorithm verify-network NETWORK
  factorithm measure LAYOUT ... [--copies N]
  factorithm benchmark LAYOUT ... [--copies N] [--repeats N]
  factorithm review REPORT [LAYOUT ...] | audit REPORT [LAYOUT ...]
  factorithm coverage [FILE] [--surface auto|all|SITE] [--recipe NAME ...] [--offline] [-o DIR]
  factorithm coverage-csv DIR [-o FILE.csv]
  factorithm microbenchmark [FILE] [--method NAME ...] [--side N] [--ticks N]
  factorithm probe [FILE] [--warmup N] [--seconds N] [-o DIR|FILE.csv]
  factorithm belt-transfer [FILE] [--warmup N] [--seconds N] [-o DIR|FILE.csv]
  factorithm relay [FILE] [--warmup N] [--seconds N] [-o DIR|FILE.csv]
  factorithm phase [FILE] [--warmup N] [--seconds N] [-o DIR]

Use - for standard input. Unless -o is given, output goes to standard output.
Use factorithm help COMMAND for examples. A generated directory includes replay.json
when the selected search trial supplies reproducible stage settings.
Search effort accepts first, balanced, deep or continuous. With an effort
level, --attempts N limits the total work. On its own it runs exactly N trials.
In continuous mode, Ctrl+C drains active trials and saves the current result.
Generate uses one search thread by default. --threads N keeps the same total
trial budget and ranking order. --progress writes a JSON record per completed
trial to standard error. Game verification runs one candidate at a time.
--solver-worker FILE starts a trusted local solver for adaptive placement.
Python scripts use python from PATH. JSON input cannot specify this program.
An ARCHIVE contains layout.json, measurement.json and options.json, or one verified JSON result.
Regularize (alias normalize) preserves beacon recipients. A changed blueprint needs fresh
verification. A standalone exchange string has no production targets for --verify.
Book checks each archived measurement and imports the book in Factorio unless --offline is set.
Probe measures individual inserters. Phase compares discharge patterns. Perf is an alias
for microbenchmark. Probe writes both JSON and CSV when the output is a directory.
Measurement options include --options FILE, --warmup auto|N, --seconds N, --native,
--period continuous|auto|N (default auto), --strict, --mean, --copies N, --stall START END, --job NAME and --fresh.
Generate --demand-control connects a single product belt to its solid feed where possible.
Use --loads 0,0.25,0.5,0.75,1 with validate or measure for independent continuous withdrawal tests.
Exit codes are 0 for success, 1 for errors and 2 for unmet criteria. Review accepts
consistent observations with shortfalls. See docs/runtime.md for examples."#;

pub fn help(topic: Option<&str>) -> &'static str {
    match topic {
        Some("prototypes") => {
            r#"factorithm prototypes -o DIR [--fresh]

Export prototype data from an installed copy of Factorio. Missing prototype
dumps and machine fluid connections are collected automatically. Use --fresh
to refresh both dumps, fluid connections and device rates. The command writes
base.json, rules.json and nodes.json to DIR and prints a JSON summary.

  factorithm prototypes -o extracted
  factorithm prototypes --fresh -o extracted"#
        }
        Some("regularize" | "normalize") => {
            r#"factorithm regularize LAYOUT|BLUEPRINT [--radius N] [--verify] [-o DIR|FILE]

Read a layout directory, layout.json or a single exchange string. Nearby beacons
can exchange positions within a radius of 3 tiles by default. Radius 0 keeps all
positions. Recipients, power networks and heat contacts stay fixed.

  factorithm regularize draft --radius 3 -o aligned
  factorithm normalize verified --verify --strict --seconds 120 -o checked

Rechecking in Factorio requires the layout's product targets. A changed exchange
string cannot inherit an earlier measurement. Output to .txt writes only the string."#
        }
        Some("rank") => {
            r#"factorithm rank ARCHIVE ... [--objective NAME] [--area-slack FRACTION] [-o FILE]

Read archived measurements without launching Factorio. Supply measured archives
with their validation options, or a full set of layouts and --timing from one
matched benchmark. The latter rechecks every replica, window and block.

  factorithm rank a b --objective area --area-slack 0.05 --catalog comparison.html
  factorithm rank a b --objective time --timing timings/benchmark.json -o ranking.json
  factorithm rank a b --policy job.json --reference example.txt

The default objective is balanced. Area slack compares every layout against one
minimum. A policy supplies its own objective, constraints and ordered preferences.
Time uses the median of complete block means. --repetitions reads another native
benchmark report or an array of matching reports. Paired intervals use whole blocks.
--reference accepts a geometry report or blueprint for a separate tower comparison."#
        }
        Some("book") => {
            r#"factorithm book ARCHIVE ... [--label TEXT] [--offline] [--job NAME] [-o BOOK.txt|DIR]

Audit every entry, then package layouts in command-line order. Each exchange
string may occur once. Factorio checks labels, slots and entity inventories
unless --offline is set. A .txt output has a matching .json inventory report.

  factorithm book a b --label Factory -o factory.txt
  factorithm book a b --offline -o imports"#
        }
        Some("phase" | "probe" | "relay" | "belt-transfer") => {
            r#"factorithm probe|relay|belt-transfer|phase [FILE] [--job NAME] [--fresh] [--warmup N] [--seconds N] [-o DIR]

Probe records inserter throughput by quality, payload and transfer geometry.
Phase compares different discharge arrangements against one full output belt.
Belt-transfer measures one inserter between a single loaded lane and a free belt.
Relay measures two inserters separated by one steel chest or one belt tile.
Measurement defaults to 120 seconds with a 100-second warmup for phase and 10 seconds otherwise.

  factorithm probe --seconds 120 -o arms
  factorithm relay --seconds 60 -o relays.csv
  factorithm phase --job phase-test -o phase.json"#
        }
        _ => HELP,
    }
}

#[derive(Debug)]
pub struct Args {
    pub op: String,
    pub paths: Vec<PathBuf>,
    pub output: Option<PathBuf>,
    pub options: Option<PathBuf>,
    pub config: Value,
    pub runtime: Value,
    pub verify: bool,
    pub generate: bool,
    pub threads: Option<usize>,
    pub worker: Option<PathBuf>,
    pub progress: bool,
}

fn number(s: &str, flag: &str) -> Result<u64> {
    s.parse().map_err(|_| format!("{flag} 需要非负整数"))
}

fn single<T>(slot: &mut Option<T>, value: T, key: &str) -> Result<()> {
    if slot.replace(value).is_some() {
        return Err(format!("重复参数 {key}"));
    }
    Ok(())
}

fn boolean(key: &str) -> bool {
    matches!(
        key,
        "expected"
            | "beacon_choices"
            | "byproducts"
            | "demand_control"
            | "switches"
            | "strict"
            | "native"
            | "fresh"
            | "clear_asteroids"
            | "activity"
            | "arm_activity"
            | "surface_activity"
            | "lane_gaps"
            | "transport_load"
            | "all"
            | "offline"
            | "evidence"
            | "profile"
            | "diagnose"
            | "baseline"
            | "repair"
    )
}

fn accepts(op: &str, key: &str) -> bool {
    match op {
        "inspect" => key == "beacon_choices",
        "prototypes" => key == "fresh",
        "recipes" => QUERY.contains(&key),
        "plan" => PLAN.contains(&key),
        "generate" => {
            key == "effort"
                || PLAN.contains(&key)
                || MEASUREMENT.contains(&key)
                || FEEDBACK.contains(&key)
        }
        "network" | "verify-network" => NETWORK.contains(&key) || MEASUREMENT.contains(&key),
        "coverage" => MATRIX.contains(&key) || MEASUREMENT.contains(&key),
        "benchmark" => ARRAY.contains(&key) || MEASUREMENT.contains(&key),
        "microbenchmark" => FIXTURE.contains(&key),
        "probe" | "relay" | "belt-transfer" | "phase" => ARMS.contains(&key),
        "regularize" => key == "radius" || MEASUREMENT.contains(&key),
        "rank" => {
            RANK_INPUT.contains(&key) || matches!(key, "objective" | "area_slack" | "catalog")
        }
        "book" => matches!(key, "offline" | "label" | "job" | "fresh"),
        "validate" | "verify" | "measure" | "review" | "audit" => {
            MEASUREMENT.contains(&key) || key == "loads"
        }
        _ => false,
    }
}

impl Args {
    pub fn parse(args: Vec<String>) -> Result<Self> {
        let mut iter = args.into_iter();
        let op = match iter.next().as_deref() {
            Some("normalize") => "regularize",
            Some("perf") => "microbenchmark",
            Some(k) => k,
            None => "help",
        }
        .to_string();
        let mut out = Self {
            op,
            paths: vec![],
            output: None,
            options: None,
            config: json!({}),
            runtime: json!({}),
            verify: false,
            generate: false,
            threads: None,
            worker: None,
            progress: false,
        };
        let mut only = false;
        while let Some(arg) = iter.next() {
            if arg == "--" {
                out.paths.extend(iter.map(PathBuf::from));
                break;
            }
            if arg == "-" || !arg.starts_with('-') {
                out.paths.push(arg.into());
                continue;
            }
            let (flag, mut inline) = match arg.split_once('=') {
                Some((k, v)) => (k, Some(v.to_owned())),
                None => (arg.as_str(), None),
            };
            let mut next = || {
                inline
                    .take()
                    .or_else(|| iter.next())
                    .filter(|s| !s.starts_with("--") && s != "-o")
                    .ok_or_else(|| format!("{flag} 缺少参数"))
            };
            match flag {
                "-h" | "--help" => {
                    out.config["topic"] = json!(out.op);
                    out.op = "help".into();
                    return Ok(out);
                }
                "-o" | "--out" | "--output" => {
                    single(&mut out.output, PathBuf::from(next()?), flag)?;
                    continue;
                }
                "--options" if accepts(&out.op, "job") => {
                    single(&mut out.options, PathBuf::from(next()?), flag)?;
                    continue;
                }
                "--progress" if out.op == "generate" && !arg.contains('=') => {
                    out.progress = true;
                    continue;
                }
                "--solver-worker" if out.op == "generate" => {
                    single(&mut out.worker, PathBuf::from(next()?), flag)?;
                    continue;
                }
                "--threads" if matches!(out.op.as_str(), "generate" | "sweep") => {
                    let n = next()?
                        .parse::<usize>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("--threads 需要正整数")?;
                    single(&mut out.threads, n, flag)?;
                    continue;
                }
                "--verify"
                    if matches!(out.op.as_str(), "generate" | "network" | "regularize")
                        && !arg.contains('=') =>
                {
                    out.verify = true;
                    continue;
                }
                "--generate" if out.op == "network" && !arg.contains('=') => {
                    out.generate = true;
                    continue;
                }
                "--layout-only"
                    if matches!(out.op.as_str(), "generate" | "network" | "regularize")
                        && !arg.contains('=') =>
                {
                    only = true;
                    continue;
                }
                "--json"
                    if matches!(out.op.as_str(), "recipes" | "doctor" | "inspect")
                        && !arg.contains('=') =>
                {
                    continue
                }
                _ => {}
            }
            let key = flag
                .strip_prefix("--")
                .ok_or_else(|| format!("未知选项 {flag}"))?;
            let (key, enabled) = match key.strip_prefix("no-") {
                Some(k) => (k, false),
                None if key == "mean" => ("strict", false),
                None => (key, true),
            };
            let key = match key {
                "hands" => "arm_activity".into(),
                "recipe" => "recipes".into(),
                "method" => "methods".into(),
                k => k.replace('-', "_"),
            };
            if !accepts(&out.op, &key) || !enabled && !boolean(&key) {
                return Err(format!("{} 不支持选项 {flag}", out.op));
            }
            let field = if key == "loads" || MEASUREMENT.contains(&key.as_str())
                || FEEDBACK.contains(&key.as_str())
                || matches!(
                    out.op.as_str(),
                    "benchmark" | "microbenchmark" | "coverage" | "probe" | "relay" | "belt-transfer" | "phase" | "book"
                ) {
                &mut out.runtime
            } else {
                &mut out.config
            };
            if key == "target" {
                let spec = next()?;
                let (name, n) = spec
                    .split_once('=')
                    .filter(|(k, n)| !k.is_empty() && !n.is_empty())
                    .ok_or("--target 应为 ITEM=PER_MIN")?;
                if field["per_min"].get(name).is_some() {
                    return Err(format!("重复目标 {name}"));
                }
                field["per_min"][name] = json!(n);
                continue;
            }
            if key == "recipes" || key == "methods" {
                let mut names = field[&key].take().as_array().cloned().unwrap_or_default();
                for item in next()?.split(',').map(str::trim) {
                    if item.is_empty() || names.iter().any(|s| s == item) {
                        return Err(format!("{flag} 名称为空或重复"));
                    }
                    names.push(json!(item));
                }
                field[&key] = json!(names);
                continue;
            }
            if (key == "period" && field.get("strict").is_some())
                || (key == "strict" && field.get("period").is_some())
            {
                return Err("--period 与 --strict 或 --mean 不能同时设置".into());
            }
            if field.get(&key).is_some() {
                return Err(format!("重复参数 {flag}"));
            }
            field[&key] = if boolean(&key) {
                if arg.contains('=') {
                    return Err(format!("{flag} 无需参数"));
                }
                json!(enabled)
            } else {
                let v = next()?;
                match key.as_str() {
                    "period" if v == "continuous" => json!(v),
                    "loads" => {
                        let mut rates = Vec::new();
                        for term in v.split(',') {
                            let amount = term.trim().parse::<f64>().ok()
                                .filter(|q| (0.0..=1.0).contains(q))
                                .ok_or("--loads 需要用逗号分隔的 0 至 1 的负载比例")?;
                            if rates.contains(&amount) {
                                return Err("负载比例重复".into());
                            }
                            rates.push(amount);
                        }
                        json!(rates)
                    }
                    "stall" => json!([number(&v, flag)?, number(&next()?, flag)?]),
                    "warmup" | "period"
                        if v == "auto" && !matches!(out.op.as_str(), "probe" | "relay" | "belt-transfer" | "phase") =>
                    {
                        json!(v)
                    }
                    "raw" => json!(v
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()),
                    "power_mw" | "spm" | "max_cost" | "utilization" | "area_slack" => json!(v
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .ok_or_else(|| format!("{flag} 需要有限数值"))?),
                    "game" | "surface" | "planner" | "objective" | "oil" | "discharge"
                    | "surplus_strategy" | "effort" | "query" | "produces" | "uses" | "orbit"
                    | "job" | "id" | "label" | "catalog" => json!(v),
                    k if RANK_INPUT.contains(&k) => json!(v),
                    _ => json!(number(&v, flag)?),
                }
            };
        }
        if out.config.get("spm").is_some() && out.config.get("per_min").is_some() {
            return Err("--target 与 --spm 不能一起使用".into());
        }
        if only && out.verify {
            return Err("--layout-only 与 --verify 不能一起使用".into());
        }
        if (out.verify || out.op == "network")
            && out.output.as_deref().is_some_and(|path| {
                !path.is_dir()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
            })
        {
            return Err("联运或验收结果需要 JSON 文件或目录".into());
        }
        if out.op == "regularize"
            && !out.verify
            && (out.runtime != json!({}) || out.options.is_some())
        {
            return Err("规整的实测参数需要启用 --verify".into());
        }
        if out.op == "rank"
            && out.config.get("policy").is_some()
            && (out.config.get("objective").is_some() || out.config.get("area_slack").is_some())
        {
            return Err("--policy 自带排序目标和面积容差".into());
        }
        if !out.verify && FEEDBACK.iter().any(|key| out.runtime.get(key).is_some()) {
            return Err("--candidates 和 --no-repair 需要启用 --verify".into());
        }
        out.generate |= out.op == "network" && (out.verify || only);
        let count = out
            .paths
            .iter()
            .chain(out.options.iter())
            .filter(|p| p.as_os_str() == "-")
            .count()
            + RANK_INPUT.iter().filter(|&&k| out.config[k] == "-").count();
        if count > 1 {
            return Err("标准输入只能读取一次".into());
        }
        if out.output.as_deref().is_some_and(|p| p.as_os_str() == "-") {
            out.output = None;
        }
        if out.op == "prototypes"
            && (!out.paths.is_empty() || super::files::directory(&out).is_none_or(|p| p.is_file()))
        {
            return Err("prototypes 只接受 -o 指定的输出目录与可选 --fresh".into());
        }
        Ok(out)
    }

    pub fn at_most_one(&self) -> Result<Option<&std::path::Path>> {
        if self.paths.len() > 1 {
            return Err(format!("{} 只接受一个输入", self.op));
        }
        Ok(self.paths.first().map(|v| v.as_path()))
    }

    pub fn check_options(&self, input: &Value) -> Result<()> {
        for k in input.as_object().ok_or("测量参数应为 JSON 对象")?.keys() {
            let key = k.as_str();
            let common = MEASUREMENT.contains(&key) || matches!(key, "levels" | "shipments");
            let allowed = match self.op.as_str() {
                "generate" => common || self.verify && FEEDBACK.contains(&key),
                "validate" | "verify" | "measure" | "review" | "audit" => {
                    common || matches!(key, "loads" | "input_budgets")
                }
                "microbenchmark" => FIXTURE.contains(&key),
                "probe" | "relay" | "belt-transfer" | "phase" => ARMS.contains(&key),
                "book" => accepts("book", key),
                "benchmark" => common || ARRAY.contains(&key),
                "coverage" => {
                    common
                        || MATRIX.contains(&key)
                        || matches!(
                            key,
                            "power"
                                | "optimize"
                                | "constraints"
                                | "design"
                                | "floor"
                                | "allocation"
                                | "discharge"
                                | "checkpoint"
                        )
                }
                _ => common,
            };
            if !allowed {
                return Err(format!("未知测量参数 {key}"));
            }
        }
        Ok(())
    }

    pub fn apply(&self, config: &mut Value) -> Result<()> {
        let fields = config.as_object_mut().ok_or("输入应为 JSON 对象")?;
        if self.config.get("per_min").is_some() {
            fields.remove("spm");
        }
        if self.config.get("spm").is_some() {
            fields.remove("per_min");
        }
        if self.op == "generate"
            && self.config.get("effort").is_some()
            && self.config.get("attempts").is_none()
        {
            fields.remove("attempts");
        }
        if self.config.get("objective").is_some() && self.op == "generate" {
            fields.remove("optimize");
        }
        if self.config.get("seed").is_some() {
            if let Some(floor) = fields.get_mut("floor").and_then(Value::as_object_mut) {
                floor.remove("seed");
            }
        }
        for (k, v) in self.config.as_object().unwrap() {
            if k == "switches" {
                let constraints = fields.entry("constraints").or_insert(json!({}));
                constraints
                    .as_object_mut()
                    .ok_or("constraints 必须为对象")?
                    .insert(k.to_owned(), v.clone());
            } else {
                fields.insert(k.to_owned(), v.clone());
            }
        }
        Ok(())
    }
}

pub fn measurement_options(input: &Value) -> Value {
    let mut out = json!({});
    for k in MEASUREMENT {
        if let Some(v) = input.get(k) {
            out[k] = v.clone();
        }
    }
    out
}
