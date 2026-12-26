"use strict";
function chart(h){
  const c=$("chart"),d=devicePixelRatio||1,w=c.clientWidth,ht=c.clientHeight;c.width=w*d;c.height=ht*d;
  const x=c.getContext("2d");x.scale(d,d);x.clearRect(0,0,w,ht);
  const n=Math.max(2,Math.floor(w/3)),s=h.slice(-n),mid=ht/2,half=mid-4;
  let m=5;for(const[u,dn]of s)m=Math.max(m,u,dn);
  x.fillStyle=css("--line");x.fillRect(0,mid,w,1);
  s.forEach(([u,dn],i)=>{const px=w-(s.length-i)*3+1;
    x.fillStyle=css("--blue");const a=Math.max(1,u/m*half);x.fillRect(px,mid-a,2,a);
    x.fillStyle=css("--ok");const b=Math.max(1,dn/m*half);x.fillRect(px,mid+1,2,b)});
}
function speed(s){
  const o=$("spd"),n=$("spdnote"),b=$("spdgo"),num=(v,f)=>v==null?"–":f(v);
  b.disabled=!!s.running;b.textContent=s.running?"Testing…":s.result||s.error?"Run again":"Start test";
  if(s.running){o.textContent="Testing "+s.running.part+(s.running.mbps==null?"…":": "+rate(s.running.mbps))}
  else if(s.error){o.textContent="The test failed";n.textContent=s.error}
  else if(s.result){const r=s.result,d=document.createElement("span"),u=document.createElement("span");
    d.className="down";d.textContent="↓ "+num(r.down_mbps,rate);u.className="up";u.textContent=" ↑ "+num(r.up_mbps,rate)+" ";
    o.replaceChildren(d,u,num(r.latency_ms,v=>v.toFixed(1)+" ms"));n.textContent=r.problem||"Measured on this device."}
}
async function load(){
  let j;try{j=await(await fetch("/api/status")).json()}catch(e){return}
  $("host").textContent=j.hostname||"RustyLab";$("model").textContent=j.model||"-";
  const u=j.uptime_s;$("uptime").textContent=Math.floor(u/86400)+"d "+Math.floor(u/3600)%24+"h "+Math.floor(u/60)%60+"m";
  $("wanip").textContent=j.wan_ip||"-";$("load").textContent=j.load1.toFixed(2);
  $("mem").textContent=j.mem_total?Math.round((1-j.mem_free/j.mem_total)*100)+"% of "+(j.mem_total/1e9).toFixed(1)+" GB":"-";
  $("temp").textContent=j.temp_c==null?"-":j.temp_c.toFixed(0)+" °C";
  $("rup").textContent="↑ "+rate(j.rate.up);$("rdown").textContent="↓ "+rate(j.rate.down);chart(j.history);speed(j.speedtest);
  const tb=$("clients");tb.replaceChildren();
  for(const l of j.leases){const tr=document.createElement("tr");tr.append(td(l.hostname),td(l.ip),td(l.mac));
    const t=document.createElement("td"),b=document.createElement("button");b.textContent=l.paused?"Resume internet":"Pause internet";
    b.onclick=()=>post("/api/pause",{mac:l.mac,pause:!l.paused});t.append(b);tr.append(t);tb.append(tr)}
  const cs=$("containers");cs.replaceChildren();$("ctitle").style.display=j.containers?"":"none";
  for(const c of j.containers||[]){const d=document.createElement("div");d.className="card";
    const i=document.createElement("div"),dot=document.createElement("span");dot.className="dot"+(c.running?" on":"");
    const nm=document.createElement("b");nm.textContent=c.name;const st=document.createElement("div");st.style.color="var(--ink3)";st.textContent=c.image+" · "+c.status;
    const top=document.createElement("div");top.append(dot,nm);i.append(top,st);
    const r=document.createElement("div");r.className="row";
    for(const a of c.running?["restart","stop"]:["start"]){const b=document.createElement("button");b.textContent=a[0].toUpperCase()+a.slice(1);
      b.onclick=()=>post("/api/docker",{name:c.name,action:a});r.append(b)}
    d.append(i,r);cs.append(d)}
}
const acts=[["Restart gateway","reboot","Restart the router? The network drops for about a minute."],["Flush DNS cache","dns"],["Renew DHCP leases","dhcp","Restart the DHCP service?"],["Reconnect WAN","wan","Redial the uplink?"],["Create snapshot","snapshot"]];
for(const[t,k,ask]of acts){const b=document.createElement("button");b.textContent=t;b.onclick=()=>post("/api/action",{name:k},ask);$("actions").append(b)}
$("spdgo").onclick=()=>post("/api/speedtest",{});
page("overview","Overview",{show:load,every:load});
