-- The loader keeps its own transport lines. A single inventory slot forms
-- the receiving buffer and physical backpressure propagates into the factory.
local function attach_demand(c,t)
  local d={withdrawn=0,series={},stock={},first_debt=0,late_ticks=0,max_debt=0}
  t.demand=d
  if not t.fluid then
    local chest=assert(c.surface.find_entity("ee-infinity-loader-chest",t.e.position))
    chest.infinity_container_filters={}
    chest.remove_unfiltered_items=false
    local inv=chest.get_inventory(defines.inventory.chest)
    assert(inv.is_empty(),"nonempty terminal before commissioning")
    t.receiver=chest
    t.chest=inv
    d.slots=#inv
    d.bar=inv.supports_bar()
    if #inv>1 then
      assert(d.bar,"receiver has no inventory limit")
      inv.set_bar(2)
    end
    d.capacity=prototypes.item[t.name].stack_size
  else
    t.saved_filter=t.e.get_infinity_pipe_filter()
    t.e.set_infinity_pipe_filter(nil)
  end
end

local function sample_sink(c,t,tick)
  if tick==0 then return end
  if cfg.stall and tick>cfg.stall[1]*60 and tick<=cfg.stall[2]*60 then return end
  local warm=cfg.warmup*60
  local elapsed=tick>warm and tick-warm or tick
  local d=t.demand
  local due=t.target*elapsed/60
  if not t.fluid then due=math.floor(due+0.00000001) end
  local before=t.target*(elapsed-1)/60
  if not t.fluid then before=math.floor(before+0.00000001) end
  -- Missed warm-up requests expire. At the measurement boundary both
  -- the demand phase and its outstanding balance start from zero.
  local n=due-(tick<=warm and before or d.withdrawn)
  if n>0 then
    local k
    if t.fluid then
      local taken=t.e.remove_fluid(1,n)
      if taken and taken.name~=t.name then fail(c,"wrong product in receiving pipe") end
      k=taken and taken.amount or 0
    else
      k=t.chest.remove{name=t.name,quality="normal",count=n}
    end
    d.withdrawn=d.withdrawn+k
  end
  local function inventory()
    if t.fluid then
      local f=t.e.get_fluid_segment_fluid(1)
      return f and f.amount or 0
    end
    return t.chest.get_item_count(t.name)
  end
  if tick==warm then
    d.withdrawn=0
    d.stock[1]=inventory()
    d.tick_stock_min=d.stock[1]
    d.tick_stock_max=d.stock[1]
  elseif tick>warm then
    local level=inventory()
    d.tick_stock_min=math.min(d.tick_stock_min,level)
    d.tick_stock_max=math.max(d.tick_stock_max,level)
    local debt=due-d.withdrawn
    if debt>0.000001 then
      d.max_debt=math.max(d.max_debt,debt)
      d.late_ticks=d.late_ticks+1
      if d.first_debt==0 then d.first_debt=elapsed end
    end
    if elapsed%60==0 then
      local a=d.series
      a[#a+1]=d.withdrawn
      d.stock[#d.stock+1]=level
    end
  end
end
-- A timed array returns to native infinity sinks before the first timed tick.
local function release_sink(t)
  if t.fluid then
    t.e.set_infinity_pipe_filter(t.saved_filter)
  else
    local chest=t.receiver
    if t.demand.bar then t.chest.set_bar() end
    chest.remove_unfiltered_items=true
  end
end
