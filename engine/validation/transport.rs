//! Motion counters are optional. The control script hash binds both the
//! sampling period and the position of the cross-section to the measurement.
use super::{array, integer, num, rows, Result, Window};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::BTreeSet;

const STRIDE: u64 = 53;

pub(super) fn instrument(src: Cow<'_, str>, enabled: bool) -> Cow<'_, str> {
    if !enabled {
        return src;
    }
    let init = "local function commission(i,spec)";
    let capture = "c.stats=force.get_item_production_statistics(surface)";
    let warm = "      inspect(c,true)";
    let track = "if cfg.arm_activity then track_hands(c) end";
    let save = "surface_lanes=c.surface_lanes,";
    let hand = "c.hands[#c.hands+1]={stack=stack,row=row,";
    let amount = "local amount=stack.valid_for_read and stack.count or 0";
    Cow::Owned(super::supply::apply(src.into_owned(),[
        (init,format!("{}\n{init}",include_str!("lua/transport_load.lua"))),
        (capture,format!("c.transport_entities=entities\n  {capture}")),
        (warm,format!("{warm}\n      transport_init(c)")),
        (track,format!("{track}\n      local stage=(event.tick-cfg.warmup*60-1)%{STRIDE}\n      if stage==0 then transport_before(c) elseif stage==1 then transport_after(c) end")),
        (save,format!("transport=c.transport,{save}")),
        (hand,format!("row.moving_ticks,row.held_still_ticks=0,0\n      {hand}arm=arm,tip=arm.held_stack_position,")),
        (amount,format!("{amount}\n    travel(ref,amount)")),
    ]))
}

pub(super) fn check(c: &mut Value, enabled: bool, w: Window) -> Result<()> {
    if !enabled {
        if c.get("transport").is_some() {
            return Err("未启用传送带流量采样".into());
        }
        return Ok(());
    }
    let ticks = w.seconds * 60;
    let count = integer(&c["transport"]["samples"])?;
    if count == 0 || count != (ticks - 1).div_ceil(STRIDE) {
        return Err("传送带流量采样次数不符".into());
    }
    let mut seen = BTreeSet::new();
    for v in array(&mut c["transport"]["lanes"])? {
        let id = integer(&v["index"])?;
        let x = num(&v["x"])?;
        let y = num(&v["y"])?;
        if !(1..=8).contains(&id)
            || num(&v["speed"])? <= 0.
            || num(&v["length"])? <= 0.
            || !seen.insert((x.to_bits(), y.to_bits(), id))
        {
            return Err("传送带流量测点重复或无效".into());
        }
        let present = integer(&v["present"])?;
        let stacks = integer(&v["stacks"])?;
        let items = integer(&v["items"])?;
        let material = v["materials"].as_object().ok_or("缺少传送带物料统计")?;
        if present > count
            || integer(&v["stationary"])? > present
            || stacks > present - integer(&v["stationary"])?
            || items < stacks
            || items > stacks * 4
            || items != super::sum_counts(material.values())?
        {
            return Err("传送带通过量与叠层统计不符".into());
        }
    }
    for hand in rows(&c["hands"])? {
        let moving = integer(&hand["moving_ticks"])?;
        let idle = integer(&hand["held_still_ticks"])?;
        if moving > ticks || idle > ticks - moving || idle > integer(&hand["occupied_ticks"])? {
            return Err("机械臂运动与持物时间不符".into());
        }
    }
    Ok(())
}

pub(super) fn suspension(src: Cow<'_, str>, enabled: bool) -> Cow<'_, str> {
    let at = "    orbit.stall.disabled_ticks=orbit.stall.disabled_ticks+1";
    if !enabled || !src.contains(at) {
        return src;
    }
    Cow::Owned(super::supply::apply(
        src.into_owned(),
        [(
            at,
            format!("{at}\n{}", include_str!("lua/paused_feed.lua")),
        )],
    ))
}
