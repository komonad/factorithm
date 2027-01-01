//! Native JSON and file interface to the same planner and generator used by the web worker.
use fbg_core::validation;
use serde_json::{json, Value};
use std::{path::Path, process::ExitCode};

#[path = "cli/archive.rs"]
mod archive;
#[path = "cli/args.rs"]
mod args;
#[path = "cli/files.rs"]
mod files;
use args::Args;

type Result<T> = std::result::Result<T, String>;
const ACCEPTED: u8 = 0;
const SHORTFALL: u8 = 2;

fn status(report: &Value) -> u8 {
    if report["passed"] == true {
        ACCEPTED
    } else {
        SHORTFALL
    }
}

fn design(args: &Args) -> Result<u8> {
    let path = args.at_most_one()?;
    let mut config = if args.op == "recipes"
        && path.is_some_and(|p| !p.exists() && p.as_os_str() != "-" && p.extension().is_none())
    {
        json!({"query":path.unwrap().to_string_lossy()})
    } else {
        let targets = args.config.get("spm").is_some() || args.config.get("per_min").is_some();
        files::source(path, "job.json", targets || args.options.is_some())?
    };
    args.apply(&mut config)?;
    if args.op == "recipes" || args.op == "plan" {
        let source = config.to_string();
        let result = if args.op == "plan" {
            fbg_core::plan(&source)?
        } else {
            fbg_core::recipes(&source)?
        };
        files::plain(args, &format!("{}.json", args.op), &result)?;
        return Ok(ACCEPTED);
    }
    let options = files::options(args, args::measurement_options(&config))?;
    let mut runtime = args::measurement_options(&options);
    runtime.as_object_mut().unwrap().remove("id");
    files::runtime_merge(&mut config, &runtime)?;
    let threads = args.threads.unwrap_or(1);
    let start = std::time::Instant::now();
    let mut report = |mut event: Value| {
        event["elapsed_ms"] = json!(start.elapsed().as_millis());
        eprintln!("{event}");
    };
    let progress = args
        .progress
        .then_some(&mut report as &mut dyn FnMut(Value));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    if config["effort"] == "continuous" {
        let signal = stop.clone();
        ctrlc::set_handler(move || {
            if signal.swap(true, std::sync::atomic::Ordering::Relaxed) {
                std::process::exit(130);
            }
        })
        .map_err(|e| format!("无法监听停止信号 · {e}"))?;
    }
    let worker = args
        .worker
        .as_deref()
        .map(fbg_core::ProposalWorker::start)
        .transpose()?;
    if worker.is_some() {
        config["placement"] = json!("adaptive");
    }
    let control = fbg_core::SearchControl {
        worker,
        progress,
        stop: Some(&stop),
    };
    let (layout, validation) = if args.verify {
        let mut result =
            validation::generate_verified_controlled(&config, &options, threads, control)?;
        let fields = result.as_object_mut().ok_or("缺少候选验收记录")?;
        let mut layout = fields.remove("layout").ok_or("缺少候选布局")?;
        let report = fields.remove("measurement").ok_or("缺少候选实测")?;
        let settings = fields.remove("options").ok_or("缺少候选验收参数")?;
        layout["verification"] = result;
        (layout, Some((report, settings)))
    } else {
        (
            files::parse(&fbg_core::generate_controlled(
                &config.to_string(),
                threads,
                control,
            )?)?,
            None,
        )
    };
    let code = validation.as_ref().map_or(ACCEPTED, |(r, _)| status(r));
    files::generated(args, layout, &config, validation)?;
    Ok(code)
}

fn network(args: &Args, mut config: Value) -> Result<u8> {
    let verify = args.verify || args.op != "network";
    let generate = args.generate || verify;
    let attempts = args.config.get("attempts");
    let network = if config["shipments"].is_array() {
        if !args.config.as_object().unwrap().is_empty() {
            return Err("已求解的联运方案不能再覆盖规划参数".into());
        }
        config.clone()
    } else {
        args.apply(&mut config)?;
        config.as_object_mut().unwrap().remove("attempts");
        let source = fbg_core::network(&config.to_string(), generate && attempts.is_none())?;
        let mut network = files::parse(&source)?;
        if let Some(n) = attempts {
            for r in network["sites"]
                .as_object_mut()
                .ok_or("联运方案缺少地表")?
                .values_mut()
            {
                if r["job"].is_null() {
                    continue;
                }
                r["job"]["attempts"] = n.clone();
                if generate {
                    match fbg_core::generate(&r["job"].to_string()) {
                        Ok(v) => r["result"] = files::parse(&v)?,
                        Err(e) => r["layout_error"] = json!(e),
                    }
                }
            }
        }
        network
    };
    let check = if verify {
        let options = files::options(args, json!({"native":true}))?;
        Some((validation::verify_network(&network, &options)?, options))
    } else {
        None
    };
    let code = check.as_ref().map_or(ACCEPTED, |(r, _)| status(r));
    if args.op == "network" {
        files::generated(args, network, &config, check)?;
    } else if let Some((report, options)) = check {
        files::measured(args, &report, &[network], &options)?;
    }
    Ok(code)
}

fn measurement(args: &Args) -> Result<u8> {
    let single = matches!(args.op.as_str(), "validate" | "verify");
    if single {
        if let Some(p) = args
            .at_most_one()?
            .filter(|p| p.is_dir() && p.join("network.json").is_file())
        {
            return network(args, files::file(&p.join("network.json"))?);
        }
    }
    let mut layouts = files::layouts(&args.paths)?;
    if layouts.is_empty() || single && layouts.len() != 1 {
        return Err("需要单张布局，批量测量请使用 measure".into());
    }
    if single && layouts[0]["sites"].is_object() {
        return network(args, layouts[0].clone());
    }
    let options = files::options(args, json!({}))?;
    let report = match args.op.as_str() {
        "benchmark" => validation::benchmark(&layouts, &options)?,
        "measure" => validation::measure(&layouts, &options)?,
        _ => validation::validate(&layouts[0], &options)?,
    };
    if layouts.len() == 1 && args.op != "benchmark" {
        let rated = options.get("loads").is_none().then_some(&report);
        files::bind_measurement(&mut layouts[0], rated);
    }
    files::measured(args, &report, &layouts, &options)?;
    Ok(status(&report))
}

fn replay(args: &Args) -> Result<u8> {
    let (source, rest) = args.paths.split_first().ok_or("需要测量报告或归档目录")?;
    let mut raw = files::source(Some(source), "measurement.json", false)?;
    let embedded = raw["blueprint"].is_string() && raw["measurement"].is_object();
    let saved = source.join("options.json");
    let settings = if embedded {
        raw["options"].take()
    } else if source.is_dir() && saved.is_file() {
        files::file(&saved)?
    } else {
        json!({})
    };
    let options = files::options(args, settings)?;
    let report = if embedded {
        raw["measurement"].take()
    } else {
        raw.take()
    };
    let layouts = if !rest.is_empty() {
        files::layouts(rest)?
    } else if embedded {
        vec![raw]
    } else if source.is_dir() {
        files::layouts(std::slice::from_ref(source))?
    } else {
        return Err("请在报告文件后指定对应布局或使用归档目录".into());
    };
    let summary = validation::review(&layouts, &report, &options)?;
    files::result(args, &format!("{}.json", args.op), &summary)?;
    Ok(if args.op == "audit" {
        status(&summary)
    } else {
        ACCEPTED
    })
}

fn experiment(args: &Args) -> Result<u8> {
    let base = files::source(
        args.at_most_one()?,
        "options.json",
        args.options.is_some() || args.runtime != json!({}),
    )?;
    let mut options = files::options(args, base)?;
    if matches!(args.op.as_str(), "probe" | "relay" | "belt-transfer" | "phase") {
        let csv = args
            .output
            .as_deref()
            .and_then(Path::extension)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"));
        if csv && args.op == "phase" {
            return Err("phase 输出应为 JSON 或目录".into());
        }
        let report = validation::arm_experiment(&args.op, &options)?;
        if args.op!="phase" && (csv || files::directory(args).is_some()) {
            if args.op=="belt-transfer" {
                files::plain(args,"belt-transfers.csv",&validation::transfer_csv(&report)?)?;
            }else if args.op=="relay" {
                files::plain(args,"relays.csv",&validation::relay_csv(&report)?)?;
            }else{
                files::plain(args,"probe.csv",&validation::probe_csv(&report)?)?;
            }
            if csv {
                return Ok(ACCEPTED);
            }
        }
        files::measured(args, &report, &[], &options)?;
        return Ok(ACCEPTED);
    }
    if args.op == "microbenchmark" {
        let report = validation::microbenchmark(&options)?;
        files::measured(args, &report, &[], &options)?;
        return Ok(ACCEPTED);
    }
    let checkpoint = files::directory(args);
    if let Some(path) = checkpoint {
        options["checkpoint"] = json!(path);
    }
    let result = validation::coverage(&options)?;
    if checkpoint.is_none() {
        files::result(args, "coverage.json", &result)?;
    }
    let ok = if result["offline"] == true {
        result["counts"]["draft"] == result["total"]
    } else {
        result["passed"] == true
    };
    Ok(if ok { ACCEPTED } else { SHORTFALL })
}

fn run(args: Args) -> Result<u8> {
    match args.op.as_str() {
        "help" | "-h" | "--help" => {
            let topic = args.config["topic"]
                .as_str()
                .or_else(|| args.paths.first().and_then(|p| p.to_str()));
            files::plain(&args, "help.txt", args::help(topic))?;
        }
        "--version" | "-V" => files::plain(
            &args,
            "version.txt",
            concat!("factorithm ", env!("CARGO_PKG_VERSION")),
        )?,
        "changelog" => {
            if !args.paths.is_empty() {
                return Err("changelog 无需输入文件".into());
            }
            files::plain(
                &args,
                "CHANGELOG.md",
                include_str!("../CHANGELOG.md").trim_end(),
            )?;
        }
        "prototypes" => {
            let directory = files::directory(&args).ok_or("prototypes 需要 -o 指定输出目录")?;
            let summary = validation::export_prototypes(directory, args.runtime["fresh"] == true)?;
            files::stdout(&summary.to_string())?;
        }
        "catalog" | "doctor" => {
            if !args.paths.is_empty() {
                return Err(format!("{} 无需输入文件", args.op));
            }
            if args.op == "catalog" {
                files::plain(&args, "catalog.json", &fbg_core::catalog())?;
            } else {
                let game = validation::locate()?;
                files::result(
                    &args,
                    "installation.json",
                    &json!({"executable":game.executable,"data":game.data,"mods":game.mods}),
                )?;
            }
        }
        "inspect" => {
            let path = args.at_most_one()?.unwrap_or_else(|| Path::new("-"));
            let text = if path.is_dir() {
                files::read(&path.join("blueprint.txt"))?
            } else {
                files::read(path)?
            };
            let doc = files::blueprint(&text)?;
            let mut metrics = fbg_core::inspect_geometry(&doc["blueprint"])?;
            if args.config["beacon_choices"] == true && metrics.get("footprint_error").is_none() {
                metrics["beacon_choices"] = fbg_core::normalize::beacon_choices(&doc)?;
            }
            files::result(&args, "regularity.json", &metrics)?;
        }
        "payload" => {
            let item = args
                .at_most_one()?
                .and_then(Path::to_str)
                .ok_or("需要物品名称")?;
            files::result(
                &args,
                "payload.json",
                &json!({"item":item,"per_launch":fbg_core::payload(item)?}),
            )?;
        }
        "recipes" | "plan" | "generate" => return design(&args),
        "sweep" => {
            let request = files::source(args.at_most_one()?, "sweep.json", false)?;
            let result = fbg_core::sweep(&request.to_string(), args.threads.unwrap_or(1))?;
            files::plain(&args, "sweep.json", &result)?;
        }
        "network" | "verify-network" => {
            return network(
                &args,
                files::source(args.at_most_one()?, "network.json", false)?,
            )
        }
        "validate" | "verify" | "measure" | "benchmark" => return measurement(&args),
        "audit" | "review" => return replay(&args),
        "coverage" | "microbenchmark" | "probe" | "relay" | "belt-transfer" | "phase" => return experiment(&args),
        "regularize" => return archive::regularize(&args),
        "rank" => return archive::rank(&args),
        "book" => return archive::book(&args),
        "coverage-csv" => {
            let root = args.at_most_one()?.ok_or("请指定全地表测量归档目录")?;
            files::plain(&args, "recipes.csv", &validation::coverage_csv(root)?)?;
        }
        op => return Err(format!("未知命令 {op}，运行 factorithm --help 查看用法")),
    }
    Ok(ACCEPTED)
}

fn main() -> ExitCode {
    let argv = std::env::args_os()
        .skip(1)
        .map(|v| {
            v.into_string()
                .map_err(|_| "命令行参数需要 UTF-8".to_owned())
        })
        .collect::<Result<Vec<_>>>();
    match argv.and_then(Args::parse).and_then(run) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "cli/tests.rs"]
mod tests;
