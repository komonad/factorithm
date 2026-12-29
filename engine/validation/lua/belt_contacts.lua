-- Isolate one incoming lane. Passive neighbours fix the receiving tile's
-- shape without introducing items or downstream backpressure.
local cases = helpers.json_to_table(require("cases"))
local dirs = {{0,-1}, {1,0}, {0,1}, {-1,0}}
local columns = math.ceil(math.sqrt(#cases))
local radius = 6 * columns + 4
local units, rows = {}, {}

local function build(s, c, n)
  local x = 12 * (n % columns) - radius + 6.5
  local y = 12 * math.floor(n / columns) - radius + 6.5
  local function at(name, d, px, py, kind)
    return assert(s.create_entity{name=name, position={px,py}, direction=d*4,
      force="player", type=kind})
  end
  local dx, dy = table.unpack(dirs[c.flow+1])
  local sx, sy = table.unpack(dirs[c.approach+1])
  local a, b = x-sx, y-sy
  local targets = {}
  if c.kind == "splitter" then
    at(c.splitter, c.flow, x-dy*0.5, y+dx*0.5)
    if sx*dy-sy*dx > 0 then a, b = a-dy, b+dx end
    if c.approach ~= (c.flow + 2) % 4 then
      targets[1] = at(c.ground, c.flow, x+dx, y+dy)
      targets[2] = at(c.ground, c.flow, x+dx-dy, y+dy+dx)
    end
  elseif c.kind == "ground" then
    targets[1] = at(c.ground, c.flow, x, y)
    if c.anchor == "rear" then at(c.ground, c.flow, x-dx, y-dy) end
    if c.anchor == "other" then at(c.ground, (c.approach+2)%4, x+sx, y+sy) end
  else
    local len = c.kind == "input" and 3 or -3
    targets[1] = at(c.tunnel, c.flow, x, y, c.kind)
    local peer = at(c.tunnel, c.flow, x+dx*len, y+dy*len,
      c.kind == "input" and "output" or "input")
    assert(targets[1].underground_belt_neighbour == peer)
  end
  local src = at(c.ground, c.approach, a, b)
  units[n+1] = {src=src, targets=targets}
  rows[n+1] = 0
end

script.on_event(defines.events.on_tick,function(ev)
  if ev.tick == 1 then
    local s = game.surfaces[1]
    s.request_to_generate_chunks({0,0}, math.ceil(radius/32)+1)
    s.force_generate_chunk_requests()
    for _,e in pairs(s.find_entities({{-radius,-radius},{radius,radius}})) do
      if e.valid and e.type ~= "character" then e.destroy() end
    end
    for i,c in ipairs(cases) do build(s, c, i-1) end
  elseif ev.tick == 3 then
    for i,u in ipairs(units) do
      assert(u.src.get_transport_line(cases[i].lane).insert_at_back{name="iron-plate",count=1})
    end
  elseif ev.tick > 3 then
    for i,u in ipairs(units) do
      if rows[i] == 0 then
        for _,dst in ipairs(u.targets) do
          for lane = 1,2 do
            if dst.get_transport_line(lane).get_item_count() > 0 then rows[i] = lane end
          end
        end
      end
      if ev.tick == 180 and rows[i] == 0 then
        assert(u.src.get_transport_line(cases[i].lane).get_item_count() == 1, i)
      end
    end
  end
  if ev.tick == 180 then helpers.write_file("results.json",helpers.table_to_json(rows),false) end
end)
