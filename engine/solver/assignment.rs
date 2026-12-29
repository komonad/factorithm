/// Rectangular assignment by shortest augmenting paths. Visiting free slots
/// last on equal costs makes symmetric pin groups deterministic.
pub(crate) fn assign(cost: &[Vec<i64>]) -> Option<Vec<usize>> {
    let n = cost.len();
    if n == 0 {
        return Some(Vec::new());
    }
    let m = cost[0].len();
    if m < n || cost.iter().any(|row| row.len() != m) {
        return None;
    }
    let mut u = vec![0i64; n];
    let mut v = vec![0i64; m];
    let mut assigned = vec![None; n];
    let mut owner = vec![None; m];
    for start in 0..n {
        let mut remain = (0..m).rev().collect::<Vec<_>>();
        let mut pred = vec![start; m];
        let mut dist = vec![i64::MAX; m];
        let mut seen = Vec::new();
        let mut row = start;
        let mut price = 0i64;
        let mut col = loop {
            let mut next = None;
            let mut best = i64::MAX;
            for (i, &j) in remain.iter().enumerate() {
                let d = price + cost[row][j] - u[row] - v[j];
                if d < dist[j] {
                    dist[j] = d;
                    pred[j] = row;
                }
                if dist[j] < best || dist[j] == best && owner[j].is_none() {
                    best = dist[j];
                    next = Some(i);
                }
            }
            price = best;
            let j = remain.swap_remove(next?);
            seen.push(j);
            if let Some(i) = owner[j] {
                row = i;
            } else {
                break j;
            }
        };
        u[start] += price;
        for j in seen {
            let delta = price - dist[j];
            v[j] -= delta;
            if let Some(i) = owner[j] {
                u[i] += delta;
            }
        }
        loop {
            let i = pred[col];
            owner[col] = Some(i);
            if let Some(old) = assigned[i].replace(col) {
                col = old;
            } else {
                break;
            }
        }
    }
    assigned.into_iter().collect()
}
