-- Sample the missing ingredient only while the machine reports a shortage.
-- Record overlap with each empty receiver independently of production totals.
local function watch_shortages(ref,recipe)
  if not recipe or ref.automatic or ref.set_recipe then return end
  ref.starved={}
  ref.fluids={}
  for _,part in pairs(recipe.ingredients) do
    if part.type=="fluid" then ref.fluids[part.name]=part.amount end
  end
end

local function trace_shortage(c,ref,status)
  if not ref.starved then return end
  local fluid=status==defines.entity_status.fluid_ingredient_shortage
  if not fluid and status~=defines.entity_status.item_ingredient_shortage then return end
  local t=game.tick-60*cfg.warmup
  local contents=fluid and ref.e.get_fluid_contents()
  for k,need in pairs(fluid and ref.fluids or ref.quantities) do
    local n=fluid and (contents[k] or 0) or ref.input.get_item_count(k)
    if n+1e-6<need then
      local w=ref.starved[k]
      if not w then
        w={ticks=0,first=t,last=-1,run=0,longest=0,overlap={}}
        ref.starved[k]=w
      end
      w.ticks=w.ticks+1
      w.run=w.last==t-1 and w.run+1 or 1
      w.longest=math.max(w.longest,w.run)
      w.last=t
      for i,sink in ipairs(c.sinks) do
        local d=sink.demand
        if d then
          local due=sink.target*t/60
          if not sink.fluid then due=math.floor(due+1e-8) end
          if due-d.withdrawn>1e-6 then
            local index=tostring(i)
            w.overlap[index]=(w.overlap[index] or 0)+1
          end
        end
      end
    end
  end
end
