local cfg = helpers.json_to_table(require("cases"))
local contexts = {}
local transfer=cfg.shipments and require("transfers")
local initial_cargo
local statuses = {}
for name,id in pairs(defines.entity_status) do statuses[id]=name end
local force

local function fail(c,msg)
  if not c.seen[msg] then c.errors[#c.errors+1]=msg c.seen[msg]=true end
end
local function qname(q) return type(q)=="string" and q or (q and q.name) or "normal" end
local function coord(c,e)
  return {x=e.position.x-c.dx,y=e.position.y-c.dy}
end
local function detail(c,e)
  local p=coord(c,e)
  return e.name.." ("..p.x..","..p.y..")"
end
local function is_machine(e)
  return e and (e.type=="assembling-machine" or e.type=="furnace")
end

-- find_entity with a prototype name defaults to normal quality.
local function placed(surface,name,pos)
  return surface.find_entities_filtered{name=name,position=pos,limit=1}[1]
end

local array_surface
local isolated={}
local function prepare_surface(i,size,spec)
  if spec and (spec.native or spec.heating or spec.lightning) then
    if spec.surface=="space-platform" then
      local platform=assert(force.create_space_platform{
        planet=spec.orbit or "nauvis",starter_pack="space-platform-starter-pack"})
      assert(platform.apply_starter_pack(true))
      if spec.clear_asteroids then isolated[platform.surface.index]={removed=0} end
      return platform.surface
    end
    local surface=game.planets[spec.surface].create_surface()
    -- Validate production on cleared land. Weather and freezing remain active.
    surface.no_enemies_mode=true
    return surface
  end
  local surface=game.create_surface("factory-"..i,{
    default_enable_all_autoplace_controls=false,
    autoplace_settings={entity={treat_missing_as_default=false}}})
  for name,value in pairs(spec and spec.properties or {}) do surface.set_property(name,value) end
  surface.request_to_generate_chunks({0,0},math.ceil(size/64)+1)
  surface.force_generate_chunk_requests()
  return surface
end

-- Only prepare the test plot. The starter hub and neighbouring plots have separate inventories.
local function prepare_plot(surface,spec,position)
  local w,h=math.ceil(spec.width/2)+4,math.ceil(spec.height/2)+4
  if surface.platform and math.abs(position[1])<w+8 and math.abs(position[2])<h+8 then
    position[1]=w+12
  end
  local cx,cy=position[1],position[2]
  local area={{cx-w,cy-h},{cx+w,cy+h}}
  if surface.platform then
    -- The foundation must join the starter hub across generated chunks.
    for x=0,cx,cx<0 and -32 or 32 do surface.request_to_generate_chunks({x,0},1) end
    for y=0,cy,cy<0 and -32 or 32 do surface.request_to_generate_chunks({cx,y},1) end
  end
  surface.request_to_generate_chunks(position,math.ceil(math.max(w,h)/32)+1)
  surface.force_generate_chunk_requests()
  local tiles={}
  if surface.platform then
    local function foundation(x,y)
      if surface.get_tile(x,y).name~="space-platform-foundation" then
        tiles[#tiles+1]={name="space-platform-foundation",position={x,y}}
      end
    end
    for x=0,cx,cx<0 and -1 or 1 do foundation(x,0) end
    for y=0,cy,cy<0 and -1 or 1 do foundation(cx,y) end
    for y=cy-h,cy+h do
      for x=cx-w,cx+w do foundation(x,y) end
    end
  else
    for _,e in pairs(surface.find_entities_filtered{area=area}) do
      if e.valid then e.destroy() end
    end
    for y=cy-h,cy+h do
      for x=cx-w,cx+w do tiles[#tiles+1]={name="concrete",position={x,y}} end
    end
  end
  surface.set_tiles(tiles,true,true,true)
  return area
end

local function environment(surface)
  if surface.platform then
    return {kind="platform",orbit=surface.platform.space_location.name,clearance=isolated[surface.index]}
  elseif surface.planet then
    return {kind="planet",name=surface.planet.name,no_enemies=surface.no_enemies_mode}
  end
  return {kind="lab"}
end

local function array_position(i)
  local a=cfg.array
  local x=((i-1)%a.cols-a.cols/2)*a.dx
  local y=(math.floor((i-1)/a.cols)-a.rows/2)*a.dy
  return {x+a.dx/2,y+a.dy/2}, {{x,y},{x+a.dx,y+a.dy}}
end

local function commission(i,spec)
  local c={spec=spec,errors={},seen={},sinks={},sources={},machines={},power={},arms={},
           solved=0,modules=0,revived=0,direct=0,underground=0,samples={},totals={},counts={},meaning={}}
  local surface=array_surface or prepare_surface(i,math.max(spec.width,spec.height),spec)
  c.surface=surface
  if spec.heating then
    assert(surface.planet and surface.planet.name==spec.surface,"missing cold planet")
    c.freezable,c.heat_nodes,c.burners={},{},{}
    c.heating={planet=surface.planet.name,checked_ticks=0,frozen_ticks=0,fueled_sources=0,
               stored_delta_j=0,prototype_watts=0,
               startup_fuel=0,fuel_used=0,feeder_fuel=0}
    for k,v in pairs(spec.heating) do c.heating[k]=v end
  end
  c.properties={}
  for name in pairs(spec.properties or {}) do c.properties[name]=surface.get_property(name) end
  local position={0,0}
  local area=nil
  if cfg.array then position,area=array_position(i) end
  c.environment=environment(surface)
  if spec.hand_limits then
    c.environment.hand_limits={level=spec.hand_limits.level,ordinary=1+force.inserter_stack_size_bonus,
      bulk=1+force.bulk_inserter_capacity_bonus,layers=1+force.belt_stack_size_bonus}
  end
  if surface.planet or surface.platform then area=prepare_plot(surface,spec,position) end
  c.area=area
  local inv=game.create_inventory(1)
  local bp=inv[1]
  bp.set_stack({name="blueprint"})
  assert(bp.import_stack(spec.text)==0,"exchange import failed")
  local entries=bp.get_blueprint_entities()
  if #entries~=spec.entities then fail(c,"lost blueprint entries") end
  bp.build_blueprint{surface=surface,force=force,position=position,build_mode=defines.build_mode.forced}
  local ghosts=surface.find_entities_filtered{type="entity-ghost",area=area}
  local function revive(g)
    if g.valid then
      local label=g.ghost_name.." "..g.position.x..","..g.position.y
      local _,e=g.revive{raise_revive=true}
      if e then c.revived=c.revived+1 else fail(c,"revive "..label) end
    end
  end
  -- A rolling stock ghost can only be revived on an existing track.
  for _,g in pairs(ghosts) do if g.valid and g.ghost_name=="straight-rail" then revive(g) end end
  for _,g in pairs(ghosts) do revive(g) end
  if c.revived~=spec.entities then fail(c,"revived "..c.revived.."/"..spec.entities) end
  for _,proxy in pairs(surface.find_entities_filtered{type="item-request-proxy",area=area}) do
    if proxy.valid then
      local target=assert(proxy.proxy_target)
      for _,req in pairs(proxy.insert_plan) do
        for _,pos in pairs(req.items.in_inventory or {}) do
          local dest=assert(target.get_inventory(pos.inventory))[pos.stack+1]
          assert(not dest.valid_for_read)
          assert(dest.set_stack{name=req.id.name,quality=qname(req.id.quality),count=pos.count or 1})
          c.modules=c.modules+(pos.count or 1)
        end
      end
      proxy.destroy()
    end
  end
  if c.modules~=spec.modules then fail(c,"module requests "..c.modules.."/"..spec.modules) end
  local entities=surface.find_entities_filtered{force=force,area=area}
  local left,top,right=1e6,1e6,-1e6
  for _,e in pairs(entities) do
    if e.name~="ee-infinity-loader-chest" then
      left=math.min(left,e.position.x)
      right=math.max(right,e.position.x)
      top=math.min(top,e.position.y)
    end
  end
  c.dx,c.dy=left-spec.min_x,top-spec.min_y
  c.equipment={}
  c.intake={}
  local pole_sites={}
  local function pole_key(p) return (p.x*2)..","..(p.y*2) end
  for _,p in ipairs(spec.power.devices or {}) do pole_sites[pole_key(p)]=p.name end
  local ns=0
  local seeded=0
  for _,e in pairs(entities) do
    if e.name~="ee-infinity-loader-chest" then
      ns=ns+1
      if c.heating then
        if e.is_freezable then
          c.freezable[#c.freezable+1]=e
          c.heating.prototype_watts=c.heating.prototype_watts+60*e.prototype.heating_energy
        end
        local tower=e.name=="heating-tower"
        if tower or e.name=="heat-pipe" then c.heat_nodes[#c.heat_nodes+1]=e end
        if tower or (e.name=="burner-inserter" and placed(surface,"heating-tower",e.drop_position)) then
          c.burners[#c.burners+1]={burner=e.burner,tower=tower}
        end
      end
      local q=qname(e.quality)
      local special=is_machine(e) or e.type=="beacon" or e.type=="inserter"
      local expected=special and "legendary" or "normal"
      if e.type=="electric-pole" then
        if spec.power.devices then
          local site=pole_key(coord(c,e))
          if pole_sites[site]~=e.name then fail(c,"power pole mismatch "..detail(c,e)) end
          pole_sites[site]=nil
        elseif e.name~=spec.power.pole then fail(c,"power pole mismatch") end
        expected=spec.power.quality
      end
      if q~=expected then fail(c,"quality "..detail(c,e).." "..q) end
      c.equipment[q]=(c.equipment[q] or 0)+1
      c.counts[e.name]=(c.counts[e.name] or 0)+1
      if spec.clean_edges and not (spec.heat_border and e.name=="heat-pipe") then
        local half=e.prototype.tile_width/2
        if e.direction==4 or e.direction==12 then half=e.prototype.tile_height/2 end
        local x=e.position.x-c.dx
        if spec.outlet_edge~=false and x+half>spec.left+spec.width-1 and e.name~="ee-infinity-pipe" and
            (e.name~="ee-infinity-loader" or e.loader_type~="input") then
          fail(c,"obstructed outlet "..detail(c,e))
        end
        if spec.inlet_edge~=false and x-half<spec.left+1 and e.name~="ee-infinity-pipe" and
            (e.name~="ee-infinity-loader" or e.loader_type~="output") then
          fail(c,"obstructed inlet "..detail(c,e))
        end
      end
      if is_machine(e) then c.machines[#c.machines+1]={e=e} end
      if spec.initial_stock and e.name=="centrifuge" then
        local recipe=e.get_recipe()
        local stock=spec.initial_stock
        if recipe and recipe.name==stock.recipe then
          local input=e.get_inventory(defines.inventory.crafter_input)
          seeded=seeded+input.insert{name=stock.item,count=stock.per_machine}
        end
      end
      if is_machine(e) or e.type=="beacon" or e.type=="inserter" or e.type=="pump" or
          e.type=="decider-combinator" or e.type=="arithmetic-combinator" or e.type=="roboport" then
        c.power[#c.power+1]=e
      end
      if e.type=="inserter" then c.arms[#c.arms+1]=e end
      if e.type=="underground-belt" then
        local n=e.underground_belt_neighbour
        if not n or n.direction~=e.direction or n.belt_to_ground_type==e.belt_to_ground_type then
          fail(c,"underground "..detail(c,e))
        elseif e.belt_to_ground_type=="input" then c.underground=c.underground+1 end
      end
      if e.name=="ee-infinity-loader" then
        local a,b=e.get_filter(1),e.get_filter(2)
        if e.loader_type=="input" then
          if a or b then fail(c,"filtered output") end
          if e.position.x~=right or e.direction~=4 then fail(c,"output location "..detail(c,e)) end
          local tile={e.position.x-1,e.position.y}
          local belt=placed(surface,"turbo-transport-belt",tile) or placed(surface,"turbo-underground-belt",tile)
          assert(belt and belt.direction==4 and (belt.type=="transport-belt" or
            belt.belt_to_ground_type=="output"),"missing final straight belt")
          c.sinks[#c.sinks+1]={e=e,belt=belt,lines={belt.get_transport_line(1),belt.get_transport_line(2)},
            last={},total=0,lanes={0,0},lane_short={0,0},lane_now={0,0},second=0,series={},misses=0,peak=0}
        else
          if e.position.x~=left or e.direction~=4 then fail(c,"input location "..detail(c,e)) end
          if not a or not b then fail(c,"incomplete input filters") end
          local source={position=coord(c,e),kind="item",a=a and a.name,b=b and b.name}
          c.sources[#c.sources+1]=source
          if cfg.activity then
            source.lanes={0,0}
            c.intake[#c.intake+1]={row=source,lines={e.get_transport_line(1),e.get_transport_line(2)},last={}}
          end
        end
      elseif e.name=="ee-infinity-pipe" then
        local filter=e.get_infinity_pipe_filter()
        if filter and filter.mode=="at-most" then
          if e.position.x~=right or filter.percentage~=0 then fail(c,"fluid outlet "..detail(c,e)) end
          c.sinks[#c.sinks+1]={e=e,fluid=filter.name,total=0,lanes={},lane_short={},second=0,series={},
            inventory={},previous=0,misses=0,peak=0}
        else
          if not filter or e.position.x~=left then fail(c,"fluid source "..detail(c,e)) end
          c.sources[#c.sources+1]={position=coord(c,e),kind="fluid",filter=filter}
        end
      elseif e.name:sub(1,3)=="ee-" and e.name~="ee-infinity-accumulator-primary-output" then
        fail(c,"unknown boundary "..e.name)
      end
    end
  end
  if next(pole_sites) then fail(c,"missing power pole") end
  if ns~=spec.entities then fail(c,"physical entities "..ns.."/"..spec.entities) end
  if spec.initial_stock and seeded~=spec.initial_stock.total then fail(c,"initial stock "..seeded) end
  if c.counts["ee-infinity-accumulator-primary-output"]~=1 then fail(c,"power source count") end
  assert(#c.sinks==#spec.sinks,"wrong sink count")
  table.sort(c.sinks,function(a,b) return a.e.position.y<b.e.position.y end)
  for k,t in ipairs(c.sinks) do
    t.name=spec.sinks[k].name
    t.target=spec.sinks[k].rate
    if t.fluid then
      assert(t.name==t.fluid and spec.sinks[k].fluid_products,"unexpected fluid outlet")
      t.producers={}
      for _,ref in ipairs(c.machines) do
        local recipe=ref.e.get_recipe()
        local product=recipe and spec.sinks[k].fluid_products[recipe.name]
        if product then
          t.producers[#t.producers+1]={ref=ref,product=product,recipe=recipe}
        end
      end
      if #t.producers==0 then fail(c,"missing fluid producer "..t.name) end
    else
      -- The exposed output of an underground belt spans half a tile. Both
      -- lanes are sampled each tick, before the loader removes the stack.
      local length=t.belt.type=="underground-belt" and 0.5 or 1
      for _,line in ipairs(t.lines) do
        if line.line_length~=length then fail(c,"meter not straight "..detail(c,t.belt)) end
      end
    end
  end
  c.regulators={}
  for _,m in ipairs(spec.regulators or {}) do
    local p={m.tile[1]+c.dx+.5,m.tile[2]+c.dy+.5}
    local belt=assert(placed(surface,m.belt,p))
    local row={tile=m.tile,a=m.item,lanes={0,0},ticks=0,windows=0}
    c.regulators[#c.regulators+1]=row
    c.intake[#c.intake+1]={row=row,lines={belt.get_transport_line(1),belt.get_transport_line(2)},last={}}
  end
  c.guards={}
  for _,g in ipairs(spec.guards or {}) do
    local bins={}
    for _,p in ipairs(g.bins) do
      local e=assert(placed(surface,"steel-chest",{c.dx+p[1],c.dy+p[2]}))
      bins[#bins+1]=e.get_inventory(defines.inventory.chest)
    end
    local machine=nil
    for _,ref in ipairs(c.machines) do
      local p=coord(c,ref.e)
      if p.x==g.consumer[1] and p.y==g.consumer[2] then machine=ref.e end
    end
    assert(machine,"missing buffer consumer")
    local report={recipe=machine.get_recipe().name,consumer=g.consumer,minimum={},maximum={},
                  empty_ticks={},lack_ticks={},missing={},shortage_ticks=0,ticks=0}
    local need={}
    for _,it in pairs(machine.get_recipe().ingredients) do
      if it.type=="item" then need[it.name]=it.amount end
    end
    for _,k in ipairs(g.items) do
      report.minimum[k]=1e9
      report.maximum[k]=0
      report.empty_ticks[k]=0
      report.lack_ticks[k]=0
      assert(need[k],"mismatched switching product")
    end
    c.guards[#c.guards+1]={bins=bins,machine=machine,input=machine.get_inventory(defines.inventory.crafter_input),
                           need=need,items=g.items,report=report}
  end
  if cfg.surface_activity then
    c.surface_lanes={}
    c.belts={}
    c.snapshots=0
    for _,e in pairs(entities) do
      if e.type=="transport-belt" then
        local p=coord(c,e)
        local counts={p.x,p.y,0,0,0,0}
        c.surface_lanes[#c.surface_lanes+1]=counts
        c.belts[#c.belts+1]={e.get_transport_line(1),e.get_transport_line(2),counts}
      end
    end
  end
  c.probes={}
  if cfg.activity then
    for _,m in ipairs(spec.meters or {}) do
      local p={m.tile[1]+c.dx+.5,m.tile[2]+c.dy+.5}
      local e=assert(placed(surface,m.belt,p))
      m.samples=0
      m.seen={0,0}
      m.items={0,0}
      m.materials={{},{}}
      c.probes[#c.probes+1]={meter=m,lines={e.get_transport_line(1),e.get_transport_line(2)}}
    end
  end
  if c.heating then
    c.heating.freezable=#c.freezable
    if #c.heat_nodes~=c.heating.pipes+c.heating.sources or #c.burners~=2*c.heating.sources then
      fail(c,"incomplete heat network or fuel supply")
    end
  end
  c.stats=force.get_item_production_statistics(surface)
  c.fluid_stats=force.get_fluid_production_statistics(surface)
  inv.destroy()
  return c
end

local function counters(c)
  local flows={}
  for _,name in ipairs(cfg.materials) do
    if prototypes.item[name] then
      flows[name]={produced=c.stats.get_input_count{name=name},used=c.stats.get_output_count{name=name}}
    else
      flows[name]={produced=c.fluid_stats.get_input_count(name),used=c.fluid_stats.get_output_count(name)}
    end
  end
  return flows
end

-- With a fixed productivity bonus, the two partial bars determine how many
-- ordinary and bonus crafts are included in products_finished.
local function ordinary_crafts(c,e,recipe,limit)
  local finished=e.products_finished
  local ratio=math.min(limit,e.productivity_bonus+recipe.productivity_bonus)
  local base=(finished+e.bonus_progress-ratio*e.crafting_progress)/(1+ratio)
  local ordinary=math.floor(base+0.5)
  if math.abs(base-ordinary)>0.25 or ordinary<0 or ordinary>finished then
    fail(c,"ambiguous productivity counter for "..detail(c,e))
  end
  return ordinary
end

-- Whole-surface counters omit returned materials such as barrels. Time the
-- factory between snapshots so reading each producer adds no probe cost to a tick.
local function production(c)
  local totals=counters(c)
  if not c.spec.hidden_products or not next(c.spec.hidden_products) then return totals end
  for _,plot in ipairs(contexts) do
    if plot.surface==c.surface then
      for _,ref in ipairs(plot.machines) do
        local recipe=ref.e.get_recipe()
        local hidden=recipe and plot.spec.hidden_products[recipe.name]
        if hidden then
          local limit=plot.spec.catalyst_limits[recipe.name]
          local n=limit and ordinary_crafts(plot,ref.e,recipe,limit) or ref.e.products_finished
          for name,quantity in pairs(hidden) do
            if totals[name] then totals[name].produced=totals[name].produced+n*quantity end
          end
        end
      end
    end
  end
  return totals
end

local function inspect(c,at_start)
  if at_start then
    c.initial_flow=counters(c)
    c.switches={}
  end
  if at_start and cfg.arm_activity then
    c.hands={}
    for _,arm in ipairs(c.arms) do
      local source,sink=arm.pickup_target,arm.drop_target
      local stack=arm.held_stack
      local row={position=coord(c,arm),name=arm.name,quality=qname(arm.quality),
                 source=source and coord(c,source),destination=sink and coord(c,sink),
                 source_name=source and source.name,destination_name=sink and sink.name,
                 items={},moved=0,occupied_ticks=0,transfers=0,peak=0}
      c.hands[#c.hands+1]={stack=stack,row=row,amount=stack.valid_for_read and stack.count or 0,
                           held=stack.valid_for_read and stack.name or nil}
    end
  end
  local machines={}
  for _,ref in ipairs(c.machines) do
    local e=ref.e
    if at_start then
      ref.start=e.products_finished
      ref.states={}
      ref.run_ticks={}
      ref.completions={}
      ref.count=ref.start
      ref.set_recipe=e.type=="assembling-machine" and e.get_control_behavior() and
        e.get_control_behavior().circuit_set_recipe or false
      ref.automatic=e.type=="furnace"
      if e.burner then
        ref.burner=e.burner
        ref.remaining=e.burner.remaining_burning_fuel
        ref.fuel_used=0
      end
      ref.lacking={}
      ref.quantities={}
      ref.input=e.get_inventory(defines.inventory.crafter_input)
      local fixed=e.get_recipe()
      ref.catalyst_limit=fixed and c.spec.catalyst_limits and c.spec.catalyst_limits[fixed.name]
      if ref.catalyst_limit then
        if ref.set_recipe then fail(c,"changed recipe with catalyst counters") end
        ref.base_start=ordinary_crafts(c,e,fixed,ref.catalyst_limit)
      end
      if not ref.set_recipe and fixed and ref.input then
        for _,ingredient in pairs(fixed.ingredients) do
          if ingredient.type=="item" then
            ref.quantities[ingredient.name]=ingredient.amount
          end
        end
      end
      if ref.set_recipe or ref.automatic then
        local recipe=e.get_recipe()
        ref.prev=recipe and recipe.name
        c.switches[#c.switches+1]=ref
      end
      ref.changes=0
    else
      local recipe=e.get_recipe()
      -- An idle furnace can forget its active recipe before the final snapshot.
      local recipe_name=recipe and recipe.name
      if ref.automatic then
        recipe_name=recipe_name or ref.prev
        if e.products_finished>ref.start and not recipe_name then fail(c,"missing furnace recipe "..detail(c,e)) end
        if ref.changes>0 then fail(c,"multiple furnace recipes "..detail(c,e)) end
      end
      local ordinary=ref.catalyst_limit and ordinary_crafts(c,e,recipe,ref.catalyst_limit)
      local bins=e.get_inventory(defines.inventory.crafter_input)
      local seg={}
      for j=1,e.fluids_count do seg[j]=e.has_fluid_segment(j) and e.get_fluid_segment_id(j) or 0 end
      local towers={}
      for _,b in pairs(e.get_beacons()) do
        local pos=coord(c,b)
        towers[#towers+1]={pos.x,pos.y}
      end
      local modules=e.get_module_inventory()
      local prod_slots=modules and modules.get_item_count{name="productivity-module-3",quality="legendary"} or 0
      local speed_slots=modules and modules.get_item_count{name="speed-module-3",quality="legendary"} or 0
      machines[#machines+1]={name=e.name,recipe=recipe_name,position=coord(c,e),
        productivity_modules=prod_slots,speed_modules=speed_slots,
        fuel=ref.fuel,fuel_used=ref.fuel_used,
        consumption_bonus=e.consumption_bonus,
        status=statuses[e.status],beacons=#towers,towers=towers,speed=e.crafting_speed,prod=e.productivity_bonus,
        crafts=e.products_finished-(ref.start or 0),lifetime=e.products_finished,fluids=e.get_fluid_contents(),
        ordinary_lifetime=ordinary,ordinary_crafts=ordinary and ordinary-ref.base_start,
        states=ref.states,lacking=ref.lacking,run_ticks=ref.run_ticks,completions=ref.completions,
        set_recipe=ref.set_recipe,changes=ref.changes,
        inputs=bins and bins.get_contents(),segments=seg}
    end
  end
  for _,t in ipairs(c.sinks) do
    local produced=t.fluid and c.fluid_stats.get_input_count(t.name) or
      c.stats.get_input_count{name=t.name,quality="normal"}
    if at_start then
      t.initial=produced
    elseif t.fluid then
      t.reported=produced-t.initial
      t.produced=t.made-t.initial_made
    else
      t.produced=produced-t.initial
    end
  end
  return machines
end

local function stocks(c)
  for _,pair in ipairs(c.guards) do
    local r=pair.report
    r.ticks=r.ticks+1
    local starved=(pair.machine.status==defines.entity_status.item_ingredient_shortage)
    if starved then
      r.shortage_ticks=r.shortage_ticks+1
      for k,n in pairs(pair.need) do
        if pair.input.get_item_count(k)<n then r.missing[k]=(r.missing[k] or 0)+1 end
      end
    end
    for _,k in ipairs(pair.items) do
      local stock=0
      for _,inv in ipairs(pair.bins) do stock=stock+inv.get_item_count(k) end
      if stock<r.minimum[k] then r.minimum[k]=stock end
      if stock>r.maximum[k] then r.maximum[k]=stock end
      if stock==0 then r.empty_ticks[k]=r.empty_ticks[k]+1 end
      r.lack_ticks[k]=r.missing[k] or 0
    end
  end
end

local function occupancy(c)
  if c.belts then
    c.snapshots=c.snapshots+1
    for _,t in ipairs(c.belts) do
      local a,b,row=t[1].get_item_count(),t[2].get_item_count(),t[3]
      if a>0 then row[3]=row[3]+1 end
      if b>0 then row[4]=row[4]+1 end
      row[5],row[6]=row[5]+a,row[6]+b
    end
  end
  for _,ref in ipairs(c.probes) do
    local m=ref.meter
    m.samples=m.samples+1
    for k,line in ipairs(ref.lines) do
      local n=line.get_item_count()
      if n>0 then
        m.seen[k]=m.seen[k]+1
        if m.seen[k]==1 or m.samples%17==0 then
          for _,e in pairs(line.get_detailed_contents()) do
            m.materials[k][e.stack.name]=true
          end
        end
      end
      m.items[k]=m.items[k]+n
    end
  end
end

local function track_hands(c)
  for _,ref in ipairs(c.hands) do
    local row,stack=ref.row,ref.stack
    local amount=stack.valid_for_read and stack.count or 0
    if ref.amount>amount then
      local n=ref.amount-amount
      row.moved=row.moved+n
      row.items[ref.held]=(row.items[ref.held] or 0)+n
      if amount==0 then row.transfers=row.transfers+1 end
    elseif amount>ref.amount then
      ref.held=stack.name
    end
    if amount>0 then
      row.occupied_ticks=row.occupied_ticks+1
      if amount>row.peak then row.peak=amount end
    end
    ref.amount=amount
  end
end

-- A burner consumes at most one of the supported fuel items per tick. Its
-- remaining energy includes a partial item at each end of a sampling window.
local function heat_fuel(c,ref,prime)
  local h=c.heating
  local item=ref.burner.currently_burning
  local active=item and item.name.name==h.fuel
  local remaining=active and ref.burner.remaining_burning_fuel or 0
  if active and not ref.seen then
    if ref.tower then h.fueled_sources=h.fueled_sources+1 end
    ref.seen=true
  end
  local energy=(ref.remaining or 0)-remaining
  if energy<0 then energy=energy+h.fuel_joules end
  ref.remaining=remaining
  return prime and 0 or energy/h.fuel_joules
end

-- Compare fuel heat to demand after accounting for the heat stored in pipes and towers.
local function heat_snapshot(c,start)
  local h=c.heating
  local stored=0
  for _,e in ipairs(c.heat_nodes) do
    local capacity=e.name=="heating-tower" and h.tower_capacity or h.pipe_capacity
    stored=stored+e.temperature*capacity
  end
  if start then
    c.initial_heat=stored
  else
    h.stored_delta_j=h.stored_delta_j+(stored-c.initial_heat)
    h.net_watts=(h.fuel_used*h.heat_joules-h.stored_delta_j)*60/h.checked_ticks
  end
end

local function heat_tick(c,warming)
  local h=c.heating
  for _,ref in ipairs(c.burners) do
    local used=heat_fuel(c,ref,false)
    if warming then
      h.startup_fuel=h.startup_fuel+used
    elseif ref.tower then
      h.fuel_used=h.fuel_used+used
    else
      h.feeder_fuel=h.feeder_fuel+used
    end
  end
  if warming and h.ready_tick then return end
  local low,high=math.huge,0
  for _,e in ipairs(c.heat_nodes) do
    local t=e.temperature
    if t<low then low=t end
    if t>high then high=t end
  end
  if warming then
    if not h.initial_c then h.initial_c=high end
    if low<h.freezing_c then return end
    for _,e in ipairs(c.freezable) do if e.frozen then return end end
    h.ready_tick=game.tick
    return
  end
  h.minimum_c=math.min(h.minimum_c or low,low)
  h.maximum_c=math.max(h.maximum_c or high,high)
  h.checked_ticks=h.checked_ticks+1
  if not h.ready_tick then fail(c,"heat network not ready during warmup") end
  if low<h.freezing_c then fail(c,"cold heat network") end
  for _,e in ipairs(c.freezable) do
    if e.frozen then
      h.frozen_ticks=h.frozen_ticks+1
      fail(c,"frozen "..detail(c,e))
    end
  end
end

local function track(c)
  if c.heating then heat_tick(c,false) end
  -- Recipe transitions are required for exact per-item counts even in a short commissioning pass.
  for _,ref in ipairs(c.machines) do
    if ref.burner then
      local active=ref.burner.currently_burning
      local remaining=ref.burner.remaining_burning_fuel
      if active then
        ref.fuel=active.name.name
        ref.energy_per_item=active.name.fuel_value
      end
      if ref.energy_per_item then
        -- One burner can replace at most one fuel item in a tick for these prototypes.
        local delta=ref.remaining-remaining
        if delta<0 then delta=delta+ref.energy_per_item end
        ref.fuel_used=ref.fuel_used+delta/ref.energy_per_item
      end
      ref.remaining=remaining
    end
    local code=ref.e.status
    local state=statuses[code] or "unclassified"
    ref.states[state]=(ref.states[state] or 0)+1
    if code==defines.entity_status.item_ingredient_shortage then
      for name,amount in pairs(ref.quantities) do
        if ref.input.get_item_count(name)<amount then
          ref.lacking[name]=(ref.lacking[name] or 0)+1
        end
      end
    end
    if ref.set_recipe or ref.automatic then
      local recipe=ref.e.get_recipe()
      local done=ref.e.products_finished
      -- A fast furnace can start, finish and clear a batch between tick samples.
      if ref.automatic and not recipe and done>ref.count then
        local previous=ref.e.previous_recipe
        if previous then
          local id=previous.name
          recipe=type(id)=="string" and {name=id} or id
        end
      end
      local active=recipe and recipe.name or ref.prev
      if active and done>ref.count then
        ref.completions[active]=(ref.completions[active] or 0)+done-ref.count
      end
      ref.count=done
      if recipe then
        local name=recipe.name
        if ref.prev and ref.prev~=name then ref.changes=ref.changes+1 end
        ref.prev=name
        if code==defines.entity_status.working then
          ref.run_ticks[name]=(ref.run_ticks[name] or 0)+1
        end
      end
    end
  end
end

local function track_input(c,first)
  for _,sample in ipairs(c.intake) do
    if sample.row.ticks then
      if first then sample.row.windows=sample.row.windows+1
      else sample.row.ticks=sample.row.ticks+1 end
    end
    local current={}
    for lane,line in ipairs(sample.lines) do
      for _,item in ipairs(line.get_detailed_contents()) do
        local id=item.unique_id
        if not first and not sample.last[id] then
          sample.row.lanes[lane]=sample.row.lanes[lane]+item.stack.count
          if item.stack.name~=sample.row.a or item.stack.quality.name~="normal" then
            fail(c,"invalid input contents "..item.stack.name)
          end
        end
        current[id]=true
      end
    end
    sample.last=current
  end
end

-- A side load at the last tile can spend less than four ticks on the line.
-- Transport IDs distinguish consecutive stacks when the loader drains every tick.
local function count_belt(c,t)
  local current={}
  local n=0
  for lane,l in ipairs(t.lines) do
    for _,item in ipairs(l.get_detailed_contents()) do
      local id=item.unique_id
      if current[id] then fail(c,"duplicate transport id") end
      current[id]=true
      if item.stack.name~=t.name or item.stack.quality.name~="normal" then
        fail(c,"mixed output "..t.name.." got "..item.stack.name)
      end
      if not t.last[id] then
        n=n+item.stack.count
        t.lane_now[lane]=t.lane_now[lane]+item.stack.count
      end
    end
  end
  t.last=current
  return n
end

-- A terminal fluid has one drain, no other consumers and one pipe segment.
-- Count local craft completions so replicas on the same surface stay independent.
local function count_fluid(c,t,elapsed)
  local segment=t.e.get_fluid_segment_fluid(1)
  local drain_id=t.e.get_fluid_segment_id(1)
  if segment and segment.name~=t.name then fail(c,"mixed fluid at "..t.name) end
  local stored=segment and segment.amount or 0
  -- Frozen pipes temporarily separate producers from the drain. Count each
  -- isolated segment once until thaw or the sampling boundary, whichever comes first.
  local settling=c.heating and not c.heating.ready_tick and elapsed<cfg.warmup*60
  local isolated=settling and {}
  local made=0
  for _,producer in ipairs(t.producers) do
    local ref,p=producer.ref,producer.product
    local e=ref.e
    local finished=e.products_finished
    made=made+finished*p.amount
    if p.exempt>0 then
      local ordinary=ordinary_crafts(c,e,producer.recipe,p.limit)
      made=made-(finished-ordinary)*p.exempt
    end
    -- A flow-through box already contributes its share to the pipe segment.
    for i=1,e.fluids_count do
      local box=e.get_fluid(i)
      if box and box.name==t.name then
        if not e.has_fluid_segment(i) then
          stored=stored+box.amount
        elseif e.get_fluid_segment_id(i)~=drain_id then
          if settling then
            local id=e.get_fluid_segment_id(i)
            if not isolated[id] then
              local part=e.get_fluid_segment_fluid(i)
              stored=stored+(part and part.amount or 0)
              isolated[id]=true
            end
          else
            fail(c,"disconnected fluid output at "..detail(c,e))
          end
        end
      end
    end
  end
  local delivered=made-stored
  local n=delivered-t.previous
  t.previous=delivered
  t.made=made
  if elapsed==cfg.warmup*60 then
    t.inventory.start=stored
    t.initial_made=made
  end
  t.inventory["end"]=stored
  if elapsed==0 then return 0 end
  if n < -0.000001 then fail(c,"negative fluid delivery for "..t.name) end
  if cfg.stall and elapsed>cfg.stall[1]*60 and elapsed<=cfg.stall[2]*60 and n>0.00001 then
    fail(c,"delivery through closed fluid outlet for "..t.name)
  end
  return math.max(0,n)
end

local function measure(c,elapsed)
  local seconds=elapsed/60
  for _,t in ipairs(c.sinks) do
    if t.fluid then
      if elapsed%60==0 then t.second=count_fluid(c,t,elapsed) end
    else
      t.second=t.second+count_belt(c,t)
    end
    if elapsed%60==0 then
      t.series[#t.series+1]=t.second
      if seconds>cfg.warmup then
        t.total=t.total+t.second
        if t.second+(t.fluid and 0.000001 or 0)<t.target then t.misses=t.misses+1 end
        for lane=1,#t.lanes do
          t.lanes[lane]=t.lanes[lane]+t.lane_now[lane]
          if t.lane_now[lane]<t.target/2 then t.lane_short[lane]=t.lane_short[lane]+1 end
        end
      end
      t.peak=math.max(t.peak,t.second)
      t.second=0
      if t.lane_now then t.lane_now[1],t.lane_now[2]=0,0 end
    end
  end
end

local function construction(c)
  if not c.counts.roboport then return nil end
  local count=0
  local network=nil
  for _,e in ipairs(c.power) do
    if e.type=="roboport" then
      local cell=e.logistic_cell
      if not cell or not cell.logistic_network then fail(c,"inactive "..detail(c,e)) return nil end
      if network and network~=cell.logistic_network then fail(c,"separate robot networks") end
      network=cell.logistic_network
      count=count+1
    end
  end
  if count~=c.counts.roboport then fail(c,"robot port count") return nil end
  local uncovered,logistics_missing=0,0
  local area=c.spec.construction_area or c.spec
  for i=0,area.width-1 do
    for j=0,area.height-1 do
      local p={c.dx+area.left+i+.5,c.dy+area.top+j+.5}
      local found=false
      for _,other in pairs(c.surface.find_logistic_networks_by_construction_area(p,force)) do
        if other==network then found=true break end
      end
      if not found then uncovered=uncovered+1 end
      if c.surface.find_logistic_network_by_position(p,force)~=network then
        logistics_missing=logistics_missing+1
      end
    end
  end
  if uncovered>0 then fail(c,"uncovered construction area "..uncovered) end
  if c.spec.logistics_required and logistics_missing>0 then
    fail(c,"uncovered logistics area "..logistics_missing)
  end
  return {ports=count,tiles=area.width*area.height,missing=uncovered,logistics_missing=logistics_missing}
end

local function finish(c)
  local machines=inspect(c,false)
  local networks={}
  for _,t in ipairs(c.spec.pipes or {}) do
    local p={x=t[1]+c.dx+.5,y=t[2]+c.dy+.5}
    local e=placed(c.surface,"pipe",p) or placed(c.surface,"ee-infinity-pipe",p)
            or placed(c.surface,"pipe-to-ground",p)
    if e and e.has_fluid_segment(1) then
      local id=tostring(e.get_fluid_segment_id(1))
      for _,sink in ipairs(c.sinks) do
        if sink.fluid==t[3] and tostring(sink.e.get_fluid_segment_id(1))~=id then
          fail(c,"disconnected outlet for "..sink.name)
        end
      end
      if networks[id] and networks[id]~=t[3] then
        fail(c,"fluid contact "..networks[id].." and "..t[3])
      end
      for material,amount in pairs(e.get_fluid_contents()) do
        if amount>0 and material~=t[3] then fail(c,"wrong fluid "..material.." at "..t[1]..","..t[2]) end
      end
      networks[id]=t[3]
    else
      fail(c,"missing pipe segment "..t[1]..","..t[2])
    end
  end
  local buffer_checks={}
  for _,pair in ipairs(c.guards) do
    local r=pair.report
    buffer_checks[#buffer_checks+1]=r
    if r.ticks~=cfg.seconds*60 then fail(c,"missing buffer samples") end
    for _,k in ipairs(pair.items) do
      if r.empty_ticks[k]>0 then
        fail(c,"empty buffer "..k.." at "..detail(c,pair.machine))
      elseif r.lack_ticks[k]>0 then
        fail(c,"consumer missing "..k.." at "..detail(c,pair.machine))
      end
    end
  end
  local network=nil
  local installed=0
  local module_grades={}
  for _,e in ipairs(c.power) do
    if not e.burner then
      if not e.electric_network_id or e.energy==0 then fail(c,"no power "..detail(c,e)) end
      if network and network~=e.electric_network_id then fail(c,"separate power networks") end
      network=e.electric_network_id
    end
    if is_machine(e) or e.type=="beacon" then
      local inv=e.get_module_inventory()
      if inv then
        for _,s in pairs(inv.get_contents()) do
          installed=installed+s.count
          local q=qname(s.quality)
          module_grades[q]=(module_grades[q] or 0)+s.count
        end
      end
    end
  end
  if installed~=c.modules then fail(c,"missing modules") end
  local idle=0
  for _,e in ipairs(c.arms) do
    local a,b=e.pickup_target,e.drop_target
    if is_machine(a) and is_machine(b) then c.direct=c.direct+1 end
    if not a or not b then idle=idle+1 end
  end
  local results={}
  for _,t in ipairs(c.sinks) do
    results[#results+1]={name=t.name,position=coord(c,t.e),target=t.target,series=t.series,
      total=t.total,rate=t.total/cfg.seconds,produced=t.produced,misses=t.misses,peak=t.peak,
      lanes=t.lanes,lane_short=t.lane_short,inventory=t.inventory,reported=t.reported}
  end
  local flows=counters(c)
  for name,count in pairs(flows) do
    count.produced=count.produced-c.initial_flow[name].produced
    count.used=count.used-c.initial_flow[name].used
  end
  if idle>0 then fail(c,"unconnected arms "..idle) end
  local loose=c.surface.find_entities_filtered{type="item-entity",area=c.area,limit=1}
  if loose[1] then fail(c,"items on ground "..detail(c,loose[1]).." "..loose[1].stack.name) end
  local hands=nil
  if c.hands then
    hands={}
    for _,ref in ipairs(c.hands) do hands[#hands+1]=ref.row end
  end
  if c.heating then
    if c.heating.checked_ticks~=60*cfg.seconds then fail(c,"incomplete heating record") end
  end
  local reach=construction(c)
  return {id=c.spec.id,surface=c.spec.surface or "nauvis",properties=c.properties,environment=c.environment,heating=c.heating,initial_stock=c.spec.initial_stock,construction=reach,errors=c.errors,revived=c.revived,modules=c.modules,installed=installed,hands=hands,
    metered=#c.regulators>0 and c.regulators or nil,
    buffer_checks=buffer_checks,counts=c.counts,inputs=c.sources,outputs=results,arms=#c.arms,direct=c.direct,fluid_segments=networks,
    equipment=c.equipment,module_qualities=module_grades,
    lanes=cfg.activity and c.spec.meters or nil,surface_lanes=c.surface_lanes,snapshots=c.snapshots,
    no_target=idle,machines=machines,underground_pairs=c.underground,flows=flows}
end

local function array_tick(tick)
  local a=cfg.array
  local elapsed=tick-60*cfg.warmup
  if elapsed<0 then return end
  local period=a.check+a.timed+1
  local offset=elapsed%period
  if offset>a.check then return end
  if offset==0 then
    for _,c in ipairs(contexts) do
      if c.heating then
        heat_snapshot(c,true)
        for _,ref in ipairs(c.burners) do heat_fuel(c,ref,true) end
      end
      -- Prime stack identities without retaining a partial sample.
      measure(c,0)
      if #c.regulators>0 then track_input(c,true) end
      for _,sink in ipairs(c.sinks) do sink.series[#sink.series]=nil end
    end
    if elapsed==0 and contexts[1] then
      contexts[1].baseline=production(contexts[1])
      if a.diagnose then
        for _,c in ipairs(contexts) do inspect(c,true) end
      end
    end
  else
    for _,c in ipairs(contexts) do
      measure(c,offset)
      if #c.regulators>0 then track_input(c,false) end
      if a.diagnose then track(c) elseif c.heating then heat_tick(c,false) end
      if c.heating and offset==a.check then heat_snapshot(c,false) end
      if #c.guards>0 then stocks(c) end
    end
  end
  if elapsed==a.rounds*period+a.check then
    local out={version=script.active_mods,plots={},flows={},elapsed=elapsed,
      warmup=cfg.warmup,levels=cfg.levels,environment=environment(array_surface)}
    for i,c in ipairs(contexts) do
      local plot={errors=c.errors,environment=c.environment,properties=c.properties,heating=c.heating,entities=c.revived,modules=c.modules,outputs={},x=c.dx,y=c.dy}
      for _,sink in ipairs(c.sinks) do
        plot.outputs[#plot.outputs+1]={item=sink.name,target=sink.target,samples=sink.series}
      end
      if #c.regulators>0 then plot.metered=c.regulators end
      if #c.guards>0 then
        plot.buffer_checks={}
        for j,pair in ipairs(c.guards) do plot.buffer_checks[j]=pair.report end
      end
      if a.diagnose then
        plot.machines={}
        for _,m in ipairs(c.machines) do
          local recipe=m.e.get_recipe()
          plot.machines[#plot.machines+1]={recipe=recipe and recipe.name or m.prev,
             position=coord(c,m.e),lacking=m.lacking,states=m.states,crafts=m.e.products_finished-m.start}
        end
      end
      out.plots[i]=plot
    end
    if contexts[1] then
      local c=contexts[1]
      local flow=production(c)
      for _,s in ipairs(c.sinks) do
        out.flows[s.name]=(flow[s.name].produced-c.baseline[s.name].produced)*60/elapsed
      end
    end
    helpers.write_file("array.json",helpers.table_to_json(out),false)
  end
end

script.on_event(defines.events.on_entity_died,function(event)
  local entity=event.entity
  if entity.force==force then
    local pos=entity.position
    local cause=event.cause and event.cause.valid and event.cause.name or "world"
    local site=entity.surface.platform and entity.surface.platform.space_location.name.." orbit" or entity.surface.name
    error(string.format("FBG_INTERRUPTED: lost %s on %s at (%g, %g), tick %d, cause %s",entity.name,
          site,pos.x,pos.y,event.tick,cause))
  end
end)

script.on_event(defines.events.on_tick,function(event)
  if event.tick==1 then
    force=game.forces.player
    force.research_all_technologies()
    local reference=cfg.cases[1] or cfg.reference
    local bonuses=reference and reference.bonuses or {}
    for _,rule in pairs(bonuses) do
      local tech=force.technologies[rule[1].."-productivity"]
      tech.level=(cfg.levels[rule[1]] or 0)+1
    end
    for name,rule in pairs(bonuses) do
      local expected=(cfg.levels[rule[1]] or 0)*rule[2]
      assert(math.abs(force.recipes[name].productivity_bonus-expected)<.00001,name)
    end
    for name,level in pairs(cfg.levels) do
      if not next(bonuses) then force.technologies[name.."-productivity"].level=level+1 end
    end
    assert(force.belt_stack_size_bonus==3 and force.bulk_inserter_capacity_bonus==11)
    local limits=reference and reference.hand_limits
    if limits then
      force.inserter_stack_size_bonus=limits.ordinary-1
      force.bulk_inserter_capacity_bonus=limits.bulk-1
      force.belt_stack_size_bonus=limits.layers-1
      assert(force.inserter_stack_size_bonus+1==limits.ordinary and
        force.bulk_inserter_capacity_bonus+1==limits.bulk and force.belt_stack_size_bonus+1==limits.layers)
    end
    if cfg.array then
      local a=cfg.array
      array_surface=prepare_surface(1,math.max(a.cols*a.dx,a.rows*a.dy),reference)
      if cfg.cases[1] then
        for i=1,a.cols*a.rows do contexts[i]=commission(i,cfg.cases[1]) end
      elseif reference and (array_surface.planet or array_surface.platform) then
        -- Match terrain generation and foundation costs on an empty map.
        for i=1,a.cols*a.rows do prepare_plot(array_surface,reference,array_position(i)) end
      end
    else
      for i,spec in ipairs(cfg.cases) do contexts[i]=commission(i,spec) end
      if transfer then transfer.connect(contexts,cfg.shipments) end
    end
  end
  if event.tick%60==0 then
    for index,log in pairs(isolated) do
      for _,body in ipairs(game.surfaces[index].find_entities_filtered{type="asteroid"}) do
        if body.valid and body.destroy() then log.removed=log.removed+1 end
      end
    end
  end
  if not cfg.timing and event.tick>0 and event.tick<=cfg.warmup*60 then
    for _,c in ipairs(contexts) do if c.heating then heat_tick(c,true) end end
  end
  if cfg.array then array_tick(event.tick) return end
  if transfer then
    transfer.tick(event.tick)
    if event.tick==60*cfg.warmup then initial_cargo=transfer.snapshot() end
  end
  if cfg.timing then
    -- Keep probes out of the timed ticks. Both counter snapshots bracket the window.
    if event.tick==60*cfg.warmup then
      for _,c in ipairs(contexts) do c.baseline=production(c) end
    elseif event.tick==60*(cfg.warmup+cfg.seconds)+1 then
      local rates,errors={},{}
      for index,c in ipairs(contexts) do
        errors[index]=c.errors
        local flow=production(c)
        rates[index]={}
        for _,t in ipairs(c.sinks) do
          rates[index][t.name]=(flow[t.name].produced-c.baseline[t.name].produced)*60/(60*cfg.seconds+1)
        end
      end
      helpers.write_file("timing.json",helpers.table_to_json({rates=rates,errors=errors,version=script.active_mods}),false)
    end
    return
  end
  if event.tick>cfg.warmup*60 and event.tick<=60*(cfg.warmup+cfg.seconds) then
    for _,c in ipairs(contexts) do
      track(c)
      if cfg.arm_activity then track_hands(c) end
      if (cfg.activity or cfg.surface_activity) and event.tick%53==0 then occupancy(c) end
      if #c.guards>0 then stocks(c) end
    end
  end
  if event.tick>(cfg.warmup+cfg.seconds)*60 then return end
  for _,c in ipairs(contexts) do
    if cfg.stall and (event.tick==cfg.stall[1]*60 or event.tick==cfg.stall[2]*60) then
      for _,t in ipairs(c.sinks) do t.e.disabled_by_script=(event.tick==cfg.stall[1]*60) end
    end
    if (cfg.activity or #c.regulators>0) and event.tick>=60*cfg.warmup then track_input(c,event.tick==60*cfg.warmup) end
    measure(c,event.tick)
    if event.tick==60*cfg.warmup then
      inspect(c,true)
      if c.heating then heat_snapshot(c,true) end
    end
    if c.heating and event.tick==60*(cfg.warmup+cfg.seconds) then heat_snapshot(c,false) end
  end
  if event.tick==60*(cfg.warmup+cfg.seconds) then
    local out={version=script.active_mods,levels=cfg.levels,warmup=cfg.warmup,seconds=cfg.seconds,cases={}}
    for i,c in ipairs(contexts) do out.cases[i]=finish(c) end
    if transfer then out.cargo={initial=initial_cargo,final=transfer.snapshot()} end
    helpers.write_file("results.json",helpers.table_to_json(out),false)
  end
end)
