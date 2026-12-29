local cfg = helpers.json_to_table(require("cases"))
local cells, surface, report = {}, nil, nil

local function build(name, x, y, direction, settings)
  local args = {name=name, position={x,y}, direction=direction or 0, force="player",
    raise_built=true, create_build_effect_smoke=false}
  for k,v in pairs(settings or {}) do args[k]=v end
  return assert(surface.create_entity(args), name)
end

local function loader(x, y, mode, first, second, size)
  local l = build("ee-infinity-loader",x,y,4,{type=mode})
  if l.loader_type ~= mode then l.loader_type=mode end
  if size then l.loader_belt_stack_size_override=size end
  local chest=assert(surface.find_entity("ee-infinity-loader-chest",l.position))
  for i,mat in ipairs({first,second}) do
    if mat then
      l.set_filter(i,{name=mat})
      chest.set_infinity_container_filter(i,{name=mat,count=500,mode="exactly"})
    end
  end
  return l
end

local function trial(q, arm, mode, payload)
  local n=#cells
  local x,y=-138.5+18*(n%16),-136.5+10*math.floor(n/16)
  build("substation",x-3.5,y+3.5)
  build("ee-infinity-accumulator-primary-output",x-5.5,y+3.5)
  local a=build(arm,x,y,0,{quality=q})
  local p,z=a.pickup_position,a.drop_position
  assert(math.floor(p.x)==math.floor(x) and math.floor(z.x)==math.floor(x))
  local src,dst=math.floor(p.y)+0.5,math.floor(z.y)+0.5
  if payload then a.inserter_stack_size_override=payload end
  if arm=="burner-inserter" then
    assert(a.get_fuel_inventory().insert({name="rocket-fuel",count=10})==10)
  end
  local monitor
  if mode:sub(1,4)=="feed" then
    local first, second = "iron-plate","iron-plate"
    if mode=="feed-near" then first=false end
    if mode=="feed-far" then second=false end
    if mode=="feed-filtered" then second="copper-plate" a.set_filter(1,{name="iron-plate"}) end
    if mode=="feed-mixed" then second="copper-plate" end
    loader(x-6,src,"output",first,second,mode=="feed-single-stack" and 1 or 4)
    for i=-5,5 do
      local j=i+(mode=="feed-ug-out" and 3 or 0)
      if (mode=="feed-ug-in" or mode=="feed-ug-out") and j>=0 and j<=3 then
        if j==0 or j==3 then build("turbo-underground-belt",x+i,src,4,{type=j==0 and "input" or "output"}) end
      else
        local belt=build("turbo-transport-belt",x+i,src,4)
        if i==-4 then monitor=belt end
      end
    end
    if mode=="feed-running" or mode=="feed-running-single" then
      local l=surface.find_entity("ee-infinity-loader",{x-6,src})
      if mode=="feed-running-single" then l.loader_belt_stack_size_override=1 end
      loader(x+6,src,"input")
    end
  else
    build("infinity-chest",x,src).set_infinity_container_filter(1,{name="iron-plate",count=500,mode="exactly"})
  end
  if mode=="extract" or mode=="extract-express" then
    for i=-1,5 do
      build(mode=="extract" and "turbo-transport-belt" or "express-transport-belt",x+i,dst,4)
    end
    loader(x+6,dst,"input")
  else
    local c=build("infinity-chest",x,dst)
    c.remove_unfiltered_items=true
  end
  cells[n+1]={arm=a,monitor=monitor,mode=mode,payload=payload,n=0,last=0,max=0,pickups=0,window=0,lo=1e8,hi=0,items={}}
end

local function setup()
  local f=game.forces.player
  f.research_all_technologies()
  report={version=script.active_mods,belt_stack_bonus=f.belt_stack_size_bonus,
    bulk_bonus=f.bulk_inserter_capacity_bonus,hand_bonus=f.inserter_stack_size_bonus,
    trials={},tech={},seconds=cfg.seconds,warmup=cfg.warmup}
  for k,v in pairs(cfg.levels) do
    local tech=f.technologies[k.."-productivity"]
    tech.level=v+1
    report.tech[k]={tech.level,tech.researched,f.recipes[k].productivity_bonus}
  end
  surface=game.create_surface("tests",{default_enable_all_autoplace_controls=false,
    autoplace_settings={entity={treat_missing_as_default=false}}})
  surface.request_to_generate_chunks({0,0},6)
  surface.force_generate_chunk_requests()
  for _,q in ipairs(cfg.qualities) do
    for _,arm in ipairs(cfg.arms) do
      for _,mode in ipairs(cfg.modes) do trial(q,arm,mode) end
      if arm=="stack-inserter" then
        for _,payload in ipairs(cfg.payloads or {}) do trial(q,arm,"extract",payload) end
      end
    end
  end
end

script.on_event(defines.events.on_tick,function(e)
  if e.tick==1 then setup() end
  local elapsed=e.tick-60*cfg.warmup
  if elapsed<0 or elapsed>cfg.seconds*60 then return end
  for _,t in ipairs(cells) do
    local h=t.arm.held_stack
    local n=h.valid_for_read and h.count or 0
    if elapsed>0 then
      local dropped=math.max(0,t.last-n)
      if dropped>0 then
        t.n=t.n+dropped
        t.window=t.window+dropped
        t.items[t.material]=(t.items[t.material] or 0)+dropped
      end
      if n>0 and t.last==0 then t.pickups=t.pickups+1 end
      t.max=math.max(t.max,n)
      if elapsed%60==0 then t.lo=math.min(t.lo,t.window) t.hi=math.max(t.hi,t.window) t.window=0 end
    end
    t.last=n
    if n>0 then t.material=h.name end
  end
  if elapsed==cfg.seconds*60 then
    for _,t in ipairs(cells) do
      report.trials[#report.trials+1]={quality=t.arm.quality.name,arm=t.arm.name,mode=t.mode,payload=t.payload,
        rate=t.n/cfg.seconds,minimum=t.lo,maximum=t.hi,max_hand=t.max,pickups=t.pickups,delivered=t.items,
        feed=t.monitor and {t.monitor.get_transport_line(1).get_item_count(),t.monitor.get_transport_line(2).get_item_count()}}
    end
    helpers.write_file("results.json",helpers.table_to_json(report),false)
  end
end)
