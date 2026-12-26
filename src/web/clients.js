"use strict";
{
const text=l=>[l.hostname,l.ip,l.mac].join(" ").toLowerCase();
const nameOf=l=>l.hostname&&l.hostname!==l.ip?l.hostname:"Unnamed device";
let seen=null;
function make(){
  const li=el("li",null,"card client"),name=el("b"),ip=el("span",null,"mono"),mac=el("span",null,"mono muted"),note=el("span",null,"muted");
  const b=actionButton("",()=>post("/api/pause",{mac:li.item.mac,pause:!li.item.paused}));
  li.parts={name,ip,mac,note,b};li.append(name,ip,mac,note,b);return li;
}
function row(li,l){
  const{name,ip,mac,note,b}=li.parts,verb=l.paused?"Resume internet":"Pause internet";li.item=l;
  setText(name,nameOf(l));setText(ip,l.ip||NONE);setText(mac,l.mac||NONE);setText(b,verb);b.setAttribute("aria-label",verb+", "+nameOf(l)+" "+(l.ip||""));
  // whether a device is paused comes from the firewall; when that could not be read there is nothing to switch
  b.hidden=l.paused==null;setText(note,l.paused==null?"Pause state unknown":l.paused?"Internet paused":"");note.className=l.paused?"warn":"muted";
}
function draw(j){
  seen=j;const all=j.leases,want=$("csearch").value.trim().toLowerCase(),list=(all||[]).filter(l=>text(l).includes(want));
  setText($("ccount"),all?all.length:NONE);keyed($("clist"),list,l=>l.mac+" "+l.ip,make,row);
  setText($("cempty"),!all?"The router's list of devices could not be read.":!all.length?"No device has an address from this router right now.":!list.length?"No device matches the search.":"");
}
$("csearch").oninput=()=>{if(seen)draw(seen)};
page("clients","Clients",useStatus(draw));
}
