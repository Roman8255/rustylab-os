"use strict";
// Interfaces, ports, Wi-Fi and the firewall rules made here. Read only, but a rule can be removed.
{
const root=$("network"),WAIT="Waiting for the first reading…",NOTHING="—";
root.append(el("h2","Network"));
const tabs=el("div",null,"tabs"),panels=[];tabs.setAttribute("role","tablist");root.append(tabs);
function choose(i){panels.forEach((p,k)=>{p.hidden=k!==i;p.tab.setAttribute("aria-selected",k===i)})}
function panel(title){
  const p=el("div"),b=el("button",title),i=panels.length;b.setAttribute("role","tab");p.setAttribute("role","tabpanel");p.setAttribute("aria-label",title);
  b.onclick=()=>{choose(i);load().catch(()=>{})};p.tab=b;tabs.append(b);panels.push(p);root.append(p);return p;
}
const part=(p,title)=>{const b=el("div",null,"group");p.append(el("h3",title),b);b.append(el("p",WAIT,"muted"));return b};
const first=panel("Ports & interfaces"),radio=panel("Radio & channels"),own=panel("Rules made here");
const boxes={ports:part(first,"Physical ports"),interfaces:part(first,"Interfaces"),wifi:part(radio,"Radios & channels"),rules:part(own,"Firewall rules made here")};
choose(0);
const note=(box,text)=>box.replaceChildren(el("p",text,"muted"));
// on a phone each row is a card, with the column titles as labels
const cards=(heads,rows)=>{const t=table(heads,rows,"cards");t.className="cards";
  for(const tr of t.tBodies[0].rows)[...tr.cells].forEach((c,i)=>{if(heads[i])c.dataset.label=heads[i]});return t};
const dot=(look,text)=>{const s=el("span");s.append(el("span",null,"dot"+(look?" "+look:"")),text);return s};
const lines=list=>{if(!list.length)return NOTHING;const s=el("span");for(const x of list)s.append(el("div",x,"addr"));return s};
const since=s=>s==null?NOTHING:s>=86400?Math.floor(s/86400)+"d "+Math.floor(s/3600)%24+"h":s>=3600?Math.floor(s/3600)+"h "+Math.floor(s/60)%60+"m":s>=60?Math.floor(s/60)+"m":s+"s";
// words and units as in the window app (src/pages/router_hw.rs)
const size=b=>b==null?NOTHING:b>=1e9?(b/1e9).toFixed(1)+" GB":(b/1e6).toFixed(1)+" MB";
const speed=v=>v==null?NOTHING:rate(v);
const right=(left,text)=>{const d=el("div",null,"head");d.append(left,el("span",text,"muted"));return d};

function ports(box,j){
  const list=j.ports.filter(p=>p.physical);
  if(!list.length)return note(box,"The router reports no physical ports.");
  box.replaceChildren(cards(["Port","Link","Negotiated","Receiving","Sending","Received","Sent"],list.map(p=>{const n=p.name.toUpperCase();return [
    el("b",p.wan&&n!=="WAN"?n+" (WAN)":n),p.carrier==null?NOTHING:dot(p.carrier?"on":"",p.carrier?"Connected":"Nothing connected"),
    p.speed_mbps==null?NOTHING:(p.speed_mbps>=1000?p.speed_mbps/1000+" Gbps":p.speed_mbps+" Mbps")+(p.duplex==="half"?", half duplex":""),
    speed(p.rx_mbps),speed(p.tx_mbps),size(p.rx_bytes),size(p.tx_bytes)]})),
    el("p","As the router sees it: received is what arrives at the port. The speed is an average of about ten seconds.","muted"));
}
function interfaces(box,j){
  if(!j.interfaces.length)return note(box,"The router reports no interfaces.");
  box.replaceChildren(cards(["Name","State","Up for","Protocol","Device","Addresses","Gateway","DNS"],
    j.interfaces.map(i=>[el("b",i.name),i.up==null?NOTHING:dot(i.up?"on":"",i.up?"Up":"Down"),since(i.uptime_s),i.proto,i.device,lines([...i.ipv4,...i.ipv6]),i.gateway,lines(i.dns)])));
}

const LOCKS={none:"Open, no password",owe:"Open, encrypted",wep:"WEP (unsafe)",psk:"WPA (old)","psk-mixed":"WPA/WPA2",psk2:"WPA2",sae:"WPA3","sae-mixed":"WPA2/WPA3",wpa:"WPA Enterprise (old)",wpa2:"WPA2 Enterprise",wpa3:"WPA3 Enterprise","wpa3-mixed":"WPA2/WPA3 Enterprise"};
const encryption=e=>e==null?null:LOCKS[e.split("+")[0]]||e;
const signal=v=>v==null?NOTHING:dot(v>=-65?"on":v>=-75?"fair":"poor",v+" dBm");
function wifiNetwork(n){
  const d=el("div",null,"net"),name=el("span"),uplink=n.mode==="sta";
  name.append(el("b",n.ssid||n.ifname||"Hidden network")," ");
  if(!uplink&&n.clients)name.append(n.clients.length+(n.clients.length===1?" client ":" clients "));
  name.append(el("span",encryption(n.encryption),"muted"));
  d.append(right(name,n.noise_dbm==null?"":"Noise "+n.noise_dbm+" dBm"));
  if(!n.ifname){d.append(el("p","This network is off.","muted"));return d}
  if(uplink){const p=el("p","This radio is a client of that network. ","muted");if(n.signal_dbm!=null)p.append(signal(n.signal_dbm));d.append(p)}
  else if(!n.clients)d.append(el("p","Connected devices and their signal need the package rpcd-mod-iwinfo on the router.","muted"));
  // what the router receives is the device's upload
  else if(n.clients.length)d.append(cards(["Name","MAC","Signal","Link rate up","Link rate down"],n.clients.map(c=>[c.name,c.mac,signal(c.signal_dbm),el("span","↑ "+speed(c.rx_mbps),"up"),el("span","↓ "+speed(c.tx_mbps),"down")])));
  return d;
}
function wifi(box,j){
  if(!j.radios.length)return note(box,"This router has no Wi-Fi.");
  box.replaceChildren(...j.radios.map(r=>{const d=el("div",null,"radio"),name=el("span");name.append(el("b",r.band||r.name)," ");
    if(r.up!=null)name.append(el("span",r.up?"Online":"Off",r.up?"badge on":"badge"));
    d.append(right(name,[r.name,r.channel==null?null:"Channel "+r.channel,r.width_mhz==null?null:r.width_mhz+" MHz"].filter(Boolean).join(" · ")),...r.networks.map(wifiNetwork));
    if(!r.networks.length)d.append(el("p","No network is set up on this radio.","muted"));return d}));
}
function rules(box,j){
  if(!j.rules.length)return note(box,"None. Rules made in OpenWrt itself are not listed here.");
  box.replaceChildren(cards(["Rule","Name","MAC",""],j.rules.map(r=>{let b="";
    if(r.kind==="pause"){b=el("button","Resume internet");b.onclick=()=>post("/api/pause",{mac:r.mac,pause:false})}
    return [el("b",r.kind==="pause"?"Internet paused":r.name||r.section),r.device,r.mac,b]})));
}

// One request after the other. An answer that says the same as the last one changes nothing on the page.
const part_=(box,path,draw)=>async()=>{
  if(root.hidden||box.closest("[hidden]"))return;
  let j;try{j=await getJson(path)}catch(e){if(e.net||e.status===401)throw e;box.said=null;return note(box,"Could not be read: "+e.message)}
  const said=JSON.stringify(j);if(box.said===said)return;box.said=said;
  if(j.available)draw(box,j);else note(box,j.reason);
};
const all=[part_(boxes.ports,"/api/ports",ports),part_(boxes.interfaces,"/api/network",interfaces),part_(boxes.wifi,"/api/wireless",wifi),part_(boxes.rules,"/api/firewall",rules)];
let busy=null,again=false,seconds=0;
async function run(){await null;try{do{again=false;for(const f of all)await f()}while(again&&!root.hidden)}finally{busy=null}}
function load(){again=!!busy;return busy||(busy=run())}
page("network","Network",{show:load,every:()=>++seconds%10||busy?undefined:load()});
}
