//! Balanced transport between interchangeable output and intake belts.
//! Reverse arcs allow a new demand to displace an earlier nearby assignment.
use super::*;

pub(super) fn spatial(sources: &[Flow], sinks: &[Flow]) -> Option<Vec<Shipment>> {
    let (n, m) = (sources.len(), sinks.len());
    if n < 2 || m < 2 || n.checked_mul(m)? > 1024 {
        return None;
    }
    let mut left = sources.iter().map(|f| f.rate).collect::<Vec<_>>();
    let mut need = sinks.iter().map(|f| f.rate).collect::<Vec<_>>();
    if (left.iter().sum::<f64>() - need.iter().sum::<f64>()).abs() > EPS {
        return None;
    }
    let mut cost = vec![0i64; n * m];
    let mut qty = vec![0f64; n * m];
    for (i, a) in sources.iter().enumerate() {
        let start = a.pin.next();
        for (j, z) in sinks.iter().enumerate() {
            let end = z.pin.before();
            let travel = start.distance(end);
            let lead = a.pin.p.step(a.pin.d, 2);
            let arrival = z.pin.p.step(z.pin.d, -2);
            let backtrack = lead.distance(end) > travel;
            let overrun = arrival.distance(start) > travel;
            cost[i * m + j] = i64::from(travel) + 3 * i64::from(backtrack) + 3 * i64::from(overrun);
        }
    }
    let nil = usize::MAX;
    let inf = i64::MAX / 4;
    let mut prev = vec![nil; n + m];
    let mut dist = vec![inf; n + m];
    let mut rounds = 0;
    while need.iter().any(|&q| q > EPS) {
        rounds += 1;
        if rounds > 2 * n * m + n + m {
            return None;
        }
        prev.fill(nil);
        dist.fill(inf);
        for i in 0..n {
            if left[i] > EPS {
                dist[i] = 0;
            }
        }
        // Positive residual supply starts at zero cost. A used lane permits
        // cancellation up to its currently assigned rate.
        for _ in 0..=n.min(m) {
            let mut changed = false;
            for i in 0..n {
                if dist[i] == inf {
                    continue;
                }
                for j in 0..m {
                    let d = dist[i] + cost[i * m + j];
                    if d < dist[n + j] {
                        dist[n + j] = d;
                        prev[n + j] = i;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
            for j in 0..m {
                for i in 0..n {
                    if qty[i * m + j] <= EPS {
                        continue;
                    }
                    let d = dist[n + j] - cost[i * m + j];
                    if d < dist[i] {
                        dist[i] = d;
                        prev[i] = n + j;
                    }
                }
            }
        }
        let j = (0..m)
            .filter(|&j| need[j] > EPS && dist[n + j] < inf)
            .min_by_key(|&j| (dist[n + j], j))?;
        let mut end = n + j;
        let mut cap = need[j];
        let mut path = Vec::new();
        while prev[end] != nil {
            if path.len() >= n + m {
                return None;
            }
            let u = prev[end];
            if u < n {
                path.push((u * m + (end - n), 1.));
            } else {
                let arc = end * m + (u - n);
                cap = cap.min(qty[arc]);
                path.push((arc, -1.));
            }
            end = u;
        }
        cap = cap.min(*left.get(end)?);
        if cap <= EPS {
            return None;
        }
        for (idx, dir) in path {
            qty[idx] += dir * cap;
        }
        left[end] -= cap;
        need[j] -= cap;
    }
    if left.iter().any(|&v| v > EPS) {
        return None;
    }
    let mut result = Vec::new();
    for (k, q) in qty.into_iter().enumerate().filter(|(_, q)| *q > EPS) {
        let (a, z) = (k / m, k % m);
        result.push(Shipment {
            a,
            z,
            q,
            start: sources[a].pin,
            end: sinks[z].pin,
        });
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn feeds(xs: &[(i32, f64)], out: bool) -> Vec<Flow> {
        xs.iter()
            .map(|&(x, rate)| Flow::new("iron-plate", rate, P(x, if out { 2 } else { 11 }), S))
            .collect()
    }
    #[test]
    fn later_draw_can_reroute_a_shorter_early_connection() {
        let a = feeds(&[(0, 1.), (4, 1.)], true);
        let z = feeds(&[(3, 1.), (9, 1.)], false);
        let r = spatial(&a, &z).unwrap();
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|v| v.a == v.z && v.q == 1.));
    }
    #[test]
    fn spatial_rates_conserve_both_sides() {
        let a = feeds(&[(21, 37.), (31, 23.), (90, 20.)], true);
        for x in 1..80 {
            let z = feeds(&[(40, x as f64), (75, 80. - x as f64)], false);
            let r = spatial(&a, &z).unwrap();
            for (i, f) in a.iter().enumerate() {
                assert!(
                    (r.iter().filter(|v| v.a == i).map(|v| v.q).sum::<f64>() - f.rate).abs() < EPS
                );
            }
            for (j, f) in z.iter().enumerate() {
                assert!(
                    (r.iter().filter(|v| v.z == j).map(|v| v.q).sum::<f64>() - f.rate).abs() < EPS
                );
            }
            assert!(r.len() <= a.len() + z.len() - 1);
        }
        assert!(spatial(&a, &feeds(&[(11, 10.), (30, 60.)], false)).is_none());
    }
}
