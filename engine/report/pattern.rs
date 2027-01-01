//! Repetition is measured on equipment footprints. A belt contributes to
//! the comparison of a machine's interfaces, never as another repeated unit.
use crate::board::{Board,Entity,P,BEACON};
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};

mod contacts;
mod cadence;
pub(crate) use cadence::pad_pairs;
#[cfg(test)]
mod tests;

type Pair = [usize; 2];
type Row = Vec<(i32,usize)>;

#[derive(Default)]
struct Pattern {
    rows: Vec<Pair>,
    columns: Vec<Pair>,
    unmatched: Vec<usize>,
    interfaces: Vec<(Pair,f64)>,
    footprint: usize,
    covered: usize,
    comparable_area: usize,
    axial_area: usize,
    pitch_area: usize,
    registered: usize,
    comparable: usize,
    mirrors: crate::regularity::arms::Mirrors,
}

fn percent(ratio:f64)->f64 {
    (10_000.*ratio).round()/100.
}

fn center(e:&Entity)->P {
    e.pos+e.pos+P(e.size.0%2,e.size.1%2)
}

fn lines(points:&[(P,usize)],transpose:bool)->Vec<Row>{
    let mut lines=BTreeMap::<i32,Row>::new();
    for &(P(x,y),id) in points {
        let (a,b)=if transpose{(y,x)}else{(x,y)};
        lines.entry(b).or_default().push((a,id));
    }
    lines.into_values().filter(|v|v.len()>=2).map(|mut v|{
        v.sort_unstable();
        v
    }).collect()
}

/// Equal intervals and two copies of a pair witness a recurring pitch.
/// Two sites alone establish an axis only when a second whole pair repeats it.
fn repeated(rows: &[Row], links: &mut Vec<Pair>, primary:bool) {
    let mut pairs = BTreeMap::new();
    for row in rows.iter().filter(|r|r.len()==2) {
        *pairs.entry((row[0].0,row[1].0)).or_insert(0usize)+=1;
    }
    for row in rows {
        let pitch=row.windows(2).map(|w|w[1].0-w[0].0).collect::<Vec<_>>();
        for (i,w) in row.windows(2).enumerate(){
            if primary && row.len()==2 && pairs[&(w[0].0,w[1].0)]>=2 || [1,2].into_iter().any(|stride|
                i>=stride && pitch[i]==pitch[i-stride] || pitch.get(i+stride)==Some(&pitch[i])) {
                links.push([w[0].1,w[1].1]);
            }
        }
    }
}

/// Sweep the projections of parallel rows. In each direction, only the
/// nearest overlapping row can be a peer. Disjoint strips cannot mask it.
fn neighbours(rows:&[Row])->BTreeSet<(usize,usize)>{
    let mut starts=(0..rows.len()).collect::<Vec<_>>();
    starts.sort_unstable_by_key(|&i|(rows[i][0].0,i));
    let mut active=BTreeSet::new();
    let mut ends=BTreeSet::new();
    let mut before=vec![None;rows.len()];
    let mut after=vec![None;rows.len()];
    let mut neighbour=|a:usize,b:usize|{
        before[b]=before[b].max(Some(a));
        if after[a].is_none_or(|id|b<id){after[a]=Some(b);}
    };
    for i in starts{
        while ends.first().is_some_and(|&(x,_)|x<rows[i][0].0){
            let (_,j)=ends.pop_first().unwrap();
            active.remove(&j);
        }
        if let Some(&j)=active.range(..i).next_back(){neighbour(j,i);}
        if let Some(&j)=active.range(i..).next(){neighbour(i,j);}
        active.insert(i);
        ends.insert((rows[i].last().unwrap().0,i));
    }
    before.into_iter().enumerate().filter_map(|(i,j)|Some((j?,i)))
        .chain(after.into_iter().enumerate().filter_map(|(i,j)|Some((i,j?)))).collect()
}

impl Pattern {
    fn register(&mut self,rows:&[Row],weight:usize){
        for (i,k) in neighbours(rows) {
            let (a,b)=(&rows[i],&rows[k]);
            self.comparable+=weight*(a.len()+b.len());
            let mut j=0;
            for &(x,id) in a {
                while j<b.len() && b[j].0<x {j+=1;}
                if j<b.len() && b[j].0==x {
                    self.columns.push([id,b[j].1]);
                    self.registered+=2*weight;
                }
            }
        }
    }

    fn family(&mut self,points:&[(P,usize)],weight:usize) {
        let horizontal=lines(points,false);
        let vertical=lines(points,true);
        // The axis with more collinear pairs is the production direction.
        // A square arrangement has no preferred orientation.
        let pairs=|r:&[Row]|r.iter().map(|v|v.len()as u64*(v.len()-1)as u64).sum::<u64>();
        let x=pairs(&horizontal);
        let y=pairs(&vertical);
        repeated(&horizontal,&mut self.rows,x>=y);
        repeated(&vertical,&mut self.rows,y>=x);
        if x>=y {self.register(&horizontal,weight);}
        if y>=x {self.register(&vertical,weight);}
    }

    fn read(b:&Board)->Self{
        let mut groups=BTreeMap::<(bool,P),Vec<(P,usize)>>::new();
        let mut result=Self::default();
        for (id,e) in b.entities.iter().enumerate(){
            if e.external() {continue;}
            let tower=e.name==BEACON;
            if tower || e.production_site(){
                groups.entry((tower,e.size)).or_default().push((center(e),id));
            }
        }
        for ((_,size),group) in &groups{
            let area=size.area() as usize;
            result.family(group,area);
            if group.len() >= 2 {
                result.comparable_area += area * group.len();
                let mut aligned=BTreeSet::new();
                for transpose in [false,true]{
                    for row in lines(group,transpose){
                        aligned.extend(row.into_iter().map(|(_,id)|id));
                    }
                }
                result.axial_area+=area*aligned.len();
                if group.len()>=3 {result.pitch_area+=area*group.len();}
            }
        }
        let repeated=result.rows.iter().flatten().copied().collect::<BTreeSet<_>>();
        // Count each footprint at most once even at row crossings.
        for ((_,size),group) in &groups{
            result.footprint+=size.area() as usize*group.len();
            for &(_,id) in group {
                if repeated.contains(&id){
                    result.covered+=size.area() as usize;
                }else{
                    result.unmatched.push(id);
                }
            }
        }
        result.interfaces=contacts::matches(b,&result.rows);
        result.mirrors=crate::regularity::arms::measure(b);
        result
    }

    fn write(&self,m:&mut Value){
        let coverage=self.covered as f64/self.footprint.max(1) as f64;
        let alignment=(self.comparable>0).then(||self.registered as f64/self.comparable as f64);
        let detail=(!self.interfaces.is_empty()).then(||self.interfaces.iter().map(|x|x.1).sum::<f64>()/self.interfaces.len() as f64);
        let mut sum=1.;
        let mut terms=1.;
        for value in [alignment,detail].into_iter().flatten() {
            sum+=value;
            terms+=1.;
        }
        // Isolated pivots supply no evidence about adjacent pairs. A short
        // cluster on a large floor contributes only its share of the hands.
        let arms=&self.mirrors;
        let count=arms.count.max(1)as f64;
        sum+=arms.covered as f64/count;
        terms+=arms.adjacent as f64/count;
        // Two sites can establish an axis. A pitch needs a third site.
        // Unrelated singleton footprints have no alignment opportunity.
        let opportunity=self.comparable_area+self.pitch_area;
        let misses=opportunity-self.axial_area-self.covered;
        let matched=if opportunity==0 {1.} else {1.-misses as f64/opportunity as f64};
        let fidelity=matched*sum/terms;
        let loss=self.comparable_area as f64*(1.-fidelity.clamp(0.,1.));
        m["pattern_opportunity"]=json!(self.comparable_area);
        m["pattern_loss"]=json!((loss*100.).round()/100.);
        m["axis_coverage"]=json!((self.comparable_area>0).then(||percent(self.axial_area as f64/self.comparable_area as f64)));
        m["mirrored_arms"]=json!(arms.covered);
        m["adjacent_arms"]=json!(arms.adjacent);
        m["arm_symmetry"]=json!(percent(arms.covered as f64/count));
        m["pattern_score"]=json!(percent(coverage*sum/terms));
        m["pattern_coverage"]=json!(percent(coverage));
        m["pattern_alignment"]=json!(alignment.map(percent));
        m["pattern_detail"]=json!(detail.map(percent));
    }
}

pub(crate) fn measure(b:&Board,m:&mut Value){
    let pattern=Pattern::read(b);
    pattern.write(m);
    cadence::local(b, &pattern.rows, m);
    cadence::measure(b, m);
}

pub(crate) fn annotate(b:&Board,layout:&mut Value){
    let pattern=Pattern::read(b);
    let details=pattern.interfaces.into_iter().map(|([i,j],score)|json!([i,j,percent(score)])).collect::<Vec<_>>();
    layout["pattern"]=json!({"rows":pattern.rows,"columns":pattern.columns,
        "unmatched":pattern.unmatched,"interfaces":details,"mirrors":pattern.mirrors.groups});
}
