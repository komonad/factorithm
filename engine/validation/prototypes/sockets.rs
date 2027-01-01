//! Probe fluid-box membership and the engine's calculated cargo weights.
use super::{equivalent, lab, map, num, read, rows, text, version, Lab, Result};
use serde_json::{json, Value};
use std::{collections::BTreeSet, fs, path::Path};

const CONTROL: &str = include_str!("sockets.lua");

fn allowed(conditions: &Value, properties: &Value) -> Result<bool> {
    for c in rows(conditions)? {
        let Some(v) = properties
            .get(text(&c["property"])?)
            .and_then(Value::as_f64)
        else {
            return Ok(false);
        };
        if c["min"].as_f64().is_some_and(|x| v < x) || c["max"].as_f64().is_some_and(|x| v > x) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn tasks(rules: &Value) -> Result<Vec<Value>> {
    let fluids = map(&rules["fluids"])?;
    let machines = map(&rules["machines"])?;
    let surfaces = map(&rules["surfaces"])?;
    let mut jobs = Vec::new();
    for (recipe, r) in map(&rules["recipes"])? {
        if !map(&r["inputs"])?
            .keys()
            .chain(map(&r["outputs"])?.keys())
            .any(|k| fluids.contains_key(k))
        {
            continue;
        }
        for (name, m) in machines {
            let categories = rows(&m["categories"])?;
            if rows(&m["fluid_ports"])?.is_empty()
                || !rows(&r["categories"])?
                    .iter()
                    .any(|k| categories.contains(k))
            {
                continue;
            }
            // One common surface is sufficient for a recipe-machine pair.
            for props in surfaces.values() {
                if allowed(&r["surface_conditions"], props)?
                    && allowed(&m["surface_conditions"], props)?
                {
                    jobs.push(json!({"name":name,"recipe":recipe,"properties":props}));
                    break;
                }
            }
        }
    }
    Ok(jobs)
}

pub(super) fn same_probe(script: &Path, tasks: &Value, control: &str) -> bool {
    let Ok(lua) = fs::read_to_string(script.join("control.lua")) else {
        return false;
    };
    if lua.replace("\r\n", "\n").trim_end() != control.replace("\r\n", "\n").trim_end() {
        return false;
    }
    let Ok(config) = fs::read_to_string(script.join("cases.lua")) else {
        return false;
    };
    let Some(encoded) = config.trim().strip_prefix("return ") else {
        return false;
    };
    // The Lua module returns a string containing the JSON task sequence.
    serde_json::from_str::<String>(encoded)
        .and_then(|s| serde_json::from_str::<Value>(&s))
        .is_ok_and(|cached| equivalent(tasks, &cached))
}

fn results(jobs: &Value, game: &str, refresh: bool) -> Result<(Value, bool)> {
    let root = lab::job_root("sockets")?;
    let data = root.join("script-output/results.json");
    if !refresh && data.is_file() {
        let _lock = lab::lock(&root)?;
        let script = root.join("mods").join(format!("{}_0.1.0", lab::PROBE));
        if same_probe(&script, jobs, CONTROL) && version(&root.join("benchmark.log"))? == game {
            return Ok((read(&data)?, true));
        }
    }
    let env = Lab::open("sockets", lab::Profile::Sockets)?;
    let values = env.benchmark(CONTROL, jobs, 3, true)?;
    if version(&env.root.join("benchmark.log"))? != game {
        return Err("原型与管口测量的游戏版本不符，请添加 --fresh 刷新全部原型".into());
    }
    Ok((values, false))
}

fn attach(rules: &mut Value, jobs: &[Value], answer: &Value) -> Result<()> {
    let groups = rows(&answer["sockets"])?;
    if jobs.len() != groups.len() {
        return Err(format!(
            "管口结果数 {} 与任务数 {} 不符",
            groups.len(),
            jobs.len()
        ));
    }
    let mut materials = BTreeSet::new();
    for recipe in map(&rules["recipes"])?.values() {
        for side in ["inputs", "outputs"] {
            materials.extend(map(&recipe[side])?.keys());
        }
    }
    let mut cargo = json!({});
    let manifest = map(&answer["cargo"])?;
    for item in materials {
        if let Some(row) = manifest.get(item) {
            if num(&row["weight"])? <= 0. || num(&row["stack"])? <= 0. {
                return Err(format!("货物重量或堆叠量无效 {item}"));
            }
            cargo[item] = row.clone();
        }
    }
    rules["cargo"] = cargo;
    for (task, record) in jobs.iter().zip(groups) {
        let name = text(&task["name"])?;
        let recipe = text(&task["recipe"])?;
        let through = rules["machines"][name]["bidirectional_ports"].as_array();
        let mut shared = json!({});
        let mut indices = json!({});
        for flag in ["input", "output"] {
            let ports = rows(&rules["machines"][name]["fluid_ports"])?
                .iter()
                .enumerate()
                .filter(|(_, p)| p[0] == flag)
                .collect::<Vec<_>>();
            let mut sets = Vec::new();
            for fluid_box in rows(record)? {
                let mut choices = Vec::new();
                for pos in rows(fluid_box)? {
                    let [x, y, _, _, flow] = rows(pos)? else {
                        return Err(format!("无效管口坐标 {name}/{recipe}"));
                    };
                    if let Some(i) = ports
                        .iter()
                        .position(|(_, p)| equivalent(&p[2], x) && equivalent(&p[3], y))
                    {
                        let port = ports[i].0;
                        let bidirectional = through.is_some_and(|ids| ids.contains(&json!(port)));
                        if bidirectional != (flow == "input-output")
                            || !bidirectional && flow != flag
                        {
                            return Err(format!("管口流向与原型不符 {name}/{recipe} #{port}"));
                        }
                        choices.push(i);
                    }
                }
                choices.sort_unstable();
                if !choices.is_empty() {
                    sets.push(choices);
                }
            }
            // Multiple openings of the same fluid box are interchangeable.
            let order = sets.iter().map(|s| s[0]).collect::<Vec<_>>();
            if sets.iter().any(|s| s.len() > 1) {
                shared[flag] = json!(sets);
            }
            if order.iter().copied().ne(0..order.len()) {
                indices[flag] = json!(order);
            }
        }
        let r = &mut rules["recipes"][recipe];
        if !map(&shared)?.is_empty() {
            r["shared_sockets"][name] = shared;
        }
        if !map(&indices)?.is_empty() {
            r["socket_indices"][name] = indices;
        }
    }
    Ok(())
}

pub(super) fn bind(rules: &mut Value, game: &str, refresh: bool) -> Result<Value> {
    let jobs = tasks(rules)?;
    let (answer, cached) = results(&json!(jobs), game, refresh)?;
    if !equivalent(&answer["pipe_reach"], &rules["pipe_reach"]) {
        return Err(format!(
            "地下管实测端点间距 {} 与原型 {} 不符",
            answer["pipe_reach"], rules["pipe_reach"]
        ));
    }
    attach(rules, &jobs, &answer)?;
    Ok(
        json!({"tasks":jobs.len(),"cached":cached,"cargo":map(&rules["cargo"])?.len(),
        "port_pairs":answer["port_pairs"],"pipe_reach":answer["pipe_reach"]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_groups_preserve_alternatives_and_nondefault_indices() {
        let mut data = json!({
            "surfaces":{"cold":{"pressure":5},"hot":{"pressure":10}},
            "fluids":{"acid":25},
            "recipes":{"wash":{"categories":["clean"],"surface_conditions":[{"property":"pressure","min":8}],
                                "inputs":{"acid":1},"outputs":{"part":1}}},
            "machines":{"cleaner":{"categories":["clean"],"fluid_ports":[
                ["input",0,1,-1],["input",0,-1,-1],["input",0,0,-1]]}}
        });
        let jobs = tasks(&data).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0]["properties"]["pressure"], 10);
        let reply = json!({"sockets":[[[[0,-1,0,-1,"input"],[-1,-1,0,-1,"input"]]]],"cargo":{
            "unused":{"weight":2,"stack":10},"part":{"weight":5,"stack":20}
        }});
        attach(&mut data, &jobs, &reply).unwrap();
        let r = &data["recipes"]["wash"];
        assert_eq!(r["shared_sockets"]["cleaner"]["input"], json!([[1, 2]]));
        assert_eq!(r["socket_indices"]["cleaner"]["input"], json!([1]));
        assert_eq!(data["cargo"], json!({"part":{"weight":5,"stack":20}}));
        assert!(attach(&mut data, &[], &reply).is_err());
        let mut mixed = reply;
        mixed["sockets"][0][0][0][4] = json!("input-output");
        assert!(attach(&mut data, &jobs, &mixed).is_err());
        data["machines"]["cleaner"]["bidirectional_ports"] = json!([2]);
        attach(&mut data, &jobs, &mixed).unwrap();
    }
}
