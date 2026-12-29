-- Keep transfer distance, both inserters and their phases fixed. Only the
-- shared contact changes. Count completed withdrawals at the far inventory.
local cfg=helpers.json_to_table(require("cases"))
local units, rows={},{}
local function setup()
  local s=game.surfaces[1]
  local force=game.forces.player
  force.research_all_technologies()
  local cols=math.ceil(math.sqrt(#cfg.cases))
  local radius=6*cols+8
  s.request_to_generate_chunks({0,0},math.ceil(radius/32)+1)
  s.force_generate_chunk_requests()
  for _,e in pairs(s.find_entities({{-radius,-radius},{radius,radius}})) do
    if e.valid and e.type~="character" then e.destroy() end
  end
  for i,c in ipairs(cfg.cases) do
    local x=12*((i-1)%cols)-radius+6.5
    local y=12*math.floor((i-1)/cols)-radius+6.5
    local function make(name,a,b,d,quality)
      return assert(s.create_entity{name=name,force=force,position={x+a,y+b},
        quality=quality or "normal",direction=d*4})
    end
    local function arm(a,b,d)
      local e=make(c.arm,a,b,d,c.quality)
      if e.burner then e.get_fuel_inventory().insert{name="rocket-fuel",count=4} end
      return e
    end
    local function chest(a,b)
      return make("steel-chest",a,b,0).get_inventory(defines.inventory.chest)
    end
    local r=c.reach
    local from=chest(-2*r,0)
    local input=arm(-r,0,3)
    local dx,dy=c.bend and 0 or r,c.bend and r or 0
    local output=arm(dx,dy,c.bend and 0 or 3)
    local sink=chest(2*dx,2*dy)
    local center=make(c.link,0,0,c.flow)
    if c.open then center.get_inventory(defines.inventory.chest).set_bar(c.open+1) end
    assert(math.floor(input.drop_position.x)==math.floor(x) and math.floor(input.drop_position.y)==math.floor(y))
    assert(math.floor(output.pickup_position.x)==math.floor(x) and math.floor(output.pickup_position.y)==math.floor(y))
    units[i]={input=input,output=output,from=from,sink=sink,center=center}
    rows[i]={received=0,peak=0}
  end
end

script.on_event(defines.events.on_tick,function(ev)
  if ev.tick==1 then setup() end
  local start=cfg.warmup*60
  for i,u in ipairs(units) do
    if not u.input.burner then u.input.energy=1e8 u.output.energy=1e8 end
    if ev.tick%30==1 then u.from.insert{name="iron-plate",count=100} end
    if ev.tick>=start and ev.tick%60==0 then
      local count=u.sink.get_item_count()
      u.sink.clear()
      if ev.tick>start then
        local row=rows[i]
        row.received=row.received+count
        row.peak=math.max(row.peak,count)
      end
    end
  end
  if ev.tick==(cfg.warmup+cfg.seconds)*60 then
    helpers.write_file("results.json",helpers.table_to_json({version=script.active_mods,observations=rows}),false)
  end
end)
