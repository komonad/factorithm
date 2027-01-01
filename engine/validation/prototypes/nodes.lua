-- Construction of the next batch overlaps the launch sequence. A full
-- waiting batch isolates the minimum time between successive launches.
local cfg=helpers.json_to_table(require("cases"))
local devices,launches={},{}
local out={devices=devices,quality={},launch_ticks={},cargo_closed_ticks={},day={}}
local function number(n)
  return math.floor(n*1000000+0.5)/1000000
end
local function device(name,q)
  local p=assert(prototypes.entity[name],name)
  local e={width=p.tile_width,height=p.tile_height,slots=p.module_inventory_size or 0}
  if p.type=="mining-drill" then e.module_inventory=defines.inventory.mining_drill_modules
  elseif p.type=="lab" then e.module_inventory=defines.inventory.lab_modules
  elseif p.type=="rocket-silo" then e.module_inventory=defines.inventory.crafter_modules end
  local supply=p.electric_energy_source_prototype
  if supply then
    e.drain_w=number(supply.drain*60)
    if p.type=="accumulator" then
      local store=game.surfaces[1].create_entity{name=name,position={0,16},quality=q,force="player"}
      e.buffer_j=store.electric_buffer_size
      store.destroy()
    end
  end
  if supply or p.type=="boiler" or p.type=="reactor" or p.type=="fusion-reactor" then
    e.watts=number(p.get_max_energy_usage(q)*60)
  end
  if p.type=="solar-panel" or p.type=="generator" or p.type=="accumulator" or p.type=="fusion-generator" then
    e.output_w=number(p.get_max_energy_production(q)*60)
  end
  if p.type=="generator" or p.type=="fusion-generator" or p.type=="fusion-reactor" then
    e.fluid_s=number(p.get_fluid_usage_per_tick(q)*60)
  elseif p.type=="lab" then
    e.speed=number(p.get_researching_speed(q))
    e.drain=p.science_pack_drain_rate_percent/100
  elseif p.type=="offshore-pump" then
    e.fluid_s=number(p.get_pumping_speed(q)*60)
  elseif p.type=="mining-drill" then
    e.speed=p.mining_speed
    e.mining_radius=number(p.mining_drill_radius+(p.quality_affects_mining_radius and prototypes.quality[q].mining_drill_mining_radius_bonus or 0))
    e.filter_count=p.filter_count
    e.drain=p.resource_drain_rate_percent/100
    e.mining_bonus=p.uses_force_mining_productivity_bonus
  elseif p.type=="rocket-silo" then
    e.speed=number(p.get_crafting_speed(q))
    e.parts=p.rocket_parts_required
  end
  return e
end
local function pump_spacing(s,f)
  local y0=-14
  local grass={}
  for x=-8,8 do for y=y0-8,y0+8 do
    grass[#grass+1]={name="grass-1",position={x,y}}
  end end
  s.set_tiles(grass,false)
  local inv=game.create_inventory(1)
  local bp=inv[1]
  bp.set_stack({name="blueprint"})
  local function place(x,y,d)
    bp.set_blueprint_entities{{entity_number=1,name="offshore-pump",direction=d*4,position={.5,.5}}}
    local ghosts=bp.build_blueprint{surface=s,force=f,position={x,y0+y},build_mode=defines.build_mode.normal}
    for _,g in pairs(ghosts) do
      if g.valid and g.ghost_name=="offshore-pump" then
        assert(g.position.x==x+.5 and g.position.y==y0+y+.5 and g.direction==4*d)
        local _,e=g.revive()
        return e
      end
    end
  end
  local function shore(wet,x,y,d)
    for i=-1,1 do for j=-2,-1 do
      local u,v=i,j
      for _=1,d do u,v=-v,u end
      wet[#wet+1]={position={x+u,y0+y+v},name="water"}
    end end
  end
  local results={}
  for d=0,3 do for dx=-4,4 do for dy=-4,4 do
    if dx~=0 or dy~=0 then
      local wet={}
      shore(wet,0,0,0)
      shore(wet,dx,dy,d)
      s.set_tiles(wet,false)
      local a=place(0,0,0)
      local b=place(dx,dy,d)
      results[#results+1]={dx,dy,d,a~=nil and b~=nil}
      if a then a.destroy() end
      if b then b.destroy() end
      for _,t in ipairs(wet) do t.name="grass-1" end
      s.set_tiles(wet,false)
    end
  end end end
  inv.destroy()
  return results
end

script.on_event(defines.events.on_tick,function(ev)
  local t=ev.tick
  if t==1 then
    local s=game.surfaces[1]
    local f=game.forces.player
    f.research_all_technologies()
    s.request_to_generate_chunks({0,0},3)
    s.force_generate_chunk_requests()
    for _,e in pairs(s.find_entities_filtered{area={{-65,-23},{65,23}}}) do
      if e.type~="character" and e.valid then e.destroy() end
    end
    out.pump_spacing=pump_spacing(s,f)
    out.version=script.active_mods.base
    local shapes={}
    for name,p in pairs(prototypes.entity) do
      local kind=p.type
      if p.items_to_place_this and (p.tile_width>1 or p.tile_height>1)
        and kind~="car" and kind~="spider-vehicle" and kind~="locomotive"
        and not string.find(kind,"wagon") and not string.find(kind,"rail") then
        shapes[name]={p.tile_width,p.tile_height}
      end
    end
    out.footprints=shapes
    out.day={dusk=s.dusk,evening=s.evening,morning=s.morning,dawn=s.dawn}
    for i,q in ipairs(cfg.qualities) do
      local grade=prototypes.quality[q]
      out.quality[q]={level=grade.level,resource_drain=grade.mining_drill_resource_drain_multiplier}
      for _,name in ipairs(cfg.devices) do
        devices[name]=devices[name] or {}
        devices[name][q]=device(name,q)
      end
      local e=assert(s.create_entity{name="rocket-silo",position={(i-3)*18+.5,.5},force=f,quality=q})
      launches[q]={entity=e}
    end
  end
  for q,c in pairs(launches) do
    local e=c.entity
    e.energy=1e8
    if c.previous and e.status==defines.entity_status.launching_rocket then
      -- The order tick closes the inventory before the next tick is sampled.
      c.closed=t-c.previous+1
    end
    e.rocket_parts=e.prototype.rocket_parts_required
    if e.rocket_silo_status==defines.rocket_silo_status.rocket_ready then
      local inv=e.rocket.get_inventory(defines.inventory.rocket_silo_rocket)
      if inv and inv.is_empty() then inv.insert{name="iron-plate",count=1} end
      if e.launch_rocket() then
        if c.previous then
          local interval=t-c.previous
          assert(not out.launch_ticks[q] or out.launch_ticks[q]==interval,"unstable launch interval")
          out.launch_ticks[q]=interval
          assert(c.closed and c.closed<interval)
          assert(not out.cargo_closed_ticks[q] or out.cargo_closed_ticks[q]==c.closed)
          out.cargo_closed_ticks[q]=c.closed
          c.intervals=(c.intervals or 0)+1
        end
        c.previous=t
        c.closed=nil
      end
    end
  end
  if t==cfg.stop then
    for q,c in pairs(launches) do assert((c.intervals or 0)>=2,q) end
    helpers.write_file("results.json",helpers.table_to_json(out),false)
  end
end)
