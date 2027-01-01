use super::*;
use crate::board::E;
use crate::cell::Service;
use crate::plan::for_layout;

fn optimum(matrix: &[Vec<i64>], rates: &[f64], limits: &[Bound]) -> i64 {
    fn visit(
        matrix: &[Vec<i64>],
        rates: &[f64],
        limits: &[Bound],
        at: usize,
        order: &mut [usize],
    ) -> i64 {
        if at == order.len() {
            if limits.iter().any(|b| b.violation(rates, order).is_some()) {
                return i64::MAX;
            }
            return order.iter().enumerate().map(|(i, &j)| matrix[i][j]).sum();
        }
        let mut best = i64::MAX;
        for j in at..order.len() {
            order.swap(at, j);
            best = best.min(visit(matrix, rates, limits, at + 1, order));
            order.swap(at, j);
        }
        best
    }
    visit(
        matrix,
        rates,
        limits,
        0,
        &mut (0..rates.len()).collect::<Vec<_>>(),
    )
}

#[test]
fn outlets_with_shared_limits_match_exhaustive_assignments() {
    let rates = [13., 8., 12., 16., 7.];
    let limits = [
        Bound {
            slots: vec![0, 1],
            min: 0.,
            max: 22.,
        },
        Bound {
            slots: vec![0, 1, 2],
            min: 30.,
            max: 34.,
        },
        Bound {
            slots: vec![3, 4],
            min: 22.,
            max: 26.,
        },
    ];
    let mut state = 11u32;
    for _ in 0..48 {
        let mut matrix = vec![vec![0i64; rates.len()]; rates.len()];
        for price in matrix.iter_mut().flatten() {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            *price = i64::from(state >> 24);
        }
        let order = assign(&matrix, &rates, &limits).unwrap_or_else(|| (0..rates.len()).collect());
        assert!(limits.iter().all(|v| v.violation(&rates, &order).is_none()));
        let score = order
            .iter()
            .enumerate()
            .map(|(i, &j)| matrix[i][j])
            .sum::<i64>();
        assert_eq!(score, optimum(&matrix, &rates, &limits));
    }
}

#[test]
fn matching_never_moves_a_heavy_load_to_a_blocked_slot() {
    let matrix = vec![vec![8, BLOCKED, 2], vec![1, 3, 4], vec![1, BLOCKED, 9]];
    let order = assign(&matrix, &[1., 12., 1.], &[]).unwrap();
    assert_eq!(order, vec![2, 1, 0]);
}

#[test]
fn splitter_tree_updates_intermediate_rates_and_producer_work() {
    let item = "iron-plate";
    let job = Job::parse(r#"{"per_min":{"iron-plate":6000},"raw":["molten-iron"]}"#).unwrap();
    let plan = for_layout(&job).unwrap();
    let work = plan.processes[0].runs_s;
    let origin = Pin::new(P(0, 0), E);
    let source = |q: f64| {
        let mut b = Block::new("row", 0);
        b.details = json!({"branches":[q,50.-q],"rate":50.});
        b.outlet(item, q, origin);
        b.outlet(item, 50. - q, origin);
        b.cell.required = work * 0.5;
        b.cell.services.push(Service {
            step: 0,
            required: work * 0.5,
            centers: vec![P(0, 0)],
        });
        b
    };
    let mut fork = Block::new("fork", usize::MAX);
    fork.inlet(item, 30., origin, false);
    fork.outlet(item, 14., origin);
    fork.outlet(item, 16., origin);
    let mut blocks = vec![source(30.), source(35.), fork];
    for q in [14., 16., 20., 35., 15.] {
        let mut consumer = Block::new("goal", usize::MAX);
        consumer.inlet(item, q, origin, false);
        blocks.push(consumer);
    }
    let pin = |owner, port| Endpoint { owner, port };
    let edges = vec![
        (pin(0, 0), pin(2, 0)),
        (pin(2, 0), pin(3, 0)),
        (pin(2, 1), pin(4, 0)),
        (pin(0, 1), pin(5, 0)),
        (pin(1, 0), pin(6, 0)),
        (pin(1, 1), pin(7, 0)),
    ];
    let mut g = Graph {
        blocks,
        edges,
        external: Vec::new(),
        ..Default::default()
    };
    let offsets = [
        P(0, 0),
        P(0, 50),
        P(40, 0),
        P(100, 50),
        P(100, 0),
        P(100, 0),
        P(100, 50),
        P(100, 0),
    ];
    g.audit(&plan).unwrap();
    assert!(reassign(&mut g, &offsets, &plan, &job, 0.18).unwrap());
    assert!(!reassign(&mut g, &offsets, &plan, &job, 0.18).unwrap());
    let group = &g.blocks[2].cell;
    assert_eq!(group.outputs.len(), 2);
    assert_eq!(
        group.inputs[0].rate,
        group.outputs.iter().map(|f| f.rate).sum::<f64>()
    );
    assert_eq!(g.source(pin(0, 0)).rate, group.inputs[0].rate);
    for (i, q) in [(0, 51.), (1, 49.)] {
        let c = &g.blocks[i].cell;
        assert_eq!(c.outputs.iter().map(|f| f.rate).sum::<f64>(), q);
        assert!((c.required - work * q / 100.).abs() < EPS);
        assert_eq!(c.services[0].required, c.required);
    }
}
