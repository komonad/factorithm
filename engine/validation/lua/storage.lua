-- Inventory is counted at the chest boundary. A carrying hand is outside
-- this boundary both on the initial tick and on the final tick.
local function track_storage(c)
  for _,arm in ipairs(c.bin_arms) do
    local n=arm.stack.valid_for_read and arm.stack.count or 0
    if arm.into and n<arm.last then
      arm.row.received=arm.row.received+arm.last-n
    elseif not arm.into and n>arm.last then
      arm.row.withdrawn=arm.row.withdrawn+n-arm.last
    end
    arm.last=n
  end
end

local function bind_bins(c)
  if c.bins then return end
  c.bins,c.storage={},{}
  for i,bin in ipairs(c.spec.storage) do
    local p={bin.center[1]+c.dx,bin.center[2]+c.dy}
    local e=assert(placed(c.surface,"steel-chest",p))
    local inv=e.get_inventory(defines.inventory.chest)
    local row={center=bin.center,open=inv.get_bar()-1}
    if row.open~=bin.open then fail(c,"inventory limit "..detail(c,e)) end
    c.bins[i],c.storage[i]=inv,row
  end
end

-- The high water mark of the plant is simultaneous. Summing independent
-- chest maxima would combine inventories observed at different ticks.
local function storage_stall(c,tick)
  if not c.spec.storage or not cfg.stall or tick<cfg.stall[1]*60 then return end
  bind_bins(c)
  local pressure=c.storage_pressure or {peak=0,samples=0}
  local total=0
  for i,inv in ipairs(c.bins) do
    local row=c.storage[i]
    local count=inv.get_item_count()
    local slots=#inv-inv.count_empty_stacks(true,true)
    row.peak=math.max(row.peak or 0,count)
    row.peak_slots=math.max(row.peak_slots or 0,slots)
    if tick==cfg.stall[1]*60 then row.before_stall=count end
    if tick==cfg.stall[2]*60 then row.at_release=count end
    total=total+count
  end
  pressure.peak=math.max(pressure.peak,total)
  pressure.samples=pressure.samples+1
  if tick==cfg.stall[1]*60 then pressure.before_stall=total end
  if tick==cfg.stall[2]*60 then pressure.at_release=total end
  c.storage_pressure=pressure
end

local function inventory_boundary(c,initial)
  if not c.spec.storage then return end
  if initial then
    bind_bins(c)
    for i,bin in ipairs(c.spec.storage) do
      local row=c.storage[i]
      row.opening=c.bins[i].get_item_count()
      if bin.arms and not cfg.array then
        c.bin_arms=c.bin_arms or {}
        row.received,row.withdrawn=0,0
        for _,a in ipairs(bin.arms) do
          local arm=assert(placed(c.surface,a[1],{a[2]+c.dx,a[3]+c.dy}))
          local stack=arm.held_stack
          local count=stack.valid_for_read and stack.count or 0
          c.bin_arms[#c.bin_arms+1]={stack=stack,last=count,into=a[4],row=row}
        end
      end
    end
  else
    for i,inv in ipairs(c.bins) do
      c.storage[i].closing=inv.get_item_count()
    end
  end
end
