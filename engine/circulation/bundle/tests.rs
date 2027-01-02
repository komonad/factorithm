use super::*;

const CONFIG: &str = include_str!("../../../examples/planet-aquilo-narrow.json");

fn half_plan(job: &Job) -> Answer<Plan> {
    let mut plan = crate::plan::for_layout(job)?;
    let panels = rows::partitions(&Cycle::match_graph(&plan, job).unwrap())?;
    assert_eq!(panels, 2);
    for op in &mut plan.processes {
        op.runs_s /= panels as f64;
    }
    Ok(plan)
}

#[test]
fn contact_capacity_tracks_each_furnace_row_and_half_load() -> Answer<()> {
    let mut input: Value = serde_json::from_str(CONFIG).unwrap();
    let mut columns = Vec::new();
    for _ in 0..2 {
        let job = Job::parse(&input.to_string())?;
        let plan = half_plan(&job)?;
        let c = Cycle::match_graph(&plan, &job).unwrap();
        let template = Frame::new(&c, 2, &job, 2)?;
        assert!(eligible(&c, &template));
        let candidates = section::layouts(&c, &template)?;
        assert!(candidates.len() >= 2);
        let first = &candidates[0];
        let f = &first.f;
        assert!(candidates.iter().any(|other| other.f.supply != f.supply));
        for shape in &candidates {
            let mut occupied = Board::default();
            for sign in [-1, 1] {
                let pin = bank(&mut occupied, &c, shape, sign, 2)?;
                assert!(occupied.get(pin.before()).is_none());
            }
            assert!(occupied
                .faces
                .iter()
                .all(|(p, d, _)| occupied.get(p.step(*d, 1)).is_none_or(|e| e.name != BEACON)));
        }
        columns.push(f.count);
        let mut board = Board::default();
        bank(&mut board, &c, first, 1, 2)?;
        for y in [
            first.refine - first.furnace_offset,
            first.refine + first.furnace_offset,
        ] {
            let available = (0..f.furnaces)
                .map(|i| {
                    let center = P(f.supply + first.furnace_pitch * i, f.mid + y);
                    let e = board.get(center).unwrap();
                    assert_eq!(e.recipe, c.smelt.recipe);
                    c.smelt.capacity(reach(&board, center, e.size.0))
                })
                .sum::<f64>();
            assert!(available + EPS >= c.smelt.runs_s / 2. * 1.05);
        }
        let q = input["per_min"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        *q = json!(q.as_u64().unwrap() * 3 / 4);
    }
    assert!(columns[1] < columns[0]);
    Ok(())
}

#[test]
fn infeasible_shared_section_leaves_the_board_free_for_independent_rows() -> Answer<()> {
    let mut job = Job::parse(CONFIG)?;
    job.max_interface = Some(1);
    job.best_effort = false;
    let plan = crate::plan::for_layout(&job)?;
    let half = half_plan(&job)?;
    let c = Cycle::match_graph(&half, &job).unwrap();
    let template = Frame::new(&c, 2, &job, 2)?;
    let mut board = Board::default();
    assert_eq!(try_place(&mut board, &c, &template, &plan, 2)?, None);
    assert!(board.entities.is_empty());
    Ok(())
}

#[test]
fn a_soft_interface_limit_keeps_competing_footprints_available() -> Answer<()> {
    let mut job = Job::parse(CONFIG)?;
    job.constraints.remove("max_interface_width");
    job.max_interface = None;
    job.best_effort = true;
    let plan = half_plan(&job)?;
    let c = Cycle::match_graph(&plan, &job).unwrap();
    let template = Frame::new(&c, 0, &job, 2)?;
    let stacked = template.extent()?;
    assert!(precedes_stack(&c, &template, stacked, 0));
    let profile = section::profiles(&c, &template).remove(0);
    let size = section::layouts(&c, &profile)?[0].f.size();
    assert!(size.1 < stacked.1);
    job.max_interface = Some(size.1 - 3);
    let c = Cycle::match_graph(&plan, &job).unwrap();
    assert_eq!(section::layouts(&c, &profile)?[0].f.size(), size);
    assert!(crate::search::span_rank(&job, size) < crate::search::span_rank(&job, stacked));
    job.best_effort = false;
    let c = Cycle::match_graph(&plan, &job).unwrap();
    assert!(section::layouts(&c, &profile).is_err());
    Ok(())
}

#[test]
fn direct_recycling_rotates_and_rejects_incompatible_flows_atomically() -> Answer<()> {
    let job = Job::parse(CONFIG)?;
    let plan = half_plan(&job)?;
    let c = Cycle::match_graph(&plan, &job).unwrap();
    let origin = P(4, -7);
    let mut producer = Board::default();
    producer.machine(c.fuel, origin, N)?;
    for face in [N, E, S, W] {
        for along in [(face + 1) % 4, (face + 3) % 4] {
            let options =
                crate::recovery::direct(&producer, origin, face, along, c.combustible, 100., &job)?;
            assert!(options.len() > 1);
            for b in options {
                let arms = b
                    .entities
                    .iter()
                    .filter(|e| e.name == BULK)
                    .collect::<Vec<_>>();
                assert_eq!(arms.len(), 2);
                for e in arms {
                    assert_eq!(b.get(e.pos.step(e.d, 1)).unwrap().pos, origin);
                    assert_eq!(b.get(e.pos.step(e.d, -1)).unwrap().name, "recycler");
                }
                assert_eq!(
                    b.entities.iter().filter(|e| e.name == "recycler").count(),
                    2
                );
            }
        }
    }
    for (along, item, qty) in [
        (S, c.combustible, 1.),
        (E, "rocket-fuel", 1.),
        (E, c.combustible, f64::NAN),
        (E, c.combustible, 1000.),
    ] {
        assert!(crate::recovery::direct(&producer, origin, N, along, item, qty, &job).is_err());
        assert_eq!(producer.entities.len(), 1);
    }
    Ok(())
}

#[test]
fn cooler_count_tracks_the_covered_capacity_of_each_product_row() -> Answer<()> {
    let job = Job::parse(CONFIG)?;
    let mut plan = half_plan(&job)?;
    let shape = |p: &Plan| -> Answer<Frame> {
        let c = Cycle::match_graph(p, &job).unwrap();
        let f = Frame::new(&c, 2, &job, 2)?;
        Ok(section::layouts(&c, &f)?.remove(0).f)
    };
    let compact = shape(&plan)?;
    assert!(compact.inlet_cooling);
    let c = Cycle::match_graph(&plan, &job).unwrap();
    let mut slice = Board::default();
    strip::fold::product(&mut slice, &c, &compact, 0, 1)?;
    let coolers: Vec<_> = slice
        .entities
        .iter()
        .filter(|e| e.recipe == c.cooling.recipe)
        .map(|e| c.cooling.capacity(reach(&slice, e.pos, e.size.0)))
        .collect();
    assert_eq!(coolers.len(), 2);
    assert!(coolers.iter().all(|&r| 2. * r + EPS >= c.cooling.runs_s));

    let recipe = c.cooling.recipe.clone();
    let weak = coolers.into_iter().reduce(f64::min).unwrap();
    let cooler = plan
        .processes
        .iter_mut()
        .find(|op| op.recipe == recipe)
        .unwrap();
    cooler.runs_s = 2. * weak + 1.;
    let split = shape(&plan)?;
    assert!(!split.inlet_cooling);
    assert_eq!(split.count, compact.count);
    assert!(split.size().0 > compact.size().0);
    Ok(())
}

#[test]
fn partially_loaded_belts_admit_both_cooling_topologies() -> Answer<()> {
    let mut job = Job::parse(CONFIG)?;
    let mut plan = half_plan(&job)?;
    for op in &mut plan.processes {
        op.runs_s *= 0.75;
    }
    let c = Cycle::match_graph(&plan, &job).unwrap();
    let base = Frame::new(&c, 0, &job, 2)?;
    assert!(!base.buffered);
    let profiles = section::profiles(&c, &base);
    for inlet_only in [true, false] {
        let f = profiles
            .iter()
            .find(|f| f.inlet_cooling == inlet_only)
            .unwrap();
        let layout = section::layouts(&c, f)?.remove(0);
        assert_eq!(layout.f.inlet_cooling, inlet_only);
        let mut b = Board::default();
        strip::fold::product(&mut b, &c, &layout.f, layout.inner, 1)?;
        let coolers = b
            .entities
            .iter()
            .filter(|e| e.recipe == c.cooling.recipe)
            .count();
        assert_eq!(coolers, if inlet_only { 2 } else { 4 });
    }
    job.discharge = "straight".to_owned();
    let c = Cycle::match_graph(&plan, &job).unwrap();
    let straight = section::profiles(&c, &Frame::new(&c, 0, &job, 2)?);
    assert!(!straight.is_empty() && straight.iter().all(|f| !f.inlet_cooling));
    Ok(())
}

#[test]
fn heating_tower_quality_changes_supply_density_without_moving_the_products() -> Answer<()> {
    let job = Job::parse(CONFIG)?;
    let plan = half_plan(&job)?;
    let c = Cycle::match_graph(&plan, &job).unwrap();
    let frame = Frame::new(&c, 2, &job, 2)?;
    let l = section::layouts(&c, &frame)?.remove(0);
    let mut base = Board::default();
    start::reserve(&mut base, l.f.mid, &job)?;
    for sign in [-1, 1] {
        strip::fold::product(&mut base, &c, &l.f, l.inner, sign)?;
        bank(&mut base, &c, &l, sign, 2)?;
    }
    let count = |grade, trial| -> Answer<usize> {
        let mut b = base.clone();
        let mut q = job.quality;
        q.heating_towers = grade;
        q.build(job.modules, || heaters(&mut b, &c, &l, trial))?;
        Ok(b.entities.iter().filter(|e| e.name == TOWER).count())
    };
    use crate::quality::Grade::{Legendary, Normal};
    let minimum = count(Legendary, 6)?;
    assert!(count(Normal, 6)? > minimum);
    assert!(count(Legendary, 2)? > minimum);
    Ok(())
}

#[test]
fn narrow_recovery_keeps_both_heated_outputs_and_building_coverage() -> Answer<()> {
    let job = Job::parse(CONFIG)?;
    let plan = crate::plan::for_layout(&job)?;
    let candidate = synthesize(&job, &plan, 2)?;
    let c = Cycle::match_graph(&plan, &job).unwrap();
    let b = &candidate.b;
    assert_eq!(candidate.heating["self_fueled"], true);
    let heating = &candidate.heating;
    assert_eq!(heating["networks"], 1);
    let burners = heating["ignition"].as_array().unwrap();
    assert_eq!(heating["seed"], 100 * burners.len());
    assert!(burners
        .iter()
        .all(|p| p["count"] == 100 && p["network"] == 0));
    assert!(heating["watts"].as_f64().unwrap() < heating["capacity_watts"].as_f64().unwrap());
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(&crate::heat::self_fueled::inspect(b)?, heating);
    assert_eq!(candidate.metrics["construction_missing"], 0);
    assert!(candidate.metrics["roboports"].as_u64().unwrap() > 0);
    assert!(
        candidate.metrics["interface_width"].as_i64().unwrap() <= job.max_interface.unwrap() as i64
    );
    assert_eq!(b.ports.iter().filter(|(_, _, out)| *out).count(), 2);
    assert_eq!(
        b.entities
            .iter()
            .filter(|e| e.recipe == c.refining.recipe)
            .count(),
        2
    );
    let transfers = b
        .entities
        .iter()
        .filter(|e| {
            e.name == BULK
                && b.get(e.pos.step(e.d, 1))
                    .is_some_and(|source| source.recipe == c.fuel.recipe)
                && b.get(e.pos.step(e.d, -1))
                    .is_some_and(|sink| sink.name == "recycler")
        })
        .count();
    assert_eq!(transfers, 2);
    Ok(())
}

#[test]
fn the_inlet_history_distinguishes_relative_obstacles_and_phases() -> Answer<()> {
    let job = Job::parse(CONFIG)?;
    let plan = half_plan(&job)?;
    let c = Cycle::match_graph(&plan, &job).unwrap();
    let frame = Frame::new(&c, 0, &job, 2)?;
    let mut l = section::layouts(&c, &frame)?.remove(0);
    let mut b = Board::default();
    let mut history = History::default();
    let conflict = |mid| crate::fabric::Conflict::Capacity(vec![P(3, mid + 1)]);
    assert!(!history.repeated(&b, &l, 0, conflict(l.f.mid)));
    l.f.mid += 1;
    assert!(history.repeated(&b, &l, 0, conflict(l.f.mid)));
    l.inner += 1;
    assert!(!history.repeated(&b, &l, 0, conflict(l.f.mid)));
    l.refine += 1;
    assert!(!history.repeated(&b, &l, 0, conflict(l.f.mid)));
    assert!(!history.repeated(&b, &l, 1, conflict(l.f.mid)));
    b.belt(P(2, l.f.mid + 1), E)?;
    assert!(!history.repeated(&b, &l, 0, conflict(l.f.mid)));
    Ok(())
}

#[test]
fn shared_pickups_need_service_time_for_both_ingredients() -> Answer<()> {
    let job = Job::parse(CONFIG)?;
    let mut plan = half_plan(&job)?;
    let c = Cycle::match_graph(&plan, &job).unwrap();
    let frame = Frame::new(&c, 0, &job, 2)?;
    let choices = section::profiles(&c, &frame);
    let mixed = choices
        .iter()
        .find(|p| p.feed_edge.iter().all(Option::is_some))
        .unwrap();
    let filtered = choices
        .iter()
        .find(|p| p.feed_edge.iter().all(Option::is_none))
        .unwrap();
    let draw = |f: &Frame| -> Answer<(usize, i32)> {
        let l = section::layouts(&c, f)?.remove(0);
        let mut b = Board::default();
        strip::fold::product(&mut b, &c, &l.f, l.inner, 1)?;
        let mut n = 0;
        for e in b.entities.iter().filter(|e| e.name.ends_with("inserter")) {
            if b.get(e.pos.step(e.d, -1))
                .is_some_and(|dst| dst.recipe == c.product.recipe)
            {
                assert!(b
                    .get(e.pos.step(e.d, 1))
                    .is_some_and(|src| src.name.ends_with("-belt")));
                n += 1;
            }
        }
        Ok((n, l.f.size().1))
    };
    let compact = draw(mixed)?;
    let separate = draw(filtered)?;
    assert_eq!(2 * compact.0, separate.0);
    assert!(compact.1 < separate.1);
    let recipe = c.product.recipe.clone();
    let material = solid(c.smelt)?.to_string();
    let op = plan
        .processes
        .iter_mut()
        .find(|op| op.recipe == recipe)
        .unwrap();
    *op.inputs.get_mut(&material).unwrap() += data().belt_rate(&material) * 2.;
    let c = Cycle::match_graph(&plan, &job).unwrap();
    assert!(section::shared_edge(&c, dimensions(&c.product.machine, N).0 + 1).is_none());
    Ok(())
}
