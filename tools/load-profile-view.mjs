// Render entity observations on the same tile grid as the blueprint preview.
const fmt = n => n.toLocaleString("zh-CN", {maximumFractionDigits: 2});
const pct = n => n == null ? "—" : (100*n).toFixed(1) + "%";
const label = (names,k) => names[k] || k;
const top = (q,names,count=3) => Object.entries(q || {}).sort((a,b)=>b[1]-a[1])
  .slice(0,count).map(([k])=>label(names,k)).join("、");
export const modes = {
  factory: ["工厂", "配方工时占可用工时的比例，发射井显示准备和升空时间占比。"],
  arm: ["机械臂", "机械臂实际移动的时间占比，包含空手回程。"],
  belt: ["传送带", "车道中点通过量占四层额定运力的比例。分流器和地下带按入口截面汇总。"],
  slots: ["带面通行", "按经过的物品叠数计算，单层和四层各占一个位置。"],
  waiting: ["持物等待", "机械臂持物且位置未变的时间占比。"],
};
const matches=(q,key)=>key==="factory" ? ["factory","launch"].includes(q.type)
  : q.type===({slots:"belt",waiting:"arm"}[key]||key);
export function value(q,key){
  return key==="slots"||key==="waiting" ? q[key] : q.load ?? q.busy;
}
export function tone(v) {
  return !v ? "#7789a0" : v < .2 ? "#62b6df" : v < .5 ? "#147bc7" :
    v < .8 ? "#0b9a7c" : v < .95 ? "#df9424" : "#cf4827";
}
export function nameOf(e,q,names){
  if (q.type==="stock") return "分拣库存";
  if (q.type==="factory" && !e[6] && e[5]==="recycler") return "余料回收";
  if (q.type==="factory" && e[5]==="assembling-machine-3") return "合成"+label(names,q.task);
  return label(names,q.task);
}
export function describe(e,q,profile,names) {
  const result=[nameOf(e,q,names)+"  ·  ("+e[0]+", "+e[1]+")"];
  if(q.type==="factory"){
    result.push("配方负载 "+pct(q.load)+"  ·  工作状态 "+pct(q.busy),
      "完成 "+fmt(q.crafts)+" 次  ·  "+fmt(q.rate)+" 次/秒  ·  "+q.beacons+" 塔");
    if(Object.keys(q.completed||{}).length) result.push(top(q.completed,names,5));
    if(q.states.no_ingredients||q.states.item_ingredient_shortage) result.push("缺料 "+pct(((q.states.no_ingredients||0)+(q.states.item_ingredient_shortage||0))/(profile.seconds*60)));
  } else if(q.type==="launch"){
    result.push("发射 "+fmt(q.crafts)+" 次  ·  发射动画 "+pct(q.busy));
  } else if(q.type==="arm"){
    result.push(label(names,q.from)+" → "+label(names,q.to),
      "摆动 "+pct(q.load)+"  ·  持物静止 "+pct(q.waiting),
      fmt(q.rate)+" 件/秒  ·  "+fmt(q.transfers)+" 趟  ·  "+fmt(q.moved/Math.max(q.transfers,1))+" 件/趟",
      top(q.items,names,5));
  } else if(q.type==="stock"){
    result.push("平均 "+fmt(q.mean)+" kg  ·  峰值 "+fmt(q.peak)+" kg",
      ...Object.entries(q.items).sort(([,a],[,b])=>b.total-a.total).slice(0,5)
       .map(([k,v])=>label(names,k)+"  ·  平均 "+fmt(v.total/q.samples)+" 件  ·  峰值 "+v.max));
  } else if(q.type==="belt"){
    result.push("通过 "+fmt(q.rate)+" 件/秒  ·  运力 "+pct(q.load)+"  ·  带面 "+pct(q.slots));
    q.lanes.forEach((v,i)=>{
      if(!v)return;
      const side=i%2?"右":"左";
      const part=q.lanes.length>4 ? (i>=4?"出":"入")+(Math.floor(i/2)%2+1) : i>1?"地下":"";
      result.push(part+side+"  "+fmt(v.rate)+" 件/秒  ·  静止 "+pct(v.waiting)+"  "+top(Object.keys(v.items||{}).length?v.items:v.stopped,names));
    });
  }
  return result.filter(Boolean);
}

export function drawLoads(ctx, frame, plan, profile, mode, selected) {
  if (!profile || !mode) return;
  const {x,y,z,width,height}=frame;
  ctx.save();
  ctx.fillStyle="rgba(250,253,255,.77)";
  ctx.fillRect(0,0,width,height);
  for(const [id,q] of Object.entries(profile.units)){
    const u=plan.units[id];
    if(!u || !matches(q,mode)) continue;
    const [cx,cy,w,h]=u.mark;
    const left=x+(cx-w/2)*z, t=y+(cy-h/2)*z;
    if(left+w*z<0||t+h*z<0||left>width||t>height) continue;
    const v=value(q,mode);
    ctx.fillStyle=tone(v);
    const padding=Math.min(w*z*.035,1.1);
    ctx.fillRect(left+padding,t+padding,w*z-2*padding,h*z-2*padding);
    if(w*z>=28&&h*z>=21){
      const fs=Math.min(18,Math.floor(w*z/3.2),Math.floor(h*z*.48));
      ctx.fillStyle="#fff";ctx.font="bold "+fs+"px system-ui";ctx.textAlign="center";ctx.textBaseline="middle";
      ctx.fillText(Math.round(100*v)+"%",x+cx*z,y+cy*z);
    }
  }
  if(selected!=null && plan.units[selected]){
    const [cx,cy,w,h]=plan.units[selected].mark;
    ctx.strokeStyle="#11294c";ctx.lineWidth=2;
    ctx.strokeRect(x+(cx-w/2)*z-2,y+(cy-h/2)*z-2,w*z+4,h*z+4);
  }
  ctx.restore();
}
export function summarize(plan,profile,mode,names) {
  const rows=[],groups=new Map();
  for(const [key,q]of Object.entries(profile.units)){
    if(!matches(q,mode))continue;
    const id=+key,e=plan.units[id].mark;
    const title=nameOf(e,q,names),v=value(q,mode);
    const row={id,q,e,title,v};
    rows.push(row);
    if(!groups.has(title))groups.set(title,[]);
    groups.get(title).push(row);
  }
  const summary=[...groups.entries()].map(([title,list])=>{
    list.sort((a,b)=>a.v-b.v);
    return {title,list,count:list.length,mean:list.reduce((s,r)=>s+r.v,0)/list.length};
  }).sort((a,b)=>b.count-a.count||a.mean-b.mean);
  return {rows,summary,mean:rows.reduce((s,r)=>s+r.v,0)/rows.length};
}
