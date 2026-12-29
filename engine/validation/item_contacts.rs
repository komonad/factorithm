//! Compare compiled contact geometry with the running game, including
//! directions that have identical tile occupancy but different output lanes.
use super::*;
use crate::board::{BeltTier, Entity};
use crate::contacts::Lane;

#[test]
#[ignore = "measures pickup tiles, drop tiles and lanes for every inserter and chute"]
fn all_inventory_drops() -> Result<()> {
    let db = data();
    let lab = Lab::new("item-contacts")?;
    let mut cases = vec![];
    let mut expected = vec![];
    for name in db.inserters.keys().chain(db.drills.keys()).chain(
        db.machines
            .iter()
            .filter_map(|(k, m)| m.vector_to_place_result.is_some().then_some(k)),
    ) {
        for d in 0..4 {
            for mirror in [false, true] {
                if mirror && !db.machines.get(name).is_some_and(|m| m.use_mirroring)
                    && !db.inserters.get(name).is_some_and(|m| m.use_mirroring)
                    && !db.drills.get(name).is_some_and(|m| m.use_mirroring) {
                    continue;
                }
                let source = Entity::new(name, P::default(), d, json!({"mirror":mirror}));
                let stroke = source.stroke();
                let end = stroke
                    .map(|s| s.drop)
                    .or_else(|| source.ejection())
                    .unwrap();
                for tier in BeltTier::ALL {
                    for flow in 0..4 {
                        for mouth in [None, Some("input"), Some("output")] {
                            let belt = if mouth.is_some() {
                                tier.underground
                            } else {
                                tier.ground
                            };
                            // A paired end may have to cross the entire machine.
                            let sign = if mouth == Some("input") { 1 } else { -1 };
                            let Some(span) = (2..=tier.reach()).find(|n| {
                                mouth.is_none()
                                    || (!source.tiles().any(|p| p == end.tile.step(flow, sign * n))
                                        && stroke.is_none_or(|s| {
                                            s.pickup.tile != end.tile.step(flow, sign * n)
                                        }))
                            }) else {
                                continue;
                            };
                            let entity = Entity::new(belt, end.tile, flow, json!({"type":mouth}));
                            let lane = match end.on_belt(&entity).unwrap() {
                                Lane::Left => 1,
                                Lane::Right => 2,
                            };
                            cases.push(json!({"source":name,"direction":d,"mirror":mirror,
                                "flow":flow,"belt":belt,"mouth":mouth,"span":span,
                                "drill":db.drills.contains_key(name),"odd":source.size.0%2!=0}));
                            let mut row = json!({"drop":[end.tile.0,end.tile.1],"lane":lane});
                            if let Some(s) = stroke {
                                row["pickup"] = json!([s.pickup.tile.0, s.pickup.tile.1]);
                            }
                            expected.push(row.clone());
                            if mouth.is_some(){continue}
                            for bend in [(flow+1)%4,(flow+3)%4] {
                                let p = end.tile.step(bend,-1);
                                if source.tiles().any(|q| q == p) || stroke.is_some_and(|s|s.pickup.tile==p) {
                                    continue;
                                }
                                let mut b=crate::board::Board::default();
                                b.add(belt,p,bend,json!({})).unwrap();
                                let lane = match end.landing(&b,&entity).unwrap(){Lane::Left=>1,Lane::Right=>2};
                                cases.push(json!({"source":name,"direction":d,"mirror":mirror,
                                    "flow":flow,"belt":belt,"bend":bend,
                                    "drill":db.drills.contains_key(name),"odd":source.size.0%2!=0}));
                                row["lane"]=json!(lane);
                                expected.push(row.clone());
                            }
                        }
                    }
                }
            }
        }
    }
    let observations = lab.benchmark(
        include_str!("lua/item_contacts.lua"),
        &json!(cases),
        601,
        true,
    )?;
    let rows = rows(&observations)?;
    assert_eq!(rows.len(), cases.len());
    for ((spec, measured), model) in cases.iter().zip(rows).zip(expected) {
        assert_eq!(*measured, model, "{spec}");
    }
    Ok(())
}

#[test]
#[ignore = "checks direct machine inventory contacts and backpressure in Factorio"]
fn chute_receivers() -> Result<()> {
    let v = Lab::new("chute-receivers")?.benchmark(
        include_str!("lua/chute_receivers.lua"),
        &json!({}),
        1201,
        true,
    )?;
    assert_eq!(rows(&v)?.len(), 152);
    for sample in rows(&v)? {
        assert_eq!(sample["on_ground"], 0, "{sample}");
        let has = |where_: &str, name: &str| {
            sample[where_].as_array().is_some_and(|v| {
                v.iter()
                    .any(|r| r["name"] == name && r["count"].as_u64() > Some(0))
            })
        };
        match text(&sample["target"])? {
            "gear" | "smelt" => assert!(integer(&sample["made"])? > 0, "{sample}"),
            "em" => assert!(has("input", "iron-plate"), "{sample}"),
            "wrong" => assert!(
                !has("input", "iron-plate") && has("inventory", "iron-plate"),
                "{sample}"
            ),
            "multi" => assert!(
                has("input", "iron-plate") && has("inventory", "copper-cable"),
                "{sample}"
            ),
            "full" => {
                assert_eq!(sample["initial"], sample["before"], "{sample}");
                assert!(
                    integer(&sample["blocked"])? > 0 && has("input", "iron-plate"),
                    "{sample}"
                );
            }
            _ => panic!("{sample}"),
        }
    }
    Ok(())
}

#[test]
fn a_chute_can_supply_a_craft_without_an_intermediate_belt() -> Result<()> {
    let job=json!({"surface":"fulgora","per_min":{"iron-stick":120},"raw":["iron-gear-wheel"],
        "recycle_overflow":true,"planner":"auto","beacons":false,"machine_modules":false,
        "quality":{"machines":"normal","inserters":"normal"},"belt_stack_size":1,
        "inserters":["fast-inserter","bulk-inserter"],"power":{"pole":"substation","quality":"normal"},
        "best_effort":false,"attempts":1,"placement":"adaptive"});
    let layout:Value=serde_json::from_str(&crate::generate(&job.to_string())?).unwrap();
    let machine=&layout["recyclers"][0];
    let [x,y]:[i32;2]=serde_json::from_value(machine["drop"].clone()).unwrap();
    let doc=crate::exchange::decode(layout["blueprint"].as_str().unwrap())?;
    let b=crate::import::read_board(&doc["blueprint"],None)?;
    assert_eq!(b.get(P(x,y)).unwrap().recipe,"iron-stick");
    assert!(layout["metrics"]["connected_supply"].as_f64().unwrap()>=1.-crate::plan::EPS);
    Ok(())
}

#[test]
#[ignore = "pulses both lanes into every ground, underground and splitter contact"]
fn conveyor_transitions() -> Result<()> {
    let mut cases = vec![];
    let mut expected = vec![];
    let number = |lane|match lane{Lane::Left=>1,Lane::Right=>2};
    for tier in BeltTier::ALL {
        for flow in 0..4 {
            for (kind,belt) in [("ground",tier.ground),("input",tier.underground),
                ("output",tier.underground),("splitter",tier.splitter)] {
                for turn in 0..4 {
                    let approach = (flow+turn)%4;
                    for anchor in ["","rear","other"] {
                        if !anchor.is_empty() && (kind!="ground" || turn%2==0) {continue}
                        let mut b=crate::board::Board::default();
                        let p=P::default();
                        let e=Entity::new(belt,p,flow,json!({"type":kind}));
                        if !anchor.is_empty() {
                            let d=if anchor=="rear"{flow}else{approach^2};
                            b.add(tier.ground,p.step(d,-1),d,json!({})).unwrap();
                        }
                        for lane in [Lane::Left,Lane::Right] {
                            cases.push(json!({"ground":tier.ground,"tunnel":tier.underground,"splitter":tier.splitter,
                                "kind":kind,"flow":flow,"approach":approach,"anchor":anchor,"lane":number(lane)}));
                            expected.push(b.entrance(&e,approach,lane).map_or(0,number));
                        }
                    }
                }
            }
        }
    }
    let v=Lab::new("conveyor-contacts")?.benchmark(include_str!("lua/belt_contacts.lua"),&json!(cases),181,true)?;
    let observed=rows(&v)?;
    assert_eq!(observed.len(),cases.len());
    for ((spec,sample),lane) in cases.iter().zip(observed).zip(expected) {
        assert_eq!(sample,&json!(lane),"{spec}");
    }
    Ok(())
}

#[test]
#[ignore = "exports and revives every inventory bar in Factorio"]
fn inventory_limits_round_trip() -> Result<()> {
    let db=data();
    let size=db.steel_chest_slots;
    let cases=(1..=size).map(|k|json!({"name":"steel-chest","limit":(k<size).then_some(k)})).collect::<Vec<_>>();
    assert!(!cases.is_empty());
    let v=Lab::new("inventory-bars")?.benchmark(include_str!("lua/chest_contacts.lua"), &json!(cases), 2,true)?;
    let seen=rows(&v)?;
    assert_eq!(seen.len(),cases.len());
    for (spec,row) in cases.iter().zip(seen) {
        let open=spec["limit"].as_u64().map_or(size,|n|n as usize);
        assert_eq!(row["name"],spec["name"]);
        assert_eq!(row["size"],size);
        assert_eq!(row["open"],open);
        assert_eq!(row["accepted"],open*db.inventory_stack("iron-plate").unwrap());
        let raw=crate::exchange::decode(text(&row["text"])?)?;
        assert_eq!(raw["blueprint"]["entities"][0]["bar"],spec["limit"]);
    }
    Ok(())
}

#[test]
#[ignore = "measures both lanes at each tier, heading, stack limit and tunnel span"]
fn loader_launches() -> Result<()> {
    let mut cases=vec![];
    let mut expected=vec![];
    for tier in BeltTier::ALL {
        for layers in 1..=4 {
            for (d,span) in (0..3).map(|d|(d,0)).chain((2..=tier.reach()).map(|n|(1,n))){
                cases.push(json!({"belt":tier.ground,"underground":tier.underground,"d":d,"span":span,"layers":layers}));
                expected.push(data().belts[tier.key].speed*240.*layers as f64*30.);
            }
        }
    }
    let v=Lab::new("loader-launches")?.benchmark(include_str!("lua/inlet_contacts.lua"),&json!(cases),2401,true)?;
    let values=rows(&v)?;
    assert_eq!(values.len(),cases.len());
    for ((spec,row),count) in cases.iter().zip(values).zip(expected){
        for lane in 0..2{
            assert!((row[lane].as_f64().unwrap()-count).abs()<=4.,"{spec} {row} {count}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "blocks and releases paired output filters and partial inventory receivers in Factorio"]
fn recycler_dispatch() -> Result<()> {
    let ticks = 360 * 60;
    let mut cases = Vec::new();
    for mirror in [false, true] {
        for name in ["arm", "empty", "small-electric-pole", "medium-electric-pole",
            "big-electric-pole", "substation", "pipe", "pipe-to-ground", "beacon", "heat-pipe",
            "lightning-rod", "lightning-collector", "stone-wall", "small-lamp", "plant"] {
            cases.push(json!({"mirror":mirror, "target":name, "reject":true}));
        }
        cases.push(json!({"mirror":mirror, "target":"plant", "reject":false}));
    }
    let v = Lab::new("recycler-dispatch")?.benchmark(
        include_str!("lua/recycler_dispatch.lua"),
        &json!({"ticks":ticks,"rows":cases}),
        ticks * 3 + 1,
        true,
    )?;
    let samples = rows(&v)?;
    assert_eq!(samples.len(), cases.len());
    let mut spills = 0;
    for (spec, periods) in cases.iter().zip(samples) {
        let periods = rows(periods)?;
        assert_eq!(periods.len(), 3);
        let normal = integer(&periods[0]["done"])?;
        let stop = integer(&periods[1]["done"])?;
        let after = integer(&periods[2]["done"])?;
        let ground = integer(&periods[2]["ground"])?;
        if spec["target"] == "empty" {
            spills += ground;
            continue;
        }
        assert_eq!(ground, 0, "{spec}");
        if spec["reject"] == false {
            assert_eq!(stop, after, "{spec}");
            continue;
        }
        assert!(normal > 0 && stop - normal < normal / 2, "{spec}");
        assert!(after - stop >= normal - 1, "{spec}");
        for phase in [&periods[0], &periods[2]] {
            assert!(integer(&phase["picked"]["advanced-circuit"])? > 0, "{spec}");
            if spec["target"] == "plant" {
                assert!(integer(&phase["delivered"])? > 0, "{spec}");
            } else {
                assert!(integer(&phase["picked"]["electronic-circuit"])? > 0, "{spec}");
            }
        }
    }
    assert!(spills > 0);
    Ok(())
}
