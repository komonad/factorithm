-- One stop/release cycle per outlet. The plant is unpowered so only an
-- automatic inventory transfer can put a green circuit in its input slots.
local cases = helpers.json_to_table(require("cases"))
local stations = {}

local function install(s, spec, i)
  local x, y = (i % 10) * 18 - 81, math.floor(i / 10) * 18 - 45
  local function put(name, dx, dy, dir, mirror)
    local e = assert(s.create_entity{name=name, force="player", position={x+dx,y+dy},
                                     direction=dir or 0, mirror=mirror})
    e.destructible = false
    return e
  end
  local m = put("recycler", 0, 0, 0, spec.mirror)
  assert(m.get_module_inventory().insert{name="speed-module-2",count=4} == 4)
  local u = {machine=m, input=m.get_inventory(defines.inventory.crafter_input),
             arms={}, samples={}, picked={}, delivered=0}
  local function extractor(px, py, dir, dx, dy, item)
    local arm = put("bulk-inserter", px, py, dir)
    arm.use_filters = true
    arm.set_filter(1, item)
    local bin = put("steel-chest", dx, dy).get_inventory(defines.inventory.chest)
    bin.set_bar(2)
    table.insert(u.arms, {arm=arm, bin=bin, item=item})
  end
  local p = m.drop_position
  local x0 = math.floor(p.x-x)+0.5
  local y0 = math.floor(p.y-y)+0.5
  if spec.target == "arm" then
    extractor(x0, y0, 8, x0, y0-1, "electronic-circuit")
  elseif spec.target == "plant" then
    local plant = put("electromagnetic-plant", x0-1.5, y0-1.5)
    plant.set_recipe("supercapacitor")
    u.receiver = plant.get_inventory(defines.inventory.crafter_input)
  else
    if spec.target ~= "empty" then
      local shape = prototypes.entity[spec.target]
      put(spec.target, x0-(shape.tile_width-1)/2, y0-(shape.tile_height-1)/2)
    end
    extractor(1.5, 0.5, 12, 2.5, 0.5, "electronic-circuit")
  end
  if spec.reject then
    extractor(-1.5, 0.5, 4, -2.5, 0.5, "advanced-circuit")
  end
  table.insert(stations, u)
end

script.on_event(defines.events.on_tick, function(ev)
  local t = ev.tick
  if t == 1 then
    game.forces.player.research_all_technologies()
    local s = game.surfaces[1]
    s.request_to_generate_chunks({0,0}, 4)
    s.force_generate_chunk_requests()
    for _,e in pairs(s.find_entities({{-110,-95},{110,95}})) do
      if e.valid and e.type ~= "character" then e.destroy() end
    end
    for i,spec in ipairs(cases.rows) do install(s, spec, i-1) end
  end
  local phase = math.floor((t-1)/cases.ticks)+1
  for _,u in ipairs(stations) do
    u.machine.energy = 1e8
    if u.input.get_item_count() < 5 then u.input.insert{name="processing-unit",count=10} end
    for _,h in ipairs(u.arms) do
      h.arm.energy = 1e8
      if t == 2 then assert(h.arm.pickup_target == u.machine) end
      if phase ~= 2 then
        local n = h.bin.get_item_count()
        assert(n == h.bin.get_item_count(h.item))
        u.picked[h.item] = (u.picked[h.item] or 0)+n
        h.bin.clear()
      end
    end
    if phase ~= 2 and u.receiver then
      assert(u.receiver.get_item_count("advanced-circuit") == 0)
      u.delivered = u.delivered+u.receiver.get_item_count("electronic-circuit")
      u.receiver.clear()
    end
    if t % cases.ticks == 0 then
      local ground = 0
      for _,e in pairs(u.machine.surface.find_entities_filtered{
          position=u.machine.drop_position, radius=2, type="item-entity"}) do
        ground = ground+e.stack.count
      end
      table.insert(u.samples, {done=u.machine.products_finished, picked=u.picked,
                               delivered=u.delivered, ground=ground})
      u.picked = {}
      u.delivered = 0
    end
  end
  if t == 3*cases.ticks then
    local rows = {}
    for i,u in ipairs(stations) do rows[i] = u.samples end
    helpers.write_file("results.json", helpers.table_to_json(rows), false)
  end
end)
