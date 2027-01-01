/// Minimize the number of independently supplied spans. The sum of
/// squared spans selects the most even cut among equal row counts.
pub(super) fn cuts(widths: &[usize], gap: usize, limit: usize) -> Option<Vec<usize>> {
    let mut costs = vec![(usize::MAX, 0i64, 0); widths.len() + 1];
    costs[0] = (0, 0, 0);
    for end in 1..=widths.len() {
        let mut span = 0;
        for start in (0..end).rev() {
            span += widths[start] + if start + 1 == end { 0 } else { gap };
            if span > limit {
                break;
            }
            let (count, cost, _) = costs[start];
            costs[end] = costs[end].min((count + 1, cost + (span as i64).pow(2), start));
        }
        if costs[end].0 == usize::MAX {
            return None;
        }
    }
    let mut i = widths.len();
    let mut ends = Vec::new();
    while i > 0 {
        ends.push(i);
        i = costs[i].2;
    }
    ends.reverse();
    Some(ends)
}
