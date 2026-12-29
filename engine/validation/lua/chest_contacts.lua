-- Round-trip inventory bars through the game's exchange string, then load
-- the revived inventory until it stops accepting normal transfer requests.
local cases = helpers.json_to_table(require("cases"))

script.on_event(defines.events.on_tick, function(event)
  if event.tick ~= 1 then return end
  local s = game.surfaces[1]
  s.request_to_generate_chunks({0,0}, 3)
  s.force_generate_chunk_requests()
  for _,e in pairs(s.find_entities({{-52,-52},{52,52}})) do
    if e.valid and e.type ~= "character" then e.destroy() end
  end
  local inv = game.create_inventory(2)
  local bp, copy = inv[1], inv[2]
  local records = {}
  for i,c in ipairs(cases) do
    bp.set_stack{name="blueprint"}
    local e = assert(s.create_entity{name=c.name, position={0.5,0.5}, force="player"})
    local input = e.get_inventory(defines.inventory.chest)
    if c.limit then input.set_bar(c.limit+1) end
    bp.create_blueprint{surface=s,force="player",area={{0,0},{1,1}}}
    e.destroy()
    local raw = bp.export_stack()
    copy.set_stack{name="blueprint"}
    assert(copy.import_stack(raw)==0)
    local ghosts = copy.build_blueprint{surface=s,force="player",position={4,4},build_mode=defines.build_mode.forced}
    local _,restored = ghosts[1].revive()
    local slots = restored.get_inventory(defines.inventory.chest)
    records[i] = {name=c.name, size=#slots, open=slots.get_bar()-1,
      accepted=slots.insert{name="iron-plate",count=10000}, text=raw}
    restored.destroy()
    bp.clear()
    copy.clear()
  end
  inv.destroy()
  helpers.write_file("results.json",helpers.table_to_json(records),false)
end)
