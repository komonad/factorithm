//! Layout directories include the exchange string and the metadata needed to
//! locate each output meter. A single JSON stream carries the same data inline.
use super::{json, Args, Result, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
};

pub fn parse(raw: &str) -> Result<Value> {
    serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("JSON 格式错误 · {e}"))
}
pub fn read(path: &Path) -> Result<String> {
    if path.as_os_str() == "-" {
        let mut raw = String::new();
        io::stdin()
            .read_to_string(&mut raw)
            .map_err(|e| e.to_string())?;
        Ok(raw)
    } else {
        fs::read_to_string(path).map_err(|e| format!("{} · {e}", path.display()))
    }
}

pub fn blueprint(raw: &str) -> Result<Value> {
    let text = raw.trim_start_matches('\u{feff}').trim();
    let doc = if text.starts_with('{') {
        let parsed = parse(text)?;
        if let Some(exchange) = parsed["blueprint"].as_str() {
            fbg_core::exchange::decode(exchange)?
        } else {
            parsed
        }
    } else {
        fbg_core::exchange::decode(text)?
    };
    if !doc["blueprint"].is_object() {
        return Err("需要一张蓝图，不能直接测量整本蓝图书".into());
    }
    Ok(doc)
}

pub fn file(path: &Path) -> Result<Value> {
    parse(&read(path)?).map_err(|e| format!("{} · {e}", path.display()))
}

pub fn source(path: Option<&Path>, folder: &str, defaults: bool) -> Result<Value> {
    match path {
        Some(p) if p.is_dir() => file(&p.join(folder)),
        Some(p) => file(p),
        None if defaults || io::stdin().is_terminal() => Ok(json!({})),
        None => {
            let raw = read(Path::new("-"))?;
            if raw.trim().is_empty() {
                Ok(json!({}))
            } else {
                parse(&raw)
            }
        }
    }
}

// A blueprint alone has no sink rates. Historical single-factory archives
// bind them to the exchange string through a measured case digest.
pub(super) fn archived_layout(path: &Path) -> Result<Value> {
    let text = read(&path.join("blueprint.txt"))?;
    let report = file(&path.join("validation.json"))?;
    let mut layout = contract(text.trim_start_matches('\u{feff}').trim(), &report)?;
    let plan = path.join("plan.json");
    if plan.is_file() {
        let plan = file(&plan)?;
        if plan["operations"]["inputs"].is_object()
            && report["cases"]
                .as_array()
                .is_some_and(|v| v.len() == 1 && v[0]["heating"].is_null())
        {
            layout["inputs_s"] = plan["operations"]["inputs"].clone();
        }
    }
    Ok(layout)
}

pub(super) fn contract(text: &str, report: &Value) -> Result<Value> {
    let checksum = format!("{:x}", Sha256::digest(text.as_bytes()));
    let mut matches = report["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["blueprint_sha256"] == checksum);
    let case = matches
        .next()
        .ok_or("历史验收记录没有匹配当前交换串的样本")?;
    if matches.next().is_some() {
        return Err("历史记录中有多组同图样本，无法确定测量目标".into());
    }
    let mut outputs = case["outputs"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("历史记录缺少输出目标")?
        .iter()
        .collect::<Vec<_>>();
    outputs.sort_by(|a, b| {
        a["position"]["y"]
            .as_f64()
            .partial_cmp(&b["position"]["y"].as_f64())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut goals = std::collections::BTreeMap::new();
    let mut sinks = Vec::new();
    for o in outputs {
        let item = o["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("历史记录出口名称无效")?;
        let rate = o["target"]
            .as_f64()
            .filter(|v| *v > 0.)
            .ok_or("历史记录出口速率无效")?;
        *goals.entry(item).or_insert(0.) += rate;
        sinks.push(json!({"name":item,"rate":rate}));
    }
    let mut layout = json!({"blueprint":text,"blueprint_sha256":checksum,"verified":false,"source":"archive",
        "surface":case["surface"].as_str().unwrap_or("nauvis"),"levels":report["levels"],
        "sinks":sinks,"outputs_s":goals});
    for (key, field) in [
        ("pipe_assignments", "pipes"),
        ("buffer_assignments", "guards"),
    ] {
        if let Some(v) = case[key].as_array() {
            layout[field] = json!(v);
        }
    }
    Ok(layout)
}

pub fn layouts(paths: &[PathBuf]) -> Result<Vec<Value>> {
    let mut list = Vec::new();
    for path in paths {
        let entry = if path.is_dir() {
            if path.join("layouts.json").is_file() {
                file(&path.join("layouts.json"))?
            } else if !path.join("layout.json").is_file() && path.join("validation.json").is_file()
            {
                archived_layout(path)?
            } else {
                file(&path.join("layout.json"))?
            }
        } else {
            file(path)?
        };
        match entry {
            Value::Array(group) => list.extend(group),
            one => list.push(one),
        }
    }
    if list.is_empty() && paths.is_empty() {
        return layouts(&[PathBuf::from("-")]);
    }
    if list.iter().any(|v| !v.is_object()) {
        return Err("需要布局 JSON 或布局数组".into());
    }
    Ok(list)
}

pub fn merge(dest: &mut Value, input: &Value) -> Result<()> {
    dest.as_object_mut()
        .ok_or("参数必须是 JSON 对象")?
        .extend(input.as_object().ok_or("参数必须是 JSON 对象")?.clone());
    Ok(())
}

pub fn runtime_merge(base: &mut Value, settings: &Value) -> Result<()> {
    if let Some(o) = base.as_object_mut() {
        if settings.get("strict").is_some() && settings.get("period").is_none() {
            o.remove("period");
        }
        if settings.get("period").is_some() && settings.get("strict").is_none() {
            o.remove("strict");
        }
    }
    merge(base, settings)
}

pub fn options(args: &Args, mut base: Value) -> Result<Value> {
    if let Some(path) = &args.options {
        let settings = source(Some(path), "options.json", false)?;
        runtime_merge(&mut base, &settings)?;
    }
    runtime_merge(&mut base, &args.runtime)?;
    args.check_options(&base)?;
    Ok(base)
}

pub fn directory(args: &Args) -> Option<&Path> {
    args.output.as_deref().filter(|p| {
        p.is_dir()
            || !p.extension().is_some_and(|ext| {
                ["json", "csv", "txt"]
                    .iter()
                    .any(|x| ext.eq_ignore_ascii_case(x))
            })
    })
}
pub fn write(path: &Path, contents: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{} · {e}", parent.display()))?;
    }
    fs::write(path, contents).map_err(|e| format!("{} · {e}", path.display()))
}

pub fn plain(args: &Args, filename: &str, contents: &str) -> Result<()> {
    if let Some(folder) = directory(args) {
        write(&folder.join(filename), contents)
    } else if let Some(path) = &args.output {
        write(path, contents)
    } else {
        stdout(contents)
    }
}

pub(super) fn stdout(contents: &str) -> Result<()> {
    let mut stream = io::stdout().lock();
    stream
        .write_all(contents.as_bytes())
        .map_err(|e| e.to_string())?;
    if !contents.ends_with('\n') {
        stream.write_all(b"\n").map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn document(path: &Path, data: &Value) -> Result<()> {
    let json = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    write(path, &json)
}

// An archive reads embedded reports before its sidecar files. A fresh run must
// remove any earlier embedded evidence before the new sidecars are written.
pub(super) fn bind_measurement(layout: &mut Value, report: Option<&Value>) {
    if let Some(fields) = layout.as_object_mut() {
        for k in [
            "measurement",
            "options",
            "verification",
            "passed",
            "strict_passed",
        ] {
            fields.remove(k);
        }
        fields.insert(
            "verified".into(),
            json!(report.is_some_and(|r| r["passed"] == true)),
        );
    }
}

pub fn result(args: &Args, filename: &str, data: &Value) -> Result<()> {
    if let Some(root) = directory(args) {
        document(&root.join(filename), data)
    } else {
        plain(args, filename, &data.to_string())
    }
}

fn layout_files(dir: &Path, data: &Value) -> Result<()> {
    let text = data["blueprint"].as_str().ok_or("布局中没有蓝图交换串")?;
    document(&dir.join("layout.json"), data)?;
    if let Some(build) = data["construction_blueprint"].as_str() {
        write(&dir.join("construction.txt"), build)?;
    }
    write(&dir.join("blueprint.txt"), text)
}

pub(super) fn replay(job: &Value, layout: &Value) -> Result<Option<Value>> {
    let overrides = &layout["search"]["replay"];
    if !overrides.is_object() {
        return Ok(None);
    }
    let mut result = job.clone();
    merge(&mut result, overrides)?;
    Ok(Some(result))
}

fn network_files(dir: &Path, network: &Value) -> Result<()> {
    let sites = network["sites"].as_object().ok_or("联运方案缺少地表记录")?;
    let mut book = Vec::new();
    let mut complete = true;
    for (site, record) in sites {
        if site.is_empty() || !site.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return Err("地表名称不能用作文件名".into());
        }
        if record["job"].is_null() {
            continue;
        }
        document(
            &dir.join("jobs").join(format!("{site}.json")),
            &record["job"],
        )?;
        if !record["result"].is_object() {
            complete = false;
            continue;
        }
        let layout = &record["result"];
        layout_files(&dir.join("sites").join(site), layout)?;
        let mut entry =
            fbg_core::exchange::decode(layout["blueprint"].as_str().ok_or("缺少交换串")?)?;
        if !entry["blueprint"].is_object() {
            return Err("地表方案应为单张蓝图".into());
        }
        entry["index"] = json!(book.len());
        book.push(entry);
    }
    if complete && !book.is_empty() {
        let version = book[0]["blueprint"]["version"].clone();
        let item = json!({"blueprint_book":{"item":"blueprint-book","version":version,"active_index":0,"blueprints":book}});
        write(&dir.join("book.txt"), &fbg_core::exchange::encode(&item))?;
    }
    document(&dir.join("network.json"), network)
}

pub fn generated(
    args: &Args,
    mut data: Value,
    job: &Value,
    check: Option<(Value, Value)>,
) -> Result<()> {
    let network = args.op == "network";
    if let Some((test, _)) = &check {
        data["verified"] = json!(test["passed"] == true);
    }
    if let Some(root) = directory(args) {
        if job.is_object() {
            document(&root.join("job.json"), job)?;
            if let Some(source) = replay(job, &data)? {
                document(&root.join("replay.json"), &source)?;
            }
        }
        if let Some(verification) = data
            .as_object_mut()
            .and_then(|obj| obj.remove("verification"))
        {
            document(&root.join("verification.json"), &verification)?;
        }
        if network {
            network_files(root, &data)?;
        } else {
            layout_files(root, &data)?;
        }
        if let Some((test, options)) = check {
            document(&root.join("options.json"), &options)?;
            document(&root.join("measurement.json"), &test)?;
        }
        Ok(())
    } else {
        if let Some((test, options)) = check {
            data["measurement"] = test;
            data["options"] = options;
        }
        if args
            .output
            .as_ref()
            .and_then(|p| p.extension())
            .is_some_and(|x| x.eq_ignore_ascii_case("txt"))
        {
            if network || args.verify {
                return Err("联运或验收结果需要 JSON 文件或目录".into());
            }
            return plain(
                args,
                "blueprint.txt",
                data["blueprint"].as_str().ok_or("缺少交换串")?,
            );
        }
        result(args, "layout.json", &data)
    }
}

pub fn measured(args: &Args, report: &Value, layouts: &[Value], options: &Value) -> Result<()> {
    if let Some(root) = directory(args) {
        document(&root.join("options.json"), options)?;
        if layouts.len() == 1 {
            if layouts[0]["sites"].is_object() {
                network_files(root, &layouts[0])?;
            } else {
                layout_files(root, &layouts[0])?;
            }
        } else if !layouts.is_empty() {
            document(&root.join("layouts.json"), &json!(layouts))?;
        }
    }
    let name = match args.op.as_str() {
        "benchmark" => "benchmark.json",
        "microbenchmark" => "microbenchmark.json",
        "probe" => "probe.json",
        "relay" => "relay.json",
        "belt-transfer" => "belt-transfer.json",
        "phase" => "phase.json",
        _ => "measurement.json",
    };
    result(args, name, report)
}
