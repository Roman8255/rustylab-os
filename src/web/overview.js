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
function draw(j){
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
