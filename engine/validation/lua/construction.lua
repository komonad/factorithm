-- A fresh force per plant receives just the recorded prerequisite closure.
-- Construction does not depend on the supply and measurement prototypes.
local cases=helpers.json_to_table(require("cases"))
local records={}

local function inspect(i,spec,record)
  assert(not script.active_mods.EditorExtensions, "unexpected editor prototypes")
  local force=game.create_force("plant-"..i)
  for _,name in ipairs(spec.technologies) do
    local tech=assert(force.technologies[name],name)
    tech.researched=true
  end
  local inv=game.create_inventory(1)
  local bp=inv[1]
  bp.set_stack{name="blueprint"}
  assert(bp.import_stack(spec.text)==0,"import")
  local entries=bp.get_blueprint_entities()
  record.entries=#entries
  local x0,y0,x1,y1=math.huge,math.huge,-math.huge,-math.huge
  local known={}
  for _,e in pairs(entries) do
    if not known[e.name] then
      local proto=assert(prototypes.entity[e.name],e.name)
      for _,item in pairs(proto.items_to_place_this or {}) do
        local prop=prototypes.item[item.name]
        if prop and not prop.hidden then
          local r=force.recipes[item.name]
          if r and r.enabled then known[e.name]=true end
        end
      end
      assert(known[e.name],"unavailable placement item "..e.name)
    end
    if e.recipe then
      local recipe=assert(force.recipes[e.recipe],e.recipe)
      assert(recipe.enabled,"locked recipe "..e.recipe)
    end
    x0,y0=math.min(x0,e.position.x),math.min(y0,e.position.y)
    x1,y1=math.max(x1,e.position.x),math.max(y1,e.position.y)
  end
  local w,h=math.ceil((x1-x0)/2)+7,math.ceil((y1-y0)/2)+7
  local surface,cx=nil,0
  if spec.surface=="space-platform" then
    local platform=assert(force.create_space_platform{
      planet=spec.orbit or "nauvis",starter_pack="space-platform-starter-pack"})
    assert(platform.apply_starter_pack(true))
    surface,cx=platform.surface,w+12
  else
    surface=assert(game.planets[spec.surface]).create_surface()
  end
  surface.request_to_generate_chunks({cx,0},math.ceil(math.max(w,h)/32)+1)
  surface.force_generate_chunk_requests()
  local area={{cx-w,-h},{cx+w,h}}
  local tiles={}
  if surface.platform then
    -- A foundation must stay connected to the starter hub.
    for x=0,cx-w-1 do
      if surface.get_tile(x,0).name~="space-platform-foundation" then
        tiles[#tiles+1]={name="space-platform-foundation",position={x,0}}
      end
    end
  else
    for _,e in pairs(surface.find_entities(area)) do
      if e.valid and e.type~="character" then e.destroy() end
    end
  end
  local tile=surface.platform and "space-platform-foundation" or "concrete"
  for y=-h,h do
    for x=cx-w,cx+w do tiles[#tiles+1]={name=tile,position={x,y}} end
  end
  surface.set_tiles(tiles,true,true,true)
  bp.build_blueprint{surface=surface,force=force,position={cx,0},build_mode=defines.build_mode.forced}
  for _,g in pairs(surface.find_entities_filtered{area=area,type="entity-ghost",force=force}) do
    if g.valid then
      local name=g.ghost_name
      local _,entity=g.revive()
      assert(entity,"placement "..name)
      record.revived=record.revived+1
    end
  end
  local installed=0
  for _,proxy in pairs(surface.find_entities_filtered{type="item-request-proxy",area=area}) do
    if proxy.valid then
      local target=assert(proxy.proxy_target)
      for _,req in pairs(proxy.insert_plan) do
        local name=req.id.name
        local recipe=force.recipes[name]
        if recipe then assert(recipe.enabled,"locked inventory "..name) end
        for _,pos in pairs(req.items.in_inventory or {}) do
          local slot=assert(target.get_inventory(pos.inventory))[pos.stack+1]
          local q=req.id.quality
          assert(slot.set_stack{name=name,quality=type(q)=="string" and q or q and q.name or "normal",count=pos.count or 1},name)
          installed=installed+(pos.count or 1)
        end
      end
    end
  end
  record.items=installed
  inv.destroy()
end

script.on_event(defines.events.on_tick,function(event)
  local i=event.tick
  local spec=cases[i]
  if not spec then return end
  local record={id=spec.id,sha=spec.sha,revived=0,version=script.active_mods.base}
  local ok,msg=pcall(inspect,i,spec,record)
  if not ok then record.fault=tostring(msg) end
  records[i]=record
  if i==#cases then helpers.write_file("results.json",helpers.table_to_json(records),false) end
end)
