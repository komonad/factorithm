//! Compare identical two-arm paths with a loaded source and a free sink.
use super::{integer,probe::GRADES,rows,Result,Window};
use crate::board::BeltTier;
use crate::validation::{data,digest,Lab};
use serde_json::{json,Value};
use std::fmt::Write;

const CONTROL:&str=include_str!("../lua/relay_service.lua");

fn cases()->Result<Vec<Value>>{
    let mut cases=Vec::new();
    let mut arms=data().inserters.iter().collect::<Vec<_>>();
    arms.sort_by_key(|row|row.0);
    for (name,proto) in arms{
        let reach=proto.reach().ok_or_else(||format!("{name} 需要非对称摆臂测点"))?;
        for quality in GRADES {
            for bend in [false,true] {
                let mut add=|link:&str,flow:u8,open:Option<u8>|{
                    cases.push(json!({"arm":name,"quality":quality,"reach":reach,"bend":bend,
                        "link":link,"flow":flow,"open":open}));
                };
                for n in [1,2]{add("steel-chest",0,Some(n));}
                for tier in BeltTier::ALL.into_iter().rev(){
                    for d in 0..4{add(tier.ground,d,None);}
                }
            }
        }
    }
    Ok(cases)
}

pub(super) fn run(w:Window<'_>)->Result<Value>{
    let lab=Lab::new(w.job)?;
    let config=json!({"cases":cases()?,"warmup":w.warmup,"seconds":w.seconds});
    let mut v=lab.benchmark(CONTROL,&config,(w.warmup+w.seconds)*60+1,w.fresh)?;
    if v["version"]["base"]!=data().version{return Err("中转实验与原型版本不符".into())}
    v["seconds"]=json!(w.seconds);
    v["warmup"]=json!(w.warmup);
    v["cases"]=config["cases"].clone();
    v["control_sha256"]=json!(digest(CONTROL.as_bytes()));
    v["dependencies"]=lab.dependencies;
    relay_csv(&v)?;
    Ok(v)
}

/// A one-slot relay must beat the best observed belt orientation to
/// justify using a chest. Reserve the smaller of the two inventory rates.
pub fn relay_csv(report:&Value)->Result<String>{
    let spec=cases()?;
    let obs=rows(&report["observations"])?;
    let seconds=integer(&report["seconds"])?;
    if seconds==0 || obs.len()!=spec.len() || rows(&report["cases"])?!=spec{
        return Err("中转实验的时窗或样本不完整".into())
    }
    let mut s="quality,arm,relay-inventory,relay-basic,relay-fast,relay-express,relay-turbo\n".to_owned();
    let stride=2+4*BeltTier::ALL.len();
    for (i,group) in obs.chunks_exact(2*stride).enumerate(){
        let first=&spec[i*2*stride];
        write!(s,"{},{}",first["quality"].as_str().unwrap(),first["arm"].as_str().unwrap()).unwrap();
        let mut inventory=u64::MAX;
        let mut belt=[0u64;BeltTier::ALL.len()];
        for (j,row) in group.iter().enumerate(){
            let n=integer(&row["received"])?;
            if n==0 || integer(&row["peak"])? > n {return Err("中转实验缺少有效收货计数".into())}
            let slot=j%stride;
            if slot==0 {inventory=inventory.min(n);}
            else if slot>=2{
                let k=(slot-2)/4;
                belt[k]=belt[k].max(n);
            }
        }
        for n in std::iter::once(inventory).chain(belt){
            write!(s,",{:.4}",n as f64/seconds as f64).unwrap();
        }
        s.push('\n');
    }
    Ok(s)
}

#[test]
#[ignore="compares every relay geometry with a fresh native measurement"]
fn measured_inventory_and_belt_curves()->Result<()> {
    let v=run(Window{job:"relay-contacts",warmup:10,seconds:60,fresh:true})?;
    let table=relay_csv(&v)?;
    assert_eq!(table.lines().collect::<Vec<_>>(),include_str!("../../../resources/relays.csv").lines().collect::<Vec<_>>());
    Ok(())
}
