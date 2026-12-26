"use strict";
{
for(const[name,about,icon,id,ask,lost]of[
  ["Restart gateway","Reboot the router. The network drops for about a minute.","refresh","reboot",true,"The router is restarting. This page comes back by itself."],
  ["Flush DNS cache","Clear cached DNS answers.","dns","dns"],
  ["Create snapshot","Save the current settings.","snapshot","snapshot"],
  ["Renew DHCP leases","Ask clients to renew addresses.","dhcp","dhcp",true],
  ["Reconnect WAN","Drop and redial the uplink.","wan","wan",true,"The uplink is redialling."],
]){
  const b=actionButton("",()=>post("/api/action",{name:id},{label:name,text:ask&&name+": "+about,lost}),"tile"),t=el("span");
  t.append(el("span",name),el("span",about,"muted"));b.append(drawing("i-"+icon),t);$("actions").append(b);
}
page("console","Console",useStatus(()=>{}));
}
