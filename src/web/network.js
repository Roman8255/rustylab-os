"use strict";
// Interfaces, ports, Wi-Fi and the firewall rules made here. Read only, but a rule can be removed.
{
const root=$("network");
const part=title=>{const b=el("div",null,"group");root.append(el("h3",title),b);b.append(el("p","Loading…","muted"));return b};
root.append(el("h2","Network"));
const boxes={interfaces:part("Interfaces"),ports:part("Ports"),wifi:part("Wi-Fi"),rules:part("Rules made here")};
const note=(box,text)=>box.replaceChildren(el("p",text,"muted"));
// on a phone each row is a card, with the column titles as labels
const cards=(heads,rows)=>{const t=table(heads,rows,"cards");t.className="cards";
  for(const tr of t.tBodies[0].rows)[...tr.cells].forEach((c,i)=>{if(heads[i])c.dataset.label=heads[i]});return t};
const dot=(on,text)=>{const s=el("span");s.append(el("span",null,on?"dot on":"dot"),text);return s};
const lines=list=>{if(!list.length)return "—";const s=el("span");for(const x of list)s.append(el("div",x,"addr"));return s};
const since=s=>s==null?"—":s>=86400?Math.floor(s/86400)+"d "+Math.floor(s/3600)%24+"h":s>=3600?Math.floor(s/3600)+"h "+Math.floor(s/60)%60+"m":s>=60?Math.floor(s/60)+"m":s+"s";
const state=up=>up==null?"—":dot(up,up?"Up":"Down");

function interfaces(box,j){
  if(!j.interfaces.length)return note(box,"The router has no interfaces.");
  box.replaceChildren(cards(["Name","State","Up for","Protocol","Device","Addresses","Gateway","DNS"],
    j.interfaces.map(i=>[el("b",i.name),state(i.up),since(i.uptime_s),i.proto,i.device,lines([...i.ipv4,...i.ipv6]),i.gateway,lines(i.dns)])));
}
function link(p){
  if(p.up===false)return dot(false,"Off");
  if(p.carrier==null)return "—";
  if(!p.carrier)return dot(false,"No cable or link");
  return dot(true,p.speed_mbps==null?"Connected":(p.speed_mbps>=1000?p.speed_mbps/1000+" Gbps":p.speed_mbps+" Mbps")+(p.duplex==="half"?", half duplex":""));
}
function ports(box,j){
  if(!j.ports.length)return note(box,"The router has no ports.");
  box.replaceChildren(cards(["Name","Kind","Link","Received","Sent"],j.ports.map(p=>[el("b",p.name),p.kind,link(p),bytes(p.rx_bytes),bytes(p.tx_bytes)])));
}

const MODES={ap:"Access point",sta:"Connected to another network",mesh:"Mesh",adhoc:"Ad hoc",monitor:"Monitor"};
const LOCKS={none:"Open, no password",owe:"Open, encrypted",wep:"WEP (unsafe)",psk:"WPA (old)","psk-mixed":"WPA/WPA2",psk2:"WPA2",sae:"WPA3","sae-mixed":"WPA2/WPA3",wpa:"WPA Enterprise (old)",wpa2:"WPA2 Enterprise",wpa3:"WPA3 Enterprise","wpa3-mixed":"WPA2/WPA3 Enterprise"};
const encryption=e=>e==null?"encryption not known":LOCKS[e.split("+")[0]]||e;
function speeds(c){ // seen from the device: what the router receives is its upload
  if(c.rx_mbps==null&&c.tx_mbps==null)return "—";
  const s=el("span");if(c.rx_mbps!=null)s.append(el("span","↑ "+rate(c.rx_mbps),"up")," ");if(c.tx_mbps!=null)s.append(el("span","↓ "+rate(c.tx_mbps),"down"));return s;
}
function wifiNetwork(n,radio){
  const d=el("div",null,"net"),top=el("div");
  top.append(el("b",n.ssid||"Hidden network")," ",el("span",[MODES[n.mode]||n.mode,encryption(n.encryption),n.ifname].filter(Boolean).join(" · "),"muted"));d.append(top);
  if(n.mode==="sta")d.append(el("p",n.signal_dbm==null?"Signal not known.":"Signal "+n.signal_dbm+" dBm","muted"));
  else if(n.clients==null)d.append(el("p",radio.up&&n.ifname?"Who is connected is not known. The package rpcd-mod-iwinfo may be missing.":"Switched off or not started.","muted"));
  else if(!n.clients.length)d.append(el("p","Nobody is connected.","muted"));
  else d.append(cards(["Device","MAC address","Signal","Link speed","Connected"],n.clients.map(c=>[c.name,c.mac,c.signal_dbm==null?"—":c.signal_dbm+" dBm",speeds(c),since(c.connected_s)])));
  return d;
}
function wifi(box,j){
  if(!j.radios.length)return note(box,"This router has no Wi-Fi radio.");
  box.replaceChildren(...j.radios.map(r=>{const d=el("div",null,"radio"),h=el("div");
    h.append(dot(r.up,r.name)," ",el("span",[r.band,r.channel==null?null:"channel "+r.channel,r.disabled?"switched off":r.up===false?"not running":null].filter(Boolean).join(" · "),"muted"));
    d.append(h,...r.networks.map(n=>wifiNetwork(n,r)));if(!r.networks.length)d.append(el("p","No network on this radio.","muted"));return d}));
}
function rules(box,j){
  if(!j.rules.length)return note(box,"None. Rules made in OpenWrt itself are not listed here.");
  box.replaceChildren(cards(["Rule","Device","MAC address",""],j.rules.map(r=>{let b="";
    if(r.kind==="pause"){b=el("button","Remove");b.onclick=()=>post("/api/pause",{mac:r.mac,pause:false})}
    return [r.kind==="pause"?"Internet paused":r.name||r.section,r.device,r.mac,b]})));
}

// One request after the other. An answer that says the same as the last one changes nothing on the page.
const part_=(box,path,draw)=>async()=>{
  let j;try{j=await getJson(path)}catch(e){if(e.net||e.status===401)throw e;box.said=null;return note(box,"Could not be read: "+e.message)}
  const said=JSON.stringify(j);if(box.said===said)return;box.said=said;
  if(j.available)draw(box,j);else note(box,j.reason);
};
const all=[part_(boxes.interfaces,"/api/network",interfaces),part_(boxes.ports,"/api/ports",ports),part_(boxes.wifi,"/api/wireless",wifi),part_(boxes.rules,"/api/firewall",rules)];
let busy=null,again=false,seconds=0;
async function run(){await null;try{do{again=false;for(const f of all)if(!root.hidden)await f()}while(again&&!root.hidden)}finally{busy=null}}
const load=()=>{again=!!busy;return busy||(busy=run())};
page("network","Network",{show:load,every:()=>++seconds%10||busy?undefined:load()});
}
