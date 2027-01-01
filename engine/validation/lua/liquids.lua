-- Pump stroke counters are sampled during the throughput window only.
local function bind_liquids(c)
  if not c.spec.liquid_controls then return end
  local function at(name,p)
    return placed(c.surface,name,{x=p[1]+c.dx,y=p[2]+c.dy})
  end
  c.liquid_refs,c.liquid_log={},{}
  for i,rule in ipairs(c.spec.liquid_controls) do
    local pump=assert(at("pump",rule.pump))
    local tank=assert(at(rule.sensor or "storage-tank",rule.tank))
    local behavior=pump.get_control_behavior()
    local condition=behavior and behavior.circuit_condition
    local comparator=rule.mode=="overflow" and ">" or "<"
    if pump.direction~=rule.direction or not condition or condition.constant~=rule.threshold or
          condition.comparator~=comparator or not condition.first_signal or
          condition.first_signal.name~=rule.fluid or condition.first_signal.type~="fluid" then
      fail(c,"liquid control "..detail(c,pump))
    end
    local row={rule=rule,ticks=0,active_ticks=0,pumped=0,minimum=25000,maximum=0}
    c.liquid_log[i]=row
    local receiver=rule.receiver and assert(at(rule.receiver.name,rule.receiver.position))
    c.liquid_refs[i]={pump=pump,tank=tank,row=row,receiver=receiver}
  end
end

local function track_liquids(c)
  if not c.liquid_refs then return end
  for _,ref in ipairs(c.liquid_refs) do
    local pump,tank,row=ref.pump,ref.tank,ref.row
    -- A dry recipe temporarily removes the receiving fluid box.
    if row.ticks==0 or (ref.receiver and not row.connected) then
      local ports={}
      for _,link in pairs(pump.get_fluid_box_pipe_connections(1) or {}) do
        ports[link.flow_direction]=link.target
      end
      local side=row.rule.mode=="overflow" and "input" or "output"
      if ref.receiver and ports.output==ref.receiver then row.connected=true end
      local waiting=ref.receiver and not ports.output and row.ticks+1<cfg.seconds*60
      if ports[side]~=tank or not ports.input or
          (not waiting and (not ports.output or ref.receiver and not row.connected)) then
        fail(c,"liquid connection "..detail(c,pump))
      end
    end
    local moved=pump.pumped_last_tick
    local level=tank.get_fluid_count(row.rule.fluid)
    if level~=tank.get_fluid_count() then fail(c,"wrong fluid "..detail(c,tank)) end
    row.minimum=math.min(level,row.minimum)
    row.maximum=math.max(level,row.maximum)
    row.pumped=row.pumped+moved
    row.ticks=row.ticks+1
    if moved>0 then row.active_ticks=row.active_ticks+1 end
  end
end
