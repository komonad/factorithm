//! Split a co-located ingredient bundle into the service windows of the
//! opposed rows. A branch retains its arrival side on a shared belt.
use super::*;
use chain::Ports;
use face::PairPorts;

pub(super) struct Supplies {
    pair: [PairPorts; 2],
    join: P,
    feed: P,
    take: P,
    mix: P,
}

fn crossing(b: &mut Board, first: P, last: P, from: i32, to: i32) -> Answer<()> {
    let a = P(from, first.1);
    let z = P(to, first.1);
    require(
        first.1 == last.1 && first.0 <= from && to <= last.0,
        "原料带缺少地下通道",
    )?;
    if first.0 < from {
        straight(b, first, a.step(W, 1))?;
    }
    under(b, a, z)?;
    if to < last.0 {
        straight(b, z.step(E, 1), last)?;
    }
    Ok(())
}

fn compound(b: &mut Board, plan: &Plan, a: &Assembly, base: P, align: &Alignment) -> Answer<()> {
    let centers = (0..3 * a.groups)
        .map(|i| base.step(E, 3 * i + 1))
        .collect::<Vec<_>>();
    let hands = if align.shared_edge {
        let start = P((align.first - 4).max(1), base.1);
        let z = *centers.last().ok_or("缺少上游机器")?;
        let end = [z, z.step(W, 1), z.step(E, 1)]
            .into_iter()
            .find(|&p| b.get(p).is_none())
            .ok_or("进料带末端已占用")?;
        track::service(b, start, end, &centers)?
    } else {
        centers
    };
    for i in 0..a.groups {
        let start = base.step(E, 9 * i);
        for x in [1, 4, 7] {
            a.chain.source.place(b, plan, start + P(x, 3), N, false)?;
            short(b, hands[(3 * i + x / 3) as usize].step(S, 1), N, true)?;
        }
        for x in [1, 5] {
            a.chain
                .middle
                .place(b, plan, start + P(x + 1, 7), N, false)?;
            short(b, start + P(x, 9), S, true)?;
            long(b, start + P(x + 1, 9), N)?;
        }
        for x in [1, 3, 5, 7] {
            short(b, start + P(x, 5), N, x == 1 || x == 7)?;
        }
    }
    Ok(())
}

fn supply(b: &mut Board, plan: &Plan, a: &Assembly, corner: P, first_join:i32) -> Answer<P> {
    let fluid = a.supply.inputs::<1, 1>().ok_or("生产排的液体入口不唯一")?.1[0];
    for i in 0..a.producers {
        let x = corner.0 + 3 * i;
        let y = corner.1;
        a.supply.place(b, plan, P(x + 1, y + 4), S, false)?;
        long(b, P(x, y + 2), N)?;
        short(b, P(x + 1, y + 2), S, true)?;
        a.supply.place(b, plan, P(x + 1, y + 8), N, false)?;
        short(b, P(x, y + 10), S, false)?;
        long(b, P(x + 1, y + 10), N)?;
    }
    let end = corner.step(E, 3 * a.producers);
    span(b, fluid, corner + P(0, 6), end + P(-1, 6))?;
    path(b, &[end, end + P(0, 11), corner + P(0, 11)], W)?;
    let first=corner + P(1,12);
    let last=end + P(-2,12);
    let rate=a.shared.station.need(a.supply.product);
    let lane=inserters::belt(a.supply.product).speed(data())*0.5;
    // Before a saturated side feed, collect on both lanes of the stem.
    // Two opposite approaches let the final machines use an empty lane
    // even if the first producers discharge in bursts.
    let pivot=(0..a.producers-1).map(|i|first.step(E,3*i)).flat_map(|p|
        [p.step(E,1),p.step(E,2)]
    ).filter(|p|p.0>=first_join).min_by_key(|p|(p.distance(first).abs_diff(p.distance(last)),*p));
    let out=if let Some(p)=pivot.filter(|_|rate+EPS>=lane){
        path(b,&[first,p],S)?;
        path(b,&[last,p.step(E,1)],W)?;
        p
    }else{
        let p=last.step(E,1);
        path(b,&[first,p],S)?;
        p
    };
    Ok(out.step(S,1))
}

/// Long hands take one ingredient from a mixed line. The independent
/// return belt occupies the intervening tile and carries the product west.
fn single_face(b: &mut Board, plan: &Plan, a: &Assembly, start: P) -> Answer<P> {
    let columns = 2 * a.spools;
    let per = a.component.station.need(a.chain.source.product) / a.chain.source.yield_;
    let demand = per * a.chain.source.op.inputs[a.chain.first];
    require(
        demand <= 0.5 * inserters::belt(a.chain.first).speed(data()) + EPS
            && a.shared.station.need(a.ingredient)
                <= 0.5 * inserters::belt(a.ingredient).speed(data()) + EPS,
        "共享供料超过单侧带宽",
    )?;
    // A perpendicular side feed changes lanes. One empty column lets
    // the three-tile turn fit between the two pairs of boundary hands.
    let shift = a.component.station.need(a.chain.source.product)
        > inserters::belt(a.chain.source.product).speed(data()) * 0.5 + EPS;
    let gap = i32::from(shift);
    let middle = columns / 2;
    for i in 0..columns {
        let center = start + P(3 * i + 1 + if i >= middle { gap } else { 0 }, 4);
        a.chain.source.place(b, plan, center, N, false)?;
        let take = if shift && i == middle { 0 } else { -1 };
        let drop = if shift && i == middle - 1 { 0 } else { 1 };
        long(b, center + P(take, -2), N)?;
        short(b, center + P(drop, -2), S, true)?;
    }
    let end = start.step(E, 3 * columns - 1 + gap);
    if shift {
        let pivot = start + P(3 * middle, 1);
        path(
            b,
            &[
                end.step(S, 1),
                pivot.step(E, 1),
                pivot + P(1, 1),
                pivot + P(-1, 1),
            ],
            N,
        )?;
        straight(b, pivot, start.step(S, 1))?;
    } else {
        straight(b, end.step(S, 1), start.step(S, 1))?;
    }
    Ok(end)
}

fn mix(b: &mut Board, s: &Supplies, product: &PairPorts, a: &Assembly, rail: i32) -> Answer<()> {
    let filter = s.take + P(1, 1);
    require(filter.0 + 2 <= s.join.0, "过滤器出口与汇合处重叠")?;
    b.add(
        BeltTier::ALL[0].splitter,
        filter,
        E,
        json!({
            "filter":{"name":a.ingredient,"quality":"normal","comparator":"="},
            "output_priority":"right"
        }),
    )?;
    path(b, &[filter.step(E, 1), s.join.step(S, 1)], N)?;
    straight(b, s.join, product.mixed.step(W, 1))?;
    path(b, &[P(1, s.join.1 - 1), P(rail + 1, s.join.1 - 1)], S)?;
    straight(b, P(rail + 1, s.join.1), s.take)?;
    Ok(())
}

fn strands(b: &mut Board, plan: &Plan, a: &Assembly, start: P) -> Answer<P> {
    for i in 0..a.spools {
        let center = start.step(E, 3 * i + 1);
        for d in [N, S] {
            let edge = center.step(d, if d == N { 3 } else { 4 });
            a.chain.source.place(b, plan, edge, N, false)?;
            let p = edge.step(d ^ 2, 2);
            if d == N {
                short(b, p.step(W, 1), S, true)?;
                long(b, p.step(E, 1), N)?;
            } else {
                long(b, p.step(W, 1), N)?;
                short(b, p.step(E, 1), S, true)?;
            }
        }
    }
    let last = start.step(E, 3 * a.spools - 1);
    straight(b, last.step(S, 1), start.step(S, 1))?;
    Ok(last)
}

fn meet(b: &mut Board, outer: &PairPorts, inner: &Ports, d: u8) -> Answer<()> {
    let tip = outer.out;
    let target = P(
        tip.0 + 1 - (outer.bulk[0].0 - outer.bulk[1].0),
        inner.middle.1,
    );
    let branch = P(target.0 + 2, inner.minor.1);
    require(
        tip.0 <= target.0 && branch.1 == target.1 + if d == S { 5 } else { -5 },
        "生产排的进出料窗口错位",
    )?;
    let turn = P(branch.0, tip.1);
    path(b, &[tip.step(E, 1), turn], d)?;
    under(b, turn.step(d, 1), turn.step(d, 3))?;
    straight(b, turn.step(d, 4), branch.step(d, -1))?;
    straight(b, branch.step(W, 1), inner.minor.step(W, 1))?;
    path(
        b,
        &[P(target.0, branch.1), target, inner.middle.step(W, 1)],
        E,
    )?;
    Ok(())
}

pub(super) fn secondary(
    b: &mut Board,
    plan: &Plan,
    a: &Assembly,
    ends: &[Ports; 2],
    align: &Alignment,
    center: P,
    paired: P,
) -> Answer<Supplies> {
    let strip = center.step(W, 9 * a.groups);
    compound(b, plan, a, strip, align)?;
    let feed = strip + P(0, 10);
    let start = P(center.0 - 3 * a.producers - 1, feed.1);
    let split = P(align.strand + 1, start.1+13);
    let take = if align.side_transfer {
        single_face(b, plan, a, split)?
    } else {
        strands(b, plan, a, split)?
    };
    let first_join=take.0+if align.side_transfer{3}else{1};
    let join=supply(b,plan,a,start,first_join)?;
    let pos = |i: usize| {
        P(
            ends[i].minor.0 - align.clearance - a.component.width(),
            ends[i].source.last().unwrap().1
                + if a.chain.under_feed {
                    0
                } else if i == 0 {
                    1
                } else {
                    -1
                },
        )
    };
    let pair = [
        a.component.offset(
            b,
            plan,
            pos(0),
            false,
            i32::from(a.chain.under_feed && pos(0).0 == align.strand + 3),
        )?,
        a.component.draw(b, plan, pos(1), true)?,
    ];
    for i in 0..2 {
        meet(b, &pair[i], &ends[i], if i == 0 { S } else { N })?;
    }
    require(
        (align.side_transfer || start.0 > take.0 + 1) && paired.0 > join.0,
        "对向供料区宽度不足",
    )?;
    Ok(Supplies {
        pair,
        join,
        feed,
        take,
        mix: P(center.0 - 2, feed.1 + 1),
    })
}

fn branch(b: &mut Board, root: P, ends: &[P], jumps: &[(i32, i32)]) -> Answer<()> {
    let last = ends.last().ok_or("分支没有需求")?;
    for y in root.1..=last.1 {
        let p = P(root.0, y);
        if let Some(&(_, z)) = jumps.iter().find(|&&(a, _)| a == y) {
            under(b, p, P(p.0, z))?;
            continue;
        }
        if jumps.iter().any(|&(a, z)| y > a && y <= z) {
            continue;
        }
        if ends.iter().any(|q| q.1 - 1 == y && q != last) {
            fork(b, p.step(E, 1), S)?;
        } else {
            b.belt(p, if y == last.1 { E } else { S })?;
        }
    }
    for &q in ends {
        let x = root.0 + 1;
        straight(b, P(x, q.1), q.step(W, 1))?;
    }
    Ok(())
}

pub(super) fn distribute(
    b: &mut Board,
    plan: &Plan,
    a: &Assembly,
    align: &Alignment,
    ends: &[Ports; 2],
    product: &PairPorts,
    s: Supplies,
) -> Answer<()> {
    let x = align.first;
    let u = align.branch;
    let v = align.strand;
    let [top, bottom] = &s.pair;
    let [upper, lower] = ends;
    let shared = [top.mixed, bottom.mixed];
    let full = [top.bulk[0], top.bulk[1], bottom.bulk[1], bottom.bulk[0]];
    let raw = product.bulk[1].1 - 2;
    let secondary = upper.minor.1;
    let feeder = s.join.1;
    let line = s.feed.1;
    let top_feed = align.top;
    let input = product.bulk[0].1 + 1;
    let over = product.bulk[0].0 - 1;

    let turns = upper.source.last().unwrap().1 + 1;
    let narrow = x == 3;
    let alternate = a.chain.under_feed;
    let joined = a.chain.cut.is_some();
    let (primary, secondary_rate) = a.chain.raw();
    let merge_first = align.share_inputs
        && plan.inputs_s[a.chain.first] - primary - a.shared.station.need(a.chain.first) * 0.5
            <= inserters::belt(a.chain.first).speed(data()) + EPS;
    let merge_second = align.share_inputs
        && plan.inputs_s[a.chain.second] - secondary_rate * 0.5
            <= inserters::belt(a.chain.second).speed(data()) + EPS;
    for y in raw + i32::from(merge_first)..turns + lower.source.len() as i32 - i32::from(joined) {
        b.port(P(0, y), a.chain.first, false)?;
    }
    for y in secondary + i32::from(merge_second)..=secondary + 2 {
        b.port(P(0, y), a.chain.second, false)?;
    }
    b.port(
        P(
            0,
            if align.side_transfer {
                feeder - 1
            } else {
                input
            },
        ),
        a.ingredient,
        false,
    )?;
    b.port(P(0, line - 1), a.resource, false)?;

    // One side of the mixed feed continues to the remote row.
    path(b, &[P(1, line - 1), P(x, line - 1)], S)?;
    straight(b, P(x - 1, line), P(s.mix.0, line))?;
    straight(b, s.mix, P(u + 1, s.mix.1))?;
    let mut windows = if align.side_transfer {
        vec![(feeder - 2, feeder + 2)]
    } else {
        vec![(input - 2, input + if narrow { 3 } else { 2 })]
    };
    let mut via = vec![
        (shared[0].1 - 2, shared[0].1 + 1),
        (shared[1].1 - 1, shared[1].1 + 1),
    ];
    let mut sockets = full;
    if alternate || joined {
        windows.push((raw, turns));
        via.push((raw, turns));
        let outlet = P((v + 4).min(full[0].0 - 1), turns + 2);
        sockets[0] = outlet;
        require(outlet.0 >= v + 3, "分流器缺少折返位置")?;
        path(b, &[outlet, P(outlet.0, full[0].1), full[0].step(W, 1)], E)?;
    }
    branch(b, P(u, s.mix.1), &shared, &windows)?;
    branch(b, P(v, feeder + 1), &sockets, &via)?;

    let y = feeder + 1;
    let main = (x - 4).max(1);
    if merge_first {
        fork(b, P(1, raw + 1), E)?;
        straight(b, P(2, raw), P(2, y + 1))?;
    } else {
        path(b, &[P(1, raw), P(main, raw), P(main, y + 1)], N)?;
    }
    fork(b, P(main + 1, y), N)?;
    if align.side_transfer {
        mix(b, &s, product, a, main)?;
        under(b, P(main, feeder), P(main, feeder - 4))?;
        straight(b, P(main, feeder - 5), P(main, line + 3))?;
    } else {
        // A single turn joins the other two low-volume inputs on opposite lanes.
        crossing(b, P(1, input), P(s.take.0, input), x - 1, x + 1)?;
        let neck = s.take.0 + 1;
        let bottom_turn = raw - 1;
        path(
            b,
            &[
                P(neck, input),
                P(neck, bottom_turn),
                P(s.join.0, bottom_turn),
            ],
            N,
        )?;
        straight(b, P(s.join.0, bottom_turn - 1), s.join.step(S, 1))?;
        straight(b, s.join.step(W, 1), product.mixed.step(W, 1))?;

        crossing(b, P(main + 1, feeder), s.take, (main + 2).max(x - 1), v)?;
        straight(b, P(main, feeder), P(main, input + 4))?;
        under(b, P(main, input + 3), P(main, input - 1))?;
        straight(b, P(main, input - 2), P(main, line + 3))?;
    }
    under(b, P(main, line + 2), P(main, line - 3))?;
    if align.shared_edge {
        straight(b, P(main, line - 4), P(main, top_feed + 1))?;
    } else {
        path(
            b,
            &[P(main, line - 4), P(main, top_feed), P(s.mix.0, top_feed)],
            E,
        )?;
    }

    for (i, p) in [P(over, raw + 1), product.bulk[1]]
        .into_iter()
        .chain(
            upper
                .source
                .iter()
                .copied()
                .take(if alternate { 1 } else { 2 }),
        )
        .enumerate()
    {
        let y = raw + 1 + i as i32;
        require(p.1 == y, "原料窗口没有对齐")?;
        let start = P(if merge_first && i == 0 { 2 } else { 1 }, y);
        if joined && i < 2 {
            crossing(b, start, p.step(W, 1), x - 1, x + 1)?;
        } else if alternate || joined {
            let entry = if joined && y == turns - 1 { x } else { start.0 };
            straight(b, P(entry, y), p.step(W, 1))?;
        } else {
            crossing(b, start, p.step(W, 1), u - 1, v + 3)?;
        }
    }
    let turn = product.bulk[0].1;
    straight(b, P(over, raw + 1), P(over, feeder + 2))?;
    under(b, P(over, feeder + 1), P(over, turn + 2))?;
    path(b, &[P(over, turn + 1), P(over, turn)], E)?;
    let drop = |b: &mut Board, raw_y: i32, lane: i32, end: i32| -> Answer<()> {
        if joined {
            if lane == 2 {
                path(
                    b,
                    &[
                        P(3, turns),
                        P(3, turns + 1),
                        P(2, turns + 1),
                        P(2, secondary - 2),
                    ],
                    S,
                )?;
            } else {
                straight(b, P(1, turns), P(1, secondary - 2))?;
            }
        } else {
            path(b, &[P(1, raw_y), P(lane, raw_y), P(lane, secondary - 2)], S)?;
        }
        under(b, P(lane, secondary - 1), P(lane, secondary + 3))?;
        path(b, &[P(lane, secondary + 4), P(lane, end)], E)
    };
    let shoulder = |b: &mut Board, from: P, p: P, d: u8| -> Answer<()> {
        let col = if d == N {
            top.bulk[0].0 + a.component.width()
        } else {
            bottom.bulk[0].0 + a.component.width()
        };
        let turn = P(col, from.1);
        track::cross(b, from, turn.step(W, 1), E)?;
        path(b, &[turn, turn.step(d, 1), p.step(W, 1)], E)
    };
    if joined {
        fork(b, P(2, turns), E)?;
        b.belt(P(1, turns - 1), E)?;
    }
    if alternate {
        let bend = P(sockets[0].0 - 2, upper.source[1].1);
        path(
            b,
            &[P(if joined { x } else { 1 }, bend.1), bend, bend.step(S, 1)],
            E,
        )?;
        shoulder(b, bend + P(1, 1), upper.source[1], N)?;
    }
    for (index, p) in lower.source.iter().rev().enumerate() {
        let y = turns + index as i32;
        let lane = if narrow { 2 } else { x - 2 } - index as i32;
        let last = p.1 - i32::from(alternate && index == 0);
        if narrow {
            drop(b, y, lane, last)?;
        } else {
            path(b, &[P(1, y), P(lane, y), P(lane, last)], E)?;
        }
        if alternate && index == 0 {
            shoulder(b, P(lane + 1, last), *p, S)?;
        } else {
            straight(b, P(lane + 1, last), p.step(W, 1))?;
        }
    }
    if merge_second {
        fork(b, P(1, secondary + 1), E)?;
    }
    for y in secondary..=secondary + 2 {
        if merge_second && y != secondary + 2 {
            straight(b, P(2, y), P(x - 1, y))?;
        } else if narrow {
            straight(b, P(1, y), P(x - 1, y))?;
        } else {
            under(b, P(1, y), P(x - 1, y))?;
        }
    }
    let back = if joined { 2 } else { 0 };
    straight(b, P(x, secondary), P(x, turns + 1 + back))?;
    under(b, P(x, turns + back), P(x, raw + back))?;
    if joined {
        straight(b, P(x, raw + 1), P(x, raw))?;
    }
    let port = input + 2;
    if narrow {
        straight(b, P(x, raw - 1), P(x, feeder + 2))?;
        under(b, P(x, feeder + 1), P(x, port + 1))?;
    } else {
        straight(b, P(x, raw - 1), P(x, port + 1))?;
    }
    if align.side_transfer {
        b.belt(P(x, port), N)?;
    } else {
        fork(b, P(x + 1, port), N)?;
        straight(b, P(x + 1, port - 1), P(v, port - 1))?;
    }
    straight(b, P(x, port - 1), P(x, line + 1))?;
    for y in secondary + 1..=secondary + 2 {
        if !narrow {
            b.belt(P(x, y), E)?;
        }
        under(b, P(u - 1, y), P(v + 2, y))?;
    }
    let end = bottom.out.0;
    let rise = P(v + 3, secondary + 1);
    path(b, &[rise, rise.step(N, 1), P(end, secondary)], E)?;
    straight(b, P(v + 3, secondary + 2), P(end, secondary + 2))?;
    Ok(())
}
