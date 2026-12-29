-- Inventory acceptance is item-specific, including at a partially blocked chute.
local units, rows = {}, {}
local dirs = {{0,-1},{1,0},{0,1},{-1,0}}
local function add(s,d,mirror,target,i)
 local n=#units
 local x,y = (n%16)*16-120, math.floor(n/16)*16-110
 local m=assert(s.create_entity{name="recycler",force="player",position={x,y},direction=4*d,mirror=mirror})
 local r={d=d,mirror=mirror,target=target,i=i}
 local dx,dy=table.unpack(dirs[d+1])
 local p=m.drop_position
 local a,b=math.floor(p.x)+0.5,math.floor(p.y)+0.5
 local f=target=="smelt"
 local side=target=="em" and 4 or 3
 local shift=(side-1)/2
 local q={a+dx*shift-dy*(i-shift),b+dy*shift+dx*(i-shift)}
 local recv=assert(s.create_entity{name=f and "electric-furnace" or (target=="em" and "electromagnetic-plant" or "assembling-machine-3"),position=q,force="player",direction=0})
 local item=target=="multi" and "electronic-circuit" or "iron-gear-wheel"
 if not f then
    local recipe=({wrong="copper-cable",multi="iron-gear-wheel",em="electronic-circuit"})[target] or "iron-gear-wheel"
    recv.set_recipe(recipe)
    assert(recv.get_recipe() and recv.get_recipe().name==recipe)
 end
 local chest=recv.get_inventory(defines.inventory.crafter_input)
 if target=="full" then chest.insert{name="iron-plate",count=1000} end
 r.initial=chest.get_item_count()
 m.get_inventory(defines.inventory.crafter_input).insert{name=item,count=100}
 units[n+1]={r=r,m=m,t=recv,src=chest}
 rows[n+1]=r
end
script.on_event(defines.events.on_tick,function(ev)
 if ev.tick==1 then
   local s=game.surfaces[1]
   game.forces.player.research_all_technologies()
   s.request_to_generate_chunks({0,0},6)
   s.force_generate_chunk_requests()
   for _,e in pairs(s.find_entities({{-170,-170},{170,170}}))do if e.valid and e.type~="character"then e.destroy() end end
   for d=0,3 do for _,mirror in ipairs({false,true}) do
    for _,target in ipairs({"gear","wrong","full","multi","em","smelt"}) do
     for i=0,(target=="em" and 3 or 2) do add(s,d,mirror,target,i) end
    end
   end end
 end
 for _,u in ipairs(units) do
   local r=u.r
   u.m.energy=1e8
   if r.target=="gear" or r.target=="smelt" then u.t.energy=1e8 end
   if r.target=="full" and ev.tick==600 then
    r.before=u.src.get_item_count()
    r.blocked=u.m.get_output_inventory().get_item_count()
    u.src.clear()
   end
   if ev.tick==1200 then
    r.on_ground=0
    for _,e in pairs(u.m.surface.find_entities_filtered{position=u.m.drop_position,radius=2,type="item-entity"})do r.on_ground=r.on_ground+e.stack.count end
    r.inventory=u.m.get_output_inventory().get_contents()
    r.input=u.src.get_contents()
    r.made=u.t.products_finished
    r.done=u.m.products_finished
   end
 end
 if ev.tick==1200 then helpers.write_file("results.json",helpers.table_to_json(rows),false) end
end)
