"use strict";
{
let hist=[];
// Upload goes up in blue, download goes down in green: one 2 px bar per sample, newest on the right.
// A sample that is missing leaves a gap; a real zero is a line of 1 px.
function chart(){
  const c=$("chart"),d=devicePixelRatio||1,w=c.clientWidth,ht=c.clientHeight;if(!w)return;c.width=w*d;c.height=ht*d;
  const x=c.getContext("2d");x.scale(d,d);
  const n=Math.max(2,Math.floor(w/3)),s=hist.slice(-n).map(v=>v||[null,null]),mid=Math.floor(ht/2),half=mid-1;
  let m=1;for(const[u,dn]of s)m=Math.max(m,u||0,dn||0);
  x.fillStyle=css("--hair");x.fillRect(0,mid,w,1);
  const up=css("--up"),down=css("--down");
  s.forEach(([u,dn],i)=>{const px=w-(s.length-i)*3+1;
    if(u!=null){const a=Math.max(1,u/m*half);x.fillStyle=up;x.fillRect(px,mid-a,2,a)}
    if(dn!=null){x.fillStyle=down;x.fillRect(px,mid+1,2,Math.max(1,dn/m*half))}});
  setText($("cspan"),hist.length<2?"Measuring the speed…":n>=120?Math.round(n/60)+" min ago":n+" s ago");setText($("cscale"),hist.length<2?"":"Full height "+rate(m));
}
const time=u=>Math.floor(u/86400)+"d "+Math.floor(u/3600)%24+"h "+Math.floor(u/60)%60+"m";
const size=b=>b>=1e9?(b/1e9).toFixed(1)+" GB":(b/1e6).toFixed(1)+" MB";
function line(id,v,always){const k=$(id).parentElement;k.hidden=!v&&!always;setText($(id),v||"not reported")}
// The LAN sockets of the drawn router: only the ports the router reports, none while they are unknown.
// A dot says that something is connected. Ports change rarely, so they are asked for twice a minute.
let asked=0;
function sockets(ports){
  const n=ports.length,step=n>6?200/(n-1):30,first=n>6?25:38+(6-n)*15,wide=Math.min(22,step-4);
  const shape=(tag,set)=>{const e=document.createElementNS(SVG,tag);for(const k in set)e.setAttribute(k,set[k]);return e};
  $("sockets").replaceChildren(...ports.flatMap((p,i)=>{const x=first+i*step,
    all=[shape("rect",{x:x-wide/2,y:54.5,width:wide,height:15,rx:2,fill:"#c9cdd6"}),shape("rect",{x:x-wide/2+3,y:57.5,width:wide-6,height:9,rx:1,fill:"#2c2f36"})];
    if(p.carrier)all.push(shape("circle",{cx:x,cy:76,r:1.8,fill:"#34d399"}));return all}));
}
async function askPorts(){
  if(Date.now()-asked<30000)return;asked=Date.now();
  let j;try{j=await getJson("/api/ports")}catch(e){return sockets([])}
  sockets(j.available?j.ports.filter(p=>p.physical&&!p.wan):[]);
}
function draw(j){
  askPorts();
  const l=j.leases,c=j.containers,r=j.rate||{},up=rate(r.up),down=rate(r.down);
  setText($("model"),(j.model||"Router")+(j.uptime_s==null?"":" · up "+time(j.uptime_s)));
  setText($("nclients"),l?l.length:NONE);setText($("ncont"),c?c.filter(x=>x.running).length:NONE);$("ncont").parentElement.hidden=!c;
  line("wanip",j.wan_ip,true);
  line("load",[j.load1==null?"":j.load1.toFixed(2),j.mem_total&&j.mem_free!=null?Math.round((1-j.mem_free/j.mem_total)*100)+"% / "+size(j.mem_total):""].filter(Boolean).join("  "),true);
  line("temp",j.temp_c==null?"":j.temp_c.toFixed(0)+"°C");
  line("release",j.release);line("agent",j.agent_version);$("device").hidden=!j.release&&!j.agent_version;
  for(const i of["rup","rup2"])setText($(i),"↑ "+up);for(const i of["rdown","rdown2"])setText($(i),"↓ "+down);
  $("chart").setAttribute("aria-label","Internet throughput over time. Now upload "+up+", download "+down);
  hist=j.history||[];chart();
  keyed($("glyphs"),l||[],x=>x.mac+" "+x.ip+" "+x.hostname,x=>{const li=el("li");li.append(glyph(x.hostname||""),el("span",named(x)?x.hostname:x.ip));return li},()=>{});
  $("glyphs").hidden=!l||!l.length;drawDevices($("odevices"),l||[]);
  setText($("oempty"),!l?"This router does not report its clients.":l.length?"":"No device has an address from this router right now.");
  drawContainers($("ocont"),c);setText($("ocempty"),!c?"This router does not report containers.":c.length?"":"There are no containers on this device.");
}
new ResizeObserver(chart).observe($("chart"));
page("overview","Overview",useStatus(draw));
}
