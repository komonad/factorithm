//! Two lane-limited sections can share a longitudinal strip. Carry the
//! second section's feed over the first and its predecessor's output under it.
use super::*;

fn run(b: &mut Board, from: P, to: P, d: u8, items: &Rates) -> Answer<()> {
    let n = from.distance(to);
    if from.step(d, n) != to {
        return Err("纵向带道端点不对齐".into());
    }
    for i in 0..n {
        let p = from.step(d, i);
        b.belt(p, d)?;
        for k in items.keys() {
            b.tag(p, k);
        }
    }
    Ok(())
}

pub(super) fn solve(
    job: &Job,
    plan: &Plan,
    trial: usize,
    cells: &[Cell],
    faces: &[Face],
) -> Answer<Candidate> {
    let h = faces[0].height + 2;
    if h != faces[1].height + 2 || job.max_interface.is_some_and(|cap| h > cap) {
        return Err("分段生产带道高度超限".into());
    }
    let mut b = Board::default();
    let feeds = [(2, faces[1].feed.clone()), (4, faces[0].feed.clone())].into();
    let end = inlet::cross(&mut b, &feeds, h, trial)?;
    let mut offsets = Vec::new();
    let mut parts = Vec::new();
    let mut next = end + 3;
    let mut bypass = 0;
    for (i, f) in faces.iter().enumerate() {
        let row = Row::place(&cells[i], f, 1, false)?;
        let (lo, hi) = row.cell.board.bounds();
        let offset = P(next - lo.0, 0);
        let first = offset.0 + f.pickups.0;
        let last = offset.0 + f.pickups.1;
        let edge = offset.0 + hi.0;
        b.append(&row.cell.board, offset)?;
        offsets.push(offset);
        parts.push(row.cell);
        let join = if i == 0 {
            let x = end + 2;
            link(&mut b, P(end + 1, 4), x - 1, &f.feed)?;
            run(&mut b, P(x, 4), P(x, 1), N, &f.feed)?;
            x
        } else {
            let x = end + 1;
            run(&mut b, P(x, 2), P(x, 0), N, &f.feed)?;
            run(&mut b, P(x, 0), P(first, 0), E, &f.feed)?;
            run(&mut b, P(first, 0), P(first, 1), S, &f.feed)?;
            first
        };
        link(&mut b, P(join, 1), last, &f.feed)?;
        let out = h - 2;
        let item = &plan.outputs_s;
        run(&mut b, P(offset.0 + f.drops.0, out), P(edge, out), E, item)?;
        run(&mut b, P(edge, out), P(edge, out + 1), S, item)?;
        if i == 0 {
            bypass = edge;
            next = edge + 1;
        } else {
            // Both banks drop on the far lane. The final side load from
            // the north puts the second bank on the empty near lane.
            link(&mut b, P(bypass, out + 1), edge + 1, item)?;
            b.port(P(edge + 2, out + 1), &f.product, true)?;
        }
    }
    limit_inlets(&mut b, plan);
    let size = b.bounds().1;
    crate::fabric::check_grid(size)?;
    let draft = Draft {
        b,
        size,
        links: Vec::new(),
        offsets,
    };
    crate::search::finish(job, plan, trial, parts, draft, false)
}
