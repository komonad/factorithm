use super::*;
#[test]
fn headers_and_transfer_faces_share_their_service_windows() {
    let job = Job::parse(include_str!("../../../examples/rocket-90.json")).unwrap();
    let plan = crate::plan::for_layout(&job).unwrap();
    job.inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                inserters::supply(&plan, || {
                    let floor = arrange::assemble(&job, &plan, &Shape::default())?;
                    let mut b = floor.b;
                    let size = floor.size;
                    check(&job, &plan, &b)?;
                    fabric::check_fluids(&b, size)?;
                    b.open_spans()?;
                    let copper = b
                        .tunnels
                        .iter()
                        .filter(|t| t.layer != 3 && t.d == E && t.a.distance(t.b) == 5)
                        .map(|t| t.a)
                        .collect::<BTreeSet<_>>();
                    let group = copper
                        .iter()
                        .copied()
                        .find(|&p| (1..4).all(|i| copper.contains(&p.step(S, i))))
                        .unwrap();
                    assert!(fabric::access::transpose(&mut b, &job.build_prices) >= 2);
                    for i in 0..4 {
                        for x in 0..=5 {
                            let e = b.get(group.step(S, i).step(E, x)).unwrap();
                            assert_eq!((e.name.as_str(), e.d), (TURBO, E));
                        }
                    }
                    b.check_belt_spans()?;
                    crate::pipeline::check(&b, crate::pipeline::LIMIT)?;
                    Ok(())
                })
            })
        })
        .unwrap();
}
