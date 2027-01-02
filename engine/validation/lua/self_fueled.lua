-- Every firing inventory starts with the blueprint's requested stack. Item
-- snapshots include unburned fractions and items travelling on a feeder arm.
local function supply_bind(c,e,ref)
  local h=c.heating
  if not h.self_fueled then return end
  ref.entity=e
  ref.warm_spent=0
  ref.run_spent=0
  ref.seed=e.get_fuel_inventory().get_item_count(h.fuel)
  if ref.tower then
    local p=coord(c,e)
    ref.x,ref.y=math.floor(p.x),math.floor(p.y)
    if math.abs(e.temperature-15)>1e-5 then fail(c,"tower is not cold at construction") end
  else
    local filter=e.get_filter(1)
    if not filter or filter.name~=h.fuel or qname(filter.quality)~="normal" then
      fail(c,"tower feeder filter")
    end
  end
end

local function supply_snapshot(c,start)
  local h=c.heating
  if not h.self_fueled then return end
  if start then h.supply={ignition={},requested=c.seed_requested or 0} end
  local proof=h.supply
  local snapshot={tower_stock=0,feeder_stock=0,produced=0}
  for _,ref in ipairs(c.burners) do
    local e=ref.entity
    local q=e.get_fuel_inventory().get_item_count(h.fuel)
    local current=ref.burner.currently_burning
    if current and current.name.name==h.fuel then
      q=q+ref.burner.remaining_burning_fuel/h.fuel_joules
    end
    if ref.tower then
      if start then
        ref.ignition_index=#proof.ignition+1
        proof.ignition[ref.ignition_index]={x=ref.x,y=ref.y,loaded=ref.seed,spent=ref.warm_spent}
      else
        local row=proof.ignition[ref.ignition_index]
        row.run_spent=ref.run_spent
        row.end_c=e.temperature
        row.end_stock=q
      end
      snapshot.tower_stock=snapshot.tower_stock+q
    else
      local held=e.held_stack
      if held.valid_for_read and held.name==h.fuel then q=q+held.count end
      snapshot.feeder_stock=snapshot.feeder_stock+q
      if not start then
        local p=coord(c,e)
        proof.feeders=proof.feeders or {}
        proof.feeders[#proof.feeders+1]={x=math.floor(p.x),y=math.floor(p.y),loaded=ref.seed,end_stock=q,
          energy=e.energy,active=e.active,status=e.status}
      end
    end
  end
  for _,ref in ipairs(c.machines) do
    local recipe=ref.e.get_recipe()
    if recipe then
      for _,product in pairs(recipe.products) do
        if product.name==h.fuel then
          -- Returned recycling products are not fresh fuel.
          local net=(product.amount or 0)-(product.ignored_by_stats or 0)
          snapshot.produced=snapshot.produced+ref.e.products_finished*net
        end
      end
    end
  end
  if start then
    proof.start=snapshot
  else
    proof.finish=snapshot
    proof.produced=snapshot.produced-proof.start.produced
    proof.replenished=h.fuel_used+h.feeder_fuel+snapshot.tower_stock+snapshot.feeder_stock
      -proof.start.tower_stock-proof.start.feeder_stock
  end
end
