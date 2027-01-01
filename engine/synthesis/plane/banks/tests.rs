use super::*;
use crate::plan::{Job,for_layout};
#[test]
fn sample_graphs(){
 let job=Job::parse(r#"{"spm":14400,"objective":"ups","towers":12,
 "levels":{"steel-plate":18,"processing-unit":13,"low-density-structure":15,"plastic-bar":10}}"#).unwrap();
 let plan=for_layout(&job).unwrap();
 job.inserters.scope(||job.quality.build(job.modules,||{
   let mut policy=Policy::new(&job,0).unwrap();
   policy.towers=10;
   for item in ["automation-science-pack","chemical-science-pack","logistic-science-pack","piercing-rounds-magazine","grenade","engine-unit","advanced-circuit"] {
    let step=provider(&plan,item).unwrap();
    let q=plan.processes[step].runs_s*plan.processes[step].outputs[item];
    let q=q.min(240.);
    let names=chains::paths(&plan,step,LAYERS);
    eprintln!("{item} {q} {}",names.len());
    for (choice,b) in search(&plan,&policy,item,q) {
       let path=&names[choice.path];
       let names=path.path.iter().chain(&path.roots).map(|&i|plan.processes[i].recipe.as_str()).collect::<Vec<_>>();
       eprintln!("{names:?} {choice:?} {:?} inputs {} work {} ",b.cell.size,b.cell.inputs.len(),crate::report::update_work(&b.cell.board));
       assert!(build(&plan,&policy,item,q,choice).is_some());
    }
   }
 }));
}