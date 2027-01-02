//! A shared coolant header occupies the gap between two mirrored banks.
//! Pairwise offsets leave a continuous central path for heat.

use super::*;

pub(super) fn beacons(
    b: &mut Board,
    f: &Frame,
    P(x, y): P,
    j: i32,
    s: i32,
    bank: Bank,
) -> Answer<()> {
    for side in [-1, 1] {
        let middle = side == s;
        if middle && (bank == Bank::Outer || (f.buffered || f.inlet_cooling) && j == f.count) {
            continue;
        }
        let offset = if middle {
            if j % 2 == 0 {
                1
            } else {
                -1
            }
        } else if !f.spread_headers && j % 2 != 0 {
            -1
        } else {
            0
        };
        let inset = !middle
            && j > 0
            && j <= f.count
            && f.feed_edge[usize::from(bank == Bank::Outer)].is_some();
        let distance = 6 - i32::from(inset);
        b.beacon(P(x + offset, y + distance * side))?;
    }
    if f.inlet_cooling {
        // The common beacon serves both coolers. Each terminal producer
        // needs its own outside beacon to keep the merge free.
        let pitch = dimensions(BEACON, N).0 + 1;
        if j == 0 && bank == Bank::Inner {
            b.beacon(P(x + 1 - pitch, y + 6 * s))?;
        }
        if j == f.count {
            b.beacon(P(x + pitch, y - 6 * s))?;
        }
    }
    Ok(())
}

/// The two pickup mouths straddle a pair of inset beacons. Their taps
/// face away from the return tee and share the two ingredient lanes.
pub(super) fn intake(b: &mut Board, f: &Frame, P(x, y): P, j: i32, offset: i32) -> Answer<()> {
    let pitch = (f.last - f.first) / (f.count + i32::from(!f.inlet_cooling));
    if j % 2 == 1 {
        b.underground(P(x - offset, y), P(x + pitch + offset, y), E, 1)?;
    } else if j < f.count {
        for u in x + offset + 1..x + pitch - offset {
            b.belt(P(u, y), E)?;
        }
    }
    Ok(())
}

pub(super) fn release(f: &Frame, x: i32, j: i32) -> i32 {
    if f.buffered && !f.inlet_cooling && j == f.count {
        x + 1
    } else if j % 2 == 0 {
        x - 2
    } else {
        x + 2
    }
}

pub(super) fn discharge(b: &mut Board, f: &Frame, P(x, line): P, j: i32, s: i32) -> Answer<()> {
    if f.inlet_cooling && j == f.count {
        // Both feeds sideload the same bend, on opposite lanes.
        b.belt(P(release(f, x, j), line), W)?;
    } else if f.buffered && j == f.count {
        // Join one tile after the penultimate drop. The direct hand needs
        // first access to slots approaching the last underground crossing.
        for dx in [-3, -2] {
            b.belt(P(x + dx, line), E)?;
        }
        b.underground(P(x - 1, line), P(x + 5, line), E, 1)?;
        b.belt(P(x + 1, line), forward(s))?;
        for dx in -2..=1 {
            b.belt(P(x + dx, line + s), W)?;
        }
        b.belt(P(x - 3, line + s), forward(-s))?;
    } else if j % 2 == 0 {
        let arm = release(f, x, j);
        b.belt(P(arm - 1, line), E)?;
        let end = if j == f.count {
            x + 5
        } else {
            release(f, x + 6, j + 1)
        };
        b.underground(P(arm, line), P(end, line), E, 1)?;
    } else if j == 1 {
        b.belt(P(release(f, x, j), line), E)?;
    }
    Ok(())
}

pub(super) fn return_line(
    b: &mut Board,
    f: &Frame,
    xs: &[i32],
    y: i32,
    s: i32,
    k: &str,
    bank: Bank,
) -> Answer<()> {
    let distance = if bank == Bank::Outer {
        f.outer_header
    } else {
        f.inner_header
    };
    let shift = f.header_shift[usize::from(bank == Bank::Outer)];
    if !f.spread_headers {
        return header(b, xs, y, s, k, 6);
    }
    // The near port is fixed even when the header moves past the beacons.
    let x = xs[0];
    b.pipe(P(x, y + 2 * s), k)?;
    tube(b, P(x, y + 3 * s), P(x, y + 5 * s), forward(s), k)?;
    for dy in 6..=distance {
        b.pipe(P(x, y + dy * s), k)?;
    }
    let line = y + distance * s;
    let edge = xs[1] + shift - 1;
    let mouth = (edge - data().pipe_reach).max(x + 1);
    for at in x + 1..mouth {
        b.pipe(P(at, line), k)?;
    }
    tube(b, P(mouth, line), P(edge, line), E, k)?;
    if shift == 0 {
        return header(b, &xs[1..], y, s, k, distance);
    }
    // A straight tee occupies both adjacent mouths. Move the tee across
    // the riser to keep an orthogonal path through the beacon interval.
    for &tap in &xs[1..] {
        b.pipe(P(tap, y + 2 * s), k)?;
        tube(b, P(tap, y + 3 * s), P(tap, line - 2 * s), forward(s), k)?;
        b.pipe(P(tap, line - s), k)?;
        b.pipe(P(tap + shift, line - s), k)?;
        b.pipe(P(tap + shift, line), k)?;
    }
    for pair in xs[1..].windows(2) {
        tube(
            b,
            P(pair[0] + shift + 1, line),
            P(pair[1] + shift - 1, line),
            E,
            k,
        )?;
    }
    Ok(())
}

pub(super) fn common(b: &mut Board, f: &Frame, xs: &[i32], y: i32, s: i32, k: &str) -> Answer<()> {
    // The last tee moves one tile towards the near machine to clear
    // the terminal inserter. Both branches still meet the same riser.
    let branch = |x| {
        if f.inlet_cooling && xs.last() == Some(&x) {
            3
        } else {
            4
        }
    };
    for &x in xs {
        let reach = branch(x);
        for dy in (2..=reach).chain([10]) {
            b.pipe(P(x, y + s * dy), k)?;
        }
        tube(b, P(x, y + s * (reach + 1)), P(x, y + s * 9), forward(s), k)?;
    }
    for pair in xs.windows(2) {
        let line = y + branch(pair[1]) * s;
        tube(b, P(pair[0] + 1, line), P(pair[1] - 1, line), E, k)?;
    }
    Ok(())
}
