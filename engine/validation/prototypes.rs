//! Rebuild the two planner profiles from official prototype dumps.
//! Catalog order is stable because surface and machine ties follow dump order.

use super::{equivalent, lab, num, rows, text, Lab, Result};
use crate::catalog::Catalog;
use lab::Profile;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::{fs, io, path::Path};

mod extract;
mod nodes;
mod sockets;

fn map(v: &Value) -> Result<&Map<String, Value>> {
    v.as_object().ok_or_else(|| "原型表需要 JSON 对象".into())
}

fn read(path: &Path) -> Result<Value> {
    let bytes = fs::read(path).map_err(|e| format!("{} · {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{} · {e}", path.display()))
}

// A raw dump contains no release number. Read the producing process's
// log so that a cached dump keeps its true version after game updates.
fn version(path: &Path) -> Result<String> {
    let log = fs::read(path).map_err(|e| format!("{} · {e}", path.display()))?;
    let s = String::from_utf8_lossy(&log);
    let v = s
        .lines()
        .find_map(|line| line.split_once("; Factorio ")?.1.split_whitespace().next())
        .filter(|n| n.split('.').count() == 3 && n.split('.').all(|k| k.parse::<u32>().is_ok()))
        .ok_or_else(|| format!("无法确认游戏版本 {}，请使用 --fresh", path.display()))?;
    Ok(v.to_owned())
}

fn enabled(mods: &Value) -> Result<BTreeSet<&str>> {
    rows(&mods["mods"])?
        .iter()
        .filter(|m| m["enabled"] == true)
        .map(|m| text(&m["name"]))
        .collect()
}

fn from_dump(root: &Path, profile: Profile) -> Result<(String, Value)> {
    let modes = read(&root.join("mods/mod-list.json"))?;
    if enabled(&modes)? != enabled(&profile.modules())? {
        return Err(format!(
            "原型缓存的模组配置不符 {}，请使用 --fresh",
            root.display()
        ));
    }
    let release = version(&root.join("dump.log"))?;
    Ok((
        release,
        read(&root.join("script-output/data-raw-dump.json"))?,
    ))
}

fn dump(game: &str, profile: Profile, refresh: bool) -> Result<(String, Value, bool)> {
    let job = format!("prototypes-{game}");
    let root = lab::job_root(&job)?;
    if !refresh && root.join("script-output/data-raw-dump.json").is_file() {
        let _lock = lab::lock(&root)?;
        let (release, v) = from_dump(&root, profile)?;
        return Ok((release, v, true));
    }
    let env = Lab::open(&job, profile)?;
    env.clear("data-raw-dump.json")?;
    env.command("dump", &["--dump-data"], 600)?;
    let (release, v) = from_dump(&env.root, profile)?;
    Ok((release, v, false))
}

// One line per recipe and cargo item keeps version diffs local.
struct Row;
impl serde_json::ser::Formatter for Row {
    fn begin_array_value<W: io::Write + ?Sized>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if !first {
            w.write_all(b", ")?;
        }
        Ok(())
    }
    fn begin_object_key<W: io::Write + ?Sized>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.begin_array_value(w, first)
    }
    fn begin_object_value<W: io::Write + ?Sized>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }
}

fn encode(mut v: Value) -> Result<Vec<u8>> {
    let obj = v.as_object_mut().ok_or("无法序列化原型")?;
    let tables = ["cargo", "recipes", "deposits", "devices", "technologies", "footprints"]
        .into_iter()
        .filter_map(|k| obj.shift_remove(k).map(|x| (k, x)))
        .collect::<Vec<_>>();
    let mut data = serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?;
    if !data.ends_with(b"\n}") {
        return Err("原型清单为空".into());
    }
    data.truncate(data.len() - 2);
    for (name, t) in tables {
        data.extend_from_slice(format!(",\n  \"{name}\": {{\n").as_bytes());
        for (i, (k, row)) in map(&t)?.iter().enumerate() {
            if i > 0 {
                data.extend_from_slice(b",\n");
            }
            data.extend_from_slice(b"    ");
            serde_json::to_writer(&mut data, k).map_err(|e| e.to_string())?;
            data.extend_from_slice(b": ");
            row.serialize(&mut serde_json::Serializer::with_formatter(&mut data, Row))
                .map_err(|e| e.to_string())?;
        }
        data.extend_from_slice(b"\n  }");
    }
    data.extend_from_slice(b"\n}\n");
    Ok(data)
}

/// Export both profiles, verifying the complete pair before writing any output.
/// Cached game results live under FBG_HOME/.work/fbg and can be reused offline.
pub fn export_prototypes(out: &Path, refresh: bool) -> Result<Value> {
    let mut reports = Vec::new();
    let mut files = Vec::new();
    let mut version = None;
    let mut probe = Value::Null;
    for (game, profile, file) in [
        ("base", Profile::Base, "base.json"),
        ("space-age", Profile::Expansion, "rules.json"),
    ] {
        let (release, raw, cached) = dump(game, profile, refresh)?;
        if version.get_or_insert(release.clone()) != &release {
            return Err("本体和太空时代的原型版本不符，请使用 --fresh".into());
        }
        let mut rules =
            extract::rules(&raw, game, &release).map_err(|e| format!("{game} · {e}"))?;
        if game == "space-age" {
            let endpoints = nodes::export(&raw, &rules, &release, refresh)?;
            files.push((out.join("nodes.json"), encode(endpoints)?));
            probe = sockets::bind(&mut rules, &release, refresh)?;
        }
        drop(raw);
        let bytes = encode(rules)?;
        let catalog: Catalog =
            serde_json::from_slice(&bytes).map_err(|e| format!("{game} · {e}"))?;
        reports.push(json!({
            "game":game,"file":file,"cached":cached,"recipes":catalog.recipes.len(),
            "machines":catalog.machines.len(),"surfaces":catalog.surfaces.len(),
            "cargo":catalog.cargo.len(),"sha256":lab::digest(&bytes)
        }));
        files.push((out.join(file), bytes));
    }
    fs::create_dir_all(out).map_err(|e| format!("{} · {e}", out.display()))?;
    for (file, bytes) in files {
        fs::write(&file, bytes).map_err(|e| format!("{} · {e}", file.display()))?;
    }
    Ok(json!({"version":version,"profiles":reports,"sockets":probe}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_profiles_exclude_addons() {
        for m in [Profile::Base, Profile::Expansion, Profile::Sockets] {
            let config = m.modules();
            let selected = enabled(&config).unwrap();
            assert!(!selected.contains("EditorExtensions") && !selected.contains("flib"));
            assert_eq!(selected.contains("space-age"), m != Profile::Base);
            assert_eq!(selected.contains(lab::PROBE), m == Profile::Sockets);
        }
    }

    #[test]
    fn catalog_roundtrip_retains_local_diffs() {
        for s in [
            include_str!("../../resources/base.json"),
            include_str!("../../resources/rules.json"),
        ] {
            let doc = serde_json::from_str(s).unwrap();
            let encoded = encode(doc).unwrap();
            assert_eq!(
                lab::digest(&encoded),
                lab::digest(s.replace("\r\n", "\n").as_bytes())
            );
        }
    }
}
