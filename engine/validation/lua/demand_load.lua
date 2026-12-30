-- Sample the feed boundary on the same clock as the receiver. An item
-- crossing a loader may sit on the belt for several ticks before crafting.
local function sample_load(c,elapsed)
  if elapsed<0 or elapsed%60~=0 then return end
  if not c.load_series then
    c.load_series={}
    for _,name in ipairs(c.spec.load_inputs) do
      c.load_series[name]={consumed={},produced={}}
    end
    for _,source in ipairs(c.sources) do
      if source.kind=="item" then
        for _,key in ipairs({source.a,source.b}) do
          if c.load_series[key] then c.load_series[key].inlet={} end
        end
      end
    end
  end
  for name,row in pairs(c.load_series) do
    local fluids=not prototypes.item[name]
    local stats=fluids and c.fluid_stats or c.stats
    local key=fluids and name or {name=name}
    local used=stats.get_output_count(key)
    local made=stats.get_input_count(key)
    if elapsed==0 then
      row.open_used=used
      row.open_made=made
    end
    row.consumed[#row.consumed+1]=used-row.open_used
    row.produced[#row.produced+1]=made-row.open_made
    if row.inlet then
      local n=0
      for _,source in ipairs(c.sources) do
        if source.kind=="item" then
          if source.a==name then n=n+source.lanes[1] end
          if source.b==name then n=n+source.lanes[2] end
        end
      end
      row.inlet[#row.inlet+1]=n
    end
  end
end

-- Closed-port measurements have their own boundary snapshots. Sharing
-- intake counters would add warm-up traffic to the delivery window.
local function survey_load(c,tick)
  if tick>=60*cfg.warmup then
    sample_load(c,tick-60*cfg.warmup)
    return
  end
  if not cfg.stall or tick<60*cfg.stall[1] or tick>60*cfg.stall[2] then return end
  local elapsed=tick-60*cfg.stall[1]
  if elapsed==0 then
    local s={sources={},intake={},stats=c.stats,fluid_stats=c.fluid_stats,
             spec=c.spec,seen=c.seen,errors=c.errors,opening=counters(c)}
    for _,sample in ipairs(c.intake) do
      local source=sample.row
      if source.kind=="item" then
        local row={kind="item",a=source.a,b=source.b,position=source.position,lanes={0,0}}
        s.sources[#s.sources+1]=row
        s.intake[#s.intake+1]={row=row,lines=sample.lines,last={}}
      end
    end
    c.closed=s
  end
  local s=c.closed
  track_input(s,elapsed==0)
  sample_load(s,elapsed)
  if tick==60*cfg.stall[2] then
    local flows=counters(c)
    for name,row in pairs(flows) do
      row.produced=row.produced-s.opening[name].produced
      row.used=row.used-s.opening[name].used
    end
    c.stall_load={inputs=s.sources,load_series=s.load_series,flows=flows}
    c.closed=nil
  end
end
