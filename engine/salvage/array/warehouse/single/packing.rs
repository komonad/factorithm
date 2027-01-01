//! Pack terminal processors into the actual silhouette of the source.
//! Each belt must retain an approach. Long obstacles across productive
//! outputs count once per affected row even if a tunnel could cross them.
use super::*;

#[derive(Clone)]
struct Site {
    grade: i32,
    end: i32,
    pos: P,
    code: usize,
    occupied: Vec<u128>,
}

fn mark(rows: &mut [u128], at: P) -> bool {
    if !(0..128).contains(&at.0) || !(0..rows.len() as i32).contains(&at.1) {
        return false;
    }
    rows[at.1 as usize] |= 1u128 << at.0;
    true
}

fn overlaps(a: &[u128], b: &[u128]) -> bool {
    a.iter().zip(b).any(|(x, y)| x & y != 0)
}

fn sites(
    b: &Board,
    base: &[u128],
    rays: &[u128],
    modules: &[Station],
    start: Pin,
    weight: i32,
) -> Vec<Site> {
    let (lo, hi) = b.bounds();
    let mut out = Vec::new();
    for (code, station) in modules.iter().enumerate() {
        let mut local = vec![0u128; station.size.1 as usize];
        let first = station.board.bounds().0;
        if station
            .board
            .occ
            .keys()
            .any(|p| !mark(&mut local, *p - first))
        {
            continue;
        }
        let width = (hi.0 - lo.0 + station.size.0 + 3).min(127);
        for y in 0..=hi.1 - lo.1 - station.size.1 {
            for x in 0..=width - station.size.0 {
                let pos = lo + P(x, y);
                let dst = Pin::new(pos + station.origin, station.dir);
                let before = dst.before();
                let q = before - lo;
                if q.0 < 0
                    || q.1 < 0
                    || q.1 >= base.len() as i32
                    || base[q.1 as usize] & (1 << q.0) != 0
                {
                    continue;
                }
                let mut risk = 0;
                let mut ok = true;
                for (j, line) in local.iter().enumerate() {
                    let row = y as usize + j;
                    let mask = line << x;
                    if base[row] & mask != 0 {
                        ok = false;
                        break;
                    }
                    let crossed = rays[row] & mask;
                    if crossed != 0 {
                        let span = 128 - crossed.leading_zeros() - crossed.trailing_zeros();
                        risk += 1 + crossed.count_ones() as i32 + 2 * (span as i32 - 9).max(0);
                    }
                }
                if !ok {
                    continue;
                }
                let mut occupied = vec![0; base.len()];
                for (j, line) in local.iter().enumerate() {
                    occupied[y as usize + j] = line << x;
                }
                if occupied[q.1 as usize] & (1 << q.0) != 0 {
                    continue;
                }
                mark(&mut occupied, q);
                let approach = before.step(station.dir ^ 2, 1) - lo;
                if !mark(&mut occupied, approach) || overlaps(base, &occupied) {
                    continue;
                }
                let back = if before.distance(start.next()) >= before.distance(start.p) {
                    4
                } else {
                    0
                };
                let length = start.next().distance(before) + back;
                let end = (x + station.size.0).max(hi.0 - lo.0);
                out.push(Site {
                    occupied,
                    pos,
                    end,
                    code,
                    grade: 2 * length + weight * risk,
                });
            }
        }
    }
    out.sort_unstable_by_key(|v| (v.end, v.grade, v.code, v.pos));
    out
}

pub(super) fn fit(
    b: &Board,
    options: &[Vec<Station>],
    pins: &[Pin],
    exits: &Map<P>,
    weight: i32,
) -> Option<([P; 3], usize)> {
    if pins.len() != 2 {
        return None;
    }
    let (lo, hi) = b.bounds();
    let h = hi.1 - lo.1;
    if h <= 0 || hi.0 - lo.0 >= 120 {
        return None;
    }
    let mut base = vec![0u128; h as usize];
    let mut rays = base.clone();
    for &p in b.occ.keys().chain(&b.reserved) {
        mark(&mut base, p - lo);
    }
    for &p in exits.values() {
        for i in 1..=2 {
            mark(&mut base, p.step(E, i) - lo);
        }
        rays[(p.1 - lo.1) as usize] |= u128::MAX << (p.0 - lo.0);
    }
    for pin in pins {
        mark(&mut base, pin.next() - lo);
        mark(&mut base, pin.next().step(pin.d, 1) - lo);
    }
    let a = sites(b, &base, &rays, &options[0], pins[0], weight);
    let b = sites(b, &base, &rays, &options[1], pins[1], weight);
    let mut best = i32::MAX;
    let mut result = None;
    for x in &a {
        if x.end * h >= best {
            break;
        }
        for y in &b {
            let area = x.end.max(y.end) * h;
            if area + x.grade >= best {
                break;
            }
            let score = area + x.grade + y.grade;
            if score >= best || overlaps(&x.occupied, &y.occupied) {
                continue;
            }
            best = score;
            result = Some(([x.pos, y.pos, P::default()], x.code | (y.code << 2)));
        }
    }
    result
}
