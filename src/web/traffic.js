"use strict";
// ---- traffic. Everything here that came off the network goes in as text, never as markup.
const MAX_ROWS=1000;
let tab="packets",since=0,epoch=0,busy=false,picked=null;
// name and address when a lease has a name, otherwise just the address
const named=(n,ip)=>n?n+" ("+ip+")":ip;
function resetList(){epoch++;since=0;picked=null;$("plist").replaceChildren();$("detail").hidden=true}
function presetBody(){const preset=$("tpreset").value;
  return preset==="device"||preset==="port"?{action:"start",preset,value:$("tvalue").value.trim()}:{action:"start",preset}}
const presetText=p=>!p||p.kind==="all"?"":p.kind==="dns"?" · only DNS":p.kind==="port"?" · only port "+p.value:" · only device "+p.value;
function presetChanged(){const k=$("tpreset").value,v=$("tvalue");v.hidden=k!=="device"&&k!=="port";v.value="";
  v.placeholder=k==="port"?"Port number":"IP or MAC address"}
async function act(action){
  try{const body=action==="start"?presetBody():{action};
    const r=await fetch("/api/traffic",{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(body)});
    const j=await r.json();if(!j.ok)say("Failed: "+(j.error||r.status));else if(action==="clear")resetList()}catch(e){say("Failed: "+e)}
  poll();
}
function clock(us){const d=new Date(us/1000),p=(n,w)=>String(n).padStart(w||2,"0");
  return p(d.getHours())+":"+p(d.getMinutes())+":"+p(d.getSeconds())+"."+p(d.getMilliseconds(),3)}
function row(p){const tr=el("tr");tr.append(td(p.seq),td(clock(p.t_us)),td(named(p.src_name,p.src)),td(named(p.dst_name,p.dst)),td(p.proto),td(p.len),td(p.info));
  if(p.seq===picked)tr.className="sel";
  tr.onclick=()=>{for(const o of $("plist").querySelectorAll("tr.sel"))o.className="";tr.className="sel";show(p.seq)};return tr}
async function packets(){
  const mine=epoch,box=$("pscroll");
  for(let page=0;page<6;page++){
    const q=new URLSearchParams({since:since,limit:MAX_ROWS,filter:$("filter").value});
    let j;try{j=await getJson("/api/traffic/packets?"+q)}catch(e){if(mine===epoch&&e.status===400)$("ferr").textContent=e.message;return}
    if(mine!==epoch)return;
    $("ferr").textContent="";
    if(j.next<since){resetList();return}
    const bottom=box.scrollHeight-box.scrollTop-box.clientHeight<30,tb=$("plist"),full=j.packets.length===MAX_ROWS;
    for(const p of j.packets)tb.append(row(p));
    while(tb.childElementCount>MAX_ROWS)tb.firstChild.remove();
    if(bottom&&j.packets.length)box.scrollTop=box.scrollHeight;
    since=j.next;
    if(!full)return;
  }
}
async function show(seq){
  picked=seq;let j;
  try{j=await getJson("/api/traffic/packet?seq="+seq)}catch(e){say(e.message);return}
  if(picked!==seq)return;
  const hex=$("hex"),spans=[];hex.replaceChildren();
  for(let i=0;i*2<j.hex.length;i++){
    if(i%16===0){if(i)hex.append("\n");hex.append(el("span",i.toString(16).padStart(4,"0")+"  ","muted"))}
    const s=el("span",j.hex.substr(i*2,2));spans.push(s);hex.append(s," ");
  }
  const mark=([a,b])=>spans.forEach((s,i)=>s.className=i>=a&&i<b?"hl":"");
  const tree=$("tree");tree.replaceChildren();
  for(const l of j.layers){const d=el("details"),head=el("summary",l.name);d.open=true;head.onclick=()=>mark(l.range);d.append(head);
    for(const f of l.fields){const line=el("div",f.name+": "+f.value,"field");line.onclick=()=>mark(f.range);d.append(line)}
    tree.append(d)}
  $("detail").hidden=false;
}
function connections(j){
  $("csource").textContent=j.source==="capture"?"From the captured packets.":"From the router's connection table. Start a capture to see names and protocols.";
  const box=$("groups");box.replaceChildren();
  if(!j.flows.length){box.append(el("p","No connections to show.","muted"));return}
  for(const d of j.devices){
    const g=el("div",null,"group"),h=el("h3",(d.hostname?d.hostname+" · ":"")+d.ip+" · "+d.flows+" connections ");h.append(updown(d.up,d.down));
    const rows=j.flows.filter(f=>f.local===d.ip).map(f=>[f.name||f.remote,f.remote_port||null,f.proto==="Other"?f.transport:f.proto,f.state||null,
      el("span","↑ "+bytes(f.up),"up"),el("span","↓ "+bytes(f.down),"down"),f.packets]);
    g.append(h,table(["Host","Port","Protocol","State","Upload","Download","Packets"],rows));box.append(g)}
}
function statistics(j){
  const total=j.protocols.reduce((a,p)=>a+p.bytes,0);
  fill("sprotos",["Protocol","Packets","Bytes","Share"],j.protocols.map(p=>{const pc=total?p.bytes/total*100:0,w=el("div"),bar=el("div",null,"share");
    bar.style.width=Math.max(1,pc)+"px";w.append(el("span",pc.toFixed(1)+" %"),bar);return[p.proto,p.packets,bytes(p.bytes),w]}),"Protocol shares need a capture.");
  fill("sdevices",["Device","Connections","Traffic"],j.devices.slice(0,10).map(d=>[d.hostname||d.ip,d.flows,updown(d.up,d.down)]),"No devices seen.");
  const names=new Map();for(const d of j.devices)for(const n of d.names)names.set(n.name,(names.get(n.name)||0)+n.bytes);
  fill("snames",["Name","Bytes"],[...names].sort((a,b)=>b[1]-a[1]).slice(0,15).map(([n,b])=>[n,bytes(b)]),"No names seen yet.");
}
async function poll(){
  if(busy)return;busy=true;
  try{
    const s=await getJson("/api/traffic/status");
    $("tstate").textContent=(s.running?"Capturing on "+s.iface:"Stopped")+presetText(s.preset)+" · "+s.count+" packets"+(s.dropped?" · "+s.dropped+" older ones discarded":"");
    $("terr").textContent=s.error||"";$("toffload").hidden=s.offload!==true;$("tstart").disabled=s.running;$("tstop").disabled=!s.running;$("tpreset").disabled=$("tvalue").disabled=s.running;
    if(tab==="packets"){if(!s.count&&$("plist").childElementCount)resetList();await packets()}
    else{const j=await getJson("/api/traffic/flows");tab==="connections"?connections(j):statistics(j)}
  }catch(e){$("terr").textContent="Cannot reach the router: "+e.message}
  finally{busy=false}
}
function pickTab(t){tab=t;for(const b of document.querySelectorAll(".tabs button")){const on=b.dataset.tab===t;b.setAttribute("aria-selected",on);$("tab-"+b.dataset.tab).hidden=!on}if(current==="traffic")poll()}
for(const b of document.querySelectorAll(".tabs button"))b.onclick=()=>pickTab(b.dataset.tab);
$("tpreset").onchange=presetChanged;$("tstart").onclick=()=>act("start");$("tstop").onclick=()=>act("stop");$("tclear").onclick=()=>act("clear");
let typing;$("filter").oninput=()=>{clearTimeout(typing);typing=setTimeout(()=>{resetList();poll()},300)};
pickTab("packets");
page("traffic","Traffic",{show:poll,every:poll});
