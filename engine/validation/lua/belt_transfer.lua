-- The pickup track ends against the arm. Supply one lane from upstream
-- and count items only after they have crossed three downstream tiles.
local cfg = helpers.json_to_table(require("cases"))
local units, observations = {}, {}
local function setup()
  local s = game.surfaces[1]
  local force = game.forces.player
  force.research_all_technologies()
  local cols = math.ceil(math.sqrt(#cfg.cases))
  local radius = 7 * cols + 8
  s.request_to_generate_chunks({0,0}, math.ceil(radius / 32) + 1)
  s.force_generate_chunk_requests()
  for _,e in pairs(s.find_entities({{-radius,-radius},{radius,radius}})) do
    if e.valid and e.type ~= "character" then e.destroy() end
  end
  for i,c in ipairs(cfg.cases) do
    local x = 14 * ((i-1) % cols) - radius + 7.5
    local y = 14 * math.floor((i-1) / cols) - radius + 7.5
    local function belt(a,b,d)
      return assert(s.create_entity{name=c.belt, force=force, position={x+a,y+b}, direction=4*d})
    end
    local arm = assert(s.create_entity{name=c.arm, force=force, quality=c.quality, position={x,y}, direction=0})
    if arm.burner then arm.get_fuel_inventory().insert{name="rocket-fuel",count=10} end
    local dx = ({1,0,-1})[c.direction]
    local dy = ({0,1,0})[c.direction]
    local from, to
    for j=0,3 do
      from = belt(0,-c.reach-j,2)
      to = belt(j*dx,c.reach+j*dy,c.direction)
    end
    units[i] = {arm=arm, input=from.get_transport_line(c.lane),
                left=to.get_transport_line(1), right=to.get_transport_line(2)}
    observations[i] = {received=0}
  end
end
script.on_event(defines.events.on_tick,function(ev)
  if ev.tick==1 then setup() end
  for i,u in ipairs(units) do
    if not u.arm.burner then u.arm.energy = 1e8 end
    u.input.insert_at_back{name="iron-plate", count=1}
    local n = u.left.get_item_count() + u.right.get_item_count()
    if n > 0 then
      if ev.tick>cfg.warmup*60 then observations[i].received = observations[i].received + n end
      u.left.clear()
      u.right.clear()
    end
  end
  if ev.tick==(cfg.warmup+cfg.seconds)*60 then
    helpers.write_file("results.json",helpers.table_to_json({version=script.active_mods,observations=observations}),false)
  end
end)
