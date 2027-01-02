//! The base probe remains byte-stable for the reference matrix. The internal
//! fuel experiment hashes the full instrumented Lua source, including its hooks.

use super::{integer, near, num, rows, Result, CONTROL};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::OnceLock;

fn instrument() -> String {
    let src = CONTROL.to_owned();
    let hooks=[
        ("local function commission(i,spec)",format!("{}\nlocal function commission(i,spec)",include_str!("lua/self_fueled.lua"))),
        ("c.modules=c.modules+(pos.count or 1)",r#"if c.heating and c.heating.self_fueled and target.name=="heating-tower" then
            c.seed_requested=(c.seed_requested or 0)+(pos.count or 1)
          elseif c.heating and c.heating.self_fueled and target.name=="burner-inserter" then
            c.seed_requested=(c.seed_requested or 0)+(pos.count or 1)
          else
            c.modules=c.modules+(pos.count or 1)
          end"#.to_owned()),
        ("c.burners[#c.burners+1]={burner=e.burner,tower=tower}",
        "c.burners[#c.burners+1]={burner=e.burner,tower=tower}\n          supply_bind(c,e,c.burners[#c.burners])".to_owned()),
        ("h.startup_fuel=h.startup_fuel+used","h.startup_fuel=h.startup_fuel+used\n      if h.self_fueled then ref.warm_spent=ref.warm_spent+used end".to_owned()),
        ("h.fuel_used=h.fuel_used+used","h.fuel_used=h.fuel_used+used\n      if ref.run_spent then ref.run_spent=ref.run_spent+used end".to_owned()),
        ("if warming and h.ready_tick then return end",r#"if warming and h.ready_tick then return end
  -- Until the last cold node thaws, a scan cannot find a ready network.
  -- The first construction snapshot and every measurement tick stay complete.
  if warming and h.self_fueled and h.initial_c then
    if c.cold_node and c.cold_node.temperature<h.freezing_c then return end
    for _,e in ipairs(c.heat_nodes) do
      if e.temperature<h.freezing_c then c.cold_node=e return end
    end
    c.cold_node=nil
  end"#.to_owned()),
        ("local function heat_snapshot(c,start)","local function heat_snapshot(c,start)\n  supply_snapshot(c,start)".to_owned()),
    ];
    apply(src, hooks)
}

/// Keep the unseeded controller source stable for archived measurements.
fn with_ignition(src: String) -> String {
    let src = src.replace(
        "if not h.self_fueled then return end",
        "if not h.self_fueled and not h.belt_start then return end",
    );
    apply(src, [
        (r#"if c.heating and c.heating.self_fueled and target.name=="heating-tower""#,
         r#"if c.heating and (c.heating.self_fueled or c.heating.belt_start) and target.name=="heating-tower""#.into()),
        ("if h.self_fueled then ref.warm_spent=",
         "if h.self_fueled or h.belt_start then ref.warm_spent=".into()),
        ("    local filter=e.get_filter(1)",
         "    if h.belt_start then return end\n    local filter=e.get_filter(1)".into()),
    ])
}

fn with_liquids(src: String) -> String {
    apply(
        src,
        [
            (
                "local function commission(i,spec)",
                format!(
                    "{}\nlocal function commission(i,spec)",
                    include_str!("lua/liquids.lua")
                ),
            ),
            (
                "c.regulators={}",
                "bind_liquids(c)\n  c.regulators={}".into(),
            ),
            (
                "measure(c,offset)",
                "measure(c,offset)\n      track_liquids(c)".into(),
            ),
            (
                "if cfg.arm_activity then track_hands(c) end",
                "track_liquids(c)\n      if cfg.arm_activity then track_hands(c) end".into(),
            ),
            (
                "metered=#c.regulators",
                "liquid_controls=c.liquid_log,metered=#c.regulators".into(),
            ),
            (
                "out.plots[i]=plot",
                "plot.liquid_controls=c.liquid_log\n      out.plots[i]=plot".into(),
            ),
        ],
    )
}

pub(super) fn apply(
    mut src: String,
    hooks: impl IntoIterator<Item = (&'static str, String)>,
) -> String {
    for (anchor, hook) in hooks {
        assert_eq!(
            src.matches(anchor).count(),
            1,
            "ambiguous probe hook {anchor}"
        );
        src = src.replacen(anchor, &hook, 1);
    }
    src
}

fn with_quality(src: &str) -> String {
    apply(src.to_owned(), [
        (r#"      local special=is_machine(e) or e.type=="beacon" or e.type=="inserter"
      local expected=special and "legendary" or "normal""#, r#"      local grades=spec.quality or {}
      local expected="normal"
      if is_machine(e) then expected=grades.machines or "legendary"
      elseif e.type=="pump" and q~="normal" then expected=grades.machines or "legendary"
      elseif e.type=="beacon" then expected=grades.beacons or "legendary"
      elseif e.name=="heating-tower" then expected=grades.heating_towers or "normal"
      elseif e.name=="burner-inserter" and grades.burner_inserters then expected=grades.burner_inserters
      elseif e.type=="inserter" then expected=grades.inserters or "legendary" end"#.into()),
        (r#"      local prod_slots=modules and modules.get_item_count{name="productivity-module-3",quality="legendary"} or 0
      local speed_slots=modules and modules.get_item_count{name="speed-module-3",quality="legendary"} or 0"#, r#"      local grade=c.spec.quality and c.spec.quality.modules or "legendary"
      local prod_slots=modules and modules.get_item_count{name="productivity-module-3",quality=grade} or 0
      local speed_slots=modules and modules.get_item_count{name="speed-module-3",quality=grade} or 0"#.into()),
    ])
}

fn with_module_items(src: &str) -> String {
    apply(src.to_owned(), [
        (r#"      local prod_slots=modules and modules.get_item_count{name="productivity-module-3",quality=grade} or 0
      local speed_slots=modules and modules.get_item_count{name="speed-module-3",quality=grade} or 0"#,
        r#"      local ids=c.spec.module_items or {}
      local prod_slots=modules and modules.get_item_count(ids.productivity or {name="productivity-module-3",quality=grade}) or 0
      local speed_slots=modules and modules.get_item_count(ids.speed or {name="speed-module-3",quality=grade}) or 0"#.into()),
        ("          module_grades[q]=(module_grades[q] or 0)+s.count",
        r#"          module_grades[q]=(module_grades[q] or 0)+s.count
          local ids=c.spec.module_items
          if ids then
            local item=e.type=="beacon" and ids.beacon or s.name==ids.productivity.name and ids.productivity or ids.speed
            if s.name~=item.name or q~=item.quality then fail(c,"module mismatch "..detail(c,e)) end
          end"#.into()),
    ])
}

pub(crate) fn control<'a>(raw: impl IntoIterator<Item = &'a Value>) -> &'static str {
    static EXTENDED: OnceLock<String> = OnceLock::new();
    static LIQUIDS: OnceLock<String> = OnceLock::new();
    static IGNITION: [OnceLock<String>; 2] = [const { OnceLock::new() }; 2];
    static GRADED: [OnceLock<String>; 5] = [const { OnceLock::new() }; 5];
    static MODULES: [OnceLock<String>; 5] = [const { OnceLock::new() }; 5];
    static EXTENSIONS: [[[OnceLock<String>; 3]; 5]; 30] =
        [const { [const { [const { OnceLock::new() }; 3] }; 5] }; 30];
    let mut platform = false;
    let mut ground_supply = false;
    let mut meters = false;
    let mut recovery = false;
    let mut reclaim = false;
    let mut direct = false;
    let mut fuel = false;
    let mut ignition = false;
    let mut liquids = false;
    let mut graded = false;
    let mut modules = false;
    for s in raw {
        platform |= s["power"]["external"].is_object();
        ground_supply |= s["power"]["external"].is_object() && s["surface"] != "space-platform";
        meters |= s["sinks"]
            .as_array()
            .is_some_and(|v| v.iter().any(|sink| sink["belt"].is_string()));
        recovery |= s["recovery"].is_object();
        direct |= s["recovery"]["machines"]
            .as_array()
            .is_some_and(|machines| machines.iter().any(|m| m["receiver"].is_array()));
        reclaim |= s["recovery"]["machines"]
            .as_array()
            .is_some_and(|machines| machines.iter().any(|m| m["arms"].is_array()));
        liquids |= s["liquid_controls"].is_array();
        fuel |= s["heating"]["self_fueled"] == true;
        ignition |= s["heating"]["belt_start"] == true;
        modules |= s["module_items"].is_object();
        graded |= s["liquid_controls"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r["sensor"] == "pipe"))
            || s["heating"].is_object()
            || s["quality"]
                .as_object()
                .is_some_and(|q| q.values().any(|v| v != "legendary"));
    }
    let (kind, source): (usize, &str) = if ignition {
        let index = usize::from(liquids);
        (
            3 + index,
            IGNITION[index].get_or_init(|| {
                let script = with_ignition(instrument());
                if liquids {
                    with_liquids(script)
                } else {
                    script
                }
            }),
        )
    } else if liquids {
        (2, LIQUIDS.get_or_init(|| with_liquids(instrument())))
    } else if fuel {
        (1, EXTENDED.get_or_init(instrument))
    } else {
        (0, CONTROL)
    };
    let (grade, script): (usize, &str) = if graded || modules {
        let script = GRADED[kind].get_or_init(|| with_quality(source));
        if modules {
            (2, MODULES[kind].get_or_init(|| with_module_items(script)))
        } else {
            (1, script)
        }
    } else {
        (0, source)
    };
    // Three power modes and five recovery modes, including off.
    let power = usize::from(platform) + usize::from(ground_supply);
    let recycling = usize::from(recovery) + usize::from(reclaim) + 2 * usize::from(direct);
    let mask = power + 3 * recycling + 15 * usize::from(meters);
    if mask == 0 {
        return script;
    }
    EXTENSIONS[mask][kind][grade].get_or_init(|| {
        let mut src = script.to_owned();
        if meters {
            src=apply(src,[
                (r#"local belt=placed(surface,"turbo-transport-belt",tile) or placed(surface,"turbo-underground-belt",tile)"#,
                    r#"local belt=surface.find_entities_filtered{position=tile,type={"transport-belt","underground-belt"},limit=1}[1]"#.into()),
                ("t.target=spec.sinks[k].rate",r#"t.target=spec.sinks[k].rate
    t.layers=spec.sinks[k].layers
    if t.layers and t.belt.name~=spec.sinks[k].belt then fail(c,"unexpected meter tier") end"#.into()),
                ("if not t.last[id] then",r#"if t.layers and item.stack.count>t.layers then fail(c,"stack above output limit for "..t.name) end
      if not t.last[id] then"#.into()),
            ]);
        }
        if platform {
            let mut supply=include_str!("lua/platform.lua").to_owned();
            if ground_supply {
                supply=supply.replace("assert(surface.platform,", "assert(spec.surface~=\"space-platform\" or surface.platform,");
            }
            src = apply(src, [
                (r#"  if c.counts["ee-infinity-accumulator-primary-output"]~=1 then fail(c,"power source count") end"#,
                    supply),
                ("  local network=nil\n  local installed=0", "  local network=c.external and c.external.electric_network_id\n  local installed=0".to_owned()),
            ]);
        }
        if recovery {
            src = super::recovery::control(src);
            if reclaim {
                src = super::recovery::with_return_chests(src);
            }
            if direct {
                src = super::recovery::with_direct(src);
            }
        }
        src
    })
}

pub(super) fn verify(h: &Value) -> Result<()> {
    let supply = &h["supply"];
    let mut expected = BTreeMap::new();
    for row in rows(&h["ignition"])? {
        expected.insert(
            (num(&row["x"])? as i32, num(&row["y"])? as i32),
            integer(&row["count"])?,
        );
    }
    if h["seed"] != supply["requested"] || integer(&h["seed"])? == 0 {
        return Err("蓝图启动库存与实装数量不符".into());
    }
    let mut starters = BTreeMap::new();
    for row in rows(&h["ignition"])? {
        if let Some(n) = row["feeder_seed"].as_u64() {
            let arm = &row["arm"];
            starters.insert((num(&arm[0])? as i32, num(&arm[1])? as i32), n);
        }
    }
    let expected_stock = expected
        .values()
        .chain(starters.values())
        .try_fold(0u64, |sum, &v| sum.checked_add(v));
    if expected_stock != h["seed"].as_u64() {
        return Err("点火库存合计不符".into());
    }
    if !starters.is_empty() || supply.get("feeders").is_some() {
        for feed in rows(&supply["feeders"])? {
            let p = (num(&feed["x"])? as i32, num(&feed["y"])? as i32);
            if starters.remove(&p).unwrap_or(0) != integer(&feed["loaded"])? {
                return Err("点火机械臂预装量不符".into());
            }
        }
        if !starters.is_empty() {
            return Err("点火机械臂记录不完整".into());
        }
    }
    let mut consumed = 0.;
    let mut running = 0.;
    let measured = rows(&supply["ignition"])?
        .iter()
        .any(|v| v.get("run_spent").is_some());
    for row in rows(&supply["ignition"])? {
        let loaded = integer(&row["loaded"])?;
        let loc = (num(&row["x"])? as i32, num(&row["y"])? as i32);
        if expected.remove(&loc) != Some(loaded) {
            return Err("单塔预置燃料数量或位置不符".into());
        }
        let spent = num(&row["spent"])?;
        if spent + 1e-6 < loaded as f64 {
            return Err(format!("预热结束时仍在使用启动库存 {loc:?}"));
        }
        consumed += spent;
        if measured {
            let used = num(&row["run_spent"])?;
            if used < 0. {
                return Err("单塔运行耗料为负".into());
            }
            running += used;
        }
    }
    if measured && !near(running, num(&h["fuel_used"])?) {
        return Err("运行耗料与各塔合计不符".into());
    }
    if !expected.is_empty() || consumed > num(&h["startup_fuel"])? + 1e-5 {
        return Err("供热塔启动燃料记录不完整".into());
    }
    let stock = |snapshot: &Value| -> Result<f64> {
        let a = num(&snapshot["tower_stock"])?;
        let b = num(&snapshot["feeder_stock"])?;
        if a < 0. || b < 0. {
            return Err("热源库存为负".into());
        }
        Ok(a + b)
    };
    let before = &supply["start"];
    let after = &supply["finish"];
    let made = num(&after["produced"])? - num(&before["produced"])?;
    let replenished =
        stock(after)? - stock(before)? + num(&h["fuel_used"])? + num(&h["feeder_fuel"])?;
    if !near(made, num(&supply["produced"])?)
        || !near(replenished, num(&supply["replenished"])?)
        || (replenished - replenished.round()).abs() > 1e-5
    {
        return Err("厂内制燃料量与供热端库存不守恒".into());
    }
    if h["belt_start"] != true && made <= 0. {
        return Err("测量期间缺少厂内燃料生产记录".into());
    }
    if replenished < 0.5 || num(&h["fuel_used"])? <= 0. {
        return Err("测量期间缺少供热塔补料或燃烧记录".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn probe_selection_preserves_the_base_source() {
        assert_eq!(control([&json!({})]), CONTROL);
        let extended = control([&json!({"heating":{"self_fueled":true}})]);
        assert!(extended.contains("local function supply_snapshot("));
        for heated in [true, false] {
            let input =
                json!({"heating":{"self_fueled":heated},"quality":{"heating_towers":"legendary"}});
            assert!(control([&input]).contains("expected=grades.heating_towers"));
        }
        assert!(extended.contains("supply_bind(c,e,c.burners[#c.burners])"));
    }
    #[test]
    fn recovery_probes_compose_with_platform_and_quality_hooks() {
        for platform in [false, true] {
            for liquids in [false, true] {
                for graded in [false, true] {
                    let mut spec = json!({});
                    if platform {
                        spec["power"] = json!({"external":{}});
                    }
                    if liquids {
                        spec["liquid_controls"] = json!([]);
                    }
                    if graded {
                        spec["module_items"] = json!({});
                    }
                    let original = control([&spec]);
                    let script = control([&spec, &json!({"recovery":{}})]);
                    assert!(script.contains("local function recovery_tick"));
                    assert!(script.contains("not ref.recovery or ref.recovery.fixed"));
                    assert_eq!(script.contains("c.environment.external_power"), platform);
                    assert_eq!(script.contains("bind_liquids(c)"), liquids);
                    assert_eq!(script.contains("module mismatch"), graded);
                    let buffers = json!({"recovery":{"machines":[{"arms":[{}]}]}});
                    let instrumented = control([&spec, &buffers]);
                    assert!(instrumented.contains("sample_recovery_arms(r,true)"));
                    assert!(instrumented.contains("arm_counts=r.counts"));
                    assert!(!script.contains("arm_counts=r.counts"));
                    assert_eq!(control([&spec, &json!({"recovery":{}})]), script);
                    assert!(!original.contains("recovery_tick"));
                    assert_eq!(control([&spec]), original);
                    let limited =
                        crate::validation::delivery::control(instrumented, &json!("auto"));
                    let probe = crate::validation::observations::pickups;
                    assert_eq!(probe(limited.clone(), false), limited);
                    let watched = probe(limited, true);
                    assert_eq!(watched.matches("sample_pickups(c,event.tick").count(), 1);
                    assert!(watched.contains("sample_recovery_arms(r,true)"));
                    assert_eq!(watched.contains("track_liquids(c)"), liquids);
                }
            }
        }
    }
    #[test]
    fn ignition_probe_requires_real_stock_turnover_without_local_fuel_production() {
        let mut h = json!({
            "belt_start":true, "seed":8,"ignition":[{"x":4,"y":2,"count":8}],
            "startup_fuel":16.25,"fuel_used":10.75,"feeder_fuel":0.25,
            "supply":{"requested":8,"ignition":[{"x":4,"y":2,"loaded":8,"spent":16.0}],
                "start":{"produced":0,"tower_stock":6,"feeder_stock":0.5},
                "finish":{"produced":0,"tower_stock":7,"feeder_stock":0.5},
                "produced":0,"replenished":12}
        });
        verify(&h).unwrap();
        h["supply"]["ignition"][0]["run_spent"] = json!(10.75);
        verify(&h).unwrap();
        h["supply"]["ignition"][0]["run_spent"] = json!(10.25);
        assert!(verify(&h).is_err());
        h["supply"]["ignition"][0]["run_spent"] = json!(10.75);
        h["supply"]["ignition"][0]["spent"] = json!(7.9);
        assert!(verify(&h).is_err());
        h["supply"]["ignition"][0]["spent"] = json!(16.);
        h["supply"]["replenished"] = json!(0);
        assert!(verify(&h).is_err());
        let spec = json!({"heating":{"belt_start":true}});
        for liquid in [json!(null), json!([])] {
            let extra = json!({"liquid_controls":liquid});
            let source = control([&spec, &extra]);
            assert!(source.contains("if h.self_fueled or h.belt_start then ref.warm_spent="));
            assert_eq!(
                source
                    .matches("if not h.self_fueled and not h.belt_start")
                    .count(),
                2
            );
            assert!(!control([&extra]).contains("h.belt_start"));
        }
    }

    #[test]
    fn seed_is_consumed_before_steady_state() {
        let mut h = json!({"seed":6,"ignition":[{"x":-1,"y":3,"count":6}],"startup_fuel":8.5,"fuel_used":3.25,"feeder_fuel":0.25,
            "supply":{"requested":6,"ignition":[{"x":-1,"y":3,"loaded":6,"spent":8.0}],"start":{"produced":30,"tower_stock":3,"feeder_stock":0.5},
            "finish":{"produced":34,"tower_stock":3.5,"feeder_stock":0.5},"produced":4,"replenished":4}});
        verify(&h).unwrap();
        let mut primed = h.clone();
        primed["ignition"][0] = json!({"x":-1,"y":3,"count":5,"arm":[-1,1],"feeder_seed":1});
        primed["supply"]["ignition"][0]["loaded"] = json!(5);
        primed["supply"]["feeders"] = json!([{"x":-1,"y":1,"loaded":1}]);
        verify(&primed).unwrap();
        primed["supply"]["feeders"][0]["loaded"] = json!(0);
        assert!(verify(&primed).is_err());
        h["supply"]["ignition"][0]["spent"] = json!(5.95);
        assert!(verify(&h).is_err());
        h["supply"]["ignition"][0]["spent"] = json!(8.);
        h["supply"]["finish"]["tower_stock"] = json!(3.);
        assert!(verify(&h).is_err());
    }
}
