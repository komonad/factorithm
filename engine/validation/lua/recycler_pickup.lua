-- Each powered arm has exactly one source, one empty sink and no belt.
local cases = helpers.json_to_table(require("cases"))
local units = {}
local function build(surface, c, i)
  local x, y = (i % 20) * 14 - 133, math.floor(i / 20) * 14 - 126
  local function put(name, dx, dy, dir, mirror)
    return assert(surface.create_entity{
      name = name, position = {x + dx, y + dy}, direction = (dir or 0) * 4,
      force = "player", mirror = mirror,
    })
  end
  local m = put("recycler", 0, 0, c.direction, c.mirror)
  local a = put(c.arm, c.x + 0.5, c.y + 0.5, c.facing)
  local sink = put("steel-chest", c.tx + 0.5, c.ty + 0.5)
  local p = m.drop_position
  assert(math.floor(p.x - x) == c.dx and math.floor(p.y - y) == c.dy)
  local box
  if c.outlet == "blocked" then
    put("small-electric-pole", c.dx + 0.5, c.dy + 0.5)
  elseif c.outlet == "chest" or c.outlet == "full" then
    box = put("steel-chest", c.dx + 0.5, c.dy + 0.5)
    if c.outlet == "full" then box.insert{name="stone", count=2400} end
  end
  local input = m.get_inventory(defines.inventory.crafter_input)
  assert(input.insert{name="iron-gear-wheel", count=100} > 0)
  units[i + 1] = {m=m, a=a, sink=sink, box=box}
end

script.on_event(defines.events.on_tick, function(event)
  if event.tick == 1 then
    local s = game.surfaces[1]
    game.forces.player.research_all_technologies()
    s.request_to_generate_chunks({0,0}, 5)
    s.force_generate_chunk_requests()
    for _, e in pairs(s.find_entities({{-148,-148},{148,148}})) do
      if e.valid and e.type ~= "character" then e.destroy() end
    end
    for i,c in ipairs(cases) do build(s, c, i-1) end
  end
  for i,u in ipairs(units) do
    u.m.energy = 1e8
    u.a.energy = 1e8
    if event.tick == 2400 then
      local c = cases[i]
      c.by_arm = u.sink.get_item_count("iron-plate")
      c.by_drop = u.box and u.box.get_item_count("iron-plate") or 0
      c.finished = u.m.products_finished
      c.stored = u.m.get_output_inventory().get_item_count()
      c.on_ground = 0
      for _, e in pairs(u.m.surface.find_entities_filtered{position=u.m.drop_position, radius=2, type="item-entity"}) do
        c.on_ground = c.on_ground + e.stack.count
      end
    end
  end
  if event.tick == 2400 then helpers.write_file("results.json", helpers.table_to_json(cases), false) end
end)
