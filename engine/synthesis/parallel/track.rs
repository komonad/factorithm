//! Cheapest legal tiling of a straight track through reserved machine
//! contacts. An occupied tile can be hidden only between two visible mouths.
use super::*;

/// Choose the pivots before another track tunnels through the row. Each
/// service window belongs to one machine and ends at the last fed tile.
pub(super) fn pivots(b:&Board,centers:&[P],first:i32,last:i32)->Answer<Vec<P>>{
    let mut windows=Vec::new();
    for &center in centers{
        let options=[center,center.step(W,1),center.step(E,1)].into_iter().filter(|p|
            (first..=last).contains(&p.0) && b.get(*p).is_none() && !b.reserved.contains(p)
        ).collect::<Vec<_>>();
        require(!options.is_empty(),"供料排没有可用抓取窗口")?;
        windows.push(options);
    }
    Ok(if windows.is_empty() {vec![]} else {inserters::adjacent(&windows)})
}

pub(super) fn cross(b: &mut Board, from: P, to: P, d: u8) -> Answer<()> {
    route(b, from, to, d, &[])
}

/// Windows are ordered along the run. A span can hide a free tile only
/// when every hand touching that tile retains another visible contact.
pub(super) fn service(b: &mut Board, from: P, to: P, windows: &[P]) -> Answer<Vec<P>> {
    let slots = windows
        .iter()
        .map(|&p| vec![p, p.step(W, 1), p.step(E, 1)])
        .collect::<Vec<_>>();
    let (run, drops) = pickup_run(b, from, to, &slots)?;
    build_run(b, run)?;
    Ok(drops)
}

type Track = Vec<(P, P, u8)>;

fn pickup_run(b: &Board, from: P, to: P, windows: &[Vec<P>]) -> Answer<(Track, Vec<P>)> {
    let mut intervals = Vec::with_capacity(windows.len());
    for slots in windows {
        let mut indices = slots
            .iter()
            .filter(|p| p.1 == from.1 && (from.0..=to.0).contains(&p.0))
            .map(|p| (p.0 - from.0) as usize);
        let first = indices.next().ok_or("出料带未覆盖机械臂")?;
        let (lo, hi) = indices.fold((first, first), |(lo, hi), x| (lo.min(x), hi.max(x)));
        intervals.push((lo, hi));
    }
    let run = plan_run(b, from, to, E, &intervals, BeltTier::ALL[0].layer)?;
    let visible = run
        .iter()
        .flat_map(|&(a, z, _)| [a, z])
        .collect::<BTreeSet<_>>();
    let drops = windows
        .iter()
        .map(|slots| {
            slots
                .iter()
                .find(|p| visible.contains(p))
                .copied()
                .ok_or("出料口不在传送带表面")
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((run, drops))
}

/// Start at the first actual drop. A shifted arm must stay within the
/// exposed face of its own machine and land on a visible belt tile.
pub(super) fn discharge(b: &mut Board, to: P, windows: &[Vec<P>]) -> Answer<Vec<P>> {
    let mut best = None;
    for &from in windows.first().ok_or("出料排缺少抓取点")? {
        let Ok((run, mut drops)) = pickup_run(b, from, to, windows) else {
            continue;
        };
        drops[0] = from;
        let tunnels = run.iter().filter(|(a, z, _)| a != z).count();
        let span = run.iter().map(|(a, z, _)| a.distance(*z)).sum::<i32>();
        let shifted = drops
            .iter()
            .zip(windows)
            .filter(|(p, w)| w.first() != Some(*p))
            .count();
        let key = (tunnels, span, shifted, from.distance(to));
        if best.as_ref().is_none_or(|(old, _, _)| key < *old) {
            best = Some((key, run, drops));
        }
    }
    let (_, run, drops) = best.ok_or("机间出料带无完整路径")?;
    build_run(b, run)?;
    Ok(drops)
}

pub(super) fn fixed(b: &mut Board, origin: P, end: i32, taps: &BTreeSet<i32>) -> Answer<()> {
    require(
        taps.iter().all(|&x| (0..=end).contains(&x)),
        "取料点超出供料带",
    )?;
    let windows = taps
        .iter()
        .map(|&x| (x as usize, x as usize))
        .collect::<Vec<_>>();
    route(b, origin, origin.step(E, end), E, &windows)
}

fn route(b: &mut Board, from: P, to: P, d: u8, windows: &[(usize, usize)]) -> Answer<()> {
    let run = plan_run(b, from, to, d, windows, BeltTier::ALL[0].layer)?;
    build_run(b, run)
}

fn build_run(b: &mut Board, run: Vec<(P, P, u8)>) -> Answer<()> {
    for (a, z, d) in run {
        if a == z {
            b.belt(a, d)?;
        } else {
            under(b, a, z)?;
        }
    }
    Ok(())
}

pub(super) fn header(b: &mut Board, k: &str, a: P, z: P) -> Answer<()> {
    let d = dir(a, z)?;
    if a.distance(z) <= 1 {
        return Ok(());
    }
    let run = plan_run(b, a.step(d, 1), z.step(d, -1), d, &[], 3)?;
    for (u, v, d) in run {
        if u == v {
            b.pipe(u, k)?;
        } else {
            landing(b, k, u, d, u.distance(v))?;
        }
    }
    Ok(())
}

fn plan_run(
    b: &Board,
    from: P,
    to: P,
    d: u8,
    windows: &[(usize, usize)],
    layer: usize,
) -> Answer<Vec<(P, P, u8)>> {
    let width = from.distance(to);
    require(from.step(d, width) == to, "穿越带缺少直线区间")?;
    let n = width as usize + 1;
    let at = |i: usize| from.step(d, i as i32);
    let free = |i: usize| b.get(at(i)).is_none() && !b.reserved.contains(&at(i));
    let reach = if layer == 3 {
        data().pipe_reach
    } else {
        BeltTier::ALL[0].routing_reach()
    } as usize;
    let mut best = vec![None; n + 1];
    best[0] = Some((0, 0, 0, 0));
    for i in 0..n {
        let Some((boxed, pairs, span, _)) = best[i] else {
            continue;
        };
        if !free(i) {
            continue;
        }
        let mut offer = |j: usize, key| {
            if best[j].is_none_or(|old| key < old) {
                best[j] = Some(key);
            }
        };
        offer(i + 1, (boxed, pairs, span, i));
        let mut covers = false;
        for j in i + 2..n.min(i + reach + 1) {
            covers |= !free(j - 1);
            if !covers || !free(j) || windows.iter().any(|&(a, z)| i < a && z < j) {
                continue;
            }
            if b.tunnels.iter().any(|t| {
                t.layer == layer
                    && t.d % 2 == d % 2
                    && ((i..=j).any(|p| at(p) == t.a || at(p) == t.b)
                        || t.inside().any(|p| p == at(i)))
            }) {
                continue;
            }
            // A buried crossing can also leave a surface pad for the
            // power network. Enclosing a row of pivots between adjacent
            // mouths consumes the last such pad in a dense machine bank.
            let locked = layer != 3 && !(i+1..j).any(free)
                && (i+1..j).any(|x| b.get(at(x)).is_some_and(|e|e.hand_reach().is_some()));
            offer(j + 1, (boxed + usize::from(locked), pairs + 1, span + j - i, i));
        }
    }
    let mut next = n;
    let mut run = vec![];
    while next > 0 {
        let (_, _, _, i) = best[next].ok_or_else(|| format!("无可用的交叉区间 {from:?} 至 {to:?}"))?;
        run.push((at(i), at(next - 1), d));
        next = i;
    }
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discharge_begins_at_the_first_served_drop() -> Answer<()> {
        let mut b = Board::default();
        b.pipe(P(3, 1), "water")?;
        b.pipe(P(7, 1), "water")?;
        let windows = vec![
            vec![P(3, 1), P(2, 1), P(4, 1)],
            vec![P(7, 1), P(6, 1), P(8, 1)],
        ];
        let points = discharge(&mut b, P(11, 1), &windows)?;
        assert_eq!(points[0], P(4, 1));
        assert!(b.get(P(2, 1)).is_none());
        for (drop, sites) in points.iter().zip(windows) {
            assert!(sites.contains(drop));
            assert!(b
                .get(*drop)
                .is_some_and(|e| BeltTier::by_name(&e.name).is_some()));
        }
        b.check_belt_spans()?;
        Ok(())
    }

    #[test]
    fn elbows_stay_exposed_on_a_track_with_two_crossings() -> Answer<()> {
        let mut b = Board::default();
        let a = P(1, 1);
        let z = P(18, 5);
        for p in [a, z] {
            b.belt(p, E)?;
        }
        for x in [4, 14] {
            for y in 0..7 {
                b.pipe(P(x, y), "water")?;
            }
        }
        bridge(&mut b, Pin::new(a, E), Pin::new(z, E))?;
        assert_eq!(b.tunnels.len(), 2);
        assert!(b.tunnels.iter().all(|t| t.d == E));
        b.check_belt_spans()?;
        Ok(())
    }

    #[test]
    fn one_span_can_pass_under_two_pickups() {
        let mut b = Board::default();
        for x in [2, 5] {
            short(&mut b, P(x, 1), N, false).unwrap();
        }
        cross(&mut b, P(1, 1), P(6, 1), E).unwrap();
        assert_eq!(b.tunnels.len(), 1);
        b.check_belt_spans().unwrap();
    }
}

/// Both pins are fixed. A turn needs a visible tile but each straight
/// section can pass below occupied cells on the available belt layer.
pub(super) fn bridge(b: &mut Board, from: Pin, to: Pin) -> Answer<()> {
    require(from.d == to.d, "接口不是同向")?;
    let d = from.d;
    let delta = to.p - from.p;
    let along =
        (if d % 2 == 0 { delta.1 } else { delta.0 }) * if d == W || d == N { -1 } else { 1 };
    let sideways = to.p - from.p.step(d, along);
    require(along > 0, "接口逆向")?;
    if sideways == P::default() {
        if along == 1 {
            return Ok(());
        }
        return cross(b, from.next(), to.before(), d);
    }
    let side = dir(P::default(), sideways)?;
    let mut best = None;
    'turn: for n in 1..along {
        let a = from.p.step(d, n);
        let z = a + sideways;
        if [a, z]
            .iter()
            .any(|p| b.occ.contains_key(p) || b.reserved.contains(p))
        {
            continue;
        }
        let mut track = vec![(a, a, side), (z, z, d)];
        for (q, r, heading) in [(from.p, a, d), (a, z, side), (z, to.p, d)] {
            if q.distance(r) <= 1 {
                continue;
            }
            let Ok(run) = plan_run(
                b,
                q.step(heading, 1),
                r.step(heading, -1),
                heading,
                &[],
                BeltTier::ALL[0].layer,
            ) else {
                continue 'turn;
            };
            track.extend(run);
        }
        let count = track.iter().filter(|(p, q, _)| p != q).count();
        let span = track.iter().map(|(p, q, _)| p.distance(*q)).sum::<i32>();
        let cost = (count, span, (2 * n - along).abs(), n);
        if best.as_ref().is_none_or(|(c, _)| cost < *c) {
            best = Some((cost, track));
        }
    }
    let (_, track) = best.ok_or_else(|| format!("供料带转向受阻 {:?} {:?}", from.p, to.p))?;
    build_run(b, track)
}
