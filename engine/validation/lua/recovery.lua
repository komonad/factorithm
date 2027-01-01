-- The drop belt or the only arm leaving a return chest measures ejected
-- items. Include both inventories to count production at the crafting tick.
-- All chutes entering one machine share its input counter. Include work
-- in progress at the window boundaries and subtract other arm deliveries.
local function chute_balance(group)
  local e = group.machine
  if group.shared then
    local total={}
    for name in pairs(group.inputs) do
      local n=group.inventory.get_item_count(name)+(group.removed[name] or 0)-(group.inserted[name] or 0)
      for _,out in ipairs(group.sources) do n=n+out.get_item_count(name) end
      total[name]=n
    end
    return total
  end
  local recipe = e.get_recipe()
  assert(not recipe or recipe.name == group.recipe, "chute receiver recipe changed")
  local bonus = math.min(group.limit, e.productivity_bonus + (recipe and recipe.productivity_bonus or 0))
  local crafts = math.floor((e.products_finished + e.bonus_progress - bonus*e.crafting_progress)/(1+bonus)+0.5)
  if e.is_crafting() then crafts=crafts+1 end
  local total = {}
  for name,qty in pairs(group.inputs) do
    local n = group.inventory.get_item_count(name) + crafts*qty - (group.inserted[name] or 0)
    for _,out in ipairs(group.sources) do n = n + out.get_item_count(name) end
    total[name] = n
  end
  return total
end

local function monitor_storage(g)
  local profile=g.profile
  if not profile then return end
  profile.ticks=profile.ticks+1
  if profile.ticks%20~=0 then return end
  local weight=0
  for _,s in pairs(g.inventory.get_contents()) do
    weight=weight+s.count*prototypes.item[s.name].weight
    local current=profile.items[s.name] or {total=0,max=0}
    current.total=current.total+s.count
    current.max=math.max(current.max,s.count)
    profile.items[s.name]=current
  end
  profile.samples=profile.samples+1
  if g.machine.type=="rocket-silo" then
    local wire=defines.wire_connector_id
    if g.stop_mass then
      local signal=g.machine.get_signal({type="virtual",name="signal-W"},wire.circuit_red)
      local closed=signal>=g.stop_mass
      profile.closed=profile.closed+(closed and 1 or 0)
      g.pause=closed and (g.pause or 0)+1 or 0
      profile.longest=math.max(profile.longest,g.pause)
    end
    if g.machine.get_signal({type="virtual",name="signal-check"},wire.circuit_red)>0 then
      profile.enabled=(profile.enabled or 0)+1
    end
    if g.machine.get_signal({type="virtual",name="signal-red"},wire.circuit_green)>0 then
      profile.returns=(profile.returns or 0)+1
    end
  end
  profile.grams=profile.grams+weight
  profile.peak_grams=math.max(profile.peak_grams,weight)
end

local function other_inserts(g)
  monitor_storage(g)
  for _,arm in ipairs(g.arms) do
    local s=arm.stack
    local n=s.valid_for_read and s.count or 0
    if arm.leaves then
      if arm.n and n>arm.n then g.removed[s.name]=(g.removed[s.name] or 0)+n-arm.n end
    elseif arm.n and arm.n>n then
      g.inserted[arm.key]=(g.inserted[arm.key] or 0)+arm.n-n
    end
    arm.n=n
    arm.key=n>0 and s.name or nil
  end
end

-- The output inventory contains both automatic drops and arm-only products.
-- Measure the latter as hand pickups plus the stock change for each item.
local function bind_extractors(r,entries,at)
  r.taps={hands={},items={}}
  for _,spec in ipairs(entries) do
    local a=at(spec.inserter,spec.center)
    local dest=at(spec.destination,spec.target)
    local hand={arm=a,destination=dest,center=spec.center,stack=a.held_stack,items={},counts={}}
    for _,name in ipairs(spec.items) do
      r.taps.items[name]=true
      hand.items[name]=true
    end
    r.taps.hands[#r.taps.hands+1]=hand
  end
end

local function extractor_tick(r,start)
  local taps=r.taps
  taps.ticks=start and 0 or taps.ticks+1
  local sample=not start and taps.ticks%60==0
  for _,h in ipairs(taps.hands) do
    local n=h.stack.valid_for_read and h.stack.count or 0
    if not start then
      local row=h.activity
      local cause=statuses[h.arm.status] or "unclassified"
      row.states[cause]=(row.states[cause] or 0)+1
      if n>h.last then row.pickups=row.pickups+1 end
      if sample then
        local stock=0
        for item in pairs(h.items) do stock=stock+r.out.get_item_count(item) end
        row.stock_sum=row.stock_sum+stock
        row.stock_max=math.max(row.stock_max,stock)
        if stock>0 then row.backlog=row.backlog+1 end
      end
    end
    if start then
      h.activity={center=h.center,states={},pickups=0,stock_sum=0,stock_max=0,backlog=0}
      assert(h.arm.pickup_target==r.machine, "recycler extraction source mismatch")
      local kind=h.destination.type
      if kind~="transport-belt" and kind~="underground-belt" then
        assert(h.arm.drop_target==h.destination, "recycler extraction destination mismatch")
      end
      h.counts={}
    elseif n>h.last then
      local name=h.stack.name
      assert(h.items[name],"unexpected recycler extraction "..name)
      h.counts[name]=(h.counts[name] or 0)+n-h.last
      r.produced[name]=(r.produced[name] or 0)+n-h.last
    end
    h.last=n
  end
end

local function extractor_snapshot(r,start)
  local stock={}
  for name in pairs(r.taps.items) do
    local n=r.out.get_item_count(name)
    stock[name]=n
    r.produced[name]=(r.produced[name] or 0)+(start and -n or n)
  end
  if start then
    extractor_tick(r,true)
    r.taps.opening=stock
    return
  end
  local counts,activity={},{}
  for i,h in ipairs(r.taps.hands) do
    counts[i]=h.counts
    activity[i]=h.activity
  end
  return {opening=r.taps.opening,closing=stock,counts=counts,activity=activity,
          ticks=r.taps.ticks,samples=math.floor(r.taps.ticks/60)}
end

local function bind_recovery(c)
  if not c.spec.recovery then return end
  local function at(name,p)
    return assert(placed(c.surface,name,{p[1]+c.dx,p[2]+c.dy}),name)
  end
  local refs,receivers={},{}
  local observed={}
  for _,ref in ipairs(c.machines) do refs[ref.e.unit_number]=ref end
  for _,entry in ipairs(c.spec.recovery.machines) do
    local e=at("recycler",entry.center)
    assert(e.mirroring == (entry.mirror or false), "recycler mirror mismatch")
    local r={fixed=entry.recipe,machine=e,out=e.get_output_inventory(),produced={},returned={}}
    if entry.extractors then bind_extractors(r,entry.extractors,at) end
    if entry.inventory then
      local dest=entry.inventory
      local machine=at(dest.name,dest.center)
      local group=receivers[machine.unit_number]
      if not group then
        local kind=defines.inventory.crafter_input
        if dest.shared and dest.name=="rocket-silo" then
          local recipe,quality=machine.get_recipe()
          assert(recipe and recipe.name=="rocket-part" and quality.name==dest.quality,"storage recipe grade")
          kind=defines.inventory.rocket_silo_rocket
        elseif dest.shared and dest.name=="cargo-wagon" then
          kind=defines.inventory.cargo_wagon
          local inv=machine.get_inventory(kind)
          assert(inv.get_bar()-1==(dest.items.bar or #inv),"wagon bar")
          for _,f in ipairs(dest.items.filters or {}) do
            local slot=inv.get_filter(f.index)
            assert(slot and slot.name==f.name and slot.quality==(f.quality or "normal"),"wagon inventory filter")
          end
        end
        group={machine=machine,recipe=dest.recipe,limit=dest.limit,arms={},inputs={},sources={},inserted={},
          inventory=machine.get_inventory(kind),shared=dest.shared,removed={}}
        receivers[machine.unit_number]=group
        r.group=group
        for _,a in ipairs(dest.inbound) do
          group.arms[#group.arms+1]={stack=at(a.inserter,a.center).held_stack}
        end
        for _,a in ipairs(dest.outbound or {}) do
          local arm=at(a.inserter,a.center)
          group.arms[#group.arms+1]={arm=arm,stack=arm.held_stack,leaves=true}
        end
      end
      if dest.stop_mass then
        assert(not group.stop_mass or group.stop_mass==dest.stop_mass,"mixed gate thresholds")
        group.stop_mass=dest.stop_mass
      end
      for name,qty in pairs(dest.inputs) do group.inputs[name]=qty end
      group.sources[#group.sources+1]=r.out
      r.to_machine=true
    elseif r.taps then
      r.by_hand=true
    elseif r.fixed then
      local belt=at(entry.belt,entry.drop)
      r.line=belt.get_transport_line(entry.lane)
      r.observed=observed
      r.upstream={}
      for _,input in pairs(belt.belt_neighbours.inputs) do
        for n=1,input.get_max_transport_line_index() do
          r.upstream[#r.upstream+1]=input.get_transport_line(n)
        end
      end
    elseif entry.from_output then
      r.arm=at(entry.inserter,entry.pickup)
      r.destination=at("recycler",entry.destination)
      r.stack=r.arm.held_stack
    else
      r.bin=at("steel-chest",entry.drop).get_inventory(defines.inventory.chest)
      r.stack=at(entry.inserter,entry.pickup).held_stack
    end
    refs[e.unit_number].recovery=r
  end
end

local function recovery_lines(r)
  -- A stack retains its ID across line boundaries. Backpressure can
  -- expose it at the same meter again or at a later discharge. The window
  -- shares one ledger, with upstream samples for stock already in transit.
  local now,previous={},r.previous
  for _,e in ipairs(r.line.get_detailed_contents()) do
    local id,k,n=e.unique_id,e.stack.name,e.stack.count
    if previous then
      local q=n-(r.observed[id] or previous[id] or 0)
      if q>0 then r.produced[k]=(r.produced[k] or 0)+q end
    end
    r.observed[id]=n
  end
  for _,line in ipairs(r.upstream) do
    for _,e in ipairs(line.get_detailed_contents()) do now[e.unique_id]=e.stack.count end
  end
  r.previous=now
end

local function recovery_stock(r)
  return r.out.get_item_count()+(r.bin and r.bin.get_item_count() or 0)
end

local function recovery_snapshot(r,start)
  local pulls=r.taps and extractor_snapshot(r,start)
  if r.to_machine or r.by_hand then
    local g=r.group
    if g and start then
      for _,a in ipairs(g.arms) do
        if a.leaves then
          assert(a.arm.pickup_target==g.machine,"shared inventory pickup "..a.arm.position.x..","..a.arm.position.y)
        end
      end
      other_inserts(g)
      g.begin=chute_balance(g)
      if g.shared then
        g.profile={ticks=0,samples=0,grams=0,peak_grams=0,items={},closed=0,longest=0}
        g.start_out={}
        for name in pairs(g.inputs) do
          g.profile.items[name]={total=0,max=0,opening=g.inventory.get_item_count(name)}
          g.start_out[name]=g.removed[name] or 0
        end
      end
    elseif g then
      for name,n in pairs(chute_balance(g)) do r.produced[name]=n-g.begin[name] end
      if g.profile then
        for name in pairs(g.inputs) do
          local row=g.profile.items[name]
          row.closing=g.inventory.get_item_count(name)
          row.taken=(g.removed[name] or 0)-g.start_out[name]
        end
      end
    end
    if start then
      r.initial=r.out.get_item_count()
      local recipe=r.machine.get_recipe()
      r.pending=r.machine.is_crafting() and recipe and recipe.name
    end
    return {produced=r.produced,returned=r.returned,extraction=pulls,opening=r.initial,closing=r.out.get_item_count(),storage=g and g.profile}
  end
  local function inventory(inv)
    for _,s in pairs(inv.get_contents()) do
      r.produced[s.name]=(r.produced[s.name] or 0)+(start and -s.count or s.count)
    end
  end
  inventory(r.out)
  if r.bin or r.arm then
    if r.bin then inventory(r.bin) end
    if start then
      if r.arm then
        assert(r.arm.pickup_target==r.machine and r.arm.drop_target==r.destination, "recycler arm mismatch")
      end
      r.held=r.stack.valid_for_read and r.stack.count or 0
      r.initial=recovery_stock(r)
      r.last=r.initial
      r.taken=0
      local recipe=r.machine.get_recipe()
      r.pending=r.machine.is_crafting() and recipe and recipe.name
    end
  elseif start then recovery_lines(r) end
  if start then return end
  return {produced=r.produced,returned=r.returned,
    opening=r.initial,closing=(r.bin or r.arm) and recovery_stock(r),taken=r.arm and r.taken}
end

local function recovery_tick(c,ref,active,count)
  local r=ref.recovery
  if r.fixed then
    if active and active~=r.fixed then fail(c,"unexpected recipe "..detail(c,ref.e)) end
    if r.taps then extractor_tick(r,false) end
    if r.by_hand then return active end
    if r.to_machine then
      if r.group then other_inserts(r.group) end
      return active
    end
    recovery_lines(r)
    return active
  end
  -- A furnace can select the next ingredient on its completion tick. Only
  -- an unfinished craft at the previous tick owns that completion.
  local completed=r.pending or active
  r.pending=ref.e.is_crafting() and active
  if r.to_machine then
    if r.group then other_inserts(r.group) end
    return completed
  end
  local held=r.stack.valid_for_read and r.stack.count or 0
  if held>r.held then
    local k=r.stack.name
    r.produced[k]=(r.produced[k] or 0)+held-r.held
    r.taken=r.taken+held-r.held
  end
  r.held=held
  if count>0 then
    local now=recovery_stock(r)+r.taken
    -- Self-recycling survivors are omitted on both sides of the native
    -- production statistics. Only gains during that recipe are survivors.
    local k=c.spec.recovery.returns[completed]
    if k and now>r.last then r.returned[k]=(r.returned[k] or 0)+now-r.last end
    r.last=now
  end
  return completed
end
