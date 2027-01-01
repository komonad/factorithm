-- The engine can expose several tiles of one internal transport line.
-- Positions are measured backwards from the front edge of each piece.
local lane_gaps={}
local function portions(e)
  local first,last=1,2
  if e.type=="underground-belt" and e.belt_to_ground_type=="input" then last=4
  elseif e.type=="splitter" then last=e.get_max_transport_line_index() end
  local parts={}
  for n=first,last do
    local l=e.get_transport_line(n)
    if l and l.valid and l.line_length>0 then
      parts[n]={line=l,length=l.line_length}
    end
  end
  return parts
end

local steps={[0]={0,-1},[4]={1,0},[8]={0,1},[12]={-1,0}}
local function port(e,n)
  local dx,dy=table.unpack(steps[e.direction])
  local side=e.type=="splitter" and (((n-1)%4<2) and -0.5 or 0.5) or 0
  return e.position.x-dy*side,e.position.y+dx*side
end

-- Two outputs of a splitter may feed adjacent belts of the same segment.
-- The physical outlet uniquely identifies the continuation.
local function contiguous(e,i,z,j)
  if i%2~=j%2 then return false end
  local x,y=port(e,i)
  local u,v=port(z,j)
  local h=steps[e.direction]
  return x+h[1]==u and y+h[2]==v
end

local function link(a,b)
  if not a or not b then return end
  local ok=a.line.line_equals(b.line)
  if not ok then
    for _,dst in pairs(a.line.output_lines) do
      if dst.line_equals(b.line) then ok=true;break end
    end
  end
  if ok then
    assert(not a.forward or a.forward==b,"ambiguous transport line exit")
    assert(not b.prev or b.prev==a,"ambiguous transport line entry")
    a.forward=b
    b.prev=a
    return true
  end
end

function lane_gaps.build(entities)
  local pieces,ordered={},{}
  for _,e in pairs(entities) do
    if e.type=="transport-belt" or e.type=="underground-belt" or e.type=="splitter" then
      local parts=portions(e)
      pieces[e.unit_number]=parts
      ordered[#ordered+1]={e=e,parts=parts}
    end
  end
  for _,v in ipairs(ordered) do
    local e,p=v.e,v.parts
    if e.type=="underground-belt" and e.belt_to_ground_type=="input" then
      local other=e.underground_belt_neighbour
      local q=other and pieces[other.unit_number]
      for k=1,2 do
        link(p[k],p[k+2])
        if q then link(p[k+2],q[k]) end
      end
    else
      for _,z in pairs(e.belt_neighbours.outputs) do
        local q=pieces[z.unit_number]
        if q and e.prototype.belt_speed==z.prototype.belt_speed and
            (e.direction==z.direction or z.type=="transport-belt" and z.belt_shape~="straight") then
          local start=e.type=="splitter" and 5 or 1
          local finish=z.type=="splitter" and 4 or 2
          for i=start,#p do
            for j=1,finish do
              if contiguous(e,i,z,j) and link(p[i],q[j]) then break end
            end
          end
        end
      end
    end
  end
  local lines={}
  local function walk(v)
    local chain={length=0}
    local q=v
    while q and not q.bound do
      q.bound=true
      q.base=chain.length
      chain.length=chain.length+q.length
      chain[#chain+1]=q
      q=q.prev
    end
    if #chain>0 then
      chain.circular=q==v
      lines[#lines+1]=chain
    end
  end
  for _,v in ipairs(ordered)do for _,q in pairs(v.parts)do if not q.forward then walk(q) end end end
  for _,v in ipairs(ordered)do for _,q in pairs(v.parts)do if not q.bound then walk(q) end end end
  local total=0
  for _,chain in ipairs(lines) do total=total+chain.length end
  local rows={}
  for i,chain in ipairs(lines) do
    local path={}
    for _,piece in ipairs(chain) do
      local l=piece.line
      local x,y=port(l.owner,l.index)
      path[#path+1]={x,y,l.index}
    end
    chain.stats={length=chain.length,path=path,gaps=0,missing_length=0,active=0,stacks=0,items=0,sample_peak=0,contents={}}
    rows[i]=chain.stats
  end
  local row={segments=#lines,lane_tiles=total,frames={},lanes=rows}
  return {lines=lines,row=row}
end

-- Stack height changes item throughput, not the length occupied on a lane.
local spacing=0.25
function lane_gaps.sample(ctx,tick)
  local count,short,longest,empty,occupied,partial,items,length,shortfall=0,0,0,0,0,0,0,0,0
  local function gap(delta)
    if delta>spacing+1e-6 then
      count=count+1
      local width=delta-spacing
      short=short+(width<spacing-1e-6 and 1 or 0)
      longest=math.max(longest,width)
      shortfall=shortfall+width
    end
  end
  for _,chain in ipairs(ctx.lines)do
    local first,last,prior,material
    local gc,sc,ic,glen=count,occupied,items,shortfall
    for _,part in ipairs(chain)do
      local list=part.line.get_detailed_contents()
      for _,v in ipairs(list) do
        local at=part.base+v.position
        if not first then first=at end
        if last then
          assert(at>=last and v.unique_id~=prior,"invalid transport line order")
          gap(at-last)
        end
        last=at
        prior=v.unique_id
        occupied=occupied+1
        material=material or v.stack.name
        local n=v.stack.count
        partial=partial+(n<4 and 1 or 0)
        items=items+n
      end
    end
    if first then
      if chain.circular then gap(first+chain.length-last) end
    else
      empty=empty+1
      length=length+chain.length
    end
    local s=chain.stats
    s.active=s.active+(first and 1 or 0)
    s.gaps=s.gaps+count-gc
    s.missing_length=s.missing_length+shortfall-glen
    s.stacks=s.stacks+occupied-sc
    s.items=s.items+items-ic
    s.sample_peak=math.max(s.sample_peak,count-gc)
    if material then s.contents[material]=(s.contents[material] or 0)+1 end
  end
  local frames=ctx.row.frames
  frames[#frames+1]={tick=tick,gaps=count,short=short,longest=longest,empty=empty,empty_length=length,
    stacks=occupied,below_four=partial,items=items,missing_length=shortfall}
end
return lane_gaps
