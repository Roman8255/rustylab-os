"use strict";
{
let seen=null;
function draw(j){
  seen=j;const all=j.leases,want=$("csearch").value.trim().toLowerCase(),list=(all||[]).filter(l=>[l.hostname,l.ip,l.mac].join(" ").toLowerCase().includes(want));
  setText($("cmodel"),j.model||"Router");drawDevices($("clist"),list);
  setText($("cempty"),!all?"The router's list of devices could not be read.":!all.length?"No device has an address from this router right now.":!list.length?"No device matches the search.":"");
}
$("csearch").oninput=()=>{if(seen)draw(seen)};
page("clients","Network clients",{short:"Clients",...useStatus(draw)});
}
