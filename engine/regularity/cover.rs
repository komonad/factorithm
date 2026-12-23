//! Minimum number of straight runs covering a family of buildings.
//! Each building belongs to a horizontal and a vertical run. Those runs
//! are the vertices of a bipartite graph and each building is one edge.
//! By König's theorem the minimum cover equals a maximum matching.
use super::P;

fn groups(sites: &[(P, P)], vertical: bool, gap: i32) -> (Vec<usize>, usize) {
    let orient = |p: P| if vertical { P(p.1, p.0) } else { p };
    let mut spans = sites
        .iter()
        .enumerate()
        .map(|(i, &(p, size))| {
            let P(x, y) = orient(p);
            let w = orient(size).0;
            (y, x - w, x + w, i)
        })
        .collect::<Vec<_>>();
    spans.sort_unstable();
    let mut n = 0;
    let mut ids = vec![0; sites.len()];
    let mut prev = None;
    for (y, left, right, i) in spans {
        if prev.is_none_or(|(axis, end)| axis != y || left > end + 2 * gap) {
            n += 1
        }
        ids[i] = n - 1;
        prev = Some((y, right));
    }
    (ids, n)
}

pub(super) fn count(sites: &[(P, P)], gap: i32) -> usize {
    let (h, m) = groups(sites, false, gap);
    let (v, n) = groups(sites, true, gap);
    let mut adj = vec![vec![]; m];
    for (a, z) in h.into_iter().zip(v) {
        adj[a].push(z);
    }
    // Reuse the search buffers. A path may traverse many alternating
    // junctions, so the matching search never recurses on the Wasm stack.
    let mut left = vec![usize::MAX; m];
    let mut right = vec![usize::MAX; n];
    let mut from = vec![usize::MAX; n];
    let mut seen = vec![usize::MAX; n];
    let mut queue = Vec::new();
    let mut matched = 0;
    for start in 0..m {
        queue.clear();
        queue.push(start);
        let mut head = 0;
        'search: while let Some(&a) = queue.get(head) {
            head += 1;
            for &z in &adj[a] {
                if seen[z] == start {
                    continue;
                }
                seen[z] = start;
                from[z] = a;
                if right[z] != usize::MAX {
                    queue.push(right[z]);
                    continue;
                }
                let mut k = z;
                while k != usize::MAX {
                    let i = from[k];
                    right[k] = i;
                    std::mem::swap(&mut k, &mut left[i]);
                }
                matched += 1;
                break 'search;
            }
        }
    }
    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_axes_and_spacings_are_rotation_invariant() {
        let row = [(0, 0), (3, 0), (6, 0), (0, 3), (0, 6), (0, 9)];
        for (dx, dy) in [(1, 1), (1, -1), (-1, -1), (-1, 1)] {
            let sites = row.map(|(x, y)| (P(2 * x * dx + 5, 2 * y * dy - 7), P(3, 3)));
            assert_eq!(count(&sites, 0), 2);
            let rotated = sites.map(|(P(x, y), size)| (P(-y, x), size));
            assert_eq!(count(&rotated, 0), 2);
        }
        let line = [0, 4, 10, 17].map(|x| (P(2 * x, 0), P(3, 3)));
        assert_eq!(count(&line, 0), 4);
        assert_eq!(count(&line, 3), 2);
        assert_eq!(count(&[], 3), 0);
    }

    #[test]
    fn alternating_path_can_replace_a_greedy_match() {
        let sites = [(0, 0), (3, 0), (0, 3)].map(|(x, y)| (P(2 * x, 2 * y), P(3, 3)));
        assert_eq!(count(&sites, 0), 2);
    }
}
