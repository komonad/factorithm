-- Account for an inbound wave, a reserved wave and a free wave. The
-- starter platform has independent limits on inventory and landing hatches.
local function receiver_capacity(c,platform,hub,launchers,slots)
  local s=platform.surface
  local hatches={}
  local function register(entity)
    for _,h in pairs(entity.cargo_hatches) do
      if h.is_input_compatible and h.owner==entity then hatches[#hatches+1]=h end
    end
  end
  register(hub)
  local inventory=hub.get_inventory(defines.inventory.hub_main)
  local function full_size()
    return #hatches>=3*launchers and #inventory>=slots
  end
  local half=prototypes.entity["cargo-bay"].tile_width/2
  local radius=hub.prototype.tile_width/2
  local bays=0
  local function attach(x,y)
    if full_size() then return end
    local p={x=hub.position.x+x,y=hub.position.y+y}
    local tiles={}
    for u=p.x-half,p.x+half-1 do for v=p.y-half,p.y+half-1 do
      tiles[#tiles+1]={name="space-platform-foundation",position={u,v}}
    end end
    s.set_tiles(tiles,true)
    local bay=assert(s.create_entity{name="cargo-bay",position=p,force=hub.force})
    assert(bay.cargo_bay_connection_owner==hub,"disconnected cargo bay")
    register(bay)
    bays=bays+1
  end
  while not full_size() do
    local prev_h,prev_i=#hatches,#inventory
    local edge=radius+half
    for t=-radius+half,radius-half,2*half do
      attach(t,edge)
      attach(t,-edge)
    end
    for t=-edge,edge,2*half do
      attach(edge,t)
      attach(-edge,t)
    end
    radius=radius+2*half
    assert(#hatches>prev_h and #inventory>prev_i,"cargo bay capacity did not increase")
  end
  assert(#hub.get_cargo_bays()==bays,"cargo bay census")
  c.hatches=hatches
  return {bays=bays,hatches=#hatches,slots=#inventory,silos=launchers,
    blocked_ticks=0,full_ticks=0,observed_ticks=0}
end

local function observe_receiver(c)
  local capacity=c.observation.orbit.capacity
  capacity.observed_ticks=capacity.observed_ticks+1
  local available=false
  for _,h in ipairs(c.hatches) do
    if not h.busy and not h.reserved then available=true break end
  end
  if not available then capacity.blocked_ticks=capacity.blocked_ticks+1 end
  local inv=c.receiver.get_inventory(defines.inventory.hub_main)
  for item,request in pairs(c.observation.orbit.requested) do
    if inv.get_insertable_count(item)<request.minimum then
      capacity.full_ticks=capacity.full_ticks+1
      break
    end
  end
end

-- The hub keeps asking for a complete shipment. Consuming received stacks
-- only after they appear in the hub bounds the receiver's inventory.
local function prepare_orbit(c)
  local launchers=0
  local required={}
  local slots={}
  for _,ref in ipairs(c.devices) do
    if next(ref.node.details.cargo or {}) then launchers=launchers+1 end
    for item,qty in pairs(ref.node.details.cargo or {}) do
      required[item]=(required[item] or 0)+qty
      slots[item]=math.min(slots[item] or qty,qty)
    end
  end
  if not next(required) then return end
  local platform=assert(force.create_space_platform{planet=c.spec.surface,starter_pack="space-platform-starter-pack"})
  assert(platform.apply_starter_pack(true))
  isolated[platform.surface.index]={removed=0}
  local hub=assert(platform.hub)
  local volume=0
  for item,total in pairs(required) do
    volume=volume+math.ceil(4*total/prototypes.item[item].stack_size)
  end
  local capacity=receiver_capacity(c,platform,hub,launchers,volume)
  local point=hub.get_logistic_point(defines.logistic_member_index.space_platform_hub_requester)
  local section=assert(point.add_section())
  local inv=hub.get_inventory(defines.inventory.hub_main)
  local i=0
  local cargo={planet=c.spec.surface,capacity=capacity,requested={},loaded={},received={},launches=0,arrivals=0}
  for item,total in pairs(required) do
    i=i+1
    local request=math.max(4*total,slots[item])
    section.set_slot(i,{value={type="item",name=item,quality="normal",comparator="="},min=request,
      import_from=c.spec.surface,minimum_delivery_count=slots[item]})
    local slot=section.get_slot(i)
    assert(slot and slot.min==request,"invalid platform demand")
    cargo.requested[item]={minimum=slots[item],quantity=request}
    cargo.received[item]=0
    cargo.loaded[item]=0
    assert(inv.get_item_count(item)==0,"unexpected initial cargo")
  end
  point.enabled=true
  c.requester=point
  c.receiver=hub
  c.observation.orbit=cargo
end

local function stall_orbit(c,tick)
  if not cfg.stall then return end
  local start,finish=cfg.stall[1]*60,cfg.stall[2]*60
  local orbit=c.observation.orbit
  if tick==start then
    c.requester.enabled=false
    orbit.stall={start_tick=start,finish_tick=finish,orders=0,disabled_ticks=0}
  end
  if tick>start and tick<=finish and not c.requester.enabled then
    orbit.stall.disabled_ticks=orbit.stall.disabled_ticks+1
  end
  if tick==finish then
    c.requester.enabled=true
    assert(orbit.stall.disabled_ticks==finish-start and c.requester.enabled,"invalid orbital demand interval")
  end
end

local function collect_cargo(c,measured)
  if not c.receiver then return end
  local inv=c.receiver.get_inventory(defines.inventory.hub_main)
  local orbit=c.observation.orbit
  for item in pairs(orbit.requested) do
    local q=inv.get_item_count{name=item,quality="normal"}
    if q>0 then
      assert(inv.remove{name=item,quality="normal",count=q}==q)
      if measured then
        orbit.received[item]=orbit.received[item]+q
      end
    end
  end
end

script.on_event(defines.events.on_cargo_pod_delivered_cargo,function(event)
  if event.tick<=cfg.warmup*60 or event.tick>60*(cfg.warmup+cfg.seconds) then return end
  for _,c in ipairs(contexts) do
    if c.receiver and c.receiver.surface==event.cargo_pod.surface then
      local orbit=c.observation.orbit
      orbit.arrivals=orbit.arrivals+1
    end
  end
end)

script.on_event(defines.events.on_rocket_launch_ordered,function(event)
  for _,c in ipairs(contexts) do
    local stall=c.receiver and c.observation.orbit.stall
    if stall then
      for _,ref in ipairs(c.devices) do
        if ref.e==event.rocket_silo and next(ref.node.details.cargo or {}) then
          if event.tick<=stall.finish_tick then
            stall.orders=stall.orders+1
          elseif not stall.restart_ticks then
            stall.restart_ticks=event.tick-stall.finish_tick
          end
        end
      end
    end
    if c.receiver and event.tick>cfg.warmup*60 and event.tick<=60*(cfg.warmup+cfg.seconds) then
      for _,ref in ipairs(c.devices) do
        if ref.e==event.rocket_silo and next(ref.node.details.cargo or {}) then
          local pod=assert(event.rocket.attached_cargo_pod)
          local inv=pod.get_inventory(defines.inventory.cargo_unit)
          local orbit=c.observation.orbit
          orbit.launches=orbit.launches+1
          ref.row.launches=ref.row.launches+1
          if ref.launch then ref.row.intervals[#ref.row.intervals+1]=event.tick-ref.launch end
          ref.launch=event.tick
          for _,stack in pairs(inv.get_contents()) do
            local k=stack.name
            if not ref.node.details.cargo[k] or qname(stack.quality)~="normal" then
              fail(c,"unexpected cargo "..k)
            else
              orbit.loaded[k]=orbit.loaded[k]+stack.count
              ref.row.cargo[k]=(ref.row.cargo[k] or 0)+stack.count
            end
          end
        end
      end
    end
  end
end)
