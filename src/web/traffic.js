"use strict";
// ---- traffic. Everything here that came off the network goes in as text, never as markup.
{
const MAX_ROWS=1000,PHONE=matchMedia("(max-width:700px)");
let tab="packets",since=0,epoch=0,picked=null;
// name and address when a lease has a name, otherwise just the address
const named=(n,ip)=>n?n+" ("+ip+")":ip;
function resetList(){epoch++;since=0;picked=null;$("plist").replaceChildren();$("detail").close()}
function presetBody(){const preset=$("tpreset").value;
  return preset==="device"||preset==="port"?{action:"start",preset,value:$("tvalue").value.trim()}:{action:"start",preset}}
const presetText=p=>!p||p.kind==="all"?"":p.kind==="dns"?" · only DNS":p.kind==="port"?" · only port "+p.value:" · only device "+p.value;
function presetChanged(){const k=$("tpreset").value,v=$("tvalue");v.hidden=k!=="device"&&k!=="port";v.value="";
  v.placeholder=k==="port"?"Port number":"IP or MAC address"}
async function act(action){
  try{await send("/api/traffic",action==="start"?presetBody():{action});if(action==="clear")resetList()}
  catch(e){say(e.net?e.message+".":"Failed: "+e.message,true)}
  await refresh();
}
function clock(us){const d=new Date(us/1000),p=(n,w)=>String(n).padStart(w||2,"0");
  return p(d.getHours())+":"+p(d.getMinutes())+":"+p(d.getSeconds())+"."+p(d.getMilliseconds(),3)}
function row(p){const tr=el("tr");tr.tabIndex=-1;tr.dataset.seq=p.seq;
  tr.append(td(p.seq,"no"),td(clock(p.t_us),"time"),td(named(p.src_name,p.src),"src"),td(named(p.dst_name,p.dst),"dst"),td(p.proto,"proto"),td(p.len,"len"),td(p.info,"info"));
  if(p.seq===picked)tr.className="sel";tr.onclick=()=>pick(tr);return tr}
function pick(tr){for(const o of $("plist").querySelectorAll("tr.sel"))o.className="";tr.className="sel";tr.focus({preventScroll:true});return show(+tr.dataset.seq,tr)}
// The list is one stop for the Tab key; the arrow keys move inside it.
$("pscroll").onkeydown=e=>{
  const on=document.activeElement.closest("#plist tr"),down=e.key==="ArrowDown";
  if(down||e.key==="ArrowUp"){const to=on?(down?on.nextElementSibling:on.previousElementSibling):$("plist").querySelector("tr.sel")||$("plist").lastElementChild;
    e.preventDefault();if(to){to.focus();if($("detail").open)pick(to)}}
  else if(on&&(e.key==="Enter"||e.key===" ")){e.preventDefault();pick(on)}
};
async function packets(){
  const mine=epoch,box=$("pscroll");
  for(let page=0;page<6;page++){
    const q=new URLSearchParams({since:since,limit:MAX_ROWS,filter:$("filter").value});
    let j;try{j=await getJson("/api/traffic/packets?"+q)}catch(e){if(e.status!==400)throw e;if(mine===epoch)$("ferr").textContent=e.message;return}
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
async function show(seq,tr){
  picked=seq;let j;
  try{j=await getJson("/api/traffic/packet?seq="+seq)}catch(e){say(e.message,true);return}
  if(picked!==seq)return;
  const box=$("detail"),per=PHONE.matches?8:16,hex=$("hex"),spans=[];hex.replaceChildren();
  for(let i=0;i*2<j.hex.length;i++){
    if(i%per===0){if(i)hex.append("\n");hex.append(el("span",i.toString(16).padStart(4,"0")+"  ","muted"))}
    const s=el("span",j.hex.substr(i*2,2));spans.push(s);hex.append(s," ");
  }
  const mark=([a,b])=>spans.forEach((s,i)=>s.className=i>=a&&i<b?"hl":"");
  const tree=$("tree");tree.replaceChildren();
  for(const l of j.layers){const d=el("details"),head=el("summary",l.name);d.open=true;head.onclick=()=>mark(l.range);d.append(head);
    for(const f of l.fields){const line=el("button",f.name+": "+f.value,"field");line.type="button";line.onclick=()=>mark(f.range);d.append(line)}
    tree.append(d)}
  $("dtitle").textContent="Packet "+seq;
  // a sheet over the list on a phone, a pane under it on a computer
  if(box.open)return;
  if(PHONE.matches)box.showModal();else{box.show();box.scrollIntoView({block:"nearest"});if(tr)tr.focus({preventScroll:true})}
}
function connections(j){
  setText($("csource"),j.source==="capture"?"From the captured packets.":"From the router's connection table. Start a capture to see names and protocols.");
  const flows=j.flows||[],box=$("groups");
  if(!flows.length){box.replaceChildren(...j.error?[]:[el("p","No connections to show.","muted")]);return}
  keyed(box,j.devices||[],d=>d.ip,()=>el("div",null,"group"),(g,d)=>{
    const h=el("h3",(d.hostname?d.hostname+" · ":"")+d.ip+" · "+d.flows+" connections ");h.append(updown(d.up,d.down));
    const rows=flows.filter(f=>f.local===d.ip).map(f=>[f.name||f.remote,f.remote_port||null,f.proto==="Other"?f.transport:f.proto,f.state||null,
      el("span","↑ "+bytes(f.up),"up"),el("span","↓ "+bytes(f.down),"down"),f.packets]);
    g.replaceChildren(h,table(["Host","Port","Protocol","State","Upload","Download","Packets"],rows,"cards"))});
}
function statistics(j){
  const protocols=j.protocols||[],devices=j.devices||[],total=protocols.reduce((a,p)=>a+p.bytes,0);
  fill("sprotos",["Protocol","Packets","Bytes","Share"],protocols.map(p=>{const pc=total?p.bytes/total*100:0,w=el("div"),bar=el("div",null,"share");
    bar.style.width=Math.max(1,pc)+"px";w.append(el("span",pc.toFixed(1)+" %"),bar);return[p.proto,p.packets,bytes(p.bytes),w]}),"Protocol shares need a capture.");
  fill("sdevices",["Device","Connections","Traffic"],devices.slice(0,10).map(d=>[d.hostname||d.ip,d.flows,updown(d.up,d.down)]),"No devices seen.");
  const names=new Map();for(const d of devices)for(const n of d.names||[])names.set(n.name,(names.get(n.name)||0)+n.bytes);
  fill("snames",["Name","Bytes"],[...names].sort((a,b)=>b[1]-a[1]).slice(0,15).map(([n,b])=>[n,bytes(b)]),"No names seen yet.");
}
async function poll(){
  const s=await getJson("/api/traffic/status");
  setText($("tstate"),(s.running?"Capturing on "+s.iface:"Stopped")+presetText(s.preset)+" · "+s.count+" packets"+(s.dropped?" · "+s.dropped+" older ones discarded":"")+(s.kernel_dropped?" · "+s.kernel_dropped+" missed by the capture":""));
  setText($("terr"),s.error||"");$("toffload").hidden=s.offload!==true;$("tstart").disabled=s.running;$("tstop").disabled=!s.running;$("tpreset").disabled=$("tvalue").disabled=s.running;
  if(tab==="packets"){setText($("flowerr"),"");if(!s.count&&$("plist").childElementCount)resetList();return packets()}
  const j=await getJson("/api/traffic/flows");
  setText($("flowerr"),j.error?"The connections could not be read: "+j.error:"");if(tab==="connections")connections(j);else statistics(j);
}
const tabs=[...$("traffic").querySelectorAll(".tabs button")];
function pickTab(t){tab=t;for(const b of tabs){const on=b.dataset.tab===t;b.setAttribute("aria-selected",on);b.tabIndex=on?0:-1;$("tab-"+b.dataset.tab).hidden=!on}if(current==="traffic")refresh()}
tabs.forEach((b,i)=>{b.onclick=()=>pickTab(b.dataset.tab);
  b.onkeydown=e=>{const by={ArrowRight:1,ArrowLeft:-1}[e.key];if(by){const n=tabs[(i+by+tabs.length)%tabs.length];n.focus();pickTab(n.dataset.tab)}}});
$("tpreset").onchange=presetChanged;$("tstart").onclick=()=>act("start");$("tstop").onclick=()=>act("stop");$("tclear").onclick=()=>act("clear");
$("dclose").onclick=()=>$("detail").close();
let typing;$("filter").oninput=()=>{clearTimeout(typing);typing=setTimeout(()=>{resetList();refresh()},300)};
pickTab("packets");
page("traffic","Traffic",{show:poll,every:poll});
}
