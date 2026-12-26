"use strict";
// Shared helpers and the menu. Every other script calls page() once; start.js opens the first one.
// Whatever came from the network goes in as text, never as markup.
// All scripts share one scope: page files keep their own names inside { }.
const $=id=>document.getElementById(id);
const NONE="–"; // not known; never shown as a zero
const rate=v=>v==null?NONE:v>=1000?(v/1000).toFixed(2)+" Gbps":v>=100?v.toFixed(0)+" Mbps":v>=1?v.toFixed(1)+" Mbps":(v*1000).toFixed(0)+" Kbps";
const bytes=v=>v==null?NONE:v>=1e9?(v/1e9).toFixed(2)+" GB":v>=1e6?(v/1e6).toFixed(1)+" MB":v>=1e3?(v/1e3).toFixed(1)+" KB":v+" B";
const css=n=>getComputedStyle(document.documentElement).getPropertyValue(n).trim();
function el(tag,text,cls){const e=document.createElement(tag);if(text!=null)e.textContent=text;if(cls)e.className=cls;return e}
function td(t,cls){return el("td",t==null?NONE:t,cls)}
const updown=(u,d)=>{const s=el("span");s.append(el("span","↑ "+bytes(u),"up")," ",el("span","↓ "+bytes(d),"down"));return s};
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
  $("asktext").textContent=q.text;ok.textContent=q.ok||"Continue";ok.className=q.danger?"danger":"p";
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
// Sends an action and tells how it went. ask: a question, or {text,ok,danger,lost}; lost is said in place
// of "Done", also when the connection drops as expected (not when the router was away already). True when the router carried it out.
async function post(path,body,ask){
  if(ask&&!await question(ask))return false;
  const there=conn.state==="ok"||conn.state==="slow";let done=false;
  try{const j=await send(path,body);done=true;say(j.note?"Done. "+j.note:ask&&ask.lost||"Done",false,!!j.note)}
  catch(e){if(e.net&&there&&ask&&ask.lost)say(ask.lost);
    else say(e.net?"No answer from the router. The action may still have been carried out.":"Failed: "+e.message,true)}
  await refresh();return done;
}

// ---- light and dark. This file runs before the page is drawn, so the remembered choice does not flash.
const THEMES=matchMedia("(prefers-color-scheme:dark)");
const theme={get(){try{return localStorage.getItem("theme")||""}catch(e){return""}},
  use(t){const d=document.documentElement;if(t==="light"||t==="dark")d.dataset.theme=t;else delete d.dataset.theme},
  next(){const other=THEMES.matches?"light":"dark",own=THEMES.matches?"dark":"light",now=document.documentElement.dataset.theme||"";
    const t=now===""?other:now===other?own:"";this.use(t);try{t?localStorage.setItem("theme",t):localStorage.removeItem("theme")}catch(e){}
    this.label();say("Theme: "+(t||"as on this device"));refresh()},
  label(){const t="Theme: "+(document.documentElement.dataset.theme||"as on this device");$("theme").title=t;$("theme").setAttribute("aria-label",t)}};
theme.use(theme.get());

// ---- pages. show() runs when a page opens, every() once a second while it is seen. Both return a promise.
const ORDER=["overview","clients","containers","traffic","network","system"],SVG="http://www.w3.org/2000/svg";
const pages=new Map();
// "#/clients": with the slash it is not the id of an element, which the browser would scroll to
const idIn=a=>a.hash.replace(/^#\/?/,"");
let current="";
function page(id,title,{show,every}){
  const a=el("a"),s=document.createElementNS(SVG,"svg"),u=document.createElementNS(SVG,"use"),at=i=>(ORDER.indexOf(i)+100)%100; // unknown ones last
 
  u.setAttribute("href","#i-"+($("i-"+id)?id:"other"));s.setAttribute("aria-hidden","true");s.append(u);
  a.href="#/"+id;a.append(s,el("span",title));pages.set(id,{a,title,show,every});
  $("nav").insertBefore(a,[...$("nav").children].find(n=>at(idIn(n))>at(id))||null);
}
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
const showName=j=>setText($("host"),j.hostname||"RustyLab");
function useStatus(draw){
  const load=async()=>{useStatus.run=useStatus.run||getJson("/api/status").finally(()=>useStatus.run=null);
    const j=useStatus.last=await useStatus.run;showName(j);draw(j)};
  return{show:()=>{if(useStatus.last)draw(useStatus.last);return load()},every:load};
}
function route(){
  const want=idIn(location);current=pages.has(want)?want:"overview";
  for(const[id,p]of pages){$(id).hidden=id!==current;if(id===current)p.a.setAttribute("aria-current","page");else p.a.removeAttribute("aria-current")}
  document.title=pages.get(current).title+" · RustyLab OS";conn.trouble="";conn.draw();scrollTo(0,0);refresh();
}
function start(){
  $("theme").onclick=()=>theme.next();theme.label();THEMES.addEventListener("change",refresh);
  addEventListener("hashchange",route);document.addEventListener("visibilitychange",refresh);route();
  if(!useStatus.run)getJson("/api/status").then(showName,()=>{}); // other pages do not ask for the router's name
  setInterval(()=>{const p=pages.get(current);if(!p||document.hidden)return;
    if(conn.state!=="lost"&&!conn.trouble)tick(p,p.every);
    else if(Date.now()-conn.tried>=5000)tick(p,p.show||p.every)},1000);
}
