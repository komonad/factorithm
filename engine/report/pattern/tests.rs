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

fn workshops(offset: i32) -> Board {
    let mut b=Board::default();
    for i in 0..4 {
        machine(&mut b,P(8*i,0));
        b.add("assembling-machine-3",P((8+offset)*i,7),N,json!({})).unwrap();
        b.add("inserter",P(8*i,2),N,json!({})).unwrap();
        b.pipe(P(8*i,4),"water").unwrap();
    }
    b
}

#[test]
fn two_regular_processes_need_a_common_translation() {
    let mut b=workshops(0);
    let aligned=metrics(&b);
    assert_eq!(aligned["repeat_pitch"],json!([8,0]));
    assert_eq!(aligned["repeat_score"],100.);
    assert_eq!(aligned["repeat_layers"]["sites"]["matched"],8);
    assert_eq!(aligned["repeat_layers"]["pipes"]["total"],4);
    b.rotate_cw();
    let rotated=metrics(&b);
    assert_eq!(rotated["repeat_score"],aligned["repeat_score"]);
    assert_eq!(rotated["repeat_pitch"],json!([0,8]));
    let drift=metrics(&workshops(1));
    assert!(drift["repeat_pitch"].is_null());
    assert_eq!(drift["repeat_score"],0.);
    assert_eq!(drift["repeat_loss"],72.);
}

#[test]
fn a_transport_run_cannot_vote_for_a_different_pitch() {
    let mut b=workshops(0);
    for x in -30..=30 {
        b.belt(P(x,13),E).unwrap();
    }
    for x in [0,8,16,24] {
        b.add("inserter",P(x,-2),if x==8 { E }else{N},json!({})).unwrap();
    }
    let result=metrics(&b);
    assert_eq!(result["repeat_pitch"],json!([8,0]));
    assert_eq!(result["repeat_layers"]["arms"]["matched"],6);
    assert_eq!(result["repeat_layers"]["belts"]["matched"],61);
    assert!(result["repeat_score"].as_f64().unwrap()<100.);
    assert!(metrics(&grid(0))["repeat_score"].is_null());
}

#[test]
fn mirrored_halves_preserve_recipes_and_reverse_horizontal_hands() {
    let mut b=Board::default();
    for x in [-6,4] {
        machine(&mut b,P(x,0));
        b.add("assembling-machine-3",P(x,8),N,json!({})).unwrap();
        b.add("inserter",P(x,3),if x<0{E}else{crate::board::W},json!({})).unwrap();
    }
    b.pipe(P(-1,10),"water").unwrap();
    let result=metrics(&b);
    assert_eq!(result["mirror_axis"],json!(["x",6.5]));
    assert_eq!(result["mirror_layers"]["arms"]["matched"],2);
    assert_eq!(result["mirror_layers"]["pipes"]["matched"],1);
    assert_eq!(result["mirror_score"],100.);
    let sites=[P(-4,-4),P(-1,-4),P(2,-4),P(12,-4)];
    assert_eq!(pad_pairs(&b,sites.into_iter()),[(P(-4,-4),P(2,-4))]);
    b.rotate_cw();
    assert_eq!(metrics(&b)["mirror_score"],result["mirror_score"]);
    assert_eq!(metrics(&b)["mirror_axis"],json!(["y",6.5]));
}

#[test]
fn a_smaller_axis_can_explain_more_of_the_service_layers() {
    let mut b=Board::default();
    for x in [0,7,14,21]{
        for y in [0,12]{
            machine(&mut b,P(x,y));
            b.add("assembling-machine-3",P(x,y+4),N,json!({})).unwrap();
            b.add("inserter",P(x,x/7+y+6),N,json!({})).unwrap();
        }
    }
    let result=metrics(&b);
    assert_eq!(result["repeat_pitch"],json!([0,12]));
    assert_eq!(result["repeat_score"],100.);
}

#[test]
fn local_mismatches_cost_their_footprint_even_beside_a_longer_row() {
    let mut b = Board::default();
    for i in 0..6 {
        machine(&mut b, P(i * 8, 0));
        b.beacon(P(i * 8, 4)).unwrap();
        b.pipe(P(i * 8, -2), "water").unwrap();
        b.belt(P(i * 8, -3), E).unwrap();
    }
    assert_eq!(metrics(&b)["row_mismatch_tiles"], 0);
    b.beacon(P(12, 3)).unwrap();
    b.pipe(P(10, -2), "water").unwrap();
    b.belt(P(9, -4), E).unwrap();
    let misses = metrics(&b)["row_mismatch_tiles"].as_i64().unwrap();
    assert_eq!(misses, 11);
    for x in 0..18 {
        machine(&mut b, P(5 * x, 16));
    }
    for _ in 0..4 {
        b.rotate_cw();
        assert_eq!(metrics(&b)["row_mismatch_tiles"], misses);
    }
}
