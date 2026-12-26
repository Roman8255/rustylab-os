"use strict";
{
function act(card,action){const name=card.item.name;
  return post("/api/docker",{name,action},action==="stop"?{text:"Stop "+name+"? What it serves is unavailable until you start it again.",ok:"Stop",danger:true}:null)}
function make(){
  const li=el("li",null,"card"),info=el("div"),dot=el("span",null,"dot"),name=el("b"),state=el("span",null,"muted"),image=el("div",null,"muted wrap"),row=el("div",null,"row");
  const b={};for(const[k,t]of[["start","Start"],["restart","Restart"],["stop","Stop"]]){b[k]=actionButton(t,()=>act(li,k));row.append(b[k])}
  li.parts={dot,name,state,image,b};info.append(dot,name," ",state,image);li.append(info,row);return li;
}
const row=b=>Object.values(b);
function draw1(li,c){
  const{dot,name,state,image,b}=li.parts;li.item=c;
  dot.className="dot"+(c.running?" on":"");setText(name,c.name);setText(state,c.running?"Running":"Stopped");
  setText(image,[c.image,c.status,c.port].filter(Boolean).join(" · "));
  const had=row(b).find(x=>x===document.activeElement);
  for(const k in b){b[k].hidden=c.running===(k==="start");b[k].setAttribute("aria-label",b[k].textContent+" "+c.name)}
  if(had&&had.hidden)row(b).find(x=>!x.hidden).focus();
}
function draw(j){
  const all=j.containers;setText($("dcount"),all?all.length:NONE);keyed($("dlist"),all||[],c=>c.name,make,draw1);
  setText($("dempty"),!all?"The containers could not be read. Docker may not be installed on this device.":all.length?"":"There are no containers on this device.");
}
page("containers","Containers",useStatus(draw));
}
