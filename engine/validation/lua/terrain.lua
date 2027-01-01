-- Ghost coordinates include the game's blueprint centring offset. Terrain
-- must exist before miners revive and before shore placement is checked.
local function prepare_sites(surface,bp,spec,position,area)
  if not spec.terrain or #spec.terrain==0 then return end
  local left,top=1e9,1e9
  local ghosts=surface.find_entities_filtered{type="entity-ghost",force=force,area=area}
  for _,g in pairs(ghosts) do
    if g.ghost_name~="offshore-pump" and g.ghost_name~="pumpjack" then
      left=math.min(left,g.position.x)
      top=math.min(top,g.position.y)
    end
  end
  assert(left<1e9,"cannot locate foundation")
  local dx,dy=left-spec.foundation.x,top-spec.foundation.y
  for _,g in pairs(ghosts) do if g.valid then g.destroy() end end
  local wet={}
  for _,t in ipairs(spec.terrain) do
    if t.tile then wet[#wet+1]={name=t.tile,position={t.x+dx,t.y+dy}} end
  end
  if #wet>0 then surface.set_tiles(wet,false) end
  for _,t in ipairs(spec.terrain) do
    local p={t.x+dx+.5,t.y+dy+.5}
    if t.deposit then
      assert(surface.create_entity{name=t.deposit,position=p,amount=t.amount or 1000000},"missing deposit")
    end
    if t.tile then assert(surface.get_tile(p).name==t.tile,"wrong shore") end
  end
  bp.build_blueprint{surface=surface,force=force,position=position,build_mode=defines.build_mode.forced}
end
