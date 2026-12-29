-- Supply a new batch only after the source has emptied. Disabling this
-- source leaves both return paths live for the final drain interval.
local poses = helpers.json_to_table(require("cases"))
local cells, rows = {}, {}
local mixes = {
  {name="self", items={"solid-fuel"}},
  {name="single-product", items={"iron-gear-wheel"}},
  {name="multiple-products", items={"low-density-structure"}},
  {name="single-product-mix", items={"iron-gear-wheel","solid-fuel","ice","steel-plate"}},
  {name="plates", items={"copper-plate","plastic-bar","steel-plate"}},
  {name="circuits", items={"advanced-circuit","electronic-circuit"}},
  {name="scrap-residue", items={"iron-gear-wheel","solid-fuel","concrete","iron-gear-wheel",
     "steel-plate","advanced-circuit","ice","iron-gear-wheel","copper-cable","concrete",
     "iron-gear-wheel","low-density-structure","processing-unit","stone","holmium-ore"}},
}
local function place(surface, pose, mix, quality, copy)
  local n = #cells
  local x, y = (n % 20) * 12 - 120, math.floor(n/20) * 14 - 120
  local powered,bins,machines = {}, {}, {}
  local function put(name, a, b, d, mirror)
    local e=assert(surface.create_entity{name=name, position={x+a,y+b}, force="player",
      direction=4*(d or 0),quality=quality,mirror=mirror})
    if name~="steel-chest" then powered[#powered+1]=e end
    return e
  end
  local links=pose.chest_transfer_directions
  for i, machine in ipairs(pose.machines) do
    local e=put("recycler",machine.x,machine.y,machine.direction,machine.mirror)
    assert(e.get_module_inventory().insert{name="speed-module-3",quality=quality,count=4}==4)
    machines[i]=e
    local grip=pose.pickup_arms[i]
    if grip then
      put("bulk-inserter",grip.x+0.5,grip.y+0.5,grip.direction)
    end
    local dir=links[i]
    if dir then
      local delta=({{0,-1},{1,0},{0,1},{-1,0}})[dir+1]
      local a,b=machine.drop[1]+0.5,machine.drop[2]+0.5
      bins[#bins+1]=put("steel-chest",a,b)
      put("bulk-inserter",a+delta[1],b+delta[2],(dir+2)%4)
    end
  end
  local x0=pose.pickup_columns[1]+0.5
  local src=put("steel-chest",x0,0.5)
  local arm=put("bulk-inserter",x0,1.5)
  if #bins>0 then
    local conn=defines.wire_connector_id.circuit_red
    for _,bin in ipairs(bins) do
      assert(bin.get_wire_connector(conn,true).connect_to(arm.get_wire_connector(conn,true)))
    end
    local ctrl=arm.get_or_create_control_behavior()
    ctrl.circuit_enable_disable=true
    ctrl.circuit_condition={first_signal={type="virtual",name="signal-everything"},comparator="<",constant=80}
  end
  local row={feed=mix.name,quality=quality,copy=copy,
    ab=links[1] and "bin" or pose.pickup_arms[1] and "arm" or "direct",
    ba=links[2] and "bin" or pose.pickup_arms[2] and "arm" or "direct"}
  rows[#rows+1]=row
  cells[n+1]={src=src,arm=arm,items=mix.items,next=copy,added=0,driven=powered,
    machines=machines,bins=bins,row=row}
end

script.on_event(defines.events.on_tick,function(event)
  local t=event.tick
  if t==1 then
    game.forces.player.research_all_technologies()
    game.forces.enemy.set_cease_fire("player",true)
    local s=game.surfaces[1]
    s.request_to_generate_chunks({0,0},5)
    s.force_generate_chunk_requests()
    for _,e in pairs(s.find_entities({{-132,-132},{132,132}})) do
      if e.valid and e.type~="character" then e.destroy() end
    end
    for _,q in ipairs{"normal","legendary"} do
      for _,mix in ipairs(mixes) do
        for i=1,6 do
          for _,pose in ipairs(poses) do place(s,pose,mix,q,i) end
        end
      end
    end
  end
  for _,u in ipairs(cells) do
    for _,m in ipairs(u.driven) do m.energy=1e8 end
    if t<=14400 and t%4==1 and u.src.get_item_count()==0 then
      local k=u.items[(u.next-1)%#u.items+1]
      u.added=u.added+u.src.insert{name=k,count=4}
      u.next=u.next+1
    end
    if t%7200==0 then
      local residual=0
      for _,e in ipairs(u.bins) do residual=residual+e.get_item_count() end
      for _,e in ipairs(u.driven) do
        if e.type=="inserter" then
          residual=residual+(e.held_stack.valid_for_read and e.held_stack.count or 0)
        else
          residual=residual+e.get_inventory(defines.inventory.crafter_input).get_item_count()
            +e.get_output_inventory().get_item_count()+(e.is_crafting() and 1 or 0)
        end
      end
      u.row[tostring(t/60)]={taken=u.added-u.src.get_item_count(),remaining=residual,
        a=u.machines[1].products_finished,b=u.machines[2].products_finished}
    end
  end
  if t==21600 then helpers.write_file("results.json",helpers.table_to_json(rows),false) end
end)
