"use strict";
// Services, the system log and package updates.
{
const root=$("system");
const note=(box,text)=>box.replaceChildren(el("p",text,"muted"));
// on a phone each row is a card, with the column titles as labels
const cards=(heads,rows)=>{const t=table(heads,rows,"cards");t.className="cards";
  for(const tr of t.tBodies[0].rows)[...tr.cells].forEach((c,i)=>{if(heads[i])c.dataset.label=heads[i]});return t};
root.append(el("h2","System"));
const tabs=el("div",null,"tabs"),panels=[];tabs.setAttribute("role","tablist");root.append(tabs);
function choose(i){panels.forEach((p,k)=>{p.hidden=k!==i;p.tab.setAttribute("aria-selected",k===i)})}
function panel(title){
  const p=el("div"),b=el("button",title),i=panels.length;b.setAttribute("role","tab");p.setAttribute("role","tabpanel");p.setAttribute("aria-label",title);
  b.onclick=()=>{choose(i);load(...all).catch(()=>{})};p.tab=b;tabs.append(b);panels.push(p);root.append(p);return p;
}
const servicesTab=panel("Services"),logTab=panel("System log"),updatesTab=panel("Updates");choose(0);

const updatesTop=el("div",null,"card"),updatesText=el("div","Waiting for the first reading…"),check=el("button","Check for updates");
updatesTop.append(updatesText,check);
const updatesList=el("div",null,"group");updatesTab.append(updatesTop,updatesList);
check.disabled=true;
check.onclick=()=>post("/api/updates",{action:"check"});
let checking=false;
function updates(_,j){
  checking=j.checking;check.disabled=j.checking;check.textContent=j.checking?"Checking…":"Check for updates";
  const p=j.packages,told=el("div",j.checking?"Loading the package lists. This can take a minute.":p==null?"Not checked since the router started.":p.length?p.length+(p.length===1?" package has":" packages have")+" a newer version.":"Every package is up to date.");
  updatesText.replaceChildren(told,el("div",j.error||"The lists come from the servers of OpenWrt. Nothing is installed from here.",j.error?"err":"muted"));
  updatesList.replaceChildren();
  if(p&&p.length)updatesList.append(cards(["Package","Installed","New"],p.map(x=>[el("b",x.name),x.installed,x.new])));
}

const servicesBox=el("div",null,"group");servicesTab.append(servicesBox);note(servicesBox,"Waiting for the first reading…");
function services(box,j){
  if(!j.services.length)return note(box,"The router has no services.");
  box.replaceChildren(cards(["Service","State","Starts with the router",""],j.services.map(s=>{
    const st=el("span");st.append(el("span",null,s.running?"dot on":"dot"),s.running==null?"Not known":s.running?"Running":"Not running");
    let b="";if(s.restart){b=el("button","Restart");b.onclick=()=>post("/api/service",{name:s.name,action:"restart"},"Restart "+s.name+"? It is not available for a moment.")}
    return [el("b",s.name),st,s.enabled==null?"—":s.enabled?"Yes":"No",b]})));
}

const bar=el("div",null,"bar"),find=el("input"),level=el("select"),count=el("span",null,"muted"),log=el("div",null,"scroll");
find.type="search";find.placeholder="Search the log";find.maxLength=60;find.setAttribute("aria-label","Search the log");
level.setAttribute("aria-label","Least important level to show");
for(const[v,t]of[["","All messages"],["notice","Notices and worse"],["warn","Warnings and worse"],["err","Errors only"]]){const o=el("option",t);o.value=v;level.append(o)}
bar.append(find,level,count);logTab.append(bar,log);log.id="syslog";log.tabIndex=0;log.setAttribute("aria-label","Messages, newest first");
function lines(box,j){
  count.textContent=j.found>j.lines.length?"Newest "+j.lines.length+" of "+j.found:j.found+(j.found===1?" message":" messages");
  if(!j.lines.length)return note(box,find.value.trim()||level.value?"No message matches.":"The log is empty.");
  box.replaceChildren(...j.lines.reverse().map(l=>{const d=el("div",null,"entry"+(["emerg","alert","crit","err"].includes(l.level)?" bad":""));
    d.append(el("span",[l.time,l.level,l.source].filter(Boolean).join(" · "),"muted"),el("div",l.text));return d}));
}

// One request after the other, in the order asked for. An answer that says the same as the last one changes nothing on the page.
const part_=(box,path,draw,fail)=>async()=>{
  if(root.hidden||box.closest("[hidden]"))return;
  const p=path();let j;try{j=await getJson(p)}catch(e){if(e.net||e.status===401)throw e;box.said=null;return fail("Could not be read: "+e.message)}
  const said=p+JSON.stringify(j);if(box.said===said)return;box.said=said;
  if(j.available)draw(box,j);else fail(j.reason,j);
};
const loadUpdates=part_(updatesTop,()=>"/api/updates",updates,(t,j)=>{checking=false;check.disabled=!!j&&!j.manager;check.textContent="Check for updates";updatesText.textContent=t;updatesList.replaceChildren()});
const loadServices=part_(servicesBox,()=>"/api/services",services,t=>note(servicesBox,t));
const loadLog=part_(log,()=>"/api/logs?limit=200&level="+level.value+"&q="+encodeURIComponent(find.value.trim()),lines,t=>{count.textContent="";note(log,t)});
const all=[loadLog,loadServices,loadUpdates],wanted=new Set();
let busy=null,seconds=0,typing;
async function run(){await null;try{while(wanted.size){const f=wanted.values().next().value;wanted.delete(f);await f()}}finally{busy=null}}
function load(...f){f.forEach(x=>wanted.add(x));return busy||(busy=run())}
find.oninput=()=>{clearTimeout(typing);typing=setTimeout(()=>load(loadLog).catch(()=>{}),300)};
level.onchange=()=>load(loadLog).catch(()=>{});
page("system","System",{show:()=>load(...all),every(){
  seconds++;if(busy)return;
  const f=[];if(seconds%5===0)f.push(loadLog);if(seconds%30===0)f.push(loadServices);if(checking&&seconds%2===0)f.push(loadUpdates);
  if(f.length)return load(...f);
}});
}
