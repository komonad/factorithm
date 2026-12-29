//! Package a static site and an offline HTML document using the same engine.

use data_encoding::BASE64;
use flate2::{write::GzEncoder, Compression};
use serde_json::{json, Value};
use std::error::Error;
use std::io::Write;
use std::{fs, path::Path};

#[path = "site/reference.rs"]
mod reference;
#[path = "site/release.rs"]
mod release;

const PAPER_URL: &str = "https://factorithm.pages.dev/paper/";

const ASSETS: &[&str] = &[
    "style.css",
    "equipment.css",
    "icons.svg",
    "favicon.svg",
    "worker.js",
];

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Example {
    id: String,
    title: String,
    stage: Option<String>,
    focus: Option<String>,
    comparison: Option<String>,
    comparison_axis: Option<String>,
}

fn gallery() -> Result<Vec<Example>, serde_json::Error> {
    serde_json::from_str(include_str!("../web/gallery.json"))
}

fn config(key: &str) -> Result<Value, Box<dyn Error>> {
    let mut config: Value =
        serde_json::from_str(&fs::read_to_string(format!("examples/{key}.json"))?)?;
    let settings = config.as_object_mut().ok_or("expected an example object")?;
    for k in ["strict", "warmup", "seconds", "copies", "sample", "period"] {
        settings.remove(k);
    }
    settings.entry("seed").or_insert(json!(0));
    Ok(config)
}

fn examples() -> Result<Value, Box<dyn Error>> {
    use sha2::{Digest, Sha256};
    let mut items = Vec::new();
    let records: Value = serde_json::from_str(include_str!("../web/measurements.json"))?;
    let runs: Value = serde_json::from_str(include_str!("../web/sample-runs.json"))?;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    for item in gallery()? {
        let id = &item.id;
        let config = config(id)?;
        let run = &runs[id];
        let source = fs::read_to_string(format!("examples/{id}.json"))?.replace("\r\n", "\n");
        let digest = format!("{:x}", Sha256::digest(source.as_bytes()));
        let mut result: Value = if run["config_sha256"] == digest
            && run["blueprint_sha256"] == records[id]["blueprint_sha256"]
            && run["construction_sha256"] == records[id]["construction_sha256"]
        {
            fbg_core::replay_search(&config.to_string(), &run["search"])
                .map_err(|e| format!("{id} · replay · {e}"))?
        } else {
            serde_json::from_str(
                &fbg_core::generate_parallel(&config.to_string(), threads)
                    .map_err(|e| format!("{id} · {e}"))?,
            )?
        };
        if let Some(record) = records.get(id) {
            let hash = format!(
                "{:x}",
                Sha256::digest(result["blueprint"].as_str().ok_or("missing blueprint")?)
            );
            let construction = result["construction_blueprint"]
                .as_str()
                .map(|text| format!("{:x}", Sha256::digest(text)));
            let levels_match = result.get("inserter_capacity_level").is_none_or(|level| {
                record["hand_limits"]["level"] == *level
                    && record["hand_limits"]["layers"] == result["belt_stack_size"].as_u64().unwrap_or(1)
            });
            if record["blueprint_sha256"] == hash
                && record["levels"] == result["levels"]
                && record["construction_sha256"] == json!(construction)
                && levels_match
            {
                result["measurement"] = record.clone();
                result["verified"] = json!(true);
            }
        }
        if result["measurement"].is_null() {
            return Err(
                format!("{id} · no matching game measurement for this search result").into(),
            );
        }
        items.push(json!({
            "id": id, "title": item.title, "focus": item.focus, "hidden": item.stage.is_none(),
            "stage":item.stage, "comparison":item.comparison, "comparison_axis":item.comparison_axis, "config": config, "result": result
        }));
    }
    items.push(reference::entry()?);
    Ok(Value::Array(items))
}

fn gzip(bytes: &[u8]) -> Result<String, std::io::Error> {
    let mut compressed = GzEncoder::new(Vec::new(), Compression::default());
    compressed.write_all(bytes)?;
    Ok(BASE64.encode(&compressed.finish()?))
}

// Both editions use the same preview index. The offline edition embeds
// independently compressed results so opening a case only inflates that case.
fn preview_index(site: &Path, examples: &Value) -> Result<(Value, Value), Box<dyn Error>> {
    let directory = site.join("examples");
    fs::create_dir_all(&directory)?;
    let mut entries = Vec::new();
    let mut offline = Vec::new();
    for item in examples.as_array().ok_or("expected a gallery")? {
        let id = item["id"].as_str().ok_or("missing example ID")?;
        let mut entry = item.clone();
        if let Some(value) = entry
            .as_object_mut()
            .ok_or("expected an example")?
            .remove("result")
        {
            let bytes = serde_json::to_vec(&value)?;
            fs::write(directory.join(format!("{id}.json")), &bytes)?;
            entry["preview"] = json!({
                "width":value["metrics"]["width"], "height":value["metrics"]["height"],
                "belt_tiles":value["metrics"]["belt_tiles"], "pipe_tiles":value["metrics"]["pipe_tiles"],
                "mode":value["measurement"]["mode"], "window_s":value["measurement"]["window_s"],
                "bytes":bytes.len(),
            });
            entries.push(entry.clone());
            entry["gzip"] = json!(gzip(&bytes)?);
        } else {
            entries.push(entry.clone());
        }
        offline.push(entry);
    }
    Ok((Value::Array(entries), Value::Array(offline)))
}

fn online_catalog(catalog: &Value, entries: Value, wasm_bytes: usize) -> String {
    let data = json!({"catalog": catalog, "wasmBytes": wasm_bytes, "examples":entries})
        .to_string()
        .replace('<', "\\u003c");
    format!(r#"<script id="fbg-catalog" type="application/json">{data}</script>"#)
}

fn inline(
    dir: &Path,
    index: &str,
    modules: &[String],
    wasm: &[u8],
    examples: Value,
) -> Result<String, Box<dyn Error>> {
    let read = |file: &str| fs::read_to_string(dir.join(file));
    let mut imports = serde_json::Map::new();
    for key in modules {
        let mut code = read(&format!("{key}.js"))?.replace("./icons.svg#", "#fbg-icon-");
        for dep in modules {
            code = code.replace(&format!("\"./{dep}.js\""), &format!("\"fbg-{dep}\""));
        }
        imports.insert(
            format!("fbg-{key}"),
            json!(format!(
                "data:text/javascript;base64,{}",
                BASE64.encode(code.as_bytes())
            )),
        );
    }
    let mapping = json!({"imports":imports});
    let network: Value = serde_json::from_str(&read("network.json")?)?;
    let data = json!({"worker":read("worker.js")?,"wasmGzip":gzip(wasm)?,"wasmBytes":wasm.len(),"examples":examples,"network":network})
        .to_string()
        .replace('<', "\\u003c");
    let sprite = read("icons.svg")?
        .replace("<svg ", "<svg style=\"display:none\" ")
        .replace(" id=\"", " id=\"fbg-icon-");
    let css = read("style.css")? + "\n" + &read("equipment.css")?;
    let favicon = format!(
        "data:image/svg+xml;base64,{}",
        BASE64.encode(read("favicon.svg")?.as_bytes())
    );
    Ok(index
        .replace("./favicon.svg", &favicon)
        .replace(r#"<link rel="stylesheet" href="./equipment.css" />"#, "")
        .replace("./paper/", PAPER_URL)
        .replace(
            r#"<link rel="stylesheet" href="./style.css" />"#,
            &format!("<style>{css}</style>"),
        )
        .replace(
            r#"<script type="module" src="./app.js"></script>"#,
            &format!(
                r#"<script type="importmap">{mapping}</script>
  <script>globalThis.fbgBundle={data}</script>
  <script type="module">import "fbg-app"</script>"#
            ),
        )
        .replace("<body>", &format!("<body>{sprite}")))
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new("dist");
    let site = root.join("web");
    let mut path = "target/wasm32-unknown-unknown/web/fbg_core.wasm".to_owned();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--wasm" => path = args.next().ok_or("missing wasm path")?,
            _ => return Err("usage: factorithm-web [--wasm FILE]".into()),
        }
    }
    let history = release::history()?;
    let catalog: Value = serde_json::from_str(&fbg_core::catalog())?;
    let game = catalog["version"]
        .as_str()
        .ok_or("missing game data version")?;
    let wasm = fs::read(path).map_err(|e| {
        format!("cargo build --target wasm32-unknown-unknown --lib --profile web · {e}")
    })?;
    let examples = examples()?;
    fs::create_dir_all(&site)?;
    let mut index = fs::read_to_string("web/index.html")?.replacen(
        "<head>",
        &format!("<head>\n    <!--\n{}-->", include_str!("../LICENSE")),
        1,
    );
    for file in ["factorithm.pdf", "factorithm-en.pdf"] {
        let source = Path::new("output/pdf").join(file);
        if source.try_exists()? {
            let papers = site.join("paper");
            fs::create_dir_all(&papers)?;
            fs::copy(source, papers.join(file))?;
        } else {
            index = index.replace(&format!("./paper/{file}"), &format!("{PAPER_URL}{file}"));
        }
    }
    for name in ASSETS {
        fs::copy(Path::new("web").join(name), site.join(name))?;
    }
    let mut modules = Vec::new();
    for entry in fs::read_dir("web")? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path.extension().is_some_and(|v| v == "js")
            && entry.file_name() != "worker.js"
        {
            fs::copy(&path, site.join(entry.file_name()))?;
            modules.push(path.file_stem().unwrap().to_string_lossy().into_owned());
        }
    }
    modules.sort();
    fs::write(site.join("fbg.wasm"), &wasm)?;
    fs::write(site.join("examples.json"), serde_json::to_vec(&examples)?)?;
    fs::copy("examples/network.json", site.join("network.json"))?;
    let (entries, offline_examples) = preview_index(&site, &examples)?;
    let index_data = online_catalog(&catalog, entries, wasm.len());
    let offline_index = release::page(&index, &history, game, None);
    let doc = inline(&site, &offline_index, &modules, &wasm, offline_examples)?;
    let filename = root.join("Factorithm.html");
    fs::write(&filename, &doc)?;
    let download = format!("Factorithm-{}.html", fbg_core::GENERATOR_VERSION);
    fs::write(site.join(&download), doc)?;
    let page = release::page(&index, &history, game, Some(&download));
    let page =
        release::cache_keys(page, &modules).replace("</body>", &format!("{index_data}\n  </body>"));
    fs::write(site.join("index.html"), page)?;
    for name in modules
        .iter()
        .map(|s| format!("{s}.js"))
        .chain(["worker.js".to_owned()])
    {
        let path = site.join(name);
        fs::write(
            &path,
            release::cache_keys(fs::read_to_string(&path)?, &modules),
        )?;
    }
    use sha2::{Digest, Sha256};
    let manifest = json!({"version":fbg_core::GENERATOR_VERSION,"game_version":game,"wasm_sha256":format!("{:x}",Sha256::digest(&wasm)),"offline":download,"releases":history});
    fs::write(
        site.join("version.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    println!("{} · {}", site.display(), filename.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_inputs_are_available_in_the_editor() {
        let catalog: Value = serde_json::from_str(&fbg_core::catalog()).unwrap();
        let items = catalog["items"].as_array().unwrap();
        for item in gallery().unwrap() {
            let id = &item.id;
            let job = config(id).unwrap();
            if let Some(raw) = job["raw"].as_array() {
                for name in raw {
                    assert!(
                        items.iter().any(|item| item["name"] == *name),
                        "{id} · {name}"
                    );
                }
            }
        }
        let scrap = items.iter().find(|item| item["name"] == "scrap").unwrap();
        assert_eq!(scrap["surfaces"], json!([]));
    }

    #[test]
    fn enrichment_editor_offers_the_net_input_on_nauvis() {
        let catalog: Value = serde_json::from_str(&fbg_core::catalog()).unwrap();
        let job = config("kovarex").unwrap();
        let item = catalog["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == "uranium-235")
            .unwrap();
        assert_eq!(item["surfaces"], json!(["nauvis"]));
        assert_eq!(item["default_raw"], job["raw"]);
        assert_eq!(item["raw_by_surface"]["nauvis"], job["raw"]);
    }

    #[test]
    fn scrap_recovery_keeps_only_requested_exports() {
        let job = config("fulgora-scrap").unwrap();
        let report = fbg_core::plan(&job.to_string()).unwrap();
        let plan: Value = serde_json::from_str(&report).unwrap();
        let inputs = plan["inputs_s"].as_object().unwrap();
        assert_eq!(inputs.len(), 2);
        assert!(inputs.contains_key("scrap") && inputs.contains_key("heavy-oil"));
        assert_eq!(
            plan["outputs_s"],
            json!({"electromagnetic-science-pack": 480.0})
        );
        assert!(!plan["recycle_s"].as_object().unwrap().is_empty());
        assert_eq!(plan["layout_limitations"], json!([]));
    }

    #[test]
    fn gallery_preserves_the_default_and_documentation_links() {
        let examples = gallery().unwrap();
        assert_eq!(examples[0].id, "science-legendary");
        let stages = examples
            .iter()
            .filter_map(|v| v.stage.as_deref())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            stages,
            ["新地星六瓶", "火箭", "三颗星", "玄冥", "传说"]
                .into_iter()
                .collect()
        );
        for id in [
            "science-compact",
            "science-narrow",
            "science-61",
            "iron-smelting-depth",
            "rocket-supplies",
            "planet-vulcanus",
        ] {
            assert!(examples.iter().any(|item| item.id == id));
        }
        for item in gallery().unwrap() {
            let id = &item.id;
            let job = config(id).unwrap();
            assert!(job["seed"].is_u64());
            assert!(job["attempts"].as_u64().is_some_and(|n| n > 0), "{id}");
            for key in ["effort", "design", "floor", "allocation", "replay"] {
                assert!(job.get(key).is_none(), "{id} · {key}");
            }
            assert!(job.get("warmup").is_none() && job.get("seconds").is_none());
        }
    }
}
