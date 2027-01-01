-- Device observations are bound by centre and prototype after ghost revival.
-- Research counters belong to a force, so each plot has an independent run.
local function configure_nodes(spec)
  if not spec or not spec.nodes then return end
  for _,n in ipairs(spec.nodes) do
    if n.details.technology then
      local tech=assert(force.technologies[n.details.technology])
      if tech.researched then tech.researched=false end
      tech.enabled=true
      force.enable_research()
      assert(force.add_research(tech),"cannot start laboratory research")
      force.research_progress=0
      break
    end
  end
  local speed=0
  for i=1,cfg.levels["research-speed"] or 0 do speed=speed+spec.lab_speed[i] end
  force.laboratory_speed_modifier=speed
  force.laboratory_productivity_bonus=(cfg.levels["research-productivity"] or 0)*spec.lab_effect
  force.mining_drill_productivity_bonus=(cfg.levels["mining-productivity"] or 0)*spec.mining_effect
end

local function start_nodes(c)
  local spec=c.spec
  if not spec.nodes then return end
  c.devices={}
  c.disposal={}
  c.observation={devices={},initial_fuel=c.primed or 0,
    research_speed=force.laboratory_speed_modifier,
    research_productivity=force.laboratory_productivity_bonus,
    mining_productivity=force.mining_drill_productivity_bonus}
  local groups={}
  for _,n in ipairs(spec.nodes) do groups[n.id]=n end
  for _,p in ipairs(spec.equipment_sites) do
    local e=assert(placed(c.surface,p.name,{c.dx+p.x,c.dy+p.y}),"missing "..p.name)
    local n=assert(groups[p.id])
    local row={id=p.id,name=e.name,position=coord(c,e),quality=qname(e.quality),working=0,ticks=0,states={}}
    local ref={e=e,node=n,row=row}
    for item in pairs(n.outputs_s) do
      if prototypes.fluid[item] then row.outlet=item end
    end
    if p.quality~=qname(e.quality) then fail(c,"device quality "..detail(c,e)) end
    if p.fuel and e.get_fuel_inventory().get_item_count(p.fuel.item)~=p.fuel.count then
      fail(c,"missing ignition fuel "..detail(c,e))
    end
    if n.details.disposal then
      c.disposal[e.unit_number]=true
      row.dropped=0
      ref.material=next(n.inputs_s)
      c.observation.surplus=c.observation.surplus or {}
      if n.details.overflow then c.observation.surplus[ref.material]={} end
      ref.held=0
      local tile=c.surface.get_tile(e.drop_position)
      if tile.name~=n.details.tile then fail(c,"invalid disposal tile "..detail(c,e)) end
    elseif e.type=="offshore-pump" then
      local d=e.direction*math.pi/8
      local pos={e.position.x+math.sin(d),e.position.y-math.cos(d)}
      row.tile=c.surface.get_tile(pos).name
      if row.tile~=n.details.tile then fail(c,"wrong shore "..detail(c,e)) end
    elseif e.type=="mining-drill" then
      row.resource=n.details.deposit
      row.deposits=0
      for _,ore in pairs(c.surface.find_entities_filtered{area=e.mining_area,type="resource"}) do
        if e.prototype.resource_categories[ore.prototype.resource_category] then
          if ore.name~=row.resource then fail(c,"mixed mining area "..detail(c,e).." "..ore.name) end
          row.deposits=row.deposits+1
        end
      end
      if row.deposits==0 then fail(c,"missing deposit "..detail(c,e)) end
      row.drop=e.drop_target and e.drop_target.name
    elseif e.type=="rocket-silo" then
      row.launches=0
      row.intervals={}
      row.cargo={}
    elseif e.type=="lab" and not c.research then
      local tech=assert(force.current_research)
      c.research={technology=tech.name,cost=tech.research_unit_count,units=0}
      c.observation.research=c.research
    end
    c.devices[#c.devices+1]=ref
    c.observation.devices[#c.observation.devices+1]=row
  end
  prepare_orbit(c)
  if spec.grid then
    if spec.power.external or c.external then fail(c,"external electricity in generation test") end
    if spec.grid.cycle_s>0 then
      c.surface.always_day=false
      c.surface.freeze_daytime=false
      c.surface.daytime=c.surface.dawn
    end
    if spec.grid.target_mw>0 then attach_load(c,spec.grid.target_mw) end
  end
end

local function launch(ref,tick,measured)
  local e,n,r=ref.e,ref.node,ref.row
  if e.rocket_silo_status~=defines.rocket_silo_status.rocket_ready then return end
  if next(n.details.cargo or {}) then return end
  if e.launch_rocket() then
    if measured then
      r.launches=r.launches+1
      if ref.launch then r.intervals[#r.intervals+1]=tick-ref.launch end
    end
    ref.launch=tick
  end
end

-- Sample the two boundaries of the accounting interval. A batch already
-- on a conveyor at the first boundary can be discarded during measurement.
local function material_stock(c,item)
  local total=0
  local function count(inv)
    if inv then total=total+inv.get_item_count(item) end
  end
  for _,e in pairs(c.surface.find_entities_filtered{area=c.area,force=force}) do
    if e.type=="inserter" then
      local h=e.held_stack
      if h.valid_for_read and h.name==item then total=total+h.count end
    elseif e.type=="transport-belt" or e.type=="underground-belt" or e.type=="splitter" then
      for i=1,e.get_max_transport_line_index() do count(e.get_transport_line(i)) end
    elseif e.type=="container" or e.type=="logistic-container" then
      count(e.get_inventory(defines.inventory.chest))
    elseif e.type=="assembling-machine" or e.type=="furnace" or e.type=="rocket-silo" then
      count(e.get_inventory(defines.inventory.crafter_input))
      count(e.get_inventory(defines.inventory.crafter_output))
      if e.type=="rocket-silo" then count(e.get_inventory(defines.inventory.rocket_silo_rocket)) end
    end
  end
  return total
end

local function tick_nodes(c,tick)
  if not c.devices then return end
  local measured=tick>cfg.warmup*60
  if c.observation.surplus and (tick==cfg.warmup*60 or tick==(cfg.warmup+cfg.seconds)*60) then
    for item,m in pairs(c.observation.surplus) do
      m[measured and "finish" or "start"]=material_stock(c,item)
    end
  end
  if c.research then
    local progress=force.research_progress
    if not force.current_research or force.current_research.name~=c.research.technology then
      fail(c,"research changed during measurement")
    end
    if measured then
      c.research.units=c.research.units+(progress-(c.progress or 0))*c.research.cost
    end
    -- Repeat a stationary research unit without granting the next level.
    if progress>=.5 then force.research_progress=0 end
    c.progress=force.research_progress
  end
  for _,ref in ipairs(c.devices) do
    local e,r=ref.e,ref.row
    if e.type=="rocket-silo" then launch(ref,tick,measured) end
    if r.dropped then
      local stack=e.held_stack
      local next_held=stack.valid_for_read and stack.count or 0
      if next_held>0 and stack.name~=ref.material then fail(c,"wrong disposal material "..stack.name) end
      if measured and next_held<ref.held then r.dropped=r.dropped+ref.held-next_held end
      ref.held=next_held
    end
    if measured then
      local state=statuses[e.status] or "passive"
      r.states[state]=(r.states[state] or 0)+1
      r.ticks=r.ticks+1
      if state=="working" then r.working=r.working+1 end
    end
  end
  if c.receiver then
    stall_orbit(c,tick)
    if measured then observe_receiver(c) end
    if tick%60==0 then collect_cargo(c,measured) end
  end
  if c.grid and measured then measure_load(c) end
end

local function device_network(c,network)
  if not c.observation then return end
  if c.delivery then c.observation.electricity=c.delivery end
  for _,ref in ipairs(c.devices) do
    local e=ref.e
    if e.type=="mining-drill" and e.name~="pumpjack" then
      ref.row.drop=e.drop_target and e.drop_target.name
      if not ref.row.drop then fail(c,"no receiving inventory or belt "..detail(c,e)) end
    end
    if e.prototype.electric_energy_source_prototype then
      if not e.electric_network_id or (network and network~=e.electric_network_id) then
        fail(c,"device disconnected "..detail(c,e))
      end
      network=e.electric_network_id
    end
  end
end

-- Local fluid sources have no recipe completion counter. Observe actual
-- withdrawals at the receiver and the inventory change of its segment.
local function metered_fluid(t,tick)
  local fluid=t.e.get_fluid_segment_fluid(1)
  local stock=fluid and fluid.amount or 0
  local q=t.device_flow or 0
  local delta=q-(t.device_before or 0)
  t.device_before=q
  t.made=q+stock
  if tick==cfg.warmup*60 then
    t.inventory.start=stock
    t.initial_made=t.made
  end
  t.inventory["end"]=stock
  return delta
end
