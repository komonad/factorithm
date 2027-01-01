-- An empty secondary input is replenished by the network once each tick.
-- Its output limit is zero, so no stored energy can feed the plant.
local function attach_load(c,mw)
  local s=c.surface
  local best,side,distance
  local directions={{-1,0},{1,0},{0,-1},{0,1}}
  for _,pole in pairs(s.find_entities_filtered{force=force,type="electric-pole",area=c.area}) do
    local x,y=pole.position.x,pole.position.y
    local bx,by=c.dx+c.spec.left,c.dy+c.spec.top
    local distances={x-bx,bx+c.spec.width-x,y-by,by+c.spec.height-y}
    for i,d in ipairs(distances) do
      if not distance or d<distance then best,side,distance=pole,directions[i],d end
    end
  end
  assert(best,"missing grid connection")
  local x,y=best.position.x,best.position.y
  local function outside(offset)
    return {math.floor(x+side[1]*(distance+offset)+.5),math.floor(y+side[2]*(distance+offset)+.5)}
  end
  local pole=assert(s.create_entity{name="substation",position=outside(2),force=force})
  local id=defines.wire_connector_id.pole_copper
  assert(best.get_wire_connector(id,true).connect_to(pole.get_wire_connector(id,true),false) or
    pole.electric_network_id==best.electric_network_id,"isolated test meter")
  local e=assert(s.create_entity{name="electric-energy-interface",position=outside(5),force=force})
  e.electric_interface_mode=defines.electric_interface_mode.secondary_input
  e.power_production=0
  e.power_usage=0
  e.output_flow_limit=0
  local joules=mw*1e6/60
  e.input_flow_limit=joules
  e.electric_buffer_size=joules
  e.energy=0
  c.grid={meter=e,pole=best,joules=joules,stores=s.find_entities_filtered{type="accumulator",area=c.area,force=force}}
  c.delivery={target_mw=mw,ticks=0,short_ticks=0,delivered_j=0,minimum_mw=mw,
    storage_min_j=1e30,storage_max_j=0,output_limit=e.output_flow_limit}
end

local function measure_load(c)
  local g,r=c.grid,c.delivery
  local e=g.meter
  if not e.valid or not g.pole.valid or e.electric_network_id~=g.pole.electric_network_id then
    fail(c,"disconnected electric load")
    return
  end
  local delivered=math.min(g.joules,e.energy)
  e.energy=0
  r.ticks=r.ticks+1
  r.delivered_j=r.delivered_j+delivered
  r.minimum_mw=math.min(r.minimum_mw,60*delivered/1e6)
  if delivered+0.001<g.joules then r.short_ticks=r.short_ticks+1 end
  local stored=0
  for _,a in ipairs(g.stores) do stored=stored+a.energy end
  r.storage_start_j=r.storage_start_j or stored
  r.storage_end_j=stored
  r.storage_min_j=math.min(r.storage_min_j,stored)
  r.storage_max_j=math.max(r.storage_max_j,stored)
end
