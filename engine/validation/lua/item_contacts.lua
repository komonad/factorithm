-- Observe the receiver before it can send the item down the rest of the line.
local cfg = helpers.json_to_table(require("cases"))
local units, rows = {}, {}
local dirs = {{0,-1}, {1,0}, {0,1}, {-1,0}}
local columns = math.ceil(math.sqrt(#cfg))
local radius = 8 * columns + 10

local function build(s, spec, n)
  local x = 16 * (n % columns) - radius + 8
  local y = 16 * math.floor(n / columns) - radius + 8
  local machine = spec.source == "recycler"
  if spec.odd then x, y = x + 0.5, y + 0.5 end
  if spec.drill then
    s.create_entity{name="iron-ore",position={x+0.2,y+0.2},amount=10000}
  end
  local src = assert(s.create_entity{name=spec.source, force="player", position={x,y},
    direction=4*spec.direction, mirror=spec.mirror})
  local row = {}
  assert(src.mirroring == spec.mirror)
  if spec.drill then
    if src.burner then src.get_fuel_inventory().insert{name="rocket-fuel",count=1} end
  elseif machine then
    src.get_inventory(defines.inventory.crafter_input).insert{name="iron-gear-wheel",count=100}
  else
    local p = src.pickup_position
    local supply = assert(s.create_entity{name="steel-chest", position=p, force="player"})
    supply.insert{name="iron-plate",count=100}
    if src.burner then src.get_fuel_inventory().insert{name="rocket-fuel",count=1} end
    row.pickup = {math.floor(p.x)-math.floor(x), math.floor(p.y)-math.floor(y)}
  end
  local point = src.drop_position
  local a, b = math.floor(point.x), math.floor(point.y)
  row.drop = {a-math.floor(x), b-math.floor(y)}
  local function belt(ax, by, kind)
    return assert(s.create_entity{name=spec.belt, position={ax+0.5,by+0.5}, force="player",
      direction=4*spec.flow, type=kind})
  end
  local target = belt(a,b,spec.mouth)
  if spec.bend then
    local dx, dy = table.unpack(dirs[spec.bend+1])
    assert(s.create_entity{name=spec.belt, position={a-dx+0.5,b-dy+0.5},
      force="player", direction=4*spec.bend})
  end
  local outlet
  if spec.mouth then
    local vx, vy = table.unpack(dirs[spec.flow+1])
    local delta = spec.mouth == "input" and spec.span or -spec.span
    local end_belt = belt(a+vx*delta,b+vy*delta,spec.mouth=="input" and "output" or "input")
    assert(target.underground_belt_neighbour == end_belt)
    if spec.mouth == "input" then outlet = end_belt end
  end
  rows[n+1]=row
  units[n+1]={src=src, target=target, outlet=outlet, row=row}
end

script.on_event(defines.events.on_tick,function(ev)
  if ev.tick == 1 then
    local s = game.surfaces[1]
    game.forces.player.research_all_technologies()
    s.request_to_generate_chunks({0,0}, math.ceil(radius/32)+1)
    s.force_generate_chunk_requests()
    for _,e in pairs(s.find_entities({{-radius,-radius},{radius,radius}})) do
      if e.valid and e.type ~= "character" then e.destroy() end
    end
    for i, spec in ipairs(cfg) do build(s, spec, i-1) end
  end
  for _,u in ipairs(units) do
    if not u.row.lane then
      if not u.src.burner then u.src.energy = 1e8 end
      for lane = 1,2 do
        -- A drop under the entrance hood can clear the surface segment
        -- before the first sample. The paired exit preserves lane identity.
        if u.target.get_transport_line(lane).get_item_count() > 0 or
            (u.outlet and u.outlet.get_transport_line(lane).get_item_count() > 0) then
          assert(not u.row.lane)
          u.row.lane = lane
        end
      end
    end
  end
  if ev.tick == 600 then helpers.write_file("results.json",helpers.table_to_json(rows),false) end
end)
