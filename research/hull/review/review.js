import {scene,drawScene,electricInfo} from "./preview.js";
const $=id=>document.getElementById(id);
const {pairs,labels,hands,belts,slots,catalog}=JSON.parse($("model").textContent);
const label=k=>labels[k]||k;
const cadence=t=>t==="auto"?"自动周期":"每 "+fmt(t)+" 秒";
const fmt=(v,n=0)=>v.toLocaleString("zh-CN",{maximumFractionDigits:n});
const clamp=(v,lo,hi)=>Math.max(lo,Math.min(v,hi));
const copyIcon='<svg viewBox="0 0 18 18" aria-hidden="true"><rect x="6" y="6" width="10" height="10" rx="2"/><path d="M12 4V3a1 1 0 0 0-1-1H4a2 2 0 0 0-2 2v7a1 1 0 0 0 1 1h1"/></svg>';
let layer="all",trace="",pair,panes=[],active=0,version=0,pending=false,timeout;
const cache=new Map();
const only=["a","b"].indexOf(new URLSearchParams(location.search).get("only"));
document.body.classList.toggle("single",only>=0);
function showPanel(index) {
  const url=new URL(location.href);
  if(index===undefined)url.searchParams.delete("only");
  else url.searchParams.set("only",index?"b":"a");
  url.hash=pair.id;
  location.href=url.href;
}
const geometry=[
  ["area","主体面积"],["belt_tiles","传送带长度"],["manhattan_hull","曼哈顿凸包"],
  ["non_routing_occupancy","非走线占比"],["cost_index","造价指数"]
];
const moduleMetrics=[
  ["installed_modules","机内插件"],["equipped","装插件的机器"],["machines","生产机器"],
  ["area","主体面积"],["cost_index","造价指数"]
];
const armMetrics=[
  ["arms","机械臂"],["mirrored_arms","镜像组内抓手"],["arm_symmetry","抓手镜像占比"],
  ["pattern_detail","接口相似度"],["pattern_score","排布规律度"]
];
const patternMetrics=[
  ["pattern_score","排布规律度"],["pattern_coverage","重复排列占比"],
  ["pattern_alignment","跨排对齐率"],["pattern_detail","接口相似度"],["non_routing_occupancy","非走线占比"]
];
const spacingMetrics=[
  ["area","主体面积"],["non_routing_occupancy","非走线占比"],["equipment_gaps","设备内隙"],
  ["largest_equipment_gap","最大内隙矩形"],["irregular_tiles","未成列设备占地"]
];
const beltMetrics=[
  ["area","主体面积"],["belt_tiles","传送带长度"],["input_belts","固体入口"],
  ["belt_backtrack","折返长度"],["underground_pairs","地下带对数"]
];
const fluidMetrics=[
  ["area","主体面积"],["pipe_tiles","管线长度"],["pipe_turns","管道转弯"],
  ["belt_tiles","传送带长度"],["routing_tiles","管带总长"]
];
const gridMetrics=[
  ["poles","杆站数量"],["adjacent_poles","中心距 1 格 · 对"],["close_poles","中心距 ≤ 2 格 · 对"],
  ["grid_edges","铜线段数"],["pole_tiles","杆站占地"]
];
const fluidColors=new Map([
  ["water",["#399add","#125a9b"]],["crude-oil",["#495268","#20283d"]],
  ["petroleum-gas",["#8e6ac2","#5e378f"]],["heavy-oil",["#974834","#6f3023"]],
  ["light-oil",["#e6a039","#9d620a"]],["sulfuric-acid",["#86a735","#506f14"]],
  ["fluoroketone-cold",["#3198cd","#11688f"]],["fluoroketone-hot",["#e27150","#a74224"]],
  ["electrolyte",["#348c9e","#145a6a"]],["holmium-solution",["#be658f","#87355d"]],
  ["molten-iron",["#538890","#26565d"]],["molten-copper",["#d66b44","#9d432a"]]
]);
let isolateBoxes=false;
function isolationMenu(container){
  if(!panes.some(p=>p.data.relays?.some(c=>c.lost.length)))return;
  const box=document.createElement("div");
  box.className="loss";
  const button=document.createElement("button");
  button.type="button";
  button.id="isolate";
  button.textContent="模拟断开机内通路";
  button.title="保持外部管道原样，检查断开机内通路后哪些机器无法进液或排液。静态检查不影响施工蓝图。";
  button.onclick=()=>{isolateBoxes=!isolateBoxes;trace="";request()};
  const note=document.createElement("span");
  note.id="lost";
  note.setAttribute("aria-live","polite");
  box.append(button,note);
  container.append(box);
}
function isolationStatus(){
  const button=$("isolate");
  if(!button)return;
  button.setAttribute("aria-pressed",String(isolateBoxes));
  const action=isolateBoxes?"恢复机内通路":"模拟断开机内通路";
  if(button.textContent!==action)button.textContent=action;
  const channels=p=>(p.data.relays||[]).filter(c=>!trace||c.fluid===trace);
  const hasOutput=panes.some(p=>channels(p).some(c=>c.outlet));
  const counts=panes.map((p,i)=>{
    const values=[];
    for(const output of [false,true]){
      const feeds=channels(p).filter(c=>c.outlet===output);
      const number=feeds.reduce((n,c)=>n+c.lost.length,0);
      const total=feeds.reduce((n,c)=>n+c.boxes,0);
      if(total)values.push((hasOutput?(output?"排液 ":"进液 "):"")+number+" / "+total);
    }
    return ((only>=0?only:i)?"B ":"A ")+(values.join("，")||"—");
  });
  const legend=hasOutput?"红框断供，紫框排液受阻":"红框失供";
  const status=(isolateBoxes?legend+" · 静态检查":"依赖贯通")+"　"+counts.join("　");
  if($("lost").textContent!==status)$("lost").textContent=status;
}
function markDisconnected(g,p){
  const {x,y,z}=p.frame;
  g.save();
  g.translate(x,y);
  g.scale(z,z);
  g.lineWidth=Math.max(.1,1.7/z);
  for(const f of p.data.relays||[]){
    if(trace&&trace!==f.fluid)continue;
    g.strokeStyle=f.outlet?"#782d9d":"#b32f16";
    g.fillStyle=f.outlet?"#8c41bd26":"#f05f3826";
    const inset=f.outlet ? .35 : .14;
    for(const port of f.lost){
      const [a,b,d]=p.plan.fluid_ports[port];
      const [u,v]=[[0,-1],[1,0],[0,1],[-1,0]][d/4];
      const host=p.plan.get(a-u,b-v);
      if(!host||host.family!=="machine")continue;
      const [cx,cy,w,h]=host.mark;
      const rect=[cx-w/2+inset,cy-h/2+inset,w-2*inset,h-2*inset];
      g.fillRect(...rect);
      g.strokeRect(...rect);
    }
  }
  g.restore();
}
function fluidLegend(){
  const el=$("liquids");
  el.hidden=layer!=="pipes";
  el.replaceChildren();
  if(el.hidden)return;
  const keys=new Set();
  for(const {plan} of panes){
    for(const e of plan.units)if(e.family==="pipe")for(const item of e.flow)keys.add(item);
    for(const socket of plan.sockets)if(socket.item)keys.add(socket.item);
  }
  for(const item of [...keys].sort()){
    const button=document.createElement("button");
    button.dataset.fluid=item;
    button.textContent=label(item);
    button.style.setProperty("--fluid",fluidColors.get(item)?.[0]||"#70abe3");
    button.onclick=()=>{trace=trace===item?"":item;request();};
    el.append(button);
  }
  isolationMenu(el);
}
const grades=[
  ["basic","黄","","#e5a426"],["fast","红","fast-","#d74b39"],
  ["express","蓝","express-","#2d65d9"],["turbo","绿","turbo-","#008765"]
].map(([id,label,prefix,color])=>({id,label,prefix,color,rate:belts[id].speed*480,reach:belts[id].reach}));
const components=new Map(grades.flatMap(t=>["transport-belt","underground-belt","splitter"]
  .map((kind,index)=>[t.prefix+kind,{...t,index}])));
function gradeTags(p){
  const counts=new Map(grades.map(t=>[t.id,[0,0,0]]));
  for(const e of p.plan.units){
    const t=components.get(e.mark[5]);
    if(t)counts.get(t.id)[t.index]++;
  }
  return grades.flatMap(t=>{
    const [ground,ends,splitters]=counts.get(t.id);
    if(!ground&&!ends&&!splitters)return [];
    return [[t.label+"带",fmt(ground)+" 格 · "+(ends%2?fmt(ends)+" 口":fmt(ends/2)+" 对")+(splitters?" · "+fmt(splitters)+" 分流":"")]];
  });
}
function paintGrades(g,p){
  const {x,y,z}=p.frame;
  g.save();g.translate(x,y);g.scale(z,z);
  for(const e of p.plan.units){
    const [u,v,w,h,d,name]=e.mark;
    const t=components.get(name);
    if(!t)continue;
    g.globalAlpha=trace&&!e.flow.includes(trace)?.14:1;
    g.fillStyle=t.color;
    const gap=z>7?.055:0;
    g.fillRect(u-w/2+gap,v-h/2+gap,w-2*gap,h-2*gap);
    if(z>5&&t.index===1){
      g.fillStyle="#112948";g.fillRect(u-.24,v-.24,.48,.48);
    }
    if(z>11){
      g.save();g.translate(u,v);g.rotate(d*Math.PI/8);
      g.strokeStyle="white";g.lineWidth=.11;
      g.beginPath();g.moveTo(-.22,.10);g.lineTo(0,-.15);g.lineTo(.22,.1);g.stroke();
      g.restore();
    }
    if(p.hot===e){g.strokeStyle="#0c254a";g.lineWidth=1.7/z;g.strokeRect(u-w/2,v-h/2,w,h);}
  }
  g.restore();
}
$("grades").innerHTML=grades.map(t=>'<span style="--grade:'+t.color+'">'+t.label+'带 '+fmt(t.rate)+' 件/秒 · 跨度 '+t.reach+'</span>').join("")+
  '<small>双车道单层上限 · 跨度按两端中心距离计 · 深色方块为地下口</small>';
function beaconRuns(p){
  if(p.runs)return p.runs;
  const towers=p.plan.units.filter(e=>e.family==="beacon");
  const matched=new Set(),runs=[];
  for(const axis of [0,1]){
    const lines=new Map();
    for(const t of towers){
      const y=t.mark[1-axis];
      if(!lines.has(y))lines.set(y,[]);
      lines.get(y).push(t);
    }
    for(const line of lines.values()){
      line.sort((a,b)=>a.mark[axis]-b.mark[axis]);
      const at=i=>line[i].mark[axis];
      for(const stride of [1,2]){
        for(let i=0;i+2*stride<line.length;i++){
          const gap=at(i+stride)-at(i);
          if(i>=stride&&at(i)-at(i-stride)===gap)continue;
          let j=i+stride;
          while(j+stride<line.length&&at(j+stride)-at(j)===gap)j+=stride;
          if(j-i<2*stride)continue;
          if(stride===2){
            const offset=at(i+1)-at(i);
            if(2*offset===gap)continue;
            let repeat=true;
            for(let k=i+2;k<j;k+=2)repeat&&=at(k+1)-at(k)===offset;
            if(!repeat)continue;
          }
          for(let k=i;k<=j;k+=stride)matched.add(line[k]);
          runs.push({a:line[i].mark,b:line[j].mark,count:(j-i)/stride+1,gap,axis,stride});
        }
      }
    }
  }
  return p.runs={matched,runs,towers};
}
function beaconStats(p){
  const {matched,runs,towers}=beaconRuns(p);
  return [["插件塔",towers.length],["等距序列 ≥ 3 座",matched.size],["最长等距组",Math.max(0,...runs.map(q=>q.count))+" 座"],
    ["水平",runs.filter(q=>!q.axis).length+" 组"],["竖直",runs.filter(q=>q.axis).length+" 组"]];
}
function drawBeacons(g,p){
  const {x,y,z}=p.frame;
  const {matched,runs}=beaconRuns(p);
  g.save();
  g.translate(x,y);g.scale(z,z);
  g.lineWidth=1.35/z;g.strokeStyle="#188a86";
  g.fillStyle="#11958920";
  for(const e of matched){
    const [a,b,w,h]=e.mark;
    g.fillRect(a-w/2,b-h/2,w,h);
    g.strokeRect(a-w/2+.07,b-h/2+.07,w-.14,h-.14);
  }
  g.lineWidth=1.25/z;g.strokeStyle="#168679bb";g.setLineDash([4/z,3/z]);
  for(const {a,b} of runs){
    const span=Math.hypot(b[0]-a[0],b[1]-a[1]);
    const dx=(b[0]-a[0])/span*1.13,dy=(b[1]-a[1])/span*1.13;
    g.beginPath();g.moveTo(a[0]+dx,a[1]+dy);g.lineTo(b[0]+dx,b[1]+dy);g.stroke();
  }
  g.restore();
}
function gridStats(p){
  const {poles,loads,links,components,close}=p.plan.grid;
  const axes=[0,1].map(i=>new Set(poles.map(t=>t.mark[i])).size);
  const total=links.reduce((sum,t)=>sum+t.length,0);
  Object.assign(p.data.metrics,{poles:poles.length,pole_tiles:poles.reduce((n,p)=>n+p.mark[2]*p.mark[3],0),grid_edges:links.length,
    close_poles:close.length,adjacent_poles:close.filter(t=>t.distance===1).length});
  const powered=loads.filter(u=>u.suppliers.length).length;
  const spec=[...new Set(poles.map(t=>t.supply.radius*2))].map(a=>a+"×"+a).join("、");
  return [["供电范围",spec],["已覆盖",fmt(powered)+" / "+fmt(loads.length)],
    ["电网",fmt(components)],["行 × 列",axes[1]+" × "+axes[0]],["铜线总长",fmt(total,1)+" 格"]];
}
const duties={production:"制造",source:"原料回收",secondary:"固定配方回收",intake:"余料进料机",return:"余料回流机",mixed:"混料回收"};
const waiting={full_output:"输出已满",no_ingredients:"缺少原料",item_ingredient_shortage:"物品不足",
  fluid_ingredient_shortage:"流体不足",waiting_for_space_in_destination:"接收端已满",
  no_power:"未供电",low_power:"供电不足",disabled_by_control_behavior:"电路停用"};
const pct=v=>fmt(v*100,1)+"%";
const dutyStats=[
  ["全厂平均",()=>true],["制造",r=>r==="production"],["原料回收",r=>r==="source"],
  ["余料进料机",r=>r==="intake"],["余料回流机",r=>r==="return"],
  ["固定配方回收",r=>r==="secondary"],["混料回收",r=>r==="mixed"],
];
function activityColumn() {
  return Number($("activityMeasure").value);
}
function operatingTags(p) {
  const column=activityColumn();
  const tags=[];
  for(const [name,test] of dutyStats){
    const data=(p.data.activity||[]).filter(v=>test(v[3])&&Number.isFinite(v[column]));
    if(data.length)tags.push([name+" · "+data.length+" 台",pct(data.reduce((s,v)=>s+v[column],0)/data.length)]);
  }
  return tags;
}
function dutyColor(n){
  const ramp=[[242,233,220],[188,222,217],[88,183,180],[22,124,133],[6,70,93]];
  const x=clamp(n,0,1)*(ramp.length-1),i=Math.min(ramp.length-2,Math.floor(x));
  return "rgb("+ramp[i].map((v,k)=>Math.round(v+(ramp[i+1][k]-v)*(x-i))).join(",")+")";
}
function slotsFor(e){
  return Array.isArray(e.mark[11]) ? e.mark[11] : [];
}
function slotTags(p){
  const totals=new Map();
  for(const e of p.plan.units){
    if(!e.mark[6])continue;
    for(const [item,,n] of slotsFor(e))totals.set(item,(totals.get(item)||0)+n);
  }
  const m=p.data.metrics;
  return [["未装插件",m.machines-m.equipped+" / "+m.machines],...[...totals].map(([k,n])=>[label(k),n])];
}
function drawSlots(g,p){
  const {x,y,z}=p.frame;
  g.save();g.translate(x,y);g.scale(z,z);
  g.textAlign="center";g.textBaseline="middle";
  for(const e of p.plan.units){
    const [a,b,w,h,,,recipe]=e.mark;
    if(!recipe)continue;
    const slots=slotsFor(e),count=slots.reduce((s,v)=>s+v[2],0);
    const color=!count?"#e9eff6":slots.every(s=>s[0].startsWith("productivity-module"))?"#bc3b2d":
      slots.every(s=>s[0].startsWith("speed-module"))?"#2464c0":"#7746a2";
    g.fillStyle=color;g.fillRect(a-w/2+.06,b-h/2+.06,w-.12,h-.12);
    g.lineWidth=(e===p.hot?2:1)/z;g.strokeStyle=e===p.hot?"#093aa5":count?"#fff":"#a4b6cb";
    g.strokeRect(a-w/2+.06,b-h/2+.06,w-.12,h-.12);
    const size=Math.min(16,z*Math.min(w,h)*.67);
    if(size<7||(!count&&size<13))continue;
    g.fillStyle=count?"#fff":"#62758c";g.font="bold "+size/z+"px system-ui";
    g.fillText(count||"–",a,b);
  }
  g.restore();
}
function showRates(show){
  $("materials").hidden=!show;
  if(!show)return;
  const items=new Set(panes.flatMap(p=>Object.keys(p.data.inputs)));
  $("rates").replaceChildren(...[...items].sort().map(k=>{
    const entry=document.createElement("div"),name=document.createElement("span");
    name.textContent=label(k);entry.append(name);
    panes.forEach((p,i)=>{
      const amount=document.createElement(i?"b":"small");
      amount.textContent=fmt(p.data.inputs[k]||0,3);
      if(i)entry.append(" → ");
      entry.append(amount);
    });
    return entry;
  }));
}
function patternTags(p){
  const {pattern,entities}=p.data.layout;
  const repeated=new Set(pattern.rows.flat());
  const count=beacon=>[...repeated].filter(i=>(entities[i][5]==="beacon")===beacon).length;
  return [["重复机器",count(false)+" / "+p.data.metrics.machines],["重复塔位",count(true)+" / "+p.data.metrics.beacons],
    ["对齐线段",pattern.columns.length],["镜像抓手",p.data.metrics.mirrored_arms+" / "+p.data.metrics.arms],
    ["相邻抓手",p.data.metrics.adjacent_arms],["最大内隙",p.data.metrics.largest_equipment_gap??"—"]];
}
function drawPattern(g,p){
  const {x,y,z}=p.frame;
  const {rows,columns,unmatched}=p.data.layout.pattern;
  const focus=p.lock||p.hot,units=p.plan.units;
  g.save();g.translate(x,y);g.scale(z,z);
  function links(edges,color,dash){
    for(const [i,j] of edges){
      const [a,b,w,h]=units[i].mark,[u,v,l,r]=units[j].mark;
      const selected=units[i]===focus||units[j]===focus;
      g.lineWidth=(selected?2.4:dash?1.25:1.8)/z;
      g.globalAlpha=selected ? 1 : focus ? .18 : dash ? .54 : .79;
      g.strokeStyle=color;
      g.setLineDash(dash&&!selected?[4/z,3/z]:[]);
      g.beginPath();
      if(a===u){
        g.moveTo(a,b+Math.sign(v-b)*h*.27);
        g.lineTo(u,v-Math.sign(v-b)*r*.27);
      }else{
        g.moveTo(a+Math.sign(u-a)*w*.27,b);
        g.lineTo(u-Math.sign(u-a)*l*.27,v);
      }
      g.stroke();
    }
  }
  links(columns,"#275ac8",true);
  links(rows,"#008376",false);
  g.setLineDash([]);
  g.globalAlpha=1;
  g.lineWidth=1.7/z;g.strokeStyle="#bc5a12";
  for(const i of unmatched){
    const [a,b,w,h]=units[i].mark;
    g.strokeRect(a-w/2+.07,b-h/2+.07,w-.14,h-.14);
  }
  g.restore();
}
function spacingTags(p){
  const {patterned_sites,repeatable_sites}=p.data.metrics;
  const [,,w,h]=p.data.layout.spacing.largest;
  return [["最大内隙",w+" × "+h],["同类设备等距排列",patterned_sites+" / "+repeatable_sites],
    ["管带总长",p.data.metrics.routing_tiles]];
}
function drawSpacing(g,p){
  const {x,y,z}=p.frame;
  const {gaps,largest,irregular}=p.data.layout.spacing;
  g.save();g.translate(x,y);g.scale(z,z);
  g.fillStyle="rgba(242,158,37,.43)";
  for(const [r,a,b] of gaps)g.fillRect(a,r,b-a,1);
  const [l,t,w,h]=largest;
  if(w && h){
    g.strokeStyle="#91430a";g.lineWidth=1.8/z;
    g.setLineDash([4/z,3/z]);g.strokeRect(l,t,w,h);g.setLineDash([]);
  }
  g.strokeStyle="#a92469";g.lineWidth=1.8/z;
  for(const id of irregular){
    const [a,b,u,v]=p.plan.units[id].mark;
    g.strokeRect(a-u/2+.07,b-v/2+.07,u-.14,v-.14);
  }
  g.restore();
}
function drawActivity(g,p){
  const {x,y,z}=p.frame;
  g.save();g.translate(x,y);g.scale(z,z);
  g.textAlign="center";g.textBaseline="middle";
  const column=activityColumn();
  for(const row of p.data.activity||[]){
    const id=row[0],rate=row[column];
    if(!Number.isFinite(rate))continue;
    const e=p.plan.units[id], [a,b,w,h]=e.mark;
    const on=!trace||[...e.flow,...e.consumes,e.primary].includes(trace);
    g.globalAlpha=on?1:.26;
    g.fillStyle=dutyColor(rate);
    g.fillRect(a-w/2+.04,b-h/2+.04,w-.08,h-.08);
    g.strokeStyle=e===p.hot?"#155aff":"#496875";
    g.lineWidth=e===p.hot?2.4/z:.8/z;
    g.strokeRect(a-w/2+.04,b-h/2+.04,w-.08,h-.08);
    const n=Math.round(rate*100);
    const px=Math.min(16,z*h*.61,z*w/(n>=100?2.65:1.95));
    if(px<7.5)continue;
    g.font="bold "+px/z+"px system-ui";
    g.fillStyle=rate>.63?"#fff":"#102f40";
    g.fillText(n+"%",a,b,w-.12);
  }
  for(const h of p.data.output_hands||[]){
    if(!h.states)continue;
    const [a,b]=p.plan.units[h.index].mark;
    g.globalAlpha=1;
    g.fillStyle=dutyColor(column===7?(h.states.waiting_for_space_in_destination||0):(h.states.working||0));
    if(column!==1)g.fillRect(a-.46,b-.46,.92,.92);
  }
  g.restore();
}
function metric(a,b,[k,title]){
  if(k.startsWith("pattern_")||k==="arm_symmetry"||k==="mirrored_arms"){
    const score=k==="pattern_score",count=k==="mirrored_arms",unit=score?" 分":count?" 个":"%";
    const label=v=>Number.isFinite(v)?fmt(v,2)+unit:"—";
    const delta=Number.isFinite(a[k])&&Number.isFinite(b[k])?b[k]-a[k]:null;
    const diff=delta===null?"无可比项":Math.abs(delta)<.005?"持平":
      (delta>0?"+":"−")+fmt(Math.abs(delta),2)+(score?" 分":count?" 个":" pp");
    return '<div class="metric"><div><span>'+title+'</span><em class="'+(delta>0?"good":delta<0?"worse":"")+'">'+diff+
      '</em></div><p><span>'+label(a[k])+'</span><i>→</i><b>'+label(b[k])+'</b></p></div>';
  }
  const share=k==="non_routing_occupancy";
  const value=n=>share?fmt(100*n,2)+"%":fmt(n,k==="cost_index" && n<1e4?1:0);
  const change=!a[k]?b[k]-a[k]:share?(b[k]-a[k])*100:100*(b[k]-a[k])/a[k];
  const better=share?change>0:change<0;
  const delta=change===0?"持平":(change>0?"+":"−")+fmt(Math.abs(change),share||Math.abs(change)<0.1?2:1)+(!a[k]?"":share?" pp":"%");
  return `<div class="metric"><div><span>${title}</span><em class="${!change?"":better?"good":"worse"}" title="${!a[k]?"绝对变化":share?"百分点":"相对变化"}">${delta}</em></div>
  <p><span>${value(a[k])}</span><i>→</i><b>${value(b[k])}</b></p></div>`;
}
function notify(s){
  $("toast").textContent=s;
  $("toast").hidden=false;
  clearTimeout(timeout);
  timeout=setTimeout(()=>$("toast").hidden=true,2400);
}
function reset(p){
  p.z=1;p.dx=p.dy=0;p.hot=p.lock=null;p.detail=false;
}
function fit(){for(const p of panes) reset(p);trace="";request();}
function request(){
  if(pending)return;
  pending=true;
  requestAnimationFrame(()=>{pending=false;render()});
}
function armEnds(e){
  const [x,y,,,d,name]=e.mark;
  const point=([u,v])=>{
    for(let i=0;i<d;i+=4)[u,v]=[-v,u];
    return [Math.floor(x+u)+0.5,Math.floor(y+v)+0.5];
  };
  return [point(hands[name].pickup),e.lanePoint||point(hands[name].insert)];
}
const handColors={
  "inserter":["#f9cd42","#5d3900"],
  "long-handed-inserter":["#df4b32","#fff"],
  "fast-inserter":["#4595df","#09275a"],
  "bulk-inserter":["#6fb558","#0e421d"],
  "stack-inserter":["#f1f0f5","#34415c"],
  "burner-inserter":["#665a51","#fff"]
};
function handTags(p){
  const {mirrors}=p.data.layout.pattern;
  const mixed=mirrors.filter(group=>new Set(group.map(i=>p.plan.units[i].mark[5])).size>1);
  return [["镜像组",mirrors.length],["混合型号组",mixed.length],
    ["长臂",p.data.metrics.long],["电杆",p.data.metrics.poles],
    ["地下带",p.data.metrics.underground_pairs+" 对"]];
}
function drawHands(g,p){
  const {z}=p.frame;
  for(const e of p.plan.units){
    const [x,y,,,dir,name]=e.mark;
    if(!handColors[name])continue;
    const [fill,ink]=handColors[name];
    g.save();g.translate(x,y);g.rotate(dir*Math.PI/8);g.fillStyle=fill;
    g.fillRect(-.46,-.46,.92,.92);
    if(z>=9){
      g.strokeStyle=ink;g.lineWidth=.095;g.lineJoin="round";g.lineCap="round";
      g.beginPath();g.moveTo(0,-.29);g.lineTo(0,.29);g.moveTo(-.22,.05);g.lineTo(0,.29);g.lineTo(.22,.05);g.stroke();
    }
    g.restore();
  }
  for(const group of p.data.layout.pattern?.mirrors||[]){
    const [a,b]=p.plan.units[group[0]].mark;
    const [c,d]=p.plan.units[group[group.length-1]].mark;
    const selected=group.some(id=>p.plan.units[id]===(p.lock||p.hot));
    g.strokeStyle=selected?"#1358db":"#087269";
    g.lineWidth=Math.min(.12,(selected?3:1.6)/z);
    g.strokeRect(Math.min(a,c)-.5,Math.min(b,d)-.5,Math.abs(a-c)+1,Math.abs(b-d)+1);
    if(z>=13){
      g.fillStyle=g.strokeStyle;
      if(a!==c){
        g.fillRect((a+c)/2-.04,b-.64,.08,.23);
        g.fillRect((a+c)/2-.04,b+.41,.08,.23);
      }else{
        g.fillRect(a-.64,(b+d)/2-.04,.23,.08);
        g.fillRect(a+.41,(b+d)/2-.04,.23,.08);
      }
    }
  }
}
function arms(g,p){
  const {x,y,z}=p.frame;
  if(layer!=="arms" && !p.hot && !p.detail)return;
  g.save();g.translate(x,y);g.scale(z,z);
  for(const e of p.plan.units){
    if(!hands[e.mark[5]] || (layer!=="arms" && p.hot!==e && !p.detail))continue;
    const [a,b]=armEnds(e);
    const long=e.mark[5]==="long-handed-inserter";
    if(!long && p.hot!==e && z<12)continue;
    const ink=long?"#bc3926":e.mark[5]==="inserter"?"#b68100":"#2058bf";
    g.strokeStyle=ink;g.fillStyle=ink;g.lineWidth=Math.max(.06,1.6/z);
    g.beginPath();g.moveTo(...a);g.lineTo(...b);g.stroke();
    g.beginPath();g.arc(...a,.18,0,2*Math.PI);g.fillStyle="#fff";g.fill();g.stroke();
    g.fillStyle=ink;g.beginPath();g.arc(...b,.21,0,2*Math.PI);g.fill();
  }
  if(layer==="arms")drawHands(g,p);
  g.restore();
}
function pipeSpan(p,unit){
  if(unit?.mark[5]!=="pipe-to-ground")return;
  const [x,y]=unit.mark;
  const link=p.data.layout.links.find(([a,b,u,v,kind])=>kind===1&&((a===x&&b===y)||(u===x&&v===y)));
  if(!link)return;
  const [a,b,u,v]=link;
  const n=Math.abs(u-a)+Math.abs(v-b),dx=Math.sign(u-a),dy=Math.sign(v-b);
  const crosses=new Set(),fluids=new Set(),same=new Set();
  for(let k=0;k<=n;k++){
    const px=a+k*dx,py=b+k*dy;
    const z=p.plan.get(px,py);
    if(k&&k<n&&z)crosses.add(z.recipe||z.name);
    for(const d of [-1,1]){
      const tx=d*dy,ty=d*dx;
      const near=p.plan.get(px+tx,py+ty);
      if(!near)continue;
      const [, , , ,face,type]=near.mark;
      if(type==="pipe-to-ground"){
        if(face!==(tx===1?12:tx===-1?4:ty===1?0:8))continue;
      }else if(!["pipe","ee-infinity-pipe","infinity-pipe"].includes(type))continue;
      for(const f of near.flow)(unit.flow.includes(f)?same:fluids).add(label(f));
    }
  }
  const info=["地下管中心距 "+n+" 格 · 中间 "+(n-1)+" 格"];
  if(crosses.size)info.push("跨过 "+[...crosses].join("、"));
  else {
    if(fluids.size)info.push("地面管会接触 "+[...fluids].join("、"));
    else if(same.size)info.push("地面管会接入相邻支路");
    else info.push("中间地面空闲");
  }
  return {a,b,u,v,info};
}
function markPipeSpan(g,p){
  const s=pipeSpan(p,p.hot);
  if(!s)return;
  const {x,y,z}=p.frame;
  g.save();g.translate(x,y);g.scale(z,z);
  g.strokeStyle="#072f68";g.lineWidth=Math.max(.11,1.8/z);
  g.setLineDash([.36,.22]);g.beginPath();
  g.moveTo(s.a,s.b);g.lineTo(s.u,s.v);g.stroke();
  g.setLineDash([]);
  for(const [u,v]of [[s.a,s.b],[s.u,s.v]]){
    g.beginPath();g.arc(u,v,.48,0,Math.PI*2);g.stroke();
  }
  g.restore();
}
function render(){
  if(!panes.length)return;
  const ratio=Math.min(devicePixelRatio||1,2.5);
  const widths=panes.map(p=>p.canvas.clientWidth);
  const heights=panes.map(p=>p.canvas.clientHeight);
  const w=Math.max(...panes.map(p=>p.plan.width));
  const h=Math.max(...panes.map(p=>p.plan.height));
  const base=Math.min((Math.min(...widths)-32)/w,(Math.min(...heights)-24)/h);
  for(const [i,p] of panes.entries()){
    const {plan,canvas}=p, width=widths[i],height=heights[i];
    const z=base*p.z;
    if(!(z>0))continue;
    if(canvas.width!==Math.round(width*ratio)||canvas.height!==Math.round(height*ratio)){
      canvas.width=Math.round(width*ratio);canvas.height=Math.round(height*ratio);
    }
    p.dx=clamp(p.dx,-(width+plan.width*z)/2+24,(width+plan.width*z)/2-24);
    p.dy=clamp(p.dy,-(height+plan.height*z)/2+24,(height+plan.height*z)/2-24);
    p.frame={width,height,margin:0,z,x:(width-plan.width*z)/2+p.dx,y:(height-plan.height*z)/2+p.dy};
    const g=canvas.getContext("2d");
    g.setTransform(ratio,0,0,ratio,0,0);
    const linked=$("underground").checked;
    const isolate=layer==="pipes"&&isolateBoxes&&p.data.relays?.length;
    const view=isolate?{...plan,boxes:plan.boxes.filter(box=>!p.data.relays.some(c=>(!trace||c.fluid===trace)&&c.fluid===box[0].item))}:plan;
    drawScene(g,p.frame,view,{layer:layer==="arms"||layer==="activity"||layer==="spacing"||layer==="pattern"||layer==="modules"?"machines":layer==="grades"?"belts":layer,grid:true,
      trace,hull:$("hull").checked,beltLinks:linked,pipeLinks:linked,
      fluidColors:layer==="pipes"?fluidColors:undefined},p.lock||p.hot);
    if(layer==="modules")drawSlots(g,p);
    else if(layer==="pattern")drawPattern(g,p);
    else if(layer==="spacing")drawSpacing(g,p);
    else if(layer==="activity")drawActivity(g,p);
    else if(layer==="beacons"&&!trace)drawBeacons(g,p);
    else if(layer==="grades")paintGrades(g,p);
    else if(layer!=="power")arms(g,p);
    if(layer==="all"||layer==="pipes")markPipeSpan(g,p);
    if(isolate)markDisconnected(g,p);
  }
  isolationStatus();
  for(const el of $("liquids").querySelectorAll("button[data-fluid]"))el.setAttribute("aria-pressed",String(el.dataset.fluid===trace));
  $("percent").textContent=fmt(panes[active].z*100)+"%";
}
const targets=()=>($("sync").checked?panes:[panes[active]]);
function overlap(on){
  $("overlap").setAttribute("aria-pressed",String(on));
  $("plans").classList.toggle("overlay",on);
  $("handle").hidden=!on;
  $("sync").disabled=on;
  if(on)$("sync").checked=true;
  $("wipe").value="50";$("wipe").oninput();
  fit();
}
$("wipe").oninput=()=>{$("plans").style.setProperty("--cut",$("wipe").value+"%");};
$("overlap").onclick=()=>overlap($("handle").hidden);
function zoom(factor,x=0,y=0){
  for(const p of targets()){
    const next=clamp(p.z*factor,.5,36);
    p.dx=x+(p.dx-x)*next/p.z;p.dy=y+(p.dy-y)*next/p.z;p.z=next;
  }
  request();
}
function edge(inlet=false){
  setLayer("all");
  for(const p of panes){
    const ys=p.data.ports.filter(k=>inlet?k.role==="input":k.role==="output" && (!pair.detail||pair.detail.includes(k.item))).map(k=>k.y);
    const center=ys.length?(Math.min(...ys)+Math.max(...ys))/2:p.plan.height/2;
    const scale=p.frame.z/p.z;
    p.z=clamp(Math.min(p.frame.width/15,p.frame.height/13)/scale,1,36);
    const z=scale*p.z;
    p.dx=(inlet?-1:1)*(p.frame.width/2-p.plan.width*z/2-17);
    p.dy=(p.plan.height/2-center)*z;
  }
  request();
}
function region(view) {
  if(!view || view.center.length!==2)return;
  setLayer(view.layer||"all");
  $("underground").checked=!!view.tunnels;
  render();
  panes.forEach((p,i)=>{
    const [x,y]=view.center[only>=0?only:i], scale=p.frame.z/p.z;
    const [width,height]=view.span;
    p.z=clamp(Math.min(p.frame.width/width,p.frame.height/height)/scale,.5,36);
    p.dx=(p.plan.width/2-x)*scale*p.z;
    p.dy=(p.plan.height/2-y)*scale*p.z;
  });
  $("guide").textContent=view.label+" · "+view.span.join(" × ")+" 格";
  request();
}
function regions(views) {
  const bar=$("regions");
  bar.hidden=!views?.length;
  bar.replaceChildren();
  const current=pairs.find(q=>q.current&&q.group===pair.group);
  if(current&&current.id!==pair.id){
    const jump=document.createElement("button");
    jump.textContent="最新方案 ↗";
    jump.onclick=()=>{
      const url=new URL(location.href);
      url.hash=current.id;
      if(only>=0)url.searchParams.set("only","b");
      const view=url.searchParams.get("view");
      if(!current.views?.some(v=>v.id===view))url.searchParams.delete("view");
      location.href=url.href;
    };
    bar.append(jump);
    bar.hidden=false;
  }
  for(const view of views||[]) {
    const button=document.createElement("button");
    button.textContent=view.label;
    button.onclick=()=>region(view);
    bar.append(button);
  }
}
function focus(){
  trace="";
  if(layer==="power"){
    for(const p of panes){
      const pole=p.lock||p.plan.grid?.close[0]?.a||p.plan.grid?.poles[0];
      if(!pole)continue;
      const [x,y]=pole.mark,scale=p.frame.z/p.z;
      const span=2*pole.supply.reach+3;
      p.z=clamp(Math.min(p.frame.width,p.frame.height)/(span*scale),1,36);
      p.dx=(p.plan.width/2-x)*scale*p.z;p.dy=(p.plan.height/2-y)*scale*p.z;
      p.lock=pole;
    }
    request();return;
  }
  if(pair.detail){
    setLayer("all");
    for(const p of panes){
      const machines=p.plan.units.filter(e=>pair.detail.includes(e.mark[6]));
      if(!machines.length)continue;
      const ranges=[0,1].map(i=>machines.map(e=>e.mark[i]));
      const [x,y]=ranges.map(a=>(Math.min(...a)+Math.max(...a))/2);
      const scale=p.frame.z/p.z;
      const height=Math.max(...ranges[1])-Math.min(...ranges[1])+9;
      p.z=clamp(Math.min(p.frame.width/20,p.frame.height/height)/scale,1,36);
      p.dx=(p.plan.width/2-x)*scale*p.z;
      p.dy=(p.plan.height/2-y)*scale*p.z;p.detail=true;
    }
    $("guide").textContent="红线为长臂 · 空心取料 · 实心放料";
    request();return;
  }
  const gears=pair.group==="trio" && !["trio","trio-standard"].includes(pair.id);
  setLayer(gears?"arms":"all");
  for(const p of panes){
    const which=gears?"iron-gear-wheel":pair.group==="chute"?Object.keys(p.data.target)[0]:null;
    const machines=p.plan.units.filter(u=>which?u.mark[6]===which:(pair.group==="arrival"||pair.group==="large") && u.mark[5]==="recycler");
    let item;
    if(which){
      const arms=p.plan.units.filter(e=>hands[e.mark[5]] &&
        p.plan.get(...armEnds(e)[1])?.mark[6]===which);
      const gear=arms.find(e=>{
        const host=p.plan.get(...armEnds(e)[1]);
        return p.plan.units.some(a=>hands[a.mark[5]] && p.plan.get(...armEnds(a)[0])===host &&
          p.plan.get(...armEnds(a)[1])?.mark[6]==="automation-science-pack");
      });
      item=gear||arms.find(e=>e.mark[5]==="long-handed-inserter")||arms[0]||machines[0];
      if(pair.group==="chute")item=p.plan.ejectors.find(e=>e.mark[6]==="iron-gear-wheel-recycling")||p.plan.ejectors[0]||item;
    }else{
      item=machines.find(e=>p.plan.get(...e.drop)?.mark[5]==="recycler")||machines[0];
    }
    const [a,b]=item?.mark||[p.plan.width/2,p.plan.height/2];
    const scale=p.frame.z/p.z;
    p.z=clamp(Math.min(p.frame.width/15,p.frame.height/13)/scale,1,36);
    p.dx=(p.plan.width/2-a)*scale*p.z;p.dy=(p.plan.height/2-b)*scale*p.z;
    p.hot=item||null;
  }
  request();
}
function pipeStats({plan, data}) {
  const endpoints = plan.units.filter(e=>e.mark[5]==="pipe-to-ground");
  const tags = [
    ["管线", data.metrics.pipe_tiles], ["转弯", data.metrics.pipe_turns || 0],
    ["地面管", plan.units.filter(e=>e.mark[5]==="pipe").length],
    ["地下管", fmt(endpoints.length/2)+" 对"],
    ["机器直接对接", fmt(plan.sockets.filter(s=>s.direct).length)+" 处"]
  ];
  if(plan.fluid_boxes?.length) {
    tags.push(["两端接通的流体盒",fmt(plan.boxes.length)+" / "+fmt(plan.fluid_boxes.length)]);
  }
  return tags;
}
function setLayer(next){
  layer=next;trace="";isolateBoxes=false;
  const grid=next==="power";
  $("key").hidden=!grid;
  $("grades").hidden=next!=="grades";
  $("hand-key").hidden=next!=="arms";
  $("slot-key").hidden=next!=="modules";
  showRates(next==="modules");
  $("pattern").hidden=next!=="pattern";
  $("spacing").hidden=next!=="spacing";
  $("activity").hidden=next!=="activity";
  if(next==="activity"){
    const field=$("activityMeasure");
    for(const option of field.options){
      option.disabled=!panes.every(p=>(p.data.activity||[]).some(v=>Number.isFinite(v[Number(option.value)])));
    }
    if(field.selectedOptions[0]?.disabled)field.value="1";
    $("activityHint").textContent=({1:"按实测完成量折算",2:"实测工作帧数占比",7:"等待落点或输出已满的帧数占比"})[activityColumn()]+" · 悬停查看等待原因";
  }
  fluidLegend();
  $("focus").textContent=grid?"电杆特写":$("focus").dataset.default;
  for(const p of panes){
    p.lock=p.hot=null;p.detail=false;
    const tags=next==="modules"?slotTags(p):next==="arms"&&p.data.layout.pattern?.mirrors?handTags(p):next==="pattern"?patternTags(p):next==="spacing"?spacingTags(p):next==="activity"?operatingTags(p):next==="beacons"?beaconStats(p):grid && p.plan.grid?gridStats(p):next==="grades"?gradeTags(p):next==="pipes"?pipeStats(p):p.tags;
    p.summary.innerHTML=tags.map(([k,v])=>'<span>'+k+'<b>'+(typeof v==="string"?v:fmt(v))+'</b></span>').join("");
  }
  const [a,b]=panes;
  if(a&&b){
    const fluids=next==="pipes"&&fluidMetrics.every(([k])=>
      Number.isFinite(a.data.metrics[k])&&Number.isFinite(b.data.metrics[k]));
    const belts=next==="belts"&&beltMetrics.every(([k])=>
      Number.isFinite(a.data.metrics[k])&&Number.isFinite(b.data.metrics[k]));
    const rows=next==="modules"?moduleMetrics:next==="arms"&&a.data.layout.pattern?.mirrors&&b.data.layout.pattern?.mirrors?armMetrics:next==="pattern"?patternMetrics:next==="spacing"?spacingMetrics:grid&&a.plan.grid&&b.plan.grid?gridMetrics:fluids?fluidMetrics:belts?beltMetrics:geometry;
    $("metrics").innerHTML=rows.map(r=>metric(a.data.metrics,b.data.metrics,r)).join("");
  }
  $("guide").textContent=next==="beacons"?"绿框标记等距塔列和重复的双塔 · 虚线沿排列方向":grid?"蓝框为独立供电 · 绿框为多处供电":next==="arms"?"红线为长臂 · 空心取料 · 实心放料":next==="pipes"?"机身内的点线表示两端已接通的双向流体盒":"滚轮缩放 · 拖动平移 · 点击高亮物料";
  for(const el of $("layers").children)el.setAttribute("aria-pressed",String(el.dataset.layer===next));
  request();
}
$("activityMeasure").onchange=()=>setLayer("activity");
function connect(p,i){
  const canvas=p.canvas;
  let drag=null,pinch=0;
  const pointers=new Map();
  const local=ev=>{
    const r=canvas.getBoundingClientRect();
    return [ev.clientX-r.left,ev.clientY-r.top];
  };
  const paneAt=ev=>!$("handle").hidden && local(ev)[0]>p.frame.width*Number($("wipe").value)/100?panes[1]:p;
  const under=ev=>{
    const [u,v]=local(ev),t=paneAt(ev),f=t.frame;
    return t.plan.get((u-f.x)/f.z,(v-f.y)/f.z);
  };
  const separation=()=>{
    const [a,b]=pointers.values();return Math.hypot(a[0]-b[0],a[1]-b[1]);
  };
  canvas.onwheel=ev=>{
    ev.preventDefault(); active=i;const [u,v]=local(ev);
    zoom(Math.exp(-clamp(ev.deltaY,-150,150)*.002),u-p.frame.width/2,v-p.frame.height/2);
  };
  canvas.onpointerdown=ev=>{
    active=i;canvas.setPointerCapture(ev.pointerId);
    const xy=local(ev);pointers.set(ev.pointerId,xy);
    drag={xy,moved:false};$("hint").hidden=true;
    if(pointers.size===2){pinch=separation();drag.moved=true;}
  };
  canvas.onpointermove=ev=>{
    if(drag && pointers.has(ev.pointerId)){
      const [u,v]=local(ev);
      pointers.set(ev.pointerId,[u,v]);
      if(pointers.size===2){
        const next=separation();
        if(pinch>0)zoom(next/pinch);
        pinch=next;drag.moved=true;return;
      }
      const dx=u-drag.xy[0],dy=v-drag.xy[1];
      if(Math.hypot(dx,dy)>2||drag.moved){
        drag.moved=true;drag.xy=[u,v];
        for(const q of targets()){q.dx+=dx;q.dy+=dy;}
        request();
      }
      return;
    }
    if(!p.frame || ev.pointerType==="touch")return;
    const e=under(ev);
    const current=paneAt(ev);
    if(e!==current.hot){
      for(const t of panes)t.hot=null;
      current.hot=e;request();
    }
    const hint=$("hint");
    hint.hidden=!e;
    if(!e)return;
    const [x,y,w,h,,name]=e.mark;
    const lines=[e.recipe?e.recipe+" · "+e.name:e.name];
    if(layer==="modules"&&e.mark[6]){
      const slots=slotsFor(e);
      if(!slots.length)lines.push("未安装机内插件");
      for(const [item,quality,n] of slots)lines.push(label(item)+" × "+n+" · "+label(quality));
    }
    if(layer==="arms"){
      const id=current.plan.units.indexOf(e);
      const group=current.data.layout.pattern?.mirrors?.find(g=>g.includes(id));
      if(group)lines.push("镜像组 · "+group.length+" 个抓手");
    }
    if(layer==="pattern"){
      const id=current.plan.units.indexOf(e),model=current.data.layout.pattern;
      const similarity=model.interfaces.filter(([a,b])=>a===id||b===id).map(([,,v])=>fmt(v,1)+"%");
      if(similarity.length)lines.push("相邻接口相似度 "+similarity.join("、"));
      if(model.unmatched.includes(id))lines.push("没有匹配的重复排列");
    }
    if(e.outputHand){
      const h=e.outputHand;
      lines.push("从回收机直取 · "+fmt(h.rate,2)+" 件/秒 · "+fmt(h.cycles,2)+" 次/秒");
      if(h.states){
        lines.push("工作 "+pct(h.states.working||0)+" · 等待放料 "+pct(h.states.waiting_for_space_in_destination||0));
        lines.push("负责物品的机内库存 · 平均 "+fmt(h.avg_stock,1)+" 件 · 峰值 "+fmt(h.max_stock));
      }
    }
    if(e.activity){
      const [,rate,busy,role,reason,wait,completed]=e.activity;
      lines.push(duties[role]+" · 利用率 "+pct(rate));
      if(busy!=null)lines.push("工作时间占比 "+pct(busy));
      if(wait>0)lines.push((waiting[reason]||reason)+" "+pct(wait));
      if(completed!=null)lines.push("完成 "+fmt(completed)+" 次");
    }
    if(e.drain)lines.push(label(e.drain[0])+" 管道读数 > "+e.drain[1]+" 时启泵","不接固体进料");
    const grade=components.get(name);
    if(grade)lines.push(grade.label+"带 · 双车道单层上限 "+fmt(grade.rate)+" 件/秒");
    if(grade?.index===1){
      const link=current.plan.links.find(r=>r.start===e||r.end===e);
      if(link){
        const [a,b]=link.start.mark,[u,v]=link.end.mark;
        lines.push("地下跨度 "+fmt(Math.abs(a-u)+Math.abs(b-v))+" / "+grade.reach+" 格");
        const id=current.data.layout.links.findIndex(([sx,sy])=>sx===a&&sy===b);
        const lower=current.data.layout.belt_grades?.find(([i])=>i===id);
        if(lower){
          const [,key,flags,q]=lower;
          const reasons={reach:"跨度超限",pair:"并行地下带串口",port:"外部接口等级",circuit:"电路监测",mixed:"混带连续供料",flow:"车道流量余量不足",unknown:"流量待确认",open:"可尝试降级"};
          lines.push("换"+({basic:"黄",fast:"红",express:"蓝"}[key]||key)+"带 · "+flags.map(f=>reasons[f]).join("、"));
          if(q>0)lines.push("估算单道上界 "+fmt(q,3)+" 件/秒");
        }
      }
    }
    if(name==="pipe-to-ground")lines.push(...(pipeSpan(current,e)?.info||[]));
    if(e.port){
      const flow=(e.port.role==="output"?current.data.target:current.data.inputs)?.[e.port.item];
      if(flow)lines.push("全厂"+(e.port.role==="output"?"目标产量":"总需求")+" "+fmt(flow,3)+(name.includes("pipe")?" 单位/秒":" 件/秒"));
      if(e.port.role==="input"&&!name.includes("pipe")&&flow>0){
        const ports=current.data.ports.filter(p=>p.role==="input"&&p.item===e.port.item);
        const supply=current.data.inlet;
        const speed=grades.find(t=>t.id===supply?.tier)?.rate;
        const capacity=speed*(supply?.stacked?current.data.layers:1);
        const count=label(e.port.item)+"入口 "+ports.length+" 条";
        lines.push(capacity?count+" · 单料满带至少 "+Math.ceil(flow/capacity-1e-9)+" 条":count);
      }
    }
    if(e.flow.length)lines.push(e.flow.map(label).slice(0,4).join("、"));
    if(layer==="power" || e.supply)lines.push(...electricInfo(e));
    if(hands[name]){
      const ends=armEnds(e).map(a=>current.plan.get(...a));
      lines.push(ends.map(k=>k?.recipe||k?.name||"空格").join(" → "));
    }
    if(e.drop){const z=current.plan.get(...e.drop);lines.push("出料 → "+(z?.recipe||z?.name||"空格"));}
    if(e.lane)lines.push("沿带前进方向的"+e.lane);
    if(e.mark[12])lines.push("已翻转");
    if(name==="steel-chest")lines.push("开放 "+current.data.boxes.find(([a,b])=>a===x&&b===y)?.[2]+" / "+slots+" 格");
    lines.push(`${w} × ${h} 格 · (${x}, ${y})`);
    hint.textContent=lines.join("\n");
    hint.style.left=clamp(ev.clientX+15,6,innerWidth-hint.offsetWidth-8)+"px";
    hint.style.top=clamp(ev.clientY+18,6,innerHeight-hint.offsetHeight-8)+"px";
  };
  canvas.onpointerup=ev=>{
    if(drag&&!drag.moved){
      const el=under(ev);
      if(layer==="power"){
        const current=paneAt(ev);
        current.lock=el && (el.supply||el.suppliers) && current.lock!==el?el:null;
        if(current.lock)notify([el.name,...electricInfo(el)].join(" · "));
        request();
      }
      const k=layer==="power"?null:el?.flow?.[0];
      trace=k&&trace!==k?k:"";
      if(trace)notify("高亮 "+label(trace)+" · 点空白处清除");
    }
    pointers.delete(ev.pointerId);
    drag=pointers.size?{xy:[...pointers.values()][0],moved:true}:null;
    request();
  };
  canvas.onpointercancel=()=>{pointers.clear();drag=null;};
  canvas.onpointerleave=()=>{for(const t of panes)t.hot=null;$("hint").hidden=true;request()};
  canvas.ondblclick=fit;
  canvas.onkeydown=ev=>{
    active=i;
    if(ev.key==="+"||ev.key==="=")zoom(1.25);
    if(ev.key==="-")zoom(.8);
    if(ev.key==="0"||ev.key==="Escape")fit();
  };
}
function save(data,ext,contents){
  const a=document.createElement("a");
  a.href=URL.createObjectURL(new Blob([contents],{type:"text/plain;charset=utf-8"}));
  a.download="factorithm-"+pair.id+"-"+data.sha.slice(0,8)+"."+ext;
  a.click();setTimeout(()=>URL.revokeObjectURL(a.href),2000);
}
function panel(data,i){
  const m=data.metrics;
  const article=document.createElement("article");
  article.className="panel "+((only>=0?only:i)?"new":"");
  const side=only>=0?only:i;
  const heading=side?pair.scope:(pair.reference||"v0.3.5");
  const size=`${m.width} × ${m.height}`;
  const labelled=heading.replace(/\s/g,"").includes(size.replace(/\s/g,""));
  const tags=[["机器",m.machines],["管线",m.pipe_tiles],["插件塔",m.beacons],["机械臂",m.arms],["其中长臂",m.long],
    ["钢箱",m.chests],["地下带",m.underground_pairs]];
  if(Number.isFinite(m.input_belts)){
    const floor=m.input_belt_minimum;
    tags.splice(1,0,["固体入口",fmt(m.input_belts)+(floor>0?" · 理论最少 "+fmt(floor):"")],["分流器",m.splitters]);
  }
  article.innerHTML=`<div class="panel-head"><div class="name"><span class="ident">${side?"B":"A"}</span>${heading}</div>
    ${labelled?"":`<span class="sizes">${size} 格</span>`}<button class="copy">${copyIcon}复制蓝图</button>
    <button class="save" title="下载蓝图串">下载</button>
    <button class="expand">${only>=0?"返回对比":"单图"}</button></div>
    <div class="viewport"><canvas aria-label="${heading} 蓝图" tabindex="0"></canvas></div>
    <div class="summary"></div>`;
  article.querySelector(".expand").onclick=()=>showPanel(only>=0?undefined:side);
  $("plans").append(article);
  const text=data.construction||data.blueprint;
  const button=article.querySelector(".copy");
  const link=article.querySelector(".save");
  if(data.blocked){
    button.innerHTML=copyIcon+"复制测试串";
    button.title="包含隐藏溢流阀，仅用于沙盒验证";
    link.textContent="含隐藏阀";
    link.title="下载沙盒测试蓝图";
    link.style.color="#ad400e";
  }else if(data.construction){
    button.innerHTML=copyIcon+"复制施工图";
    link.title="下载施工蓝图，使用普通带口、管口和外部供电";
  }else{
    button.innerHTML=copyIcon+"复制测试串";
    button.title=data.layout.entities.some(e=>e[5]==="ee-infinity-accumulator-primary-output")
      ?"带沙盒测试接口与测试电源":"带沙盒测试接口，需外部供电";
  }
  if(data.unprimed || data.startup?.passed===false){
    button.textContent=data.unprimed?"缺少点火燃料":"施工验收未过";
    button.title=data.unprimed?"仅验证了测试供料器，普通燃料带冷启动需要点火燃料":"普通接口实测存在迟交";
    button.disabled=true;
    link.hidden=true;
  }
  if(!data.passed){
    article.classList.add("failed");
    button.textContent="交付未通过";
    button.title=deliveryFailure(data);
    button.disabled=true;
    link.hidden=true;
  }
  const download=()=>save(data,"txt",text);
  article.querySelector(".save").onclick=download;
  article.querySelector(".copy").onclick=async()=>{
    try{await navigator.clipboard.writeText(text);notify(heading+" 蓝图已复制")}
    catch{download();notify("剪贴板不可用，已下载蓝图串")}
  };
  const p={data,tags,summary:article.querySelector(".summary"),plan:scene(data,label),canvas:article.querySelector("canvas")};
  for(const row of data.activity||[])p.plan.units[row[0]].activity=row;
  for(const hand of data.output_hands||[])p.plan.units[hand.index].outputHand=hand;
  if(data.startup){
    const test=data.startup;
    p.tags.push(["施工图",test.passed?"按需交付通过":"未通过，迟交 "+fmt(test.outputs.reduce((n,o)=>n+o.late,0))+" 刻"]);
    if(test.seed)p.tags.push(["点火",fmt(test.seed)+" 件 · "+fmt(test.ready_tick/60,1)+" 秒就绪"]);
  }
  if(p.plan.grid?.poles.length){
    const {poles,close}=p.plan.grid;
    p.tags.push(["供电",fmt(poles.length)+" 座 · "+fmt(close.length)+" 对近杆"]);
  }
  reset(p);connect(p,i);
  return p;
}
function deliveryFailure(d) {
  return d.outputs.filter(o=>o.debt || o.late).map(o=>
    label(o.item)+(o.debt?" 欠交 "+fmt(o.debt):" 已补齐")+" · 迟交 "+fmt(o.late)+" 刻"
  ).join("，")||"交付周期未满足";
}
function reports(values){
  const panel=$("failure");
  panel.replaceChildren();
  panel.hidden=values.every(d=>d.passed);
  for(const [index,d] of values.entries()){
    if(d.passed)continue;
    const heading=document.createElement("strong");
    heading.textContent=(values.length<2?"":index?"B · ":"A · ")+deliveryFailure(d);
    panel.append(heading);
    for(const row of d.shortfalls || []){
      const time=document.createElement("span");
      time.textContent="首次欠交 "+fmt(row.first_tick/60,2)+" 秒 · 最高欠交 "+fmt(row.peak_debt)+" 件";
      panel.append(time);
      const seen=new Set();
      const events=[...row.observations].sort((a,b)=>a.depth-b.depth || b.during_debt_ticks-a.during_debt_ticks);
      for(const q of events){
        if(!q.during_debt_ticks || seen.has(q.recipe))continue;
        seen.add(q.recipe);
        const focus=document.createElement("button");
        focus.textContent=label(q.recipe)+" 缺"+label(q.ingredient)+" "+fmt(q.during_debt_ticks)+" 刻";
        focus.title="放大欠交期间等待时间最长的这台设备";
        focus.onclick=()=>{
          setLayer("all");
          const p=panes.find(p=>p.data===d);
          const {x,y}=q.machine;
          const u=p?.plan.get(x,y);
          if(!u)return;
          for(const pane of panes){
            const items=pane.plan.units.filter(k=>k.mark[6]===q.recipe);
            const selected=pane===p?u:items.sort((a,b)=>Math.hypot(a.mark[0]-x,a.mark[1]-y)-Math.hypot(b.mark[0]-x,b.mark[1]-y))[0];
            if(!selected)continue;
            pane.hot=selected;
            const [u0,v0]=selected.mark,base=pane.frame.z/pane.z;
            pane.z=clamp(Math.min(pane.frame.width/22,pane.frame.height/16)/base,1,36);
            pane.dx=(pane.plan.width/2-u0)*base*pane.z;
            pane.dy=(pane.plan.height/2-v0)*base*pane.z;
          }
          trace=q.ingredient;
          request();
        };
        panel.append(focus);
      }
    }
  }
}
function restartEvidence(s){
  if(!s)return "";
  const counts=s.counts.map(([item,count])=>label(item)+" "+fmt(count)).join(" · ");
  const rows=[`停止取货 ${fmt(s.stalled)} 秒，恢复 ${fmt(s.delay)} 秒后测量 ${fmt(s.seconds)} 秒`,
    `${s.passed?"按时交付":"交付未通过"} · ${counts}`];
  if(s.mixed)rows.push(`恢复后有产出的混料回收机 ${s.active} / ${s.mixed} 台`);
  if(s.limit)rows.push(`单箱最多开放 ${s.limit} 格，实测最多用 ${s.occupied} 格`,
    `总库存峰值 ${fmt(s.peak)} 件，恢复取货时 ${fmt(s.release)} 件`);
  return `<div class="restart"><b>堵塞恢复</b>${rows.map(row=>`<p>${row}</p>`).join("")}</div>`;
}
function evidence(d,i){
  const totals=new Map();
  for(const o of d.outputs)totals.set(o.item,(totals.get(o.item)||0)+o.count);
  const delivered=Array.from([...totals].sort(([a],[b])=>a.localeCompare(b)),([k,n])=>`${label(k)} ${fmt(n)}`).join(" · ");
  return `<div class="result ${i?"new":""} ${d.passed?"":"failed"}"><div><b class="ident">${i?"B":"A"}</b><strong>${d.passed?"按时交付 · 欠交 0":deliveryFailure(d)}</strong>
    <span>${cadence(d.period)}取货</span></div>
    <p>${delivered}</p>
    <small>${d.rate?`废料 ${fmt(d.rate,3)} 件/秒 · `:""}${d.boxes.length?`钢箱共开放 ${fmt(d.boxes.reduce((a,b)=>a+b[2],0))} 格 · `:""}蓝图 SHA-256 <code>${d.sha.slice(0,16)}</code></small>${restartEvidence(d.restart)}</div>`;
}
async function loadPair(next){
  const t=++version;
  if(!cache.has(next.id)){
    const bytes=Uint8Array.from(atob(next.data),c=>c.charCodeAt(0));
    const stream=new Blob([bytes]).stream().pipeThrough(new DecompressionStream("deflate"));
    cache.set(next.id,await new Response(stream).json());
  }
  if(version!==t)return;
  pair=next;active=0;
  const all=cache.get(pair.id);
  const values=only<0?all:[all[only]];
  const [a,b]=values;
  for(const tab of $("case-list").children)tab.setAttribute("aria-current",String(tab.dataset.id===pair.group));
  const choices=pairs.filter(q=>q.group===pair.group);
  const sections=new Map();
  for(const q of choices){
    const name=q.category||"其他方案";
    if(!sections.has(name))sections.set(name,[]);
    sections.get(name).push(new Option(q.edition,q.id,false,q.id===pair.id));
  }
  const items=[...sections].flatMap(([label,list])=>{
    if(sections.size===1)return list;
    const group=document.createElement("optgroup");
    group.label=label;group.replaceChildren(...list);
    return [group];
  });
  $("editions").replaceChildren(...items);
  $("editions").value=pair.id;
  $("editions").hidden=choices.length<2;
  document.querySelector("h1").textContent=pair.title;
  $("rate").textContent=pair.badge;
  $("verified").textContent="Factorio "+a.game+(only>=0?" · 按时交付":" · 两图均按时交付");
  const failed=values.some(d=>!d.passed);
  $("verified").classList.toggle("failed",failed);
  if(failed){
    const status=d=>d.passed?"按时交付":"交付未通过";
    const delivery=b&&a.passed!==b.passed?"A "+status(a)+" · B "+status(b):"交付未通过";
    $("verified").textContent="Factorio "+a.game+" · "+delivery;
  }
  else if(values.some(d=>d.startup?.passed===false)){
    $("verified").textContent="测试口通过 · 存在施工图迟交";
    $("verified").classList.add("failed");
  }else if(values.some(d=>d.unprimed))$("verified").textContent="仅测试口按时交付 · 施工图需点火";
  else if(values.every(d=>d.startup?.passed))$("verified").textContent="测试口与施工图均按时交付";
  reports(values);
  $("plans").classList.toggle("vertical",values.every(v=>v.layout.width/v.layout.height>2.85));
  $("plans").replaceChildren();
  panes=values.map(panel);
  $("note").textContent=pair.note;
  $("timing").textContent=`预热 ${fmt(a.warmup)} 秒 · 计量 ${fmt(a.seconds)} 秒 · ${cadence(a.period)}核对交付`;
  $("results").innerHTML=values.map((v,i)=>evidence(v,only>=0?only:i)).join("");
  const mid=pair.benchmark||["trio","trio-standard"].includes(pair.id);
  $("focus").dataset.default=pair.detail?.length===1?"取料特写":pair.detail?"共带特写":mid?"放大中段":({
    trio:"长臂特写",chute:"出料口特写",arrival:"回收机特写",large:"回收机特写"
  })[pair.group]||"放大中段";
  $("layers").querySelector('[data-layer="pipes"]').disabled=!values.some(d=>d.metrics.pipe_tiles>0);
  $("layers").querySelector('[data-layer="beacons"]').disabled=!values.some(d=>d.metrics.beacons>0);
  $("layers").querySelector('[data-layer="power"]').disabled=!panes.some(p=>p.plan.grid);
  const pattern=values.every(d=>d.layout.pattern&&Number.isFinite(d.metrics.pattern_score));
  $("layers").querySelector('[data-layer="pattern"]').hidden=!pattern;
  const spacing=values.every(d=>d.layout.spacing&&spacingMetrics.every(([k])=>Number.isFinite(d.metrics[k])));
  $("layers").querySelector('[data-layer="spacing"]').hidden=!spacing;
  const modules=values.some(d=>d.metrics.installed_modules>0)||pair.layer==="modules";
  $("layers").querySelector('[data-layer="modules"]').hidden=!modules;
  const available=values.every(d=>d.activity?.length);
  $("layers").querySelector('[data-layer="activity"]').disabled=!available;
  regions(pair.views);
  setLayer(only>=0?"all":pair.layer||"all");overlap(false);render();
  const params=new URLSearchParams(location.search);
  const view=pair.views?.find(item=>item.id===params.get("view"));
  if(params.get("view")==="arms")setLayer("arms");
  else if(modules&&params.get("view")==="modules")setLayer("modules");
  else if(pattern&&params.get("view")==="pattern")setLayer("pattern");
  else if(spacing&&params.get("view")==="spacing")setLayer("spacing");
  else if(available&&["activity","busy","backpressure"].includes(params.get("view"))){
    $("activityMeasure").value=({busy:"2",backpressure:"7"})[params.get("view")]||"1";
    setLayer("activity");
  }
  else if(view)region(view);
  else if(params.has("inlet") || pair.inlet)edge(true);
  else if(params.has("edge") || pair.edge)edge();
  else if(pair.detail && params.has("zoom"))focus();
  if(params.get("cut")==="1"&&$("isolate")){
    isolateBoxes=true;
    request();
  }
  document.title=pair.title+(only>=0?" · "+a.metrics.width+" × "+a.metrics.height:" · 蓝图对比")+" · Factorithm";
  if(only>=0) {
    $("plans").setAttribute("aria-label","蓝图");
    $("note").textContent=pair.badge+" · "+Object.keys(a.target).map(label).join("、");
  }
}
$("editions").onchange=e=>location.hash=e.target.value;
$("case-list").innerHTML=pairs.filter(q=>q.id===q.group).map(o=>`<button data-id="${o.id}">${o.short}</button>`).join("");
if(catalog){
  const a=document.createElement("a");
  a.href=catalog;
  a.textContent="全部示例";
  $("case-list").prepend(a);
}
$("case-list").onclick=e=>{if(e.target.dataset.id)location.hash=e.target.dataset.id;};
$("layers").onclick=e=>{if(e.target.dataset.layer)setLayer(e.target.dataset.layer);};
$("minus").onclick=()=>zoom(.8);$("plus").onclick=()=>zoom(1.25);$("fit").onclick=fit;
$("inlet").onclick=()=>edge(true);$("edge").onclick=()=>edge();
$("focus").onclick=focus;$("hull").onchange=$("underground").onchange=request;
$("sync").onchange=()=>{if($("sync").checked)fit()};
window.addEventListener("resize",request);
const select=()=>loadPair(pairs.find(p=>p.id===location.hash.slice(1))||pairs[0]);
window.addEventListener("hashchange",select);
select();
