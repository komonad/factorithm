//! Snapshots of physical spacing on continuous, equal-speed lane runs.
use super::{integer, near, num, rows, Result, Window};
use serde_json::{json, Value};
use std::borrow::Cow;

// Coprime with 60 and the usual inserter swing periods.
const STRIDE: u64 = 283;

pub(super) fn instrument(src: Cow<'_, str>, enabled: bool) -> Cow<'_, str> {
    if !enabled {
        return src;
    }
    let init = "local function commission(i,spec)";
    let capture = "c.stats=force.get_item_production_statistics(surface)";
    let warm = "      inspect(c,true)";
    let track = "if cfg.arm_activity then track_hands(c) end";
    let save = "surface_lanes=c.surface_lanes,";
    Cow::Owned(super::supply::apply(src.into_owned(), [
        (init, format!("local lane_probe=(function()\n{}\nend)()\n{init}", include_str!("lua/lane_gaps.lua"))),
        (capture, format!("c.lane_sources=entities\n  {capture}")),
        (warm, format!("{warm}\n      c.spacing=lane_probe.build(c.lane_sources)")),
        (track, format!("{track}\n      if (event.tick-cfg.warmup*60-1)%{STRIDE}==0 then lane_probe.sample(c.spacing,event.tick) end")),
        (save,format!("lane_gaps=c.spacing.row,{save}")),
    ]))
}

pub(super) fn check(c:&mut Value, enabled:bool,w:Window)->Result<()> {
    if !enabled {
        if c.get("lane_gaps").is_some(){return Err("未启用车道间隙测量".into())}
        return Ok(());
    }
    let data=&mut c["lane_gaps"];
    let frames=rows(&data["frames"])?;
    let n=frames.len() as u64;
    let lanes=rows(&data["lanes"])?;
    let length=num(&data["lane_tiles"])?;
    if n==0 || n!=(60*w.seconds).div_ceil(STRIDE) || integer(&data["segments"])?!=lanes.len() as u64{
        return Err("车道间隙测量数量不符".into())
    }
    let mut tiles=0.;
    for line in lanes {
        let distance=num(&line["length"])?;
        if distance<=0. || integer(&line["active"])? > n || rows(&line["path"])?.is_empty() {
            return Err("车道间隙分段无效".into())
        }
        tiles+=distance;
    }
    if !near(tiles,length) {return Err("车道间隙分段总长度不一致".into())}
    let mut sorted=Vec::with_capacity(n as usize);
    for (i,frame) in frames.iter().enumerate() {
        let gaps=integer(&frame["gaps"])?;
        if integer(&frame["tick"])?!=60*w.warmup+1+i as u64*STRIDE
            || gaps>integer(&frame["stacks"])? || integer(&frame["short"])?>gaps
            || integer(&frame["below_four"])?>integer(&frame["stacks"])?
            || integer(&frame["empty"])?>lanes.len() as u64
            || num(&frame["missing_length"])?<0. || num(&frame["missing_length"])? > length {
            return Err("车道间隙快照无效".into())
        }
        sorted.push(gaps);
    }
    sorted.sort_unstable();
    let sum=|xs:&[Value],k:&str|xs.iter().try_fold(0.,|total,v|Ok::<_,String>(total+num(&v[k])?));
    for k in ["gaps","missing_length","stacks","items"] {
        if !near(sum(lanes,k)?,sum(frames,k)?) {return Err(format!("车道间隙统计不一致 · {k}"))}
    }
    let mean=|k:&str|sum(frames,k).map(|v|v/n as f64);
    let count=mean("gaps")?;
    let summary=json!({
        "samples":n,"stride_ticks":STRIDE,"mean_gaps":count,
        "p95_gaps":sorted[(95*sorted.len()).div_ceil(100)-1],
        "gaps_per_1000_lane_tiles":(length>0.).then(||1000.*count/length),
        "mean_short_gaps":mean("short")?,"mean_missing_length":mean("missing_length")?,
        "mean_empty_length":mean("empty_length")?,"mean_stacks":mean("stacks")?,
        "mean_items":mean("items")?
    });
    if data.get("summary").is_some_and(|v| !super::equivalent(v,&summary)){
        return Err("车道间隙摘要不一致".into())
    }
    data["summary"]=summary;
    Ok(())
}
