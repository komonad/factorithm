//! Pack auxiliary cells into short rows beside a long bank. The maximum
//! row depth is minimized subject to the remaining interface width.
use super::*;

fn partition(sizes: &[P], gap: P, width: i32) -> Option<Vec<usize>> {
    if sizes.is_empty() || width <= 0 {
        return None;
    }
    // At a fixed depth the least height of each prefix is sufficient.
    // A deeper envelope can only add possible breaks.
    let fit = |depth| {
        let mut cost = vec![(i32::MAX, 0); sizes.len() + 1];
        cost[0] = (0, 0);
        for end in 1..=sizes.len() {
            let mut size = P(0, 0);
            for start in (0..end).rev() {
                size.0 += sizes[start].0 + if start + 1 == end { 0 } else { gap.0 };
                if size.0 > depth {
                    break;
                }
                size.1 = size.1.max(sizes[start].1);
                if cost[start].0 > width {
                    continue;
                }
                let h = cost[start].0 + size.1 + if start == 0 { 0 } else { gap.1 };
                if h <= width {
                    cost[end] = cost[end].min((h, start));
                }
            }
            if cost[end].0 > width {
                return None;
            }
        }
        let mut cuts = Vec::new();
        let mut i = sizes.len();
        while i > 0 {
            cuts.push(i);
            i = cost[i].1;
        }
        cuts.reverse();
        Some(cuts)
    };
    let mut low = sizes.iter().map(|p| p.0).max()?;
    let mut high = sizes.iter().map(|p| p.0).sum::<i32>() + gap.0 * (sizes.len() as i32 - 1);
    while low < high {
        let mid = low + (high - low) / 2;
        if fit(mid).is_some() {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    fit(low)
}

pub(in crate::placement) fn beside(
    g: &Graph,
    f: &Settings,
    trial: usize,
    limit: i32,
) -> Option<serde_json::Value> {
    let t = Topology::new(g).ok()?;
    let n = t.shelves.len();
    if !(2..=LIMIT).contains(&n) || !t.goals.is_empty() {
        return None;
    }
    let sizes = t
        .shelves
        .iter()
        .map(|&id| bbox(&g.blocks[id]).1)
        .collect::<Vec<_>>();
    let main = (0..n).max_by_key(|&i| sizes[i].area())?;
    let mut others = (0..n).filter(|&i| i != main).collect::<Vec<_>>();
    // External supplies enter at the left. Keep supplying cells ahead of
    // terminal consumers and put like-height cells on the same shelf.
    others.sort_by_key(|&i| {
        let cell = &g.blocks[t.shelves[i]].cell;
        (
            cell.outputs.is_empty(),
            std::cmp::Reverse(sizes[i].1),
            cell.step,
            i,
        )
    });
    let span = sizes[main].1;
    let room = (limit - 2 * f.border).max(span);
    let blocks = others.iter().map(|&i| sizes[i]).collect::<Vec<_>>();
    if span + blocks.iter().map(|p| p.1).max()? + f.aisle <= room {
        return None;
    }
    let cuts = partition(&blocks, P(f.gap, f.aisle), room)?;
    let mut reverse = Vec::with_capacity(n);
    for (i, &end) in cuts.iter().enumerate().rev() {
        let start = if i == 0 { 0 } else { cuts[i - 1] };
        reverse.extend_from_slice(&others[start..end]);
    }
    let mut forward = others;
    forward.push(main);
    reverse.push(main);
    let align = vec![3 + 4 * (trial % 4); n];
    Some(json!({"forward":forward,"reverse":reverse,"align":align}))
}

/// Search both feed directions of a long auxiliary row beside the main
/// bank. A terminal follows its supplier's outlet end on the short axis.
pub(in crate::placement) fn turns(
    g: &Graph,
    limit: i32,
) -> Vec<(Vec<(usize, u8)>, serde_json::Value)> {
    let Ok(t) = Topology::new(g) else {
        return Vec::new();
    };
    let n = t.shelves.len();
    if !(2..=LIMIT).contains(&n) || !t.goals.is_empty() {
        return Vec::new();
    }
    let size = t
        .shelves
        .iter()
        .map(|&id| bbox(&g.blocks[id]).1)
        .collect::<Vec<_>>();
    let main = (0..n).max_by_key(|&i| size[i].area()).unwrap();
    if size[main].1 > limit {
        return Vec::new();
    }
    let mut rest = (0..n).filter(|&i| i != main).collect::<Vec<_>>();
    rest.sort_by_key(|&i| {
        (
            g.blocks[t.shelves[i]].cell.outputs.is_empty(),
            std::cmp::Reverse(size[i].0),
            i,
        )
    });
    let Some(&line) = rest
        .iter()
        .filter(|&&i| {
            size[i].0 > size[i].1 && size[i].0 <= limit && pose::turnable(&g.blocks[t.shelves[i]])
        })
        .max_by_key(|&&i| size[i].0 - size[i].1)
    else {
        return Vec::new();
    };
    let lead = &g.blocks[t.shelves[line]];
    let peers = rest
        .iter()
        .copied()
        .filter(|&i| {
            let b = &g.blocks[t.shelves[i]];
            b.kind == lead.kind
                && b.cell.step == lead.cell.step
                && size[i].0 <= limit
                && size[i].0 > size[i].1
                && pose::turnable(b)
        })
        .collect::<Vec<_>>();
    let mut out = Vec::new();
    for angle in [1, 3] {
        let mut align = vec![4; n];
        for &i in &rest {
            if !peers.contains(&i) && g.blocks[t.shelves[i]].cell.outputs.is_empty() {
                align[i] = if angle == 1 { 12 } else { 0 };
            }
        }
        for reverse in [false, true] {
            let mut order = rest.clone();
            if reverse {
                if order.len() == 1 {
                    continue;
                }
                order.reverse();
            }
            order.push(main);
            let turns = peers
                .iter()
                .map(|&i| (t.shelves[i], angle))
                .collect::<Vec<_>>();
            // A terminal can share the strip of its shortest supplier.
            // Opposite order in the two permutations stacks these two
            // cells; all other pairs keep their lateral precedence.
            for &terminal in &rest {
                let id = t.shelves[terminal];
                let sink = &g.blocks[id];
                if !sink.cell.outputs.is_empty()
                    || !pose::turnable(sink)
                    || size[terminal].0 >= size[terminal].1
                    || peers.contains(&terminal)
                {
                    continue;
                }
                let source =
                    order
                        .iter()
                        .copied()
                        .filter(|i| peers.contains(i))
                        .filter(|&i| size[i].0 + size[terminal].0 <= limit)
                        .filter(|&i| {
                            t.paths.iter().any(|path| path.end.owner == id
                        && matches!(path.start, Origin::Local(p) if p.owner == t.shelves[i]))
                        })
                        .min_by_key(|&i| size[i].0);
                let Some(source) = source else { continue };
                let mut front = order.clone();
                front.retain(|&i| i != terminal);
                let index = front.iter().position(|&i| i == source).unwrap();
                let mut back = front.clone();
                front.insert(index + usize::from(angle == 1), terminal);
                back.insert(index + usize::from(angle != 1), terminal);
                let mut offset = align.clone();
                offset[source] = if angle == 1 { 0 } else { 12 };
                offset[terminal] = offset[source];
                for end in [angle, angle ^ 2] {
                    let mut rotated = turns.clone();
                    rotated.push((id, end));
                    out.push((
                        rotated,
                        json!({"forward":front,"reverse":back,"align":offset}),
                    ));
                }
            }
            out.push((
                turns,
                json!({"forward":order,"reverse":order,"align":align}),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn depth_limit_opens_only_when_a_shelf_fits_the_width() {
        let input = [P(5, 7), P(5, 7), P(22, 6), P(3, 4)];
        assert_eq!(partition(&input, P(2, 1), 19).unwrap(), [2, 3, 4]);
        assert_eq!(partition(&input, P(2, 1), 18).unwrap(), [2, 4]);
        assert_eq!(partition(&input, P(2, 1), 7).unwrap(), [4]);
        assert!(partition(&input, P(2, 1), 6).is_none());
    }
}
