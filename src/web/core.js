"use strict";
// Shared helpers and the menu. Every other script calls page() once; start.js opens the first one.
// Whatever came from the network goes in as text, never as markup.
// All scripts share one scope: page files keep their own names inside { }.
const $=id=>document.getElementById(id);
const NONE="—"; // not known; never shown as a zero
const rate=v=>v==null?NONE:v>=1000?(v/1000).toFixed(2)+" Gbps":v>=100?v.toFixed(0)+" Mbps":v>=1?v.toFixed(1)+" Mbps":(v*1000).toFixed(0)+" Kbps";
const bytes=v=>v==null?NONE:v>=1e9?(v/1e9).toFixed(2)+" GB":v>=1e6?(v/1e6).toFixed(1)+" MB":v>=1e3?(v/1e3).toFixed(1)+" KB":v+" B";
const css=n=>getComputedStyle(document.documentElement).getPropertyValue(n).trim();
function el(tag,text,cls){const e=document.createElement(tag);if(text!=null)e.textContent=text;if(cls)e.className=cls;return e}
function td(t,cls){return el("td",t==null?NONE:t,cls)}
const updown=(u,d)=>{const s=el("span");s.append(el("span","↑ "+bytes(u),"up")," ",el("span","↓ "+bytes(d),"down"));return s};
const SVG="http://www.w3.org/2000/svg";
// one of the drawings at the top of index.html
function drawing(id,cls){const s=document.createElementNS(SVG,"svg"),u=document.createElementNS(SVG,"use");u.setAttribute("href","#"+id);
  s.setAttribute("aria-hidden","true");s.setAttribute("class",cls||"icon");s.append(u);return s}
function setText(e,t){t=String(t);if(e.textContent!==t)e.textContent=t}
// cls "cards": on a phone each row becomes a card with the column titles as labels
function table(heads,rows,cls){const t=el("table",null,cls),h=el("tr"),b=el("tbody"),th=el("thead");
  for(const x of heads)h.append(el("th",x));th.append(h);
  for(const r of rows){const tr=el("tr");r.forEach((c,i)=>{let d;if(c instanceof Node){d=el("td");d.append(c)}else d=td(c);
    if(heads[i])d.dataset.label=heads[i];tr.append(d)});b.append(tr)}
  t.append(th,b);return t}
function fill(id,heads,rows,empty,cls){$(id).replaceChildren(rows.length?table(heads,rows,cls):el("p",empty,"muted"))}
// Brings the children of box in line with items and keeps the ones that stay, so focus and taps survive.
function keyed(box,items,key,make,draw){
  const old=new Map([...box.children].map(n=>[n.dataset.key,n])),want=new Set(items.map(i=>String(key(i))));
  for(const[k,n]of old)if(!want.has(k)){n.remove();old.delete(k)}
  let at=box.firstElementChild;
  for(const i of items){const k=String(key(i));let n=old.get(k);
    if(n)old.delete(k);else{n=make(i);n.dataset.key=k}
    draw(n,i);if(n===at)at=at.nextElementSibling;else box.insertBefore(n,at)}
  while(at){const n=at.nextElementSibling;at.remove();at=n} // two with one key
}

// ---- messages and questions
// long: stays for 10 seconds; bad is also red
function say(t,bad,long){const m=el("button",t,bad?"bad":"");m.type="button";m.title="Close";m.onclick=()=>m.remove();
  $("msg").replaceChildren(m);clearTimeout(say.t);say.t=setTimeout(()=>m.remove(),bad||long?10000:3500)}
// Own dialog in place of the browser's. The answer is true only for the named button.
function question(q){
  if(typeof q==="string")q={text:q};
  const d=$("ask"),ok=$("askok");if(d.open)return Promise.resolve(false);
  $("asktext").textContent=q.text;ok.textContent=q.ok||"Confirm";ok.className=q.danger?"danger":"p";
  d.returnValue="";d.showModal();
  return new Promise(done=>d.addEventListener("close",()=>done(d.returnValue==="ok"),{once:true}));
}
function actionButton(text,fn,cls){const b=el("button",text,cls);b.type="button";
  b.onclick=async()=>{if(b.getAttribute("aria-disabled"))return;b.setAttribute("aria-disabled","true");
    try{await fn()}finally{b.removeAttribute("aria-disabled")}};return b}

// ---- the connection. state: start, ok, slow, lost, denied
const conn={state:"start",seen:null,tried:0,trouble:"",
  set(state){if(state==="ok")this.seen=new Date();if(state==="lost")this.tried=Date.now();this.state=state;this.draw()},
  draw(){
    const last=this.seen?"Last answer at "+this.seen.toLocaleTimeString()+".":"There was no answer yet.";
    const[text,label,fn]=this.state==="lost"?["The router cannot be reached. "+last+" Trying again every 5 seconds.","Try now",refresh]
      :this.state==="denied"?["The router refused the password.","Sign in again",()=>location.reload()]
      :this.state==="slow"?["The router is slow to answer. "+last]
      :this.trouble?[this.trouble]:this.state==="start"?["Loading…"]:[""];
    document.body.classList.toggle("stale",this.state==="lost"||this.state==="denied");
    if(this.shown===text)return;this.shown=text;
    const n=$("net");n.className=this.state==="start"?"":this.state==="slow"?"warn":"bad";
    n.replaceChildren(...text?[el("span",text)]:[]);if(label){const b=el("button",label);b.onclick=fn;n.append(b)}
  },
  // An answer of any kind means that the router is there. Errors carry .status, or .net without an answer.
  async ask(path,opt,ms){
    const c=new AbortController(),end=setTimeout(()=>c.abort(),ms),slow=opt?0:setTimeout(()=>{if(this.state==="ok")this.set("slow")},4000);
    let r,text;
    try{r=await fetch(path,{...opt,signal:c.signal});text=await r.text()}
    catch(e){if(this.state!=="denied")this.set("lost");const x=new Error("No answer from the router");x.net=true;throw x}
    finally{clearTimeout(end);clearTimeout(slow)}
    this.set(r.status===401?"denied":"ok");
    let j=null;try{j=JSON.parse(text)}catch(e){}
    if(r.ok&&j&&j.ok!==false)return j;
    const x=new Error(r.status===401?"The password was refused":j&&j.error||(r.ok?"The answer could not be read":"HTTP "+r.status));x.status=r.status;throw x;
  }};
const getJson=path=>conn.ask(path,null,20000);
const send=(path,body)=>conn.ask(path,{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(body)},150000);
// Sends an action and tells how it went. ask: a question, or {text,ok,danger,label,lost}: text is the question
// (none: it is not asked), label names the action in the message, lost is said in place of "done", also when
// the connection drops as expected (not when the router was away already). True when the router carried it out.
async function post(path,body,ask){
  const q=typeof ask==="string"?{text:ask}:ask||{};
  if(q.text&&!await question(q))return false;
  const there=conn.state==="ok"||conn.state==="slow";let done=false;
  try{const j=await send(path,body);done=true;const t=q.lost||(q.label?q.label+": done on the router":"Done");say(j.note?t+". "+j.note:t,false,!!j.note)}
  catch(e){if(e.net&&there&&q.lost)say(q.lost);
    else say(e.net?"No answer from the router. The action may still have been carried out.":(q.label?q.label+" failed: ":"Failed: ")+e.message,true)}
  await refresh();return done;
}

// ---- light and dark. This file runs before the page is drawn, so the remembered choice does not flash.
const THEMES=matchMedia("(prefers-color-scheme:dark)"),PHONE=matchMedia("(max-width:700px)");
const kept={get(k){try{return localStorage.getItem(k)||""}catch(e){return""}},
  set(k,v){try{v?localStorage.setItem(k,v):localStorage.removeItem(k)}catch(e){}}};
const theme={
  use(t){const d=document.documentElement;if(t==="light"||t==="dark")d.dataset.theme=t;else delete d.dataset.theme},
  next(){const other=THEMES.matches?"light":"dark",own=THEMES.matches?"dark":"light",now=document.documentElement.dataset.theme||"";
    const t=now===""?other:now===other?own:"";this.use(t);kept.set("theme",t);
    this.label();say("Theme: "+(t||"as on this device"));refresh()},
  label(){const t="Theme: "+(document.documentElement.dataset.theme||"as on this device");$("theme").title=t;$("theme").setAttribute("aria-label",t)}};
theme.use(kept.get("theme"));

// ---- pages. show() runs when a page opens, every() once a second while it is seen. Both return a promise.
const ORDER=["overview","clients","traffic","network","speed","containers","console","system"];
const pages=new Map();
// "#/clients": with the slash it is not the id of an element, which the browser would scroll to
const idIn=a=>a.hash.replace(/^#\/?/,"");
let current="";
// short: the name on a phone. tabs: names for the top bar, with pick(number) called when one is chosen.
// always: also refreshed while live refresh is held.
function page(id,title,{show,every,always,short,tabs,pick}){
  const a=el("a"),at=i=>(ORDER.indexOf(i)+100)%100; // unknown ones last
  a.href="#/"+id;a.title=title;a.setAttribute("aria-label",title);a.dataset.id=id;
  a.append(drawing("i-"+($("i-"+id)?id:"other")),el("span",title,"long"),el("span",short||title,"short"));
  pages.set(id,{a,title,show,every,always,tabs:tabs||[title],pick,tab:0});
  $("nav").insertBefore(a,[...$("nav").children].find(n=>at(idIn(n))>at(id))||null);
}
// The tabs of the open page. A page with only one shows its name there.
function drawTabs(p){
  const many=p.tabs.length>1,h=el("h1",many?p.title:p.tabs[0],many?"unseen":"on");
  const all=many?p.tabs.map((t,i)=>{const b=el("button",t);b.type="button";b.setAttribute("role","tab");
    b.onclick=()=>pickTab(p,i);b.onkeydown=e=>{const by={ArrowRight:1,ArrowLeft:-1}[e.key];if(by){pickTab(p,(i+by+all.length)%all.length);all[p.tab].focus()}};return b}):[];
  const box=el("div",null,"tablist");if(many){box.setAttribute("role","tablist");box.setAttribute("aria-label",p.title)}
  p.buttons=all;box.append(...all);$("tabs").replaceChildren(h,box);$("tabs").classList.toggle("many",many);markTab(p);
}
function markTab(p){p.buttons.forEach((b,i)=>{b.setAttribute("aria-selected",i===p.tab);b.tabIndex=i===p.tab?0:-1})}
function pickTab(p,i){p.tab=i;markTab(p);if(p.pick)p.pick(i);refresh()}
// At most one load per page is on its way. With again, a call in between makes it load once more.
function tick(p,fn,again){
  if(!fn||conn.state==="denied")return;
  if(p.run){if(again)p.again=true;return p.run}
  p.run=(async()=>{
    do{p.again=false;let t="";
      try{await fn()}catch(e){if(!e.net&&e.status!==401){t=e.status?"The router reported a problem: "+e.message:"This page cannot be shown: "+e.message;if(!e.status)console.error(e)}}
      if(p===pages.get(current)){conn.trouble=t;if(t)conn.tried=Date.now();conn.draw()}
      fn=p.show||fn;
    }while(p.again&&p===pages.get(current)&&!document.hidden);
  })().finally(()=>p.run=null);
  return p.run;
}
function refresh(){const p=pages.get(current);if(p&&!document.hidden)return tick(p,p.show,true)}
// Pages that live from /api/status share one request and the latest answer.
// The name in the top bar; the menu leaves out containers when the router reports none.
const showName=j=>{const c=pages.get("containers");if(c)c.a.hidden=!j.containers;setText($("host"),j.hostname||"Router")};
function useStatus(draw){
  const load=async()=>{useStatus.run=useStatus.run||getJson("/api/status").finally(()=>useStatus.run=null);
    const j=useStatus.last=await useStatus.run;showName(j);draw(j)};
  return{show:()=>{if(useStatus.last)draw(useStatus.last);return load()},every:load};
}
function route(){
  const want=idIn(location);current=pages.has(want)?want:"overview";
  for(const[id,p]of pages){$(id).hidden=id!==current;if(id===current)p.a.setAttribute("aria-current","page");else p.a.removeAttribute("aria-current")}
  drawTabs(pages.get(current));menu.more(false);
  document.title=pages.get(current).title+" · RustyLab OS";conn.trouble="";conn.draw();scrollTo(0,0);refresh();
}
// The menu button widens the rail on a computer, where that is remembered, and opens the whole menu on a phone.
const menu={
  more(on){$("rail").classList.toggle("more",on);this.label()},
  wide(on){document.documentElement.classList.toggle("wide",on);this.label()},
  label(){const on=PHONE.matches?$("rail").classList.contains("more"):document.documentElement.classList.contains("wide"),b=$("menu");
    b.title=on?"Collapse menu":"Expand menu";b.setAttribute("aria-label",b.title);b.setAttribute("aria-expanded",on)},
  start(){this.wide(kept.get("rail")==="wide");PHONE.addEventListener("change",()=>this.more(false));
    $("menu").onclick=()=>{if(PHONE.matches)return this.more(!$("rail").classList.contains("more"));
      const on=!document.documentElement.classList.contains("wide");this.wide(on);kept.set("rail",on?"wide":"")};
    addEventListener("keydown",e=>{if(e.key==="Escape")this.more(false)});
    addEventListener("click",e=>{if(!$("rail").contains(e.target)||e.target.closest("#nav a"))this.more(false)})}};
// Holds the once-a-second refresh; what you do yourself is still sent and shown.
const live={on:true,draw(){const b=$("live");b.replaceChildren(drawing(this.on?"i-pause":"i-play"));b.title=this.on?"Pause live refresh":"Resume live refresh";b.setAttribute("aria-label",b.title);b.classList.toggle("on",!this.on)},
  start(){this.draw();$("live").onclick=()=>{this.on=!this.on;this.draw();if(this.on)refresh()}}};
function start(){
  menu.start();live.start();
  $("theme").onclick=()=>theme.next();theme.label();THEMES.addEventListener("change",refresh);
  addEventListener("hashchange",route);document.addEventListener("visibilitychange",refresh);route();
  if(!useStatus.run)getJson("/api/status").then(showName,()=>{}); // other pages do not ask for the router's name
  setInterval(()=>{const p=pages.get(current);if(!p||document.hidden||!live.on&&!p.always)return;
    if(conn.state!=="lost"&&!conn.trouble)tick(p,p.every);
    else if(Date.now()-conn.tried>=5000)tick(p,p.show||p.every)},1000);
}
