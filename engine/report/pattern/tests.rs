use super::*;
use crate::board::{E,N,S};

fn metrics(b:&Board)->Value {
    let mut m=json!({});
    measure(b,&mut m);
    m
}

fn machine(b:&mut Board,p:P) {
    b.add("assembling-machine-2",p,N,json!({})).unwrap();
}

fn grid(offset:i32)->Board{
    let mut b=Board::default();
    for i in 0..6 {
        machine(&mut b,P(-21+i*5,0));
        machine(&mut b,P(-21+i*5+offset,9));
    }
    b
}

#[test]
fn shifting_a_whole_row_changes_only_registration() {
    let a=metrics(&grid(0));
    let b=metrics(&grid(1));
    assert_eq!(a["pattern_coverage"],b["pattern_coverage"]);
    assert_eq!(a["pattern_score"],100.);
    assert_eq!(a["pattern_alignment"],100.);
    assert_eq!(b["pattern_alignment"],0.);
    assert!(b["pattern_score"].as_f64().unwrap()<100.);
    assert!(a["pattern_detail"].is_null());
}

#[test]
fn a_pair_on_a_fragment_does_not_complete_a_broken_band(){
    let mut b=Board::default();
    for p in [P(3,0),P(6,0),P(12,0),P(22,0),P(3,5),P(6,5)]{b.beacon(p).unwrap();}
    assert_eq!(metrics(&b)["pattern_coverage"],0.);
    assert_eq!(metrics(&Board::default())["pattern_score"],0.);
}

#[test]
fn two_matching_pairs_form_a_rectangle() {
    let mut b=Board::default();
    for x in [0,4] {
        for y in [2,13] {machine(&mut b,P(x,y));}
    }
    assert_eq!(metrics(&b)["pattern_score"],100.);
}

#[test]
fn doublets_repeat_over_a_wider_pitch(){
    let mut b=Board::default();
    for x in [0,3,10,13,20,23] { b.beacon(P(x,0)).unwrap(); }
    assert_eq!(metrics(&b)["pattern_score"],100.);
    b.beacon(P(27,2)).unwrap();
    assert!(metrics(&b)["pattern_score"].as_f64().unwrap()<100.);
}

fn process(change:bool)->Board {
    let mut b=Board::default();
    for i in 0..5 {
        let x=i*7;
        let offset=i32::from(change && i==2);
        machine(&mut b,P(x,0));
        b.add("inserter",P(x+offset,2),N,json!({})).unwrap();
        b.belt(P(x+offset,3),E).unwrap();
        b.belt(P(x+1+offset,3),S).unwrap();
        b.pipe(P(x+1,-2),"water").unwrap();
    }
    b
}

#[test]
fn repeating_a_bend_and_adding_a_distant_belt_preserves_the_score(){
    let mut b=process(false);
    let mut m=metrics(&b);
    assert_eq!(m["pattern_detail"],100.);
    assert_eq!(m["pattern_score"],100.);
    for x in -150..=-10 {b.belt(P(x,8),E).unwrap();}
    assert_eq!(m,metrics(&b));
    b=process(true);
    m=metrics(&b);
    assert!(m["pattern_detail"].as_f64().unwrap()<100.);
    assert_eq!(m["pattern_coverage"],100.);
    for _ in 0..4 {
        b.rotate_cw();
        assert_eq!(metrics(&b),m);
    }
}

#[test]
fn projections_match_all_nearest_overlapping_intervals(){
    let intervals=[(0,3),(3,6),(4,8),(1,8),(9,11),(6,12)];
    for mut code in 0usize..intervals.len().pow(5) {
        let rows=(0..5).map(|i|{
            let (x,y)=intervals[code%intervals.len()];
            code/=intervals.len();
            vec![(x,2*i),(y,2*i+1)]
        }).collect::<Vec<_>>();
        let mut expected=BTreeSet::new();
        for (i,row) in rows.iter().enumerate() {
            let overlaps=|&j:&usize|rows[j][1].0>=row[0].0 && rows[j][0].0<=row[1].0;
            if let Some(j)=(0..i).rev().find(overlaps){expected.insert((j,i));}
            if let Some(j)=(i+1..rows.len()).find(overlaps){expected.insert((i,j));}
        }
        assert_eq!(neighbours(&rows),expected);
    }
}

#[test]
fn pattern_is_maximized_in_both_ranking_modes(){
    for policy in [json!({"objective":"pattern_score"}),json!({"optimize":["pattern_score"]})] {
        let mut job=json!({"per_min":{"iron-gear-wheel":120}});
        job.as_object_mut().unwrap().extend(policy.as_object().unwrap().clone());
        let order=crate::plan::Job::parse(&job.to_string()).unwrap();
        let values=[crate::report::metrics(&grid(1)),crate::report::metrics(&grid(0))];
        assert_eq!(crate::search::select_metrics(&order,&[&values[0],&values[1]]).unwrap(),Some(1));
    }
}
