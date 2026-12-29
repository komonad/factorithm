-- Measure both lanes beyond the first component, after the longest possible
-- tunnel has filled, with a single material and no side feeds.
local cases=helpers.json_to_table(require("cases"))
local ends,counts={},{}
local function setup()
  local s=game.surfaces[1]
  game.forces.player.research_all_technologies()
  s.request_to_generate_chunks({0,0},6)
  s.force_generate_chunk_requests()
  for _,e in pairs(s.find_entities({{-160,-160},{160,160}})) do
    if e.valid and e.type~="character" then e.destroy() end
  end
  for i,c in ipairs(cases) do
    local x,y=20*((i-1)%14)-138.5,16*math.floor((i-1)/14)-98.5
    local function place(name,col,row,d,k)
      return assert(s.create_entity{name=name,force="player",position={x+col,y+row},
        direction=4*d,type=k,raise_built=true,create_build_effect_smoke=false})
    end
    local src=place("ee-infinity-loader",-1,0,1,"output")
    if src.loader_type~="output" then src.loader_type="output" end
    src.loader_belt_stack_size_override=c.layers
    local chest=assert(s.find_entity("ee-infinity-loader-chest",src.position))
    for j=1,2 do
      src.set_filter(j,{name="iron-plate"})
      chest.set_infinity_container_filter(j,{name="iron-plate",count=500,mode="exactly"})
    end
    if c.span>0 then
      place(c.underground,0,0,1,"input")
      place(c.underground,c.span,0,1,"output")
    else
      place(c.belt,0,0,c.d)
    end
    local dx,dy=({0,1,0})[c.d+1],({-1,0,1})[c.d+1]
    local last
    for offset=1,3 do last=place(c.belt,c.span+dx*offset,dy*offset,c.d) end
    ends[i]={last.get_transport_line(1),last.get_transport_line(2)}
    counts[i]={0,0}
  end
end
script.on_event(defines.events.on_tick,function(t)
  if t.tick==1 then setup() end
  for i,lines in ipairs(ends) do
    for lane,line in ipairs(lines) do
      local n=line.get_item_count()
      if t.tick>600 then counts[i][lane]=counts[i][lane]+n end
      if n>0 then line.clear() end
    end
  end
  if t.tick==2400 then helpers.write_file("results.json",helpers.table_to_json(counts),false) end
end)
