use super::*;

#[derive(Clone, Copy)]
struct Field {
    rows: i32,
    cols: i32,
    width: i32,
    panels: i32,
    batteries: i32,
}

fn field(job: &Job, panels: i32, batteries: i32, trial: usize) -> Answer<Field> {
    let (a, b, reach) = crate::power::reach(job)?;
    let span = (a + b).min(reach as i32).max(4);
    let first = ((9 * panels + 4 * batteries).max(1) + span * span - 1) / (span * span);
    let mut best = None;
    let mut choice = None;
    for n in first..=(first * 3 + 2).min((panels + batteries).max(1)) {
        let p = (panels + n - 1) / n;
        let s = (batteries + n - 1) / n + 1;
        for w in 3..=span {
            let r = (p + w / 3 - 1) / (w / 3);
            let band = (s + w / 2 - 1) / (w / 2);
            let h = r * 3 + band * 2;
            if h > span || h < 1 {
                continue;
            }
            let ideal = ((n as f64 * h as f64 / w as f64).sqrt().round() as i32).max(1);
            let goals = [ideal, 1, n, ideal + 1, (ideal - 1).max(1)];
            for cols in goals.into_iter().map(|v| v.min(n)) {
                let rows = (n + cols - 1) / cols;
                let (x, y) = (w * cols, h * rows);
                let actual = if trial % 2 == 0 { P(x, y) } else { P(y, x) };
                let violation = job
                    .max_interface
                    .map_or(0, |v| (actual.1 - v as i32).max(0))
                    + job.max_depth.map_or(0, |v| (actual.0 - v as i32).max(0));
                let square = (x - y).abs();
                let cost = (
                    violation,
                    x * y + n * 8 + square * (1 + (trial / 2 % 3) as i32),
                    n,
                    square,
                    w,
                );
                if best.is_none_or(|cur| cost < cur) {
                    best = Some(cost);
                    choice = Some(Field {
                        rows,
                        cols,
                        width: w,
                        panels: r,
                        batteries: band,
                    });
                }
            }
        }
        if n > first + 8 && choice.is_some() {
            break;
        }
    }
    choice.ok_or("所选电杆覆盖范围不足以布置光伏与储能单元".into())
}

pub(super) fn solar(
    units: &mut Vec<Block>,
    job: &Job,
    nodes: &[&Node],
    trial: usize,
) -> Answer<()> {
    let (mut panels, mut storage) = (Vec::new(), Vec::new());
    for &node in nodes {
        let dst = if node.entity == "solar-panel" {
            &mut panels
        } else {
            &mut storage
        };
        dst.extend(std::iter::repeat_n(node, node.count as usize));
    }
    let f = field(job, panels.len() as i32, storage.len() as i32, trial)?;
    let w = f.width;
    let h = 3 * f.panels + 2 * f.batteries;
    let mut g = Block::new("node", 0);
    let count = f.rows * f.cols;
    for i in 0..count {
        let p = P(i % f.cols * w, i / f.cols * h);
        let mut area = Vec::new();
        for row in 0..f.panels {
            let y = 3 * row
                + 1
                + if row >= f.panels / 2 {
                    2 * f.batteries
                } else {
                    0
                };
            for x in 0..w / 3 {
                area.push(p + P(x * 3 + 1 + (w % 3) / 2, y));
            }
        }
        let mut banks = Vec::new();
        for y in 0..f.batteries {
            for x in 0..w / 2 {
                banks.push(p + P(x * 2 + 1, (f.panels / 2) * 3 + y * 2 + 1));
            }
        }
        let center = p + P(w / 2, h / 2);
        banks.sort_by_key(|a| a.square(center));
        let pad = banks.remove(0);
        if count > 1 && job.grid_alignment() != "strict" {
            crate::power::station(&mut g.cell.board, job, pad)?;
        }
        area.sort_by_key(|a| a.square(center));
        for (set, available) in [(&mut panels, area), (&mut storage, banks)] {
            let take = set.len().div_ceil((count - i) as usize);
            if take > available.len() {
                return Err("光伏矩阵容量不足".into());
            }
            for pos in available.into_iter().take(take) {
                put(&mut g.cell.board, set.pop().unwrap(), pos, N)?;
            }
        }
    }
    if trial % 2 == 1 {
        g.cell.board.rotate_cw();
    }
    units.push(g.finish()?);
    Ok(())
}

fn plan_steam_export(nodes: &[&Node]) -> bool {
    let produced = nodes
        .iter()
        .filter_map(|n| n.outputs_s.get("steam"))
        .sum::<f64>();
    let needed = nodes
        .iter()
        .filter_map(|n| n.inputs_s.get("steam"))
        .sum::<f64>();
    produced > needed + EPS
}

pub(super) fn steam(
    units: &mut Vec<Block>,
    job: &Job,
    nodes: &[&Node],
    intake: Option<&Node>,
    trial: usize,
) -> Answer<()> {
    let mut boilers = Vec::new();
    let mut engines = Vec::new();
    let mut heaters = Vec::new();
    for &n in nodes {
        let group = match rules::data().devices[&n.entity].kind.as_str() {
            "boiler" => &mut boilers,
            "generator" => &mut engines,
            _ => &mut heaters,
        };
        group.extend(std::iter::repeat_n(n, n.count as usize));
    }
    let columns = if boilers.is_empty() {
        let depth = if trial % 2 == 0 { 2 } else { 1 };
        engines.len().div_ceil(depth)
    } else {
        boilers.len()
    };
    if columns == 0 {
        return Err("热源缺少换热器".into());
    }
    let mut g = Block::new("node", 0);
    let mut water = false;
    let mut fuel = BTreeMap::<String, (i32, i32, f64)>::new();
    let mut engine = 0;
    // Independent boiler columns need no common header if their connected
    // turbines can convert the required flow without cross-column sharing.
    let mut offset = 0;
    let mut independent = 0.;
    for (col, n) in boilers.iter().enumerate() {
        let count = (engines.len() + col) / columns;
        let flow = engines[offset..offset + count]
            .iter()
            .map(|t| t.inputs_s["steam"] * t.capacity_s / t.rate_s)
            .sum::<f64>();
        independent += flow.min(n.outputs_s["steam"] * n.capacity_s / n.rate_s);
        offset += count;
    }
    let demand = engines
        .iter()
        .map(|n| n.inputs_s["steam"] / f64::from(n.count))
        .sum::<f64>();
    let direct = !boilers.is_empty()
        && !engines.is_empty()
        && independent + EPS >= demand
        && boilers.iter().all(|n| n.id == boilers[0].id)
        && engines.iter().all(|n| n.id == engines[0].id)
        && !plan_steam_export(nodes);
    let (left, right, reach) = crate::power::reach(job)?;
    let depth = engines.first().map_or(0, |n| dimensions(&n.entity, N).1);
    let engine_rows = engines.len().div_ceil(columns);
    let tight = columns > 1
        && (left + right) < depth * engine_rows as i32
        && reach < f64::from(depth * engine_rows as i32 + 2);
    let aisle = tight && engine_rows > 1;
    let clearance = if tight && trial % 2 == 1 && direct {
        1
    } else {
        0
    };
    let first_center = -2 - depth / 2 - i32::from(!direct) - clearance;
    let mut header = false;
    for col in 0..columns {
        let x = 3 * col as i32;
        let count = (engines.len() + col) / columns;
        if let Some(&n) = boilers.get(col) {
            let index = put(&mut g.cell.board, n, P(x, 0), N)?;
            if let Some(pump) = intake {
                let dir = if trial % 2 == 0 { E } else { W };
                if (dir == E && col + 1 == columns) || (dir == W && col == 0) {
                    let (p, _, _) = n
                        .ports(&g.cell.board.entities[index])
                        .into_iter()
                        .find(|(_, d, k)| *d == dir && pump.outputs_s.contains_key(k))
                        .ok_or("取液泵与加热器缺少相向接口")?;
                    let pump_id = put(&mut g.cell.board, pump, p, dir)?;
                    if !pump
                        .ports(&g.cell.board.entities[pump_id])
                        .iter()
                        .any(|(tile, d, _)| *tile == p.step(dir, -1) && *d == (dir ^ 2))
                    {
                        return Err("取液泵出口没有接上加热器".into());
                    }
                }
            } else if !water {
                g.cell.board.pipe(P(-2, 0), "water")?;
                water = true;
            }
            for (item, &q) in &n.inputs_s {
                if rules::utility(item) || data().is_fluid(item) {
                    continue;
                }
                let unit = q / f64::from(n.count);
                let arm = hand(job, item, unit, true)?;
                g.cell.board.add(arm, P(x, 1), S, json!({}))?;
                let row = fuel.entry(item.clone()).or_insert((x, x, 0.));
                row.1 = x;
                row.2 += unit;
            }
        }
        for j in 0..count {
            let n = engines[engine];
            let center = first_center - (depth + i32::from(aisle)) * j as i32;
            put(&mut g.cell.board, n, P(x, center), N)?;
            if aisle && j > 0 {
                g.cell.board.pipe(P(x, center + depth / 2 + 1), "steam")?;
            }
            if clearance > 0 && j == 0 {
                g.cell.board.pipe(P(x, -2), "steam")?;
            }
            engine += 1;
        }
        if !direct {
            let start = if header { x - 2 } else { x };
            for t in start..=x {
                g.cell.board.pipe(P(t, -2), "steam")?
            }
            header = true;
        }
    }
    if direct {
        // These pipes are links inside independently balanced columns.
        // There is no manifold crossing the boundary of the cell.
        let board = &mut g.cell.board;
        board.terminals.remove("steam");
        for p in board.pipes.remove("steam").into_iter().flatten() {
            for q in p.neighbors() {
                if board.get(q).is_none() {
                    board.openings.insert(q, "steam".into());
                }
            }
        }
    }
    for (k, (lo, hi, q)) in fuel {
        let pin = straight(&mut g.cell.board, &k, lo, hi, 2)?;
        g.inlet(&k, q, pin, false);
    }
    if !heaters.is_empty() {
        heat(&mut g, job, &heaters, columns as i32)?;
    }
    units.push(finish_bank(g)?);
    Ok(())
}

fn heat(g: &mut Block, job: &Job, heaters: &[&Node], columns: i32) -> Answer<()> {
    let last = 3 * (columns - 1);
    let mut high = last;
    let mut electrical = None;
    let mut spent = None;
    let mut prev = None;
    let thermal = &rules::data().power;
    let working = thermal["heat-exchanger"]["minimum"]
        .as_f64()
        .ok_or("缺少换热器最低温度")?;
    for (i, &n) in heaters.iter().enumerate() {
        let r = dimensions(&n.entity, N).1 / 2;
        let x = if heaters.len() == 1 {
            last / 2
        } else {
            (i as i32 * last / (heaters.len() as i32 - 1)).max(prev.unwrap_or(-6) + 2 * r + 2)
        };
        let y = 2 + r;
        high = high.max(x);
        prev = Some(x);
        let id = put(&mut g.cell.board, n, P(x, y), N)?;
        let (k, q) = n.inputs_s.first_key_value().ok_or("热源缺少燃料")?;
        let unit = q / f64::from(n.count);
        let ceiling = thermal[&n.entity]["maximum"]
            .as_f64()
            .ok_or("缺少热源最高温度")?;
        let temperature = (working + (ceiling - working) / 3.).floor() as i64;
        g.cell.board.entities[id].attrs["control_behavior"] = crate::heat::self_fueled::sensor();
        let mut attrs = json!({"control_behavior":crate::heat::self_fueled::control(temperature)});
        if n.entity == "nuclear-reactor" {
            attrs["override_stack_size"] = json!(1);
        }
        // A cold network depresses electric hand speed until every exchanger
        // has reached the working temperature. Size refuelling at full burn.
        let peak = unit * f64::from(n.count) * n.capacity_s / n.rate_s;
        let arm = hand(job, k, peak, true)?;
        let input = g.cell.board.add(arm, P(x - 1, y + r + 1), S, attrs)?;
        g.cell.board.wire(input, id, 1);
        let row = electrical.get_or_insert((k, x - 1, x - 1, y + r + 2, 0.));
        if row.0 != k || row.3 != y + r + 2 {
            return Err("同排热源需要相同燃料和尺寸".into());
        }
        row.2 = x - 1;
        row.4 += unit;
        if n.entity == "heating-tower" {
            if !job.inserters.contains("burner-inserter") || !data().thermal.fuels.contains_key(k) {
                return Err(format!("供热塔冷启动需要可使用 {k} 的热能机械臂"));
            }
            let ignition = ((working + temperature as f64) / 2.).ceil() as i64;
            let pilot = g.cell.board.add(
                "burner-inserter",
                P(x, y + r + 1),
                S,
                json!({"control_behavior":crate::heat::self_fueled::control(ignition)}),
            )?;
            g.cell.board.wire(pilot, id, 1);
            row.2 = x;
        }
        if let Some((item, &v)) = n.outputs_s.iter().find(|(k, _)| !rules::utility(k)) {
            let arm = hand(job, item, v / f64::from(n.count), false)?;
            if heaters.len() > 1 {
                let long = "long-handed-inserter";
                if !job.inserters.contains(long) {
                    return Err("并排核反应堆的乏燃料排需要加长机械臂".into());
                }
                g.cell.board.add(long, P(x + 1, y + r + 1), N, json!({}))?;
            } else {
                g.cell.board.add(arm, P(x + 1, y + r + 1), N, json!({}))?;
            }
            let row = spent.get_or_insert((
                item,
                x + 1,
                x + 1,
                y + r + 2 + i32::from(heaters.len() > 1),
                0.,
            ));
            row.2 = x + 1;
            row.4 += v / f64::from(n.count);
        }
    }
    for x in 0..=high {
        g.cell.board.add("heat-pipe", P(x, 1), N, json!({}))?;
    }
    if let Some(n) = heaters.iter().find(|n| n.entity == "nuclear-reactor") {
        // The fuel feeder only has power once the entire exchanger row
        // reaches working temperature, including its most distant pipe.
        let mut joules = 0.;
        let target = working + f64::from(high) + 1.;
        for e in &g.cell.board.entities {
            if let Some(spec) = thermal.get(&e.name).filter(|v| v["start"].is_number()) {
                joules += (target - spec["start"].as_f64().unwrap())
                    * spec["joules_per_degree"].as_f64().unwrap();
            }
        }
        let value = thermal["uranium-fuel-cell"]
            .as_f64()
            .ok_or("缺少燃料棒热值")?;
        let cells = (joules / (value * f64::from(n.count))).ceil().max(1.) as usize;
        if cells > data().stack("uranium-fuel-cell") {
            return Err("单堆冷启动备料超过燃料槽".into());
        }
        for e in g
            .cell
            .board
            .entities
            .iter_mut()
            .filter(|e| e.name == "nuclear-reactor")
        {
            e.attrs["items"][0]["items"]["in_inventory"][0]["count"] = json!(cells);
        }
    }
    if let Some((k, start, end, y, q)) = electrical {
        let pin = straight(&mut g.cell.board, k, start, end, y)?;
        g.inlet(k, q, pin, false);
    }
    if let Some((k, start, end, y, q)) = spent {
        straight(&mut g.cell.board, k, start, end, y)?;
        g.outlet(k, q, Pin::new(P(end, y), E));
    }
    Ok(())
}
