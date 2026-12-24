use super::*;
use crate::plan::Job;

fn with_rows(test: impl FnOnce(&Plan, &Policy)) -> Answer<()> {
    let mut job = Job::parse(include_str!("../../../examples/rocket-90.json"))?;
    job.design.insert("reserve".to_owned(), json!(0.));
    job.design.insert("hand_use".to_owned(), json!(0.72));
    let plan = crate::plan::for_layout(&job)?;
    let policy = Policy::new(&job, 0)?;
    job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            inserters::supply(&plan, || {
                test(&plan, &policy);
                Ok(())
            })
        })
    })
}

#[test]
fn opposed_fluid_sockets_share_a_header_without_a_solid_inlet() -> Answer<()> {
    with_rows(|plan, policy| {
        let item = "rocket-fuel";
        let sink = provider(plan, item).unwrap();
        let b = wet::select(plan, policy, sink, item, plan.outputs_s[item]).unwrap();
        let c = b.cell;
        assert!(c.inputs.is_empty());
        assert_eq!(c.outputs.len(), 1);
        assert_eq!(c.services.len(), 2);
        assert_eq!(c.services[0].centers.len(), c.services[1].centers.len());
        let arms = c
            .board
            .entities
            .iter()
            .filter(|e| e.name == LONG)
            .collect::<Vec<_>>();
        assert_eq!(arms.len(), c.services[0].centers.len());
        for e in arms {
            let pickup = c.board.get(e.pos.step(e.d, 2)).unwrap();
            let drop = c.board.get(e.pos.step(e.d, -2)).unwrap();
            assert_eq!(pickup.recipe, "solid-fuel-from-light-oil");
            assert_eq!(drop.recipe, item);
        }
        assert!(c
            .board
            .faces
            .iter()
            .all(|(_, _, fluid)| fluid == "light-oil"));
    })
}

#[test]
fn paired_long_transfers_leave_a_tunnel_for_the_middle_feed() -> Answer<()> {
    with_rows(|plan, policy| {
        let item = "processing-unit";
        let sink = provider(plan, item).unwrap();
        let b = cascade::select(plan, policy, sink, item, plan.outputs_s[item]).unwrap();
        let c = b.cell;
        let receivers = c.services[2].centers.len();
        let arms = c
            .board
            .entities
            .iter()
            .filter(|e| e.name == LONG && e.cargo == ["electronic-circuit"])
            .collect::<Vec<_>>();
        assert_eq!(arms.len(), receivers * 2);
        assert!(receivers > 1);
        for e in arms {
            assert_eq!(
                c.board.get(e.pos.step(e.d, 2)).unwrap().recipe,
                "electronic-circuit"
            );
            assert_eq!(c.board.get(e.pos.step(e.d, -2)).unwrap().recipe, item);
            assert!(c
                .board
                .tunnels
                .iter()
                .any(|t| t.layer != 3 && t.inside().any(|p| p == e.pos)));
        }
        assert_eq!(
            c.inputs.iter().filter(|f| f.name == "copper-plate").count(),
            2
        );
    })
}
