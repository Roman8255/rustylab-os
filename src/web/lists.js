"use strict";
// The device table and the container rows: the overview and their own pages show the same.
const KINDS=[["phone",["phone","android","galaxy","pixel","redmi"]],["tablet",["ipad","tablet"]],["tv",["tv","chromecast"]],["desktop",["desktop","imac","-pc"]]];
// a picture for a device, guessed from its name
function glyph(name){name=name.toLowerCase();const k=KINDS.find(([,words])=>words.some(w=>name.includes(w)));return drawing("d-"+(k?k[0]:"laptop"),"glyph")}
const named=l=>l.hostname&&l.hostname!==l.ip;
const deviceName=l=>named(l)?l.hostname:"Unnamed device";
function deviceRow(){
  const tr=el("tr"),name=el("span"),ip=el("td",null,"soft"),mac=el("td",null,"soft"),first=el("td",null,"name"),last=el("td",null,"do"),note=el("span",null,"muted");
  const b=actionButton("",()=>post("/api/pause",{mac:tr.item.mac,pause:!tr.item.paused}),"link");
  tr.parts={name,ip,mac,note,b,first};first.append(name);last.append(b,note);tr.append(first,ip,mac,last);return tr;
}
function drawDevice(tr,l){
  const{name,ip,mac,note,b,first}=tr.parts,verb=l.paused?"Resume internet":"Pause internet";
  if(!tr.item||tr.item.hostname!==l.hostname){if(first.firstChild!==name)first.firstChild.remove();first.prepend(glyph(l.hostname||""))}
  tr.item=l;setText(name,deviceName(l));setText(ip,l.ip||NONE);setText(mac,l.mac||NONE);setText(b,verb);b.setAttribute("aria-label",verb+", "+deviceName(l)+" "+(l.ip||""));
  // whether a device is paused comes from the firewall; when that could not be read there is nothing to switch
  b.hidden=l.paused==null;setText(note,l.paused==null?"Pause state unknown":"");
}
const drawDevices=(body,list)=>{keyed(body,list,l=>l.mac+" "+l.ip,deviceRow,drawDevice);body.parentElement.hidden=!list.length};

function containerRow(){
  const li=el("li"),info=el("div",null,"wrap"),dot=el("span",null,"dot"),name=el("b"),state=el("span",null,"muted"),row=el("div",null,"row"),b={};
  const act=action=>post("/api/docker",{name:li.item.name,action},action==="stop"?{text:"Stop "+li.item.name+"? What it serves is unavailable until you start it again.",ok:"Stop"}:null);
  for(const[k,t]of[["start","Start"],["restart","Restart"],["stop","Stop"]]){b[k]=actionButton(t,()=>act(k));row.append(b[k])}
  li.parts={dot,name,state,b};info.append(dot,name," ",state);li.append(info,row);return li;
}
function drawContainer(li,c,full){
  const{dot,name,state,b}=li.parts,all=Object.values(b),had=all.find(x=>x===document.activeElement);li.item=c;
  dot.className="dot"+(c.running?" on":"");setText(name,c.name);
  setText(state,[c.status||(c.running?"Running":"Stopped"),...full?[c.image,c.port]:[]].filter(Boolean).join(" · "));
  for(const k in b){b[k].hidden=c.running===(k==="start");b[k].setAttribute("aria-label",b[k].textContent+" "+c.name)}
  if(had&&had.hidden)all.find(x=>!x.hidden).focus();
}
const drawContainers=(list,all,full)=>keyed(list,all||[],c=>c.name,containerRow,(li,c)=>drawContainer(li,c,full));
