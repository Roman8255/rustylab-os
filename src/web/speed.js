"use strict";
{
const num=v=>v==null?NONE:v<10?v.toFixed(1):v.toFixed(0);
// end of the dial: the first round number that holds the value
const top=v=>[10,25,50,100,250,500,1000,2500,5000,10000].find(t=>v<=t)||v;
function draw(j){
  const s=j.speedtest||{},run=s.running,r=s.result,up=run&&run.part==="upload",v=run?run.mbps:r?r.down_mbps:null;
  setText($("spdnum"),num(v));
  setText($("spdlabel"),run?"Testing "+run.part:s.error?"The test failed":r?"Download":"Ready");
  $("spdarc").setAttribute("stroke-dasharray",(v>0?Math.min(1,v/top(v))*100:0)+" 200");$("spdarc").style.stroke=up?"var(--up)":"var(--down)";$("spdarc").style.display=v>0?"":"none";
  $("spdgo").disabled=!!run;setText($("spdgo"),run?"Testing…":r||s.error?"Run again":"Start test");
  const done=!run&&!s.error&&!!r;$("spdres").hidden=!done;setText($("spderr"),!run&&s.error||"");
  if(done){const mb=x=>x==null?NONE:num(x)+" Mbps";setText($("spddown"),mb(r.down_mbps));setText($("spdup"),mb(r.up_mbps));setText($("spdlat"),r.latency_ms==null?NONE:r.latency_ms.toFixed(1)+" ms")}
  setText($("spdnote"),done?"Measured on the router "+(j.hostname||"")+(r.problem?". Not everything could be measured: "+r.problem:""):"");
}
$("spdgo").onclick=()=>post("/api/speedtest",{},{label:"Speed test",lost:"The speed test has started."});
page("speed","Speed test",{tabs:["Instant test"],always:true,...useStatus(draw)});
}
