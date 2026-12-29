//! Three interleaved beacon rows share the pitch of the direct-transfer
//! columns. The two oil rails tap alternate gaps, leaving the third
//! liquid free to enter the open end of a converter pair.
use super::{manifold::Bank, *};

impl Bank<'_> {
    fn switch(&self, pitch: i32) -> i32 {
        (self.pairs() / 2) * 2 * pitch - pitch / 2
    }

    pub(super) fn service(&self, b: &mut Board, plan: &Plan, start: P) -> Answer<()> {
        let width = data().machines[&plan.processes[self.output].machine].size;
        let pitch = width + dimensions(BEACON, N).0;
        let y = start.1 - pitch / 2;
        let turn = start.0 + self.switch(pitch) - pitch / 2;
        let last = P(turn - 1, y);
        let mut hands = vec![];
        let mut windows = vec![];
        for x in (start.0..turn).step_by(pitch as usize) {
            let host = *b.occ.get(&P(x, start.1)).ok_or("出料带缺少生产设备")?;
            let p = P(x, y);
            let face = |q: P| b.occ.get(&q.step(S, 2)) == Some(&host);
            let points = [p, p.step(W, 1), p.step(E, 1)];
            let id = points
                .into_iter()
                .filter(|&q| face(q))
                .find_map(|q| {
                    let &i = b.occ.get(&q.step(S, 1))?;
                    let e = &b.entities[i];
                    (e.name == STACK && e.d == S && e.cargo.iter().any(|v| v == self.item))
                        .then_some(i)
                })
                .ok_or("出料带缺少机械臂")?;
            let slots = points
                .into_iter()
                .filter(|&q| {
                    let pad = q.step(S, 1);
                    face(q)
                        && b.occ.get(&pad).is_none_or(|&other| other == id)
                        && !b.reserved.contains(&pad)
                })
                .collect::<Vec<_>>();
            hands.push(id);
            windows.push(slots);
        }
        let drops = track::discharge(b, last, &windows)?;
        let moves = hands
            .into_iter()
            .zip(drops)
            .filter_map(|(id, q)| {
                let p = q.step(S, 1);
                (b.entities[id].pos != p).then_some((id, p))
            })
            .collect::<Vec<_>>();
        let unique = moves.iter().map(|m| m.1).collect::<BTreeSet<_>>();
        require(
            moves.len() == unique.len() && unique.iter().all(|p| !b.occ.contains_key(p)),
            "出料臂移位冲突",
        )?;
        crate::normalize::apply_moves(b, &moves);
        Ok(())
    }

    pub(super) fn lattice(&self, b: &mut Board, plan: &Plan, start: P, shape: &Shape) -> Answer<P> {
        let width = data().machines[&plan.processes[self.output].machine].size;
        let pitch = width + dimensions(BEACON, N).0;
        let cap = shape.nesting.is_some_and(|v| v.compact_ends);
        let paired = shape.paired_return;
        let half = pitch / 2;
        let step = width + 1;
        let period = 2 * pitch;
        let pairs = self.pairs();
        let oil = self.fluid;
        let last = pairs * period - half;
        let trim = shape.nesting.map_or(0, |v| v.overlap_columns as i32);
        let middle = self.switch(pitch);
        // Use a single pitch boundary to expose a construction site. Only
        // runs crossing this cut need a new underground decomposition.
        let extra = if shape.service_gap {
            require(
                pairs >= 2 && self.feeds.len() == 1,
                "没有可用的供电与建造间隙",
            )?;
            (dimensions("roboport", N).0 - (pitch - width)).max(0)
        } else {
            0
        };
        let at = |x, y| start + P(x + if x > middle { extra } else { 0 }, y);
        let jog = shape.side_transfer && pairs > 1;
        let top = if jog { Some(middle) } else { None };
        let bottom =
            if paired || shape.service_gap || shape.nesting.is_some_and(|s| s.align_discharge) {
                top
            } else {
                top.map(|x| x - pitch)
            };
        let mut index = 0;
        for feed in &self.feeds {
            let common = feed.fluid == oil;
            for j in 0..feed.pairs {
                let x = index * period;
                for (u, sign) in [(x, -1), (x + pitch, 1)] {
                    let inlet = cap && u == 0;
                    let tip = trim > 0 && index == pairs - 1 && sign > 0;
                    for (y, from, side) in
                        [(0, S, sign), (2 * step, N, if tip { sign } else { -sign })]
                    {
                        let p = at(u, y);
                        rows::oriented_machine(
                            b,
                            plan,
                            self.output,
                            p,
                            if paired && from == N {
                                if sign < 0 {
                                    E
                                } else {
                                    W
                                }
                            } else if inlet {
                                W
                            } else {
                                from
                            },
                            false,
                            false,
                        )
                        .ok_or("内向进液口冲突")?;
                        let hand = p.step(from, 2) + P(if inlet { 1 } else { side }, 0);
                        b.add(BULK, hand, from, json!({}))?;
                        b.tag(hand, self.material);
                        let mut drop = p.step(from, -2);
                        if let Some(x) = if from == S { top } else { bottom } {
                            if u.abs_diff(x) == half as u32 {
                                drop.0 += (u - x).signum();
                            }
                        }
                        b.add(
                            STACK,
                            drop,
                            from,
                            json!({"override_stack_size":4*shape.stack_layers.max(1)}),
                        )?;
                        b.tag(drop, self.item);
                    }
                    let u = u + i32::from(inlet);
                    let tap = if common {
                        at(u - sign, step - 2)
                    } else {
                        at(u - sign * 2, step + 1)
                    };
                    super::stepped::source(b, plan, feed.op, at(u, step), tap)?;
                }
                if !common {
                    span(
                        b,
                        feed.fluid,
                        at(x + half - 1 + i32::from(cap && index == 0), step + 1),
                        at(x + half + 1, step + 1),
                    )?;
                    b.pipe(at(x + half, step), feed.fluid)?;
                    if j > 0 {
                        landing(
                            b,
                            feed.fluid,
                            at(x + half + 1 - period, step),
                            E,
                            period - 2,
                        )?;
                    }
                }
                span(
                    b,
                    oil,
                    at(if cap && index == 0 { x + half } else { x }, 2),
                    at(x + pitch, 2),
                )?;
                b.pipe(at(x + half, 1), oil)?;
                if paired {
                    // The lower sockets face each other. A riser feeds both
                    // directly from the upper header across the converter row.
                    let tap = x + half;
                    landing(b, oil, at(tap, step - 1), S, step)?;
                    span(b, oil, at(tap - 1, 2 * step), at(tap + 1, 2 * step))?;
                }
                if index == 0 && cap {
                    for y in [0, 2 * step].into_iter().take(if paired { 1 } else { 2 }) {
                        span(b, oil, at(-half, y), at(-2, y))?;
                        b.pipe(at(-half, if y == 0 { 1 } else { y - 1 }), oil)?;
                    }
                    landing(b, oil, at(-half + 1, 1), E, pitch - 2)?;
                    if !paired {
                        landing(b, oil, at(-half, 2), S, 2 * step - 4)?;
                    }
                } else if index == 0 {
                    span(b, oil, at(-half - 1, 1), at(-half, 1))?;
                    landing(b, oil, at(-half + 1, 1), E, pitch - 2)?;
                    if !paired {
                        landing(b, oil, at(-half - 1, 2), S, 2 * step - 4)?;
                        b.pipe(at(-half - 1, 2 * step - 1), oil)?;
                    }
                } else if extra > 0 && x - half == middle {
                    track::header(b, oil, at(x + half - period, 1), at(x + half, 1))?;
                } else {
                    landing(b, oil, at(x + half + 1 - period, 1), E, period - 2)?;
                }
                index += 1;
            }
        }
        for col in 0..=pairs * 2 {
            let x = col * pitch - half;
            if cap && col == 0 {
                b.beacon(at(1 - half, step))?;
                continue;
            }
            if trim > 0 && col == 2 * pairs {
                if paired {
                    continue;
                }
                let end = last - pitch;
                let y = step * 2 - 2;
                span(b, oil, at(end, y), at(end + half, y))?;
                b.pipe(at(end, y + 1), oil)?;
                landing(b, oil, at(end + 1 - pitch, y + 1), E, pitch - 2)?;
                continue;
            }
            if (!shape.service_gap || x != middle)
                && (col % 2 == 0
                    || col / 2
                        >= self
                            .feeds
                            .iter()
                            .take_while(|v| v.fluid != oil)
                            .map(|v| v.pairs)
                            .sum::<i32>())
            {
                b.beacon(at(x, step + i32::from(paired && col % 2 == 1)))?;
            }
            b.beacon(at(x, -1))?;
            b.beacon(at(x, 2 * step + 1 + i32::from(paired && col % 2 == 1)))?;
            if !paired && col % 2 == 0 {
                let y = step * 2 - 2;
                span(
                    b,
                    oil,
                    at((x - half).max(-half), y),
                    at((x + half).min(last), y),
                )?;
                b.pipe(at(x, y + 1), oil)?;
                if col > 0 {
                    if extra > 0 && x - period == middle {
                        track::header(b, oil, at(x - period, y + 1), at(x, y + 1))?;
                    } else {
                        landing(b, oil, at(x + 1 - period, y + 1), E, period - 2)?;
                    }
                }
            }
        }
        let edge = pairs * period - 1 - trim;
        for (y, d, junction, switch) in [
            (-half, S, step, top),
            (step * 2 + half, N, step + 1, bottom),
        ] {
            let mut a = at(0, y);
            let segment = |b: &mut Board, from: P, to: P| {
                let taps = b
                    .entities
                    .iter()
                    .filter(|e| e.cargo.iter().any(|v| v == self.item))
                    .filter_map(|e| e.stroke().map(|s| s.drop.tile))
                    .filter(|p| p.1 == y + start.1 && (from.0..=to.0).contains(&p.0))
                    .map(|p| p.0 - from.0)
                    .collect();
                track::fixed(b, from, to.0 - from.0, &taps)
            };
            if let Some(x) = switch {
                let left = at(x - half, y);
                let right = at(x + half, y);
                if paired && d == N {
                    segment(b, a, left.step(W, 1))?;
                    path(b, &[left, left.step(d, 1)], E)?;
                } else if d == S && shape.nesting.is_some_and(|s| s.pocket()) {
                    path(b, &[left, left.step(d, 1)], E)?;
                } else {
                    path(b, &[a, left, left.step(d, 1)], E)?;
                }
                under(b, left.step(d, 1).step(E, 1), right.step(d, 1).step(W, 1))?;
                b.belt(right.step(d, 1), d ^ 2)?;
                a = right.step(W, 1);
            }
            if paired && d == N {
                segment(b, a, at(edge - 1, y))?;
                a = at(edge, y);
            }
            path(
                b,
                &[a, at(edge, y), at(edge, junction)],
                if d == S { E } else { N },
            )?;
        }
        Ok(at(edge, step))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_merge_prefers_reserve_on_both_incoming_belts() -> Answer<()> {
        use super::super::manifold;
        use crate::contacts::paths::Paths;
        let job = Job::parse(
            &json!({"per_min":{"rocket-fuel":14400},
            "raw":["light-oil"],"constraints":{"construction":"connected"}})
            .to_string(),
        )?;
        let plan = crate::plan::for_layout(&job)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                inserters::supply(&plan, || {
                    for side_transfer in [false, true] {
                        let shape = Shape {
                            paired_return: true,
                            service_gap: true,
                            side_transfer,
                            recessed: true,
                            stack_layers: 1,
                            ..Default::default()
                        };
                        let floor = manifold::assemble(&job, &plan, &shape)?;
                        let shortage = Paths::saturated_feeds(&floor.b, &plan);
                        assert_eq!(shortage, if side_transfer { 0 } else { 2 });
                    }
                    Ok(())
                })
            })
        })
    }

    #[test]
    fn opposed_inputs_can_share_an_exact_rate_belt_before_the_meter() -> Answer<()> {
        use super::super::manifold;
        for (rate, kind) in [
            (3600, "transport-belt"),
            (7200, "fast-transport-belt"),
            (10800, EXPRESS),
        ] {
            let job = Job::parse(
                &json!({"per_min":{"rocket-fuel":rate},
                "raw":["light-oil"],"constraints":{"construction":"connected"}})
                .to_string(),
            )?;
            let plan = crate::plan::for_layout(&job)?;
            job.inserters.scope(|| {
                job.quality.build(job.modules, || {
                    inserters::supply(&plan, || {
                        let shape = Shape {
                            paired_return: true,
                            service_gap: true,
                            recessed: true,
                            stack_layers: 1,
                            ..Default::default()
                        };
                        let b = manifold::assemble(&job, &plan, &shape)?.b;
                        let out = b.ports.iter().find(|p| p.2).ok_or("无输出")?.0;
                        assert_eq!(b.get(out.step(W, 1)).map(|e| e.name.as_str()), Some(TURBO));
                        assert_eq!(b.get(out.step(W, 2)).map(|e| e.name.as_str()), Some(kind));
                        Ok(())
                    })
                })
            })?;
        }
        Ok(())
    }

    #[test]
    fn facing_return_pairs_share_a_header_and_keep_all_drops_visible() -> Answer<()> {
        for target in [3600, 7200] {
            let job = Job::parse(
                &json!({"per_min":{"rocket-fuel":target},"raw":["light-oil"],"constraints":{"construction":"connected"}}).to_string(),
            )?;
            let plan = crate::plan::for_layout(&job)?;
            job.inserters.scope(|| {
                job.quality.build(job.modules, || {
                    inserters::supply(&plan, || {
                        let bank = (0..plan.processes.len())
                            .find_map(|step| Bank::derive(&plan, step, job.utilization))
                            .ok_or("没有直插生产排")?;
                        for (side_transfer, service_gap) in
                            [(false, false), (true, false), (false, true), (true, true)]
                        {
                            let mut b = Board::default();
                            let shape = Shape {
                                paired_return: true,
                                service_gap,
                                side_transfer,
                                recessed: true,
                                ..Default::default()
                            };
                            let end = bank.draw(&mut b, &plan, P(5, 3), &shape)?;
                            let all = b
                                .entities
                                .iter()
                                .filter(|e| e.name == STACK)
                                .filter_map(|e| e.stroke())
                                .collect::<Vec<_>>();
                            assert_eq!(all.len(), 4 * bank.pairs() as usize);
                            for arm in all {
                                assert!(b
                                    .get(arm.drop.tile)
                                    .is_some_and(|e| BeltTier::by_name(&e.name).is_some()));
                            }
                            let circuits = crate::pipeline::headers(&b)?;
                            assert_eq!(circuits.len(), 1);
                            assert!(b.pipes[bank.fluid].iter().all(|&p| b.get(p).is_some_and(
                                |e| e.name == "pipe-to-ground" || circuits[0].taps.contains(&p)
                            )));
                            assert_eq!(
                                b.tunnels
                                    .iter()
                                    .filter(|t| t.layer == 3 && t.d == S)
                                    .count(),
                                bank.pairs() as usize
                            );
                            b.check_belt_spans()?;
                            let size = P(end.0 + 2, b.bounds().1 .1);
                            fabric::check_fluids(&b, size)?;
                            if service_gap {
                                power::construction(&mut b, size, &job)?;
                                assert!(b.entities.iter().any(|e| e.name == "roboport"));
                            }
                        }
                        Ok(())
                    })
                })
            })?;
        }
        Ok(())
    }
}
