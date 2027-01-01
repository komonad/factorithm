    if c.spec.recovery then
      local feed=c.spec.recovery.feed
      local count=c.stats.get_output_count{name=feed}
      local a=orbit.stall.feed
      if not a then
        a={item=feed,first=count,last=count,last_active_tick=start,tail_start=math.max(start,finish-3600),tail=0}
        orbit.stall.feed=a
      end
      if count>a.last then
        a.last_active_tick=tick
        if tick>a.tail_start then a.tail=a.tail+count-a.last end
      end
      a.last=count
    end
