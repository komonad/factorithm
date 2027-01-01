-- Two observations of the same stack distinguish movement across the
-- midpoint from a full, stationary lane. Position decreases towards the exit.
local function transport_init(c)
  c.transport={samples=0,lanes={}}
  c.transport_lines={}
  for _,e in pairs(c.transport_entities) do
    if e.type=="transport-belt" or e.type=="underground-belt" or e.type=="splitter" then
      local last=2
      if e.type=="splitter" then last=e.get_max_transport_line_index()
      elseif e.type=="underground-belt" and e.belt_to_ground_type=="input" then last=4 end
      local p=coord(c,e)
      for k=1,last do
        local line=e.get_transport_line(k)
        if line and line.valid and line.line_length>0 then
          local row={x=p.x,y=p.y,index=k,length=line.line_length,speed=e.prototype.belt_speed,
                     present=0,stationary=0,stacks=0,items=0,materials={},stopped={}}
          c.transport.lanes[#c.transport.lanes+1]=row
          c.transport_lines[#c.transport_lines+1]={line=line,row=row,cut=line.line_length/2}
        end
      end
    end
  end
end

local function transport_before(c)
  for _,v in ipairs(c.transport_lines) do
    v.id=nil
    for _,a in ipairs(v.line.get_detailed_contents()) do
      if a.position>=v.cut then
        if a.position<v.cut+0.25 then
          v.id,v.before=a.unique_id,a.position
        end
        break
      end
    end
  end
end

local function transport_after(c)
  c.transport.samples=c.transport.samples+1
  for _,v in ipairs(c.transport_lines) do
    if v.id then
      local row=v.row
      row.present=row.present+1
      for _,a in ipairs(v.line.get_detailed_contents()) do
        if a.unique_id==v.id then
          if a.position<v.cut then
            local n,k=a.stack.count,a.stack.name
            row.stacks=row.stacks+1
            row.items=row.items+n
            row.materials[k]=(row.materials[k] or 0)+n
          elseif a.position==v.before then
            row.stationary=row.stationary+1
            local k=a.stack.name
            row.stopped[k]=(row.stopped[k] or 0)+1
          end
          break
        end
      end
    end
  end
end

local function travel(ref,amount)
  local row=ref.row
  local state=statuses[ref.arm.status] or "unclassified"
  row.states=row.states or {}
  row.states[state]=(row.states[state] or 0)+1
  local p=ref.arm.held_stack_position
  if p.x~=ref.tip.x or p.y~=ref.tip.y then
    row.moving_ticks=row.moving_ticks+1
  elseif amount>0 then
    row.held_still_ticks=row.held_still_ticks+1
  end
  ref.tip=p
end
