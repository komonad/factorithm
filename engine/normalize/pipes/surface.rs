//! A buried pipe has only two exposed faces. Opening its span is valid
//! when the added contacts leave pressure domains and control wires intact.
use super::*;

fn clear(b: &Board, t: &Tunnel, pins: &BTreeMap<P, u8>, wired: &BTreeSet<P>, fluid: &str) -> bool {
    for (p, d) in [(t.a, t.d ^ 2), (t.b, t.d)] {
        let Some(e) = b.get(p) else { return false };
        if e.name != END
            || e.d != d
            || e.cargo != [fluid]
            || wired.contains(&p)
            || e.attrs.get("control_behavior").is_some()
            || e.attrs["quality"].as_str().is_some_and(|q| q != "normal")
        {
            return false;
        }
    }
    for p in t.inside().chain([t.a, t.b]) {
        if p != t.a && p != t.b && (b.occ.contains_key(&p) || b.reserved.contains(&p)) {
            return false;
        }
        if b.heat_clearance.contains(&p) {
            return false;
        }
        for d in [t.d ^ 1, t.d ^ 3] {
            if b.get(p.step(d, 1)).is_some_and(|e| graph::joins(e, d ^ 2)) {
                return false;
            }
            if pins.get(&p).is_some_and(|mask| mask & (1 << d) != 0) {
                let Some(owner) = b.get(p.step(d, 1)) else {
                    return false;
                };
                // A second mouth of a shared fluid box is safe only when
                // its commissioned tap belongs to this same run.
                let Ok(sockets) = owner.sockets() else {
                    return false;
                };
                if !sockets
                    .iter()
                    .any(|s| owner.pos + P(s.dx, s.dy) == p && s.fluid == fluid)
                    || !sockets.iter().any(|s| {
                        let q = owner.pos + P(s.dx, s.dy);
                        s.fluid == fluid
                            && (q == t.a.step(t.d, -1) || q == t.b.step(t.d, 1))
                            && b.get(q)
                                .is_some_and(|e| e.name == "pipe" && e.cargo == [fluid])
                    })
                {
                    return false;
                }
            }
        }
    }
    true
}

pub(crate) fn expose(b: &mut Board, job: &Job) -> usize {
    if !b.tunnels.iter().any(|t| t.layer == 3) {
        return 0;
    }
    let price = |name: &str| {
        crate::report::cost(
            &BTreeMap::from([(format!("{name}@normal"), 1)]),
            &job.build_prices,
        )
        .0
    };
    let pair = 2. * price(END);
    let surface = price("pipe");
    let pins = graph::outlets(b);
    let wired = b
        .wires
        .iter()
        .flat_map(|w| [w[0], w[2]])
        .map(|n| b.entities[n - 1].pos)
        .collect();
    let mut opened = BTreeSet::new();
    for t in b.tunnels.clone().into_iter().filter(|t| t.layer == 3) {
        if surface * f64::from(t.a.distance(t.b) + 1) > pair + 1e-6 {
            continue;
        }
        let Some(fluid) = b.get(t.a).and_then(|e| e.cargo.first()).cloned() else {
            continue;
        };
        if !clear(b, &t, &pins, &wired, &fluid) {
            continue;
        }
        for p in [t.a, t.b] {
            let e = &mut b.entities[b.occ[&p]];
            e.name = "pipe".into();
            e.d = N;
        }
        for p in t.inside() {
            b.pipe(p, &fluid).expect("clear span");
        }
        opened.insert(t.a);
    }
    b.tunnels.retain(|t| t.layer != 3 || !opened.contains(&t.a));
    opened.len()
}
