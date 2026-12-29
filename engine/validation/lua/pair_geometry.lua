-- Feed just one machine per copy to identify both directed transfers.
local poses = helpers.json_to_table(require("cases"))
local units = {}
local columns = math.ceil(math.sqrt(2 * #poses))
local radius = columns * 7 + 8
local function cell(surface, pose, id, seed)
  local index = #units
  local x, y = (index % columns) * 14 - radius + 8, math.floor(index / columns) * 14 - radius + 8
  local driven, machines = {}, {}
  local function put(item, a, b, d, mirror)
    local e = assert(surface.create_entity{
      name = item, position = {x+a, y+b}, direction = d * 4, force = "player", mirror = mirror,
    })
    if item ~= "steel-chest" then driven[#driven+1] = e end
    return e
  end
  for i, spec in ipairs(pose.machines) do
    local m = put("recycler", spec.x, spec.y, spec.direction, spec.mirror)
    machines[i] = m
    local drop = m.drop_position
    local a, b = drop.x - x, drop.y - y
    assert(math.floor(a) == spec.drop[1] and math.floor(b) == spec.drop[2])
    local grip=pose.pickup_arms[i]
    if grip then
      put("bulk-inserter", grip.x+0.5, grip.y+0.5, grip.direction)
    end
    local route = pose.chest_transfer_directions[i]
    if route then
      local step = ({{0,-1}, {1,0}, {0,1}, {-1,0}})[route+1]
      put("steel-chest", a, b, 0)
      put("bulk-inserter", a+step[1], b+step[2], (route+2)%4)
    end
  end
  units[index+1] = {
    pose = id, seed = seed, driven = driven,
    source = machines[seed].get_inventory(defines.inventory.crafter_input),
    target = machines[3-seed],
  }
end

script.on_event(defines.events.on_tick, function(event)
  local tick = event.tick
  if tick == 1 then
    game.forces.player.research_all_technologies()
    local surface = game.surfaces[1]
    surface.request_to_generate_chunks({0,0}, math.ceil(radius/32)+1)
    surface.force_generate_chunk_requests()
    for _, entity in pairs(surface.find_entities({{-radius,-radius},{radius,radius}})) do
      if entity.valid and entity.type ~= "character" then entity.destroy() end
    end
    for id, pose in ipairs(poses) do
      cell(surface, pose, id, 1)
      cell(surface, pose, id, 2)
    end
  end
  local rows = {}
  for _, u in ipairs(units) do
    for _, m in ipairs(u.driven) do m.energy = 1e8 end
    if tick % 60 == 1 and tick < 3001 then
      u.source.insert{name = "solid-fuel", count = 10}
    end
    if tick == 3600 then
      rows[#rows+1] = {pose = u.pose, seed = u.seed, received = u.target.products_finished}
    end
  end
  if tick == 3600 then helpers.write_file("results.json", helpers.table_to_json(rows), false) end
end)
