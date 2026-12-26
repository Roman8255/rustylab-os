"use strict";
{
let hist=[];
const ABOUT=[$("spd").textContent,$("spdnote").textContent];
// Upload goes up in blue, download goes down in green: one 2 px bar per sample, newest on the right.
// A sample that is missing leaves a gap; a real zero is a line of 1 px.
function chart(){
  const c=$("chart"),d=devicePixelRatio||1,w=c.clientWidth,ht=c.clientHeight;if(!w)return;c.width=w*d;c.height=ht*d;
  const x=c.getContext("2d");x.scale(d,d);
  const n=Math.max(2,Math.floor(w/3)),s=hist.slice(-n).map(v=>v||[null,null]),mid=Math.floor(ht/2),half=mid-4;
  let m=5;for(const[u,dn]of s)m=Math.max(m,u||0,dn||0);
  x.fillStyle=css("--line");x.fillRect(0,mid,w,1);
  const up=css("--up"),down=css("--down");
  s.forEach(([u,dn],i)=>{const px=w-(s.length-i)*3+1;
    if(u!=null){const a=Math.max(1,u/m*half);x.fillStyle=up;x.fillRect(px,mid-a,2,a)}
    if(dn!=null){x.fillStyle=down;x.fillRect(px,mid+1,2,Math.max(1,dn/m*half))}});
  setText($("cspan"),n>=120?Math.round(n/60)+" min ago":n+" s ago");setText($("cscale"),"Full height "+rate(m));
}
function speed(s){
  const o=$("spd"),n=$("spdnote"),b=$("spdgo"),num=(v,f)=>v==null?NONE:f(v);
  b.disabled=!!s.running;setText(b,s.running?"Testing…":s.result||s.error?"Run again":"Start test");
  if(s.running){setText(o,"Testing "+s.running.part+(s.running.mbps==null?"…":": "+rate(s.running.mbps)));setText(n,ABOUT[1])}
  else if(s.error){setText(o,"The test failed");setText(n,s.error)}
  else if(s.result){const r=s.result;
    o.replaceChildren(el("span","↓ "+num(r.down_mbps,rate),"down")," ",el("span","↑ "+num(r.up_mbps,rate),"up")," "+num(r.latency_ms,v=>v.toFixed(1)+" ms"));
    setText(n,r.problem||"Measured on this device.")}
  else{setText(o,ABOUT[0]);setText(n,ABOUT[1])}
}
const time=u=>{const d=Math.floor(u/86400);return(d?d+"d ":"")+Math.floor(u/3600)%24+"h "+Math.floor(u/60)%60+"m"};
const known=(v,f)=>v==null||v===""?NONE:f?f(v):v;
function extra(id,v){$(id).parentElement.hidden=!v;setText($(id),v||"")}
function draw(j){
  setText($("model"),known(j.model));setText($("uptime"),known(j.uptime_s,time));setText($("wanip"),known(j.wan_ip));
  setText($("load"),known(j.load1,v=>v.toFixed(2)));setText($("temp"),known(j.temp_c,v=>v.toFixed(0)+" °C"));
  setText($("mem"),j.mem_total&&j.mem_free!=null?Math.round((1-j.mem_free/j.mem_total)*100)+"% of "+bytes(j.mem_total):NONE);
  extra("release",j.release);extra("agent",j.agent_version);
  const r=j.rate||{},up=rate(r.up),down=rate(r.down);setText($("rup"),"↑ "+up);setText($("rdown"),"↓ "+down);
  $("chart").setAttribute("aria-label","Internet throughput over time. Now upload "+up+", download "+down);
  hist=j.history||[];chart();speed(j.speedtest||{});
  const l=j.leases,c=j.containers,paused=(l||[]).filter(x=>x.paused).length;
  setText($("nclients"),l?l.length:NONE);setText($("nclients2"),!l?"could not be read":paused?paused+" paused":"with an address");
  setText($("ncont"),c?c.filter(x=>x.running).length:NONE);setText($("ncont2"),c?"running of "+c.length:"not available");
}
for(const[t,name,ask]of[
  ["Flush DNS cache","dns"],
  ["Renew DHCP leases","dhcp",{text:"Restart the DHCP service?",ok:"Restart"}],
  ["Reconnect WAN","wan",{text:"Redial the uplink? The internet is gone for a moment.",ok:"Reconnect",lost:"The uplink is redialling."}],
  ["Create snapshot","snapshot"],
  ["Restart gateway","reboot",{text:"Restart the router? The network drops for about a minute.",ok:"Restart",danger:true,lost:"The router is restarting. This page comes back by itself."}],
])$("actions").append(actionButton(t,()=>post("/api/action",{name},ask)));
$("spdgo").onclick=()=>post("/api/speedtest",{});
new ResizeObserver(chart).observe($("chart"));
page("overview","Overview",useStatus(draw));
}
