-- The circuit controls the machine. Only the upstream pipe has a test supply.
local cases=helpers.json_to_table(require("cases"))
local results,units={},{}
local function setup()
  local f=game.forces.player
  f.research_all_technologies()
  local s=game.surfaces.nauvis
  s.request_to_generate_chunks({0,0},4)
  s.force_generate_chunk_requests()
  for _,e in pairs(s.find_entities{{-80,-70},{80,70}}) do
    if e.valid and e.type~="character" then e.destroy() end
  end
  local tiles={}
  for x=-80,80 do for y=-70,70 do tiles[#tiles+1]={name="concrete",position={x,y}} end end
  s.set_tiles(tiles,true,true,true)
  local inv=game.create_inventory(1)
  local bp=inv[1]
  for i,spec in ipairs(cases) do
    local x,y=(i-1)%8*18-65,math.floor((i-1)/8)*17-59
    bp.set_stack{name="blueprint"}
    assert(bp.import_stack(spec.text)==0)
    bp.build_blueprint{surface=s,force=f,position={x,y},build_mode=defines.build_mode.forced}
    local u={}
    for _,g in pairs(s.find_entities_filtered{area={{x-7,y-7},{x+7,y+7}},type="entity-ghost"}) do
      local _,e=g.revive()
      assert(e,g.valid and g.ghost_name or "revive")
      u[e.type]=e
    end
    assert(s.create_entity{name="substation",position={x+5,y+1},force=f})
    local power=assert(s.create_entity{name="electric-energy-interface",position={x+5,y-2},force=f})
    power.power_production=1e7
    local row={key=spec.key,leaked=0,pumped=0,changes=0,crafts=0,seen={}}
    units[i]={m=assert(u["assembling-machine"]),pipe=assert(u.pipe),pump=assert(u.pump),spec=spec,r=row}
    results[i]=row
  end
  inv.destroy()
end
script.on_event(defines.events.on_tick,function(event)
  local tick=event.tick
  if tick==1 then setup() end
  for _,u in ipairs(units) do
    local r=u.r
    local recipe=u.m.get_recipe()
    local k=recipe and recipe.name or "-"
    if tick>240 then
      if tick<=3600 then
        r.pumped=r.pumped+u.pump.pumped_last_tick
        if u.last~=k then r.changes=r.changes+1 end
        r.seen[k]=(r.seen[k] or 0)+1
      elseif tick>3630 then
        r.leaked=r.leaked+u.pump.pumped_last_tick
      end
    end
    u.last=k
    u.pipe.set_fluid(1,{name=u.spec.fluid,amount=tick>3600 and 10 or 100})
    if tick==3899 then
      r.crafts=u.m.products_finished
      r.per_second=r.pumped*60/(3600-240)
      r.energy=u.m.energy
    end
  end
  if tick==3899 then helpers.write_file("results.json",helpers.table_to_json(results),false) end
end)
