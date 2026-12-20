//! A transverse row of regions has its supply and collection faces on
//! opposite long edges. Route the two faces to the west and east interfaces.
use super::collect::belt;
use super::*;

#[derive(Clone, Copy)]
struct Frame {
    length: i32,
    top: i32,
}

impl Frame {
    fn point(self, p: P) -> P {
        P(self.length - p.1, self.top + p.0)
    }

    fn project(self, mut b: Board) -> Answer<Board> {
        let removed = b.ports.iter().map(|(p, _, _)| *p).collect::<BTreeSet<_>>();
        if b.wires.iter().any(|&[i, _, j, _]| {
            removed.contains(&b.entities[i - 1].pos) || removed.contains(&b.entities[j - 1].pos)
        }) {
            return Err("分区接口接有控制电路".into());
        }
        b.remove_unwired(&removed);
        b.occ.clear();
        let mut out = Board {
            wires: b.wires,
            ..Default::default()
        };
        for mut e in b.entities {
            let P(w, h) = e.size;
            // The integer anchor of an even-sized rectangle lies on a tile edge.
            e.pos = self.point(e.pos) + P(1 - h % 2, 0);
            e.size = P(h, w);
            e.d = (e.d + 1) % 4;
            out.insert(e)?;
        }
        out.tunnels = b
            .tunnels
            .into_iter()
            .map(|t| Tunnel {
                a: self.point(t.a),
                b: self.point(t.b),
                d: (t.d + 1) % 4,
                ..t
            })
            .collect();
        for (k, points) in b.pipes {
            out.pipes.insert(
                k,
                points
                    .into_iter()
                    .filter(|p| !removed.contains(p))
                    .map(|p| self.point(p))
                    .collect(),
            );
        }
        out.faces = b
            .faces
            .into_iter()
            .map(|(p, d, k)| (self.point(p), (d + 1) % 4, k))
            .collect();
        out.openings = b
            .openings
            .into_iter()
            .map(|(p, k)| (self.point(p), k))
            .collect();
        out.tails = b
            .tails
            .into_iter()
            .map(|t| crate::discharge::Tail {
                drop: self.point(t.drop),
                forward: (t.forward + 1) % 4,
                toward: (t.toward + 1) % 4,
            })
            .collect();
        Ok(out)
    }
}

// The surface and underground edges of this one-dimensional DAG share
// endpoints. Advancing past both mouths prevents overlapping tunnel pairs.
fn connect(b: &mut Board, k: &str, start: P, end_y: i32, dir: u8, fluid: bool) -> Answer<()> {
    let delta = if dir == S {
        end_y - start.1
    } else {
        start.1 - end_y
    };
    let len = (delta + 1).max(0) as usize;
    let reach = if fluid {
        10
    } else {
        crate::inserters::tiers().primary().reach()
    } as usize;
    let layer = if fluid { 3 } else { 1 };
    let pos = |i: usize| start.step(dir, i as i32);
    let free = |i| b.get(pos(i)).is_none();
    let mut paths = vec![None; len + 1];
    paths[len] = Some((0, 0, len));
    for i in (0..len).rev() {
        if !free(i) {
            continue;
        }
        let safe = !fluid
            || [E, W].iter().all(|&d| {
                b.get(pos(i).step(d, 1)).is_none_or(|e| {
                    !matches!(e.name.as_str(), "pipe" | FLUID)
                        && (e.name != "pipe-to-ground" || e.d != (d + 2) % 4)
                })
            });
        if safe {
            paths[i] = paths[i + 1].map(|(j, c, _)| (j, c + 1, i));
        }
        for z in i + 2..=i.saturating_add(reach).min(len - 1) {
            if !free(z) {
                continue;
            }
            let Some((j, c, _)) = paths[z + 1] else {
                continue;
            };
            if (i + 1..z).all(free) {
                continue;
            }
            let candidate = (j + 1, c + 2, z);
            if paths[i].is_none_or(|v| candidate < v) {
                paths[i] = Some(candidate);
            }
        }
    }
    let mut i = 0;
    while i < len {
        let a = pos(i);
        let (_, _, z) = paths[i].ok_or_else(|| format!("{k} 在 {a:?} 无法跨过分区干线"))?;
        if z > i {
            b.underground(a, pos(z), dir, layer)?;
            b.tag(a, k);
            b.tag(pos(z), k);
        } else if fluid {
            b.pipe(a, k)?;
        } else {
            belt(b, k, a.0, a.1, dir)?;
        }
        i = z + 1;
    }
    Ok(())
}

struct Supply {
    name: String,
    taps: Vec<i32>,
    depth: i32,
    rate: f64,
}

impl Supply {
    fn trunk(&self, b: &mut Board, y: i32, count: i32, pitch: i32) -> Answer<Vec<(P, String)>> {
        let k = &self.name;
        let per = (pipeline::LIMIT / pitch).max(1);
        let zones = (count + per - 1) / per;
        if self.taps.len() != zones as usize {
            return Err(format!("{k} 供压分区数不一致"));
        }
        let mut contacts = Vec::new();
        let mut start = 1;
        let mut row = y;
        b.port(P(0, row), k, false)?;
        let width = count * pitch;
        for (index, &x) in self.taps.iter().enumerate() {
            let next = (index + 1) as i32;
            let mut end = x;
            let mut a = 0;
            let mut to = row;
            if next < zones {
                let demand = (zones - next) * per;
                let boundary = width - demand * pitch;
                let pumps = (self.rate * f64::from(demand) / f64::from(count) / pipeline::PUMP_RATE
                    - crate::plan::EPS)
                    .ceil() as i32;
                // Opposite rails allow a parallel bank to transfer the
                // unconsumed flow without connecting adjacent pressure zones.
                let room = self.taps[index + 1] - x - 1;
                if pumps > room || pumps < 1 {
                    return Err(format!("{k} 供压边界容纳不了 {pumps} 台泵"));
                }
                a = (boundary - pumps / 2).clamp(x + 1, self.taps[index + 1] - pumps);
                end = a + pumps - 1;
                let d = if row == y { N } else { S };
                to = if d == N { y - 3 } else { y };
                for px in a..=end {
                    let p = P(px, y - 1);
                    b.add("pump", p, d, json!({}))?;
                    b.tag(p, k);
                }
            }
            for px in start..=end {
                b.add("pipe", P(px, row), N, json!({}))?;
                b.tag(P(px, row), k);
            }
            contacts.push((P(x, row), k.clone()));
            row = to;
            start = a;
        }
        Ok(contacts)
    }
}

pub(super) fn layout(
    src: Board,
    size: P,
    plan: &Plan,
    loads: &Value,
    count: i32,
    pitch: i32,
    reverse: bool,
) -> Answer<(Board, P)> {
    if reverse && count != 1 {
        return Err("多分区干线需要同向供料".into());
    }
    let mut input = Vec::new();
    let mut output = Vec::new();
    let mut network = BTreeMap::<String, Vec<i32>>::new();
    for (p, k, out) in &src.ports {
        let x = size.1 - p.1;
        if *out {
            output.push((x, k.clone()))
        } else if data().is_fluid(k) {
            network.entry(k.clone()).or_default().push(x)
        } else {
            input.push((x, k.clone()))
        }
    }
    input.sort_unstable();
    output.sort_unstable();
    // Before downstream buffers fill, every upstream panel can draw at its
    // installed rate. A bank sized for mean consumption starves the last tap.
    let capacity = loads
        .as_array()
        .ok_or("缺少分区生产信息")?
        .iter()
        .filter_map(|record| Some((record["recipe"].as_str()?, record["capacity_s"].as_f64()?)))
        .collect::<BTreeMap<_, _>>();
    let mut supply = network
        .into_iter()
        .map(|(name, mut taps)| {
            taps.sort_unstable();
            let depth = src
                .entities
                .iter()
                .filter(|e| {
                    e.cargo.contains(&name) && matches!(e.name.as_str(), "pipe" | "pipe-to-ground")
                })
                .map(|e| {
                    if reverse {
                        size.0 - 1 - e.pos.0
                    } else {
                        e.pos.0
                    }
                })
                .max()
                .unwrap_or(0);
            let peak = plan
                .processes
                .iter()
                .filter_map(|op| Some(op.inputs.get(&name)? * capacity.get(op.recipe.as_str())?))
                .sum::<f64>()
                * f64::from(count);
            let rate = plan.inputs_s[&name].max(peak);
            Supply {
                name,
                taps,
                depth,
                rate,
            }
        })
        .collect::<Vec<_>>();
    supply.sort_by_key(|s| std::cmp::Reverse(s.depth));
    let stride = if count == 1 { 2 } else { 5 };
    // A single panel has empty fixture columns. The innermost turns can
    // occupy the old loaders as long as a tunnel still has a free mouth.
    let top = if count == 1 && supply.is_empty() {
        (input.len() as i32 - 1).max(0)
    } else {
        input.len() as i32 + stride * supply.len() as i32 + 1
    };
    let tail = output.len() as i32 - i32::from(count == 1 && !output.is_empty());
    let frame = Frame {
        length: size.1,
        top: if reverse { tail } else { top },
    };
    let meter = i32::from(count == 1 && output.last().is_some_and(|(x, _)| *x == size.1));
    let final_size = P(size.1 + 2 + meter, top + size.0 + tail);
    if i64::from(final_size.0) * i64::from(final_size.1) > BOARD_TILES {
        return Err("横向分区超过合并预算".into());
    }
    let mut b = frame.project(src)?;
    let y_at = |y| if reverse { final_size.1 - 1 - y } else { y };
    let dir = if reverse { N } else { S };
    let mut taps = Vec::new();
    for (i, line) in supply.iter().enumerate() {
        taps.extend(line.trunk(&mut b, y_at(top - 2 - stride * i as i32), count, pitch)?);
    }
    for (p, k) in taps {
        connect(&mut b, &k, p.step(dir, 1), y_at(top), dir, true)?;
    }
    // Monotone bends preserve port order and keep like inputs contiguous.
    for (i, (x, k)) in input.iter().rev().enumerate() {
        let y = y_at(i as i32);
        b.port(P(0, y), k, false)?;
        for px in 1..*x {
            belt(&mut b, k, px, y, E)?
        }
        belt(&mut b, k, *x, y, dir)?;
        connect(&mut b, k, P(*x, y).step(dir, 1), y_at(top), dir, false)?;
    }
    let bottom = top + size.0 - 1;
    for (i, (x, k)) in output.iter().rev().enumerate() {
        let lane = bottom + i32::from(count != 1) + i as i32;
        for py in bottom..lane {
            belt(&mut b, k, *x, y_at(py), dir)?
        }
        let y = y_at(lane);
        for px in *x..final_size.0 - 1 {
            belt(&mut b, k, px, y, E)?
        }
        b.port(P(final_size.0 - 1, y), k, true)?;
    }
    b.terminals.clear();
    Ok((b, final_size))
}
