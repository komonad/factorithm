local cfg=helpers.json_to_table(require("cases"))
script.on_event(defines.events.on_tick,function(e)
  if e.tick~=1 then return end
  local f=game.forces.player
  f.research_all_technologies()
  local surface=game.create_surface("ports",{default_enable_all_autoplace_controls=false,
    autoplace_settings={entity={treat_missing_as_default=false}}})
  surface.request_to_generate_chunks({0,0},2)
  surface.force_generate_chunk_requests()
  -- A valid bore carries the same segment to both exterior pipes,
  -- while a pipe touching the side of a mouth stays isolated.
  local function bore(span)
    local function place(name,x,y,d)
      return assert(surface.create_entity{name=name,position={x+0.5,y+0.5},direction=d,force=f})
    end
    local a,z=place("pipe-to-ground",0,0,12),place("pipe-to-ground",span,0,4)
    local left,right=place("pipe",-1,0,0),place("pipe",span+1,0,0)
    local edge=place("pipe",0,1,0)
    local function segment(e)
      assert(e.has_fluid_segment(1))
      return e.get_fluid_segment_id(1)
    end
    assert(segment(a)==segment(left) and segment(z)==segment(right))
    assert(segment(a)~=segment(edge) and segment(z)~=segment(edge))
    local joined=segment(a)==segment(z)
    for _,p in ipairs({left,right,edge,a,z}) do p.destroy() end
    return joined
  end
  local reach=0
  while bore(reach+1) do
    reach=reach+1
  end
  local sockets={}
  local tested,joined=0,0
  local function pipe(port)
    return assert(surface.create_entity{name="pipe",position=port.target_position,force=f})
  end
  for _,task in ipairs(cfg) do
    for name,value in pairs(task.properties) do surface.set_property(name,value) end
    for _,direction in ipairs({0,4,8,12}) do
      local m=assert(surface.create_entity{name=task.name,position={0,0},recipe=task.recipe,
        direction=direction,force=f})
      assert(m.get_recipe() and m.get_recipe().name==task.recipe,task.name.." cannot bind "..task.recipe)
      local groups={}
      for j=1,m.fluids_count do
        local links=m.get_fluid_box_pipe_connections(j) or {}
        local pos={}
        for i,v in ipairs(links) do
          pos[#pos+1]={v.position.x-m.position.x,v.position.y-m.position.y,
                       v.target_position.x-v.position.x,v.target_position.y-v.position.y,v.flow_direction}
          -- Nonadjacent pipes have no external path between them.
          for k=i+1,#links do
            local w=links[k]
            local a,b=pipe(v),pipe(w)
            local gap=math.abs(a.position.x-b.position.x)+math.abs(a.position.y-b.position.y)
            if gap>1 then
              assert(a.has_fluid_segment(1) and b.has_fluid_segment(1))
              local same=a.get_fluid_segment_id(1)==b.get_fluid_segment_id(1)
              local through=v.flow_direction=="input-output" and w.flow_direction=="input-output"
              assert(same==through,task.name.."/"..task.recipe.." fluid box "..j.." direction "..direction)
              tested=tested+1
              if same then joined=joined+1 end
            end
            a.destroy()
            b.destroy()
          end
        end
        groups[j]=pos
      end
      if direction==0 then sockets[#sockets+1]=groups end
      m.destroy()
    end
  end
  -- The engine computes missing prototype weights from ingredients and stack sizes.
  local cargo={}
  for name,p in pairs(prototypes.item) do
    if p.weight>0 then cargo[name]={weight=p.weight,stack=p.stack_size} end
  end
  helpers.write_file("results.json",helpers.table_to_json{sockets=sockets,cargo=cargo,
    pipe_reach=reach,port_pairs={tested=tested,joined=joined}},false)
end)
