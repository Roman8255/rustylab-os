"use strict";
page("containers","Containers",useStatus(j=>{
  const all=j.containers;setText($("dmodel"),j.model||"Router");drawContainers($("dlist"),all,true);
  setText($("dempty"),!all?"The containers could not be read. Docker may not be installed on this device.":all.length?"":"There are no containers on this device.");
}));
