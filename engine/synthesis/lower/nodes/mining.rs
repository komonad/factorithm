use super::*;

pub(super) fn pumps(units: &mut Vec<Block>, n: &Node) -> Answer<()> {
    let fluid = n.outputs_s.keys().next().ok_or("近海泵缺少流体")?;
    let mut g = Block::new("node", 0);
    let pitch = rules::data().devices[&n.entity].pitch();
    for i in 0..n.count as i32 {
        let p = P(pitch * i, 0);
        put(&mut g.cell.board, n, p, N)?;
        g.cell.board.pipe(p.step(S, 1), fluid)?;
        if i > 0 {
            for gap in 1..pitch {
                g.cell.board.pipe(p + P(-gap, 1), fluid)?;
            }
        }
    }
    units.push(g.finish()?);
    Ok(())
}

pub(super) fn drills(units: &mut Vec<Block>, job: &Job, n: &Node, trial: usize) -> Answer<()> {
    let (k, &amount) = n.outputs_s.first_key_value().ok_or("矿机缺少产物")?;
    let size = dimensions(&n.entity, N);
    if data().is_fluid(k) {
        for _ in 0..n.count {
            let mut g = Block::new("node", 0);
            put(&mut g.cell.board, n, P(0, 0), N)?;
            g.cell.board.pipe(P(1, -2), k)?;
            units.push(g.finish()?);
        }
        return Ok(());
    }
    let unit = amount / f64::from(n.count);
    let lane = job
        .effective_belts()
        .output
        .rate(data(), k)
        .min(data().belt_rate(k))
        / 2.;
    // A mining drill deposits single items. Belt stack research cannot raise
    // the rate of a direct mining lane.
    let lane = lane / (job.effective_belts().output.layers(data(), k) as f64);
    let per_side = ((lane + EPS) / unit).floor() as usize;
    if per_side == 0 {
        return Err(format!("{k} 的单台产出超过一条车道"));
    }
    let burner = rules::data().devices[&n.entity].burner;
    let sides = if burner || trial % 3 == 2 { 1 } else { 2 };
    let count = n.count as usize;
    let pitch = if trial % 3 == 0 {
        count.div_ceil(sides)
    } else {
        ((count as f64).sqrt().ceil() as usize).max(1)
    };
    let max = sides * per_side.min(pitch);
    let groups = count.div_ceil(max);
    for i in 0..groups {
        let m = (count + i) / groups;
        let mut g = Block::new("node", 0);
        let mut first = i32::MAX;
        let mut last = i32::MIN;
        let mut centers = Vec::new();
        for j in 0..m {
            let x = (j / sides) as i32 * size.0;
            let d = if j % sides == 0 { N } else { S };
            let y = if d == N {
                1 + size.1 / 2
            } else {
                -size.1.div_euclid(2) - 1
            };
            let p = P(x, y);
            let id = put(&mut g.cell.board, n, p, d)?;
            let drop = g.cell.board.entities[id]
                .ejection()
                .ok_or("矿机缺少出料方向")?
                .tile;
            if drop.1 != 0 {
                return Err(format!("矿机出料未落在收集带 {drop:?}"));
            }
            first = first.min(drop.0);
            last = last.max(drop.0);
            centers.push((p, d));
        }
        straight(&mut g.cell.board, k, first, last, 0)?;
        g.outlet(k, unit * m as f64, Pin::new(P(last, 0), E));
        for (item, &q) in &n.inputs_s {
            if data().is_fluid(item) {
                // Adjacent drill sockets form a through connection in each bank.
                for &(p, d) in centers.iter().take(sides) {
                    let shift = if n.entity == "big-mining-drill" {
                        if d == N {
                            -1
                        } else {
                            1
                        }
                    } else {
                        0
                    };
                    g.cell.board.pipe(p + P(-size.0 / 2 - 1, shift), item)?;
                }
            } else {
                let y = size.1 + 2;
                let pin = straight(&mut g.cell.board, item, 0, centers.last().unwrap().0 .0, y)?;
                let arm = hand(job, item, q / f64::from(n.count), true)?;
                for &(p, _) in &centers {
                    g.cell.board.add(arm, P(p.0, y - 1), S, json!({}))?;
                }
                g.inlet(item, q * m as f64 / f64::from(n.count), pin, false);
            }
        }
        units.push(g.finish()?);
    }
    Ok(())
}
