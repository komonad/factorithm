-- The receiver owns its input slot and its in-progress craft. Direct output
-- equals the change in these stocks plus completions, less other deliveries.
local function bind_direct(r,entry,at,refs)
  local e=at("recycler",entry.receiver)
  local other=assert(refs[e.unit_number])
  if entry.junction and other.junction then
    local group=other.junction
    group.sources[#group.sources+1]=r.out
    r.direct={joined=true}
    return
  end
  r.direct={ref=other,input=e.get_inventory(defines.inventory.crafter_input),arms={},sources={},shared=entry.junction}
  if entry.junction then other.junction=r.direct end
  for _,a in ipairs(entry.inbound) do
    local arm=at(a.inserter,a.center)
    table.insert(r.direct.arms,{arm=arm})
  end
end

local function pending_item(e)
  if not e.is_crafting() then return nil end
  local recipe=assert(e.get_recipe())
  return recipe.ingredients[1].name
end

local function direct_stock(r)
  local d=r.direct
  local v=r.out.get_item_count()+d.input.get_item_count()+(d.ref.e.is_crafting() and 1 or 0)
  for _,out in ipairs(d.sources) do v=v+out.get_item_count() end
  return v
end

local function direct_snapshot(r,start,inventory)
  local d=r.direct
  if d.joined then
    if start then
      local recipe=r.machine.get_recipe()
      r.pending=r.machine.is_crafting() and recipe and recipe.name
      return
    end
    return {produced={},returned={},opening=0,closing=0,received=0,inserted=0}
  end
  local e=d.ref.e
  for _,out in ipairs(d.sources) do inventory(out) end
  inventory(d.input)
  local item=pending_item(e)
  if item then r.produced[item]=(r.produced[item] or 0)+(start and -1 or 1) end
  if start then
    d.count=e.products_finished
    d.delivered=0
    r.initial=direct_stock(r)
    r.last=r.initial
    local recipe=r.machine.get_recipe()
    r.pending=r.machine.is_crafting() and recipe and recipe.name
    for _,a in ipairs(d.arms) do
      assert(a.arm.drop_target and a.arm.drop_target.unit_number==e.unit_number,"direct receiver mismatch")
      local h=a.arm.held_stack
      a.n=h.valid_for_read and h.count or 0
      a.key=h.valid_for_read and h.name or nil
    end
    return
  end
  for recipe,n in pairs(d.ref.completions) do
    local k=assert(recipe:match("^(.*)%-recycling$"))
    r.produced[k]=(r.produced[k] or 0)+n
  end
  for k,n in pairs(r.produced) do if n==0 then r.produced[k]=nil end end
  return {produced=r.produced,returned=r.returned,opening=r.initial,closing=direct_stock(r),
          received=e.products_finished-d.count,inserted=d.delivered}
end

local function direct_tick(c,r,completed,count)
  local d=r.direct
  if d.joined or (d.shared and #d.arms==0) then return end
  for _,a in ipairs(d.arms) do
    local h=a.arm.held_stack
    local n=h.valid_for_read and h.count or 0
    local key=h.valid_for_read and h.name or nil
    local put=a.n-(key==a.key and n or 0)
    if put>0 then
      d.delivered=d.delivered+put
      r.produced[a.key]=(r.produced[a.key] or 0)-put
    end
    a.n,a.key=n,key
  end
  if count>0 and not d.shared then
    local now=direct_stock(r)+d.ref.e.products_finished-d.count-d.delivered
    local k=c.spec.recovery.returns[completed]
    if k and now>r.last then r.returned[k]=(r.returned[k] or 0)+now-r.last end
    r.last=now
  end
end
