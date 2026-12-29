use super::*;
use crate::plan::for_layout;

fn load() -> Job {
    Job::parse(include_str!("../../../../examples/metallurgy.json")).unwrap()
}

#[test]
fn parallel_processes_use_the_same_equipment_span() -> Answer<()> {
    let job=load();
    let plan=for_layout(&job)?;
    let (jobs,count)=offers(&job,&plan,2).unwrap();
    assert!(count>=jobs.len());
    assert!(jobs.len()>=2);
    let mut orientations=BTreeSet::new();
    job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(&job,&plan,||{
        for settings in &jobs{
            let graph=synthesis::lower(settings,&plan,2)?;
            graph.audit(&plan)?;
            let p=Assignment::incumbent(settings).unwrap();
            let station=graph.blocks.iter().position(|b|b.kind=="duplex").unwrap();
            let row=&graph.blocks[station];
            let demand=row.cell.outputs[0].rate;
            assert_eq!(row.cell.services.len(),2);
            for group in &row.cell.services{
                let share=demand*group.required/row.cell.required;
                assert!(share <= data().belt_rate(&row.cell.outputs[0].name)/2.+crate::plan::EPS);
            }
            row.cell.board.check_belt_spans()?;
            assert_eq!(p.changes.len(),graph.blocks.iter().filter(|b|!b.cell.services.is_empty()).count());
            let mut spans=Vec::new();
            for m in &p.changes{
                if m.id==station{orientations.insert(m.code);}
                let block=placement::joint::variant(&graph.blocks[m.id],m.code).unwrap();
                let face=Face::read(m.id,&block,m.code).unwrap();
                if face.side==Face::read(station,row,0).unwrap().side{
                    spans.push((m.at.0+face.left,face.width,face.count));
                }
            }
            assert!(spans.len()>=2);
            assert!(spans.windows(2).all(|r|r[0]==r[1]));
            assert!(!p.pads.is_empty());
        }
        Ok(())
    })))?;
    assert!(orientations.len()>=2);
    Ok(())
}

#[test]
fn explicit_floor_and_straight_outlet_bound_the_band_search()->Answer<()>{
    let mut job=load();
    let plan=for_layout(&job)?;
    job.floor.insert("variant".into(),json!(0));
    assert!(offers(&job,&plan,2).is_none());
    job.floor.clear();
    job.discharge="straight".into();
    assert!(offers(&job,&plan,2).is_none());
    Ok(())
}
