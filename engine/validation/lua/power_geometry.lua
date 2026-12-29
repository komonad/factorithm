-- Observe game connections at the two independent boundaries. Pole sites
-- are isolated so no other electric network can supply a test receiver.
local cfg=helpers.json_to_table(require("cases"))
local rows,loads={},{}
local function build(s,c,i)
  local proto=prototypes.entity[c.name]
  local reach=proto.get_max_wire_distance(c.quality)
  local width=proto.tile_width
  local off=width%2*0.5
  local x,y=((i-1)%5-2)*112+off,(math.floor((i-1)/5)-2)*112+off
  local function pole(a,b)
    return assert(s.create_entity{name=c.name,force="player",position={x+a,y+b},
      quality=c.quality,create_build_effect_smoke=false})
  end
  local source=pole(0,0)
  local function wire(e)
    return e.get_wire_connector(defines.wire_connector_id.pole_copper,true)
  end
  local origin=wire(source)
  local row={name=c.name,quality=c.quality,size=width,supply=proto.get_supply_area_distance(c.quality),
    reach=reach,auto=proto.auto_connect_up_to_n_wires,samples={},covered={}}
  for dx=0,math.floor(reach)+1 do
    local edge=math.sqrt(math.max(0,reach^2-dx^2))
    for dy=math.floor(edge),math.floor(edge)+1 do
      local other=pole(dx,dy)
      row.samples[#row.samples+1]={dx,dy,origin.can_wire_reach(wire(other))}
      other.destroy()
    end
  end
  local peers={}
  for _,p in ipairs({{1,0},{1,1},{0,1},{-1,1},{-1,0},{-1,-1},{0,-1},{1,-1}}) do
    local e=pole(3*p[1],3*p[2])
    peers[#peers+1]=e
    origin.connect_to(wire(e),true)
  end
  row.degree=origin.connection_count
  local inv=game.create_inventory(2)
  local bp,copy=inv[1],inv[2]
  bp.set_stack{name="blueprint"}
  bp.create_blueprint{surface=s,force="player",area={{x-4,y-4},{x+4,y+4}}}
  copy.set_stack{name="blueprint"}
  assert(copy.import_stack(bp.export_stack())==0)
  local ghosts=copy.build_blueprint{surface=s,force="player",position={x+20,y},
    build_mode=defines.build_mode.forced}
  local built={}
  for _,g in ipairs(ghosts) do
    local _,e=g.revive()
    assert(e)
    built[#built+1]=e
  end
  row.restored=0
  for _,e in ipairs(built) do row.restored=math.max(row.restored,wire(e).connection_count) end
  for _,e in ipairs(built) do e.destroy() end
  inv.destroy()
  for _,e in ipairs(peers) do e.destroy() end
  local a=math.floor(x)+1
  assert(s.create_entity{name="ee-infinity-accumulator-primary-output",force="player",
    position={a+1,math.floor(y)}})
  for _,test in ipairs(c.tests) do
    local entity=assert(s.create_entity{name=test[1],force="player",
      position={math.floor(x)+test[2]+0.5,math.floor(y)+test[3]+0.5}})
    loads[#loads+1]={e=entity,r=row}
  end
  rows[i]=row
end
script.on_event(defines.events.on_tick,function(ev)
  if ev.tick==1 then
    local s=game.create_surface("power-test",{default_enable_all_autoplace_controls=false,
      autoplace_settings={entity={treat_missing_as_default=false}}})
    s.request_to_generate_chunks({0,0},10)
    s.force_generate_chunk_requests()
    for i,c in ipairs(cfg)do build(s,c,i) end
  elseif ev.tick==30 then
    for _,t in ipairs(loads) do
      local covered=t.r.covered
      covered[#covered+1]=t.e.is_connected_to_electric_network()
    end
    helpers.write_file("results.json",helpers.table_to_json(rows),false)
  end
end)
