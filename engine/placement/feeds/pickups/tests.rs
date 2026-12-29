use super::*;
use crate::board::LOAD;

fn fixed(p:P, rate:f64, forward:bool)->Stop {
    let start=Pin::new(p,E);
    let passes=if forward{vec![Pass{start,end:Pin::new(p.step(E,2),E),capacity:15.,change:None,cost:0}]}else{vec![]};
    Stop{start,rate,passes}
}

fn solve(stations:&[Stop],count:usize,policy:usize)->Vec<Network>{
    options(stations,count,15.,policy,&mut Quotes::new(&Board::default(),P(40,24)))
}

#[test]
fn terminals_that_cannot_forward_can_branch_after_the_last_through_pickup(){
    let s=[fixed(P(25,7),3.,false),fixed(P(4,8),2.,true),fixed(P(25,9),5.,false)];
    assert!(solve(&s,1,0).is_empty());
    let n=solve(&s,1,1);
    let root=&n[0].roots[0];
    assert_eq!(root.rate,10.);
    let Node::Through(1,_,next)=&root.node else{panic!("expected a shared prefix")};
    assert_eq!(next.rate,8.);
    assert!(matches!(next.node,Node::Fork(..)));
    assert_eq!(root.forks,1);
}

#[test]
fn every_prefix_carries_the_complete_remaining_load(){
    let mut s=[fixed(P(3,8),7.,true),fixed(P(15,8),5.,true),fixed(P(22,8),3.,false)];
    let result=solve(&s,1,0);
    let Node::Through(0,_,right)=&result[0].roots[0].node else{panic!()};
    assert_eq!(right.rate,8.);
    s[0].rate+=0.01;
    assert!(solve(&s,1,0).is_empty());
    assert!(solve(&s,1,1).is_empty());
    let two=solve(&s,2,0);
    assert!(two[0].roots.iter().all(|r|r.rate<=15.));
    s[0].rate=7.;
    s[0].passes[0].capacity=6.;
    assert!(solve(&s,1,0).is_empty());
}

#[test]
fn isolated_drops_share_an_input_while_preserving_their_inventories()->Answer<()>{
    let mut g=Graph::default();
    let mut b=Board::default();
    let mut offsets=Vec::new();
    let item="iron-plate";
    let mut centers=BTreeSet::new();
    for x in [10,16,4]{
        let mut block=Block::new("row",0);
        let board=&mut block.cell.board;
        let id=board.add("assembling-machine-2",P(0,0),N,json!({}))?;
        board.entities[id].recipe="iron-gear-wheel".into();
        board.add("fast-inserter",P(0,2),S,json!({}))?;
        board.belt(P(0,3),N)?;
        block.inlet(item,2.,Pin::new(P(0,3),N),false);
        let offset=P(x,4);
        centers.insert(offset);
        let mut c=block.finish()?;
        c.cell.board.tag(P(0,2),item);
        b.append(&c.cell.board,offset)?;
        offsets.push(offset);
        g.external.push(at(g.blocks.len(),0));
        g.blocks.push(c);
    }
    let size=P(22,10);
    let ports=g.external.clone();
    let space=Space{board:&b,size,offsets:&offsets,reserved:BTreeMap::new()};
    assert!(ports.iter().all(|&z|space.tail(&g,z,true).is_none()));
    let mut blocked=BTreeSet::new();
    let network=plan(&g,&space,&ports,1,&blocked,0).unwrap();
    network.install(&mut g,&mut b,&mut offsets,&ports,&mut blocked)?;
    assert_eq!(g.external.len(),1);
    assert_eq!(g.sink(g.external[0]).rate,6.);
    assert_eq!(g.edges.len(),2);
    assert!(g.edges.iter().all(|&(a,z)|g.source(a).rate==g.sink(z).rate));
    let mut links=crate::placement::banks::internal(&g,&offsets);
    let first=real(&g,g.external[0],false,&offsets);
    let source=P(0,first.p.1);
    b.port(source,item,false)?;
    links.push(Link{from:Pin::new(source,E),to:first,item:item.to_owned(),rate:6.});
    let job=crate::plan::Job::parse(r#"{"allocation":{"inventory_contacts":true}}"#)?;
    crate::fabric::negotiated(&mut b,size,&links,0,&BTreeMap::new(),&job)?;
    for arm in b.entities.iter().filter_map(|e|e.stroke()){
        let machine=b.get(arm.drop.tile).unwrap();
        assert!(centers.remove(&machine.pos));
        assert!(b.get(arm.pickup.tile).unwrap().name.ends_with("transport-belt"));
    }
    assert!(centers.is_empty());
    assert_eq!(b.entities.iter().filter(|e|e.name==LOAD).count(),1);
    assert!(!b.entities.iter().any(|e|e.name.ends_with("splitter")));
    Ok(())
}

#[test]
fn opening_a_scheduled_tree_preserves_stations_and_controlled_branches()->Answer<()> {
    let mut graph=Graph::default();
    let raw="copper-plate";
    for _ in 0..3{
        let mut station=Block::new("row",0);
        station.cell.board.belt(P(0,0),E)?;
        station.inlet(raw,2.,Pin::new(P(0,0),E),false);
        graph.blocks.push(station.finish()?);
    }
    let end=split(&mut graph,raw,[(raw,2.),(raw,2.)],false)?;
    let first=split(&mut graph,raw,[(raw,4.),(raw,2.)],true)?;
    graph.edges.extend([(at(first,0),at(end,0)),(at(first,1),at(2,0)),(at(end,0),at(0,0)),(at(end,1),at(1,0))]);
    graph.external.push(at(first,0));
    let mut offsets=(0..5).map(|i|P(i*4,3)).collect::<Vec<_>>();
    let inlets=BTreeMap::from([(raw.to_string(),1)]);
    let mut controlled=graph.clone();
    controlled.blocks[end].cell.board.entities[0].attrs["output_priority"]=json!("right");
    consumers(&mut controlled,&mut offsets,&inlets);
    assert_eq!(controlled.external,vec![at(first,0)]);
    assert_eq!(controlled.edges.len(),4);
    consumers(&mut graph,&mut offsets,&inlets);
    assert_eq!(graph.external,vec![at(0,0),at(1,0),at(2,0)]);
    assert_eq!(offsets,vec![P(0,3),P(4,3),P(8,3)]);
    assert!(graph.edges.is_empty());
    Ok(())
}
