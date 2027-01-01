//! The state is the remaining draw count of each optional material.
//! Two prefixes with the same state have identical feasible suffixes.
//! With r rejected multisets, r+1 distinct prefixes per state suffice.
use super::Cost;
use std::collections::BTreeMap;

struct Entry {
    ids: Vec<usize>,
    price: usize,
    tie: f64,
}
impl Entry {
    fn rank(&self, other: &Self) -> std::cmp::Ordering {
        self.price
            .cmp(&other.price)
            .then_with(|| self.tie.total_cmp(&other.tie))
            .then_with(|| self.ids.cmp(&other.ids))
    }
}

/// The outer option delegates large state spaces to the integer model.
pub(super) fn solve(
    n: usize,
    counts: &[usize],
    prices: &[(Vec<usize>, Cost)],
    area: bool,
    excluded: &[Vec<usize>],
) -> Option<Option<Vec<usize>>> {
    if n == 0 || n > 64 || counts.iter().any(|&v| v > n) || excluded.len() > 32 {
        return None;
    }
    let optional = counts
        .iter()
        .enumerate()
        .filter(|&(_, v)| *v > 0 && *v < n)
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let keep = excluded.len() + 1;
    let states = optional.iter().fold(1usize, |p, &i| {
        p.saturating_mul(1 + counts[i].min(n - counts[i]))
    });
    if states
        .saturating_mul(prices.len())
        .saturating_mul(n)
        .saturating_mul(keep)
        > 6_000_000
    {
        return None;
    }
    let mut choices = Vec::new();
    for (id, (items, cost)) in prices.iter().enumerate() {
        if counts
            .iter()
            .enumerate()
            .any(|(i, &v)| (v == n && !items.contains(&i)) || (v == 0 && items.contains(&i)))
        {
            continue;
        }
        let bits = optional
            .iter()
            .map(|&i| u8::from(items.contains(&i) ^ (counts[i] > n / 2)))
            .collect::<Vec<_>>();
        choices.push((id, bits, cost.prices(area)));
    }
    let demand = optional
        .iter()
        .map(|&i| counts[i].min(n - counts[i]) as u8)
        .collect::<Vec<_>>();
    let mut table = BTreeMap::from([(
        demand,
        vec![Entry {
            ids: vec![],
            price: 0,
            tie: 0.,
        }],
    )]);
    for remaining in (0..n).rev() {
        let mut next = BTreeMap::<Vec<u8>, Vec<Entry>>::new();
        for (state, paths) in table {
            for (id, mask, (price, tie)) in &choices {
                if state
                    .iter()
                    .zip(mask)
                    .any(|(&q, &x)| q < x || usize::from(q - x) > remaining)
                {
                    continue;
                }
                let after = state.iter().zip(mask).map(|(&q, &x)| q - x).collect();
                let best = next.entry(after).or_default();
                for path in &paths {
                    let amount = path.price + price;
                    if best.len() == keep && amount > best[keep - 1].price {
                        continue;
                    }
                    let mut ids = path.ids.clone();
                    let pos = ids.partition_point(|&i| i < *id);
                    ids.insert(pos, *id);
                    if best.iter().any(|e| e.ids == ids) {
                        continue;
                    }
                    let entry = Entry {
                        price: amount,
                        tie: path.tie + tie,
                        ids,
                    };
                    let at = best.partition_point(|p| p.rank(&entry).is_lt());
                    if at < keep {
                        best.insert(at, entry);
                        best.truncate(keep);
                    }
                }
            }
        }
        table = next;
    }
    Some(
        table
            .into_values()
            .flatten()
            .find(|p| {
                !excluded.iter().any(|row| {
                    let mut ids = row.clone();
                    ids.sort_unstable();
                    ids == p.ids
                })
            })
            .map(|p| p.ids),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_draws_survive_exclusion_and_complemented_counts() {
        let entries: Vec<_> = (0..8)
            .map(|i| {
                let mut set = vec![0];
                set.extend((0..3).filter(|j| i & (1 << j) != 0).map(|j| j + 1));
                (
                    set,
                    Cost {
                        devices: 1 + i % 3,
                        width: 1 + (i * 7 % 11) as i32,
                        ..Cost::default()
                    },
                )
            })
            .collect();
        for area in [false, true] {
            let mut all = Vec::new();
            for a in 0..entries.len() {
                for b in a..entries.len() {
                    for c in b..entries.len() {
                        for d in c..entries.len() {
                            let ids = vec![a, b, c, d];
                            if [4, 3, 2, 1].iter().enumerate().all(|(j, &n)| {
                                ids.iter().filter(|&&i| entries[i].0.contains(&j)).count() == n
                            }) {
                                let (cost, tie) = ids
                                    .iter()
                                    .map(|&i| entries[i].1.prices(area))
                                    .fold((0, 0.), |(x, y), (dx, dy)| (x + dx, y + dy));
                                all.push((cost, tie as i32, ids));
                            }
                        }
                    }
                }
            }
            all.sort();
            let mut excluded = vec![];
            for (_, _, ids) in all {
                assert_eq!(
                    solve(4, &[4, 3, 2, 1], &entries, area, &excluded),
                    Some(Some(ids.clone()))
                );
                excluded.push(ids);
            }
            assert_eq!(
                solve(4, &[4, 3, 2, 1], &entries, area, &excluded),
                Some(None)
            );
        }
    }
}
