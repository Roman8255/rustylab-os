"use strict";
// Shared helpers and the menu. Every other script calls page() once; start.js opens the first one.
// Whatever came from the network goes in as text, never as markup.
const $=id=>document.getElementById(id);
const rate=v=>v>=1000?(v/1000).toFixed(2)+" Gbps":v>=100?v.toFixed(0)+" Mbps":v>=1?v.toFixed(1)+" Mbps":(v*1000).toFixed(0)+" Kbps";
function say(t){const m=$("msg");m.textContent=t;m.style.display="block";clearTimeout(say.t);say.t=setTimeout(()=>m.style.display="none",3500)}
async function post(path,body,ask){
  if(ask&&!confirm(ask))return;
  try{const r=await fetch(path,{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(body)});
    const j=await r.json();say(j.ok?"Done":"Failed: "+(j.error||r.status));refresh()}catch(e){say("Failed: "+e)}
}
const css=n=>getComputedStyle(document.documentElement).getPropertyValue(n).trim();
function el(tag,text,cls){const e=document.createElement(tag);if(text!=null)e.textContent=text;if(cls)e.className=cls;return e}
function td(t,cls){return el("td",t==null?"—":t,cls)}
const bytes=v=>v==null?"—":v>=1e9?(v/1e9).toFixed(2)+" GB":v>=1e6?(v/1e6).toFixed(1)+" MB":v>=1e3?(v/1e3).toFixed(1)+" KB":v+" B";
const updown=(u,d)=>{const s=el("span");s.append(el("span","↑ "+bytes(u),"up")," ",el("span","↓ "+bytes(d),"down"));return s};
async function getJson(path){const r=await fetch(path);let j={};try{j=await r.json()}catch(e){}
  if(!r.ok){const e=new Error(j.error||"HTTP "+r.status);e.status=r.status;throw e}return j}
function table(heads,rows){const t=el("table"),h=el("tr"),b=el("tbody"),th=el("thead");
  for(const x of heads)h.append(el("th",x));th.append(h);
  for(const r of rows){const tr=el("tr");for(const c of r){if(c instanceof Node){const d=el("td");d.append(c);tr.append(d)}else tr.append(td(c))}b.append(tr)}
  t.append(th,b);return t}
function fill(id,heads,rows,empty){$(id).replaceChildren(rows.length?table(heads,rows):el("p",empty,"muted"))}
$("theme").onclick=()=>{const r=document.documentElement;const dark=(r.dataset.theme||(matchMedia("(prefers-color-scheme:dark)").matches?"dark":"light"))==="dark";r.dataset.theme=dark?"light":"dark";refresh()};

// ---- pages. show() runs when a page opens, every() once a second while it is seen.
const pages=new Map();
let current="";
function page(id,title,{show,every}){
  const b=el("button",title);b.onclick=()=>{location.hash=id==="overview"?"":id};
  $("nav").append(b);pages.set(id,{b,show,every});
}
function refresh(){const p=pages.get(current);if(p&&p.show)p.show()}
function route(){
  const want=location.hash.slice(1);current=pages.has(want)?want:"overview";
  for(const[id,p]of pages){$(id).hidden=id!==current;p.b.setAttribute("aria-selected",id===current)}
  refresh();
}
function start(){addEventListener("hashchange",route);route();
  setInterval(()=>{const p=pages.get(current);if(p&&p.every&&!document.hidden)p.every()},1000)}
