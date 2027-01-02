"use strict";
const $ = id => document.getElementById(id);
const query = $("query"), writable = $("writable");
const systems = {windows:"Windows", macos:"macOS", linux:"Linux"};
const categories = [
  ["all","All devices",[]],
  ["mouse","Mice",["Mouse"]],
  ["keyboard","Keyboards",["Keyboard","Keypad"]],
  ["audio","Audio",["Audio","Audio earphones","Speaker","Earbuds","Microphone","Mixer"]],
  ["laptop","Laptops",["Laptop"]],
  ["pad","Controllers",["Gamepad","Arcade controller"]],
  ["box","Accessories",["Accessory","Mouse mat","Chair"]]
];
const icons = {"USB":"usb", "Receiver":"radio", "Bluetooth":"bt", "Wi-Fi":"wifi",
  "Local network":"wifi", "Display":"display", "PlayStation":"pad", "Xbox":"pad",
  "Shared ID":"info", "Unknown":"info"};
const platforms=Object.keys(catalog.systems);
const list=new Intl.ListFormat("en-GB",{style:"short",type:"conjunction"});
const osNames=keys=>list.format(keys.map(key=>systems[key]));
const models=combinePlatforms();
const families = [...new Set(models.map(m=>m.family))].sort();
const perPage = 20;
const sort = new Intl.Collator("en",{numeric:true, sensitivity:"base"});
const copyLabel=location.protocol==="file:" ? "Copy local link" : "Copy link";
let page = 1, category = "all", expanded = "", highlight = "";

// Group by physical connection ID, keeping the availability of each function.
function combinePlatforms() {
  const byModel=new Map();
  for(const os of platforms) for(const m of catalog.systems[os]) {
    if(!byModel.has(m.id)) byModel.set(m.id,{...m,paths:[]});
    const {paths}=byModel.get(m.id);
    for(const path of m.paths) {
      let merged=paths.find(p=>p.pid===path.pid);
      if(!merged) {
        merged={...path,variants:[],kinds:[],features:[]};
        paths.push(merged);
      }
      merged.variants.push({...path,os});
      if(!merged.kinds.includes(path.kind)) merged.kinds.push(path.kind);
      for(const feature of path.features)
        if(!merged.features.includes(feature)) merged.features.push(feature);
    }
  }
  return [...byModel.values()];
}

function el(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}
function icon(name, cls="") {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("aria-hidden","true");
  if (cls) svg.setAttribute("class", cls);
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href","#"+name);
  svg.append(use);
  return svg;
}
function label(kind) {
  const node = el("span","kind");
  node.append(icon(icons[kind]||"info"),kind);
  return node;
}
function action(text, cls, onclick) {
  const button = el("button",cls,text);
  button.type="button";
  button.onclick=onclick;
  return button;
}
function familyIcon(family) {
  return categories.find(c=>c[2].includes(family))?.[0] || "box";
}
function familyName(family) {
  if (family.startsWith("Iot ")) return "Lighting";
  return family.replace("Argb","ARGB");
}
function chooseCategory(id) {
  category=id;
  refresh();
}
for (const [id,title] of categories) {
  const button = action(title, "", ()=>chooseCategory(id));
  button.prepend(icon(id));
  button.dataset.category=id;
  $("types").append(button);
}
const more=el("label","more"), moreLabel=el("span","","More"), familySelect=el("select");
familySelect.setAttribute("aria-label","Device category");
function options(title, pairs) {
  const group=el("optgroup");
  group.label=title;
  for(const [id,name] of pairs) group.append(new Option(name,id));
  familySelect.append(group);
}
options("Categories",categories);
options("Device types",families.map(f=>[f,f.replace("Iot ","IoT ").replace("Argb","ARGB")]));
familySelect.onchange=()=>chooseCategory(familySelect.value);
more.append(icon("all","category-symbol"),moreLabel,icon("down","arrow"),familySelect);
$("types").append(more);

const productIds=new Set(models.flatMap(m=>m.paths.flatMap(p=>[p.pid,p.usb?.slice(-4),...(p.components||[])])));
$("version").textContent="v"+catalog.version;

function normal(value) {
  return value.toLowerCase().replace(/[^a-z0-9]/g,"");
}
function matches() {
  const needle=query.value.trim().replace(/^razer(?:\s+|$)/i,"");
  const full=needle.match(/^(?:usb[\\\s]*)?(?:vid_)?([0-9a-f]{4})(?::|&pid_)([0-9a-f]{4})(?:&.*)?$/i);
  const pid=needle.match(/^(?:0x|pid[_:\s]+)?([a-f\d]{4})$/i)?.[1].toUpperCase();
  const terms=needle.split(/\s+/).map(normal).filter(Boolean);
  const chosen=categories.find(c=>c[0]===category);
  const groups=new Map();
  for(const m of models) {
    if(category!=="all" && !(chosen ? chosen[2].includes(m.family) : m.family===category)) continue;
    const name=normal(m.name);
    const paths=m.paths.filter(p=>{
      if (writable.checked && !p.variants.some(v=>v.access==="controls")) return false;
      if(full) {
        const address=p.usb || (p.kinds.some(k=>["USB","Receiver","PlayStation","Xbox","Shared ID"].includes(k)) ? "1532:"+p.pid : "");
        return address===(full[1]+":"+full[2]).toUpperCase() ||
          (full[1]==="1532" && (p.components?.includes(full[2].toUpperCase()) || p.fixedReceiver===full[2].toUpperCase()));
      }
      if(pid && (p.pid===pid || p.fixedReceiver===pid || p.usb?.endsWith(":"+pid) || p.components?.includes(pid))) return true;
      if(pid && productIds.has(pid)) return false;
      return terms.every(word=>name.includes(word) || word===p.pid.toLowerCase() ||
        (p.panel && normal(p.panel).includes(word)) ||
        p.kinds.some(kind=>normal(kind)===word));
    });
    if(!paths.length) continue;
    const key=m.family+"|"+m.name.toLowerCase();
    if(!groups.has(key)) groups.set(key, {name:m.name, family:m.family, models:[]});
    groups.get(key).models.push({...m,paths});
  }
  const results=[];
  for(const g of groups.values()) {
    g.paths=g.models.flatMap(m=>m.paths);
    g.legacy=g.models.every(m=>m.extra);
    g.id=g.models[0].id;
    g.photo=g.models.find(m=>m.art)?.id;
    results.push(g);
  }
  return results.sort((a,b)=>Number(a.legacy)-Number(b.legacy) || sort.compare(a.name,b.name));
}
function tokens(names,compact=false) {
  const div=el("span","features");
  const visible = compact ? names.slice(0,3) : names;
  for(const name of visible) div.append(el("span",name.endsWith("(read only)")?"tag read":"tag",""+name));
  if (visible.length<names.length) div.append(el("span","more-count","+"+(names.length-visible.length)+" more"));
  return div;
}
function summary(group) {
  const btn=action(undefined,"summary-button grid",()=>toggle(group,btn));
  btn.setAttribute("aria-expanded",String(expanded===group.id));
  const device=el("span","device");
  const thumb=el("span","thumb");
  const fallback=()=>thumb.replaceChildren(icon(familyIcon(group.family)));
  if(group.photo) {
    const img=el("img");
    img.alt=""; img.loading="lazy"; img.onerror=fallback;
    img.src="images/"+group.photo+".png";
    thumb.append(img);
  } else fallback();
  const name=el("span"), sub=el("span","sub",familyName(group.family)+"  ·  ");
  sub.append(group.paths.length===1 ? el("code","",group.paths[0].pid) : group.paths.length+" IDs");
  name.append(el("span","title",group.name),sub);
  device.append(thumb,name);
  const links=el("span","links");
  for(const kind of new Set(group.paths.flatMap(c=>c.kinds))) links.append(label(kind));
  const supported=platforms.filter(os=>group.paths.some(p=>p.variants.some(v=>v.os===os&&v.features.length)));
  if(supported.length && supported.length<platforms.length)
    sub.append("  ·  "+osNames(supported)+" only");
  const names=[...new Set(group.paths.flatMap(p=>p.features))];
  const info=names.length ? tokens(names,true) :
    el("span","unavailable",group.paths.some(p=>p.access==="local")?"Local assignments only":"Identification only");
  btn.append(device,links,info,el("span","current-functions"),icon("down","chevron"));
  return btn;
}
function syncUrl() {
  const params=new URLSearchParams();
  if(query.value || highlight) params.set("q",query.value);
  if(category!=="all") params.set("category",category);
  if(writable.checked) params.set("controls","1");
  if(page>1) params.set("page",page);
  if(highlight) params.set("id",highlight);
  const hash=params.toString();
  if(location.hash.slice(1)!==hash) history.replaceState(null,"",location.href.split("#")[0]+(hash?"#"+hash:""));
}
function deviceLink(pid) {
  const url=new URL(location.href);
  url.hash=new URLSearchParams({id:pid}).toString();
  return url.href;
}
async function share(btn,pid) {
  const url=deviceLink(pid);
  try {
    await navigator.clipboard.writeText(url);
    btn.replaceChildren(icon("check"),"Copied");
    setTimeout(()=>btn.replaceChildren(icon("link"),copyLabel),1800);
  } catch {
    window.prompt("Copy this device link",url);
  }
}
function notes(model,p) {
  const entries=[], specs=[];
  if(p.usb) specs.push("USB ID "+p.usb);
  if(p.dpi&&!p.paired) specs.push("Up to "+p.dpi.toLocaleString("en-US")+" DPI");
  if(p.resize) specs.push("Adjustable stage count");
  if(p.rates?.length&&!p.paired) specs.push("Polling "+p.rates.join(" / ")+" Hz");
  if(p.zones?.length) specs.push("Lighting zones • "+p.zones.join(", "));
  if(p.imports) specs.push("Profile import");
  if(p.local) specs.push("Local playback for "+p.local.join(", "));
  if(p.dial) specs.push("Dial presets include "+p.dial.join(", "));
  if(specs.length) entries.push(specs.join(" · "));
  if(p.pc) entries.push((p.kinds.some(k=>k==="Xbox"||k==="PlayStation")?
    "Switch to PC mode and select ":"For device settings select ")+p.pc.join(" or ")+".");
  if(p.features.some(f=>f.startsWith("Linked Games ("))) entries.push("Linked mappings need UnSynapsed running and the linked app in focus. Input counts can overlap.");
  if(p.components) entries.push("Related USB component "+(p.components.length===1?"ID ":"IDs ")+p.components.join(", ")+". Controls require the separate 1532:"+p.pid+" connection.");
  const linuxInput=p.variants.find(v=>v.os==="linux")?.gameInput;
  if(p.mouseInputs) {
    const tilt=p.variants.some(v=>v.mouseTilt);
    const buttons=p.desktop&&!tilt ? "thumb buttons" : "inputs";
    const setup=p.switch123 ? " Set the switch underneath to 123." : "";
    entries.push("For the "+p.mouseInputs+" "+buttons+", choose “Buttons on this mouse”."+setup+" Keep UnSynapsed running and the selected app in focus.");
    if(tilt) entries.push("Left and right wheel tilt need a separate button or horizontal scroll signal. Vertical scrolling alone cannot trigger them.");
    entries.push("Only this mouse triggers these actions. Windows keeps the original input and adds your action. "+(p.variants.some(v=>v.mouseWayland)
      ? "Wayland can replace it with access to the matching USB inputs and uinput. On macOS and X11 you can only edit these mappings."
      : "On macOS and Linux you can only edit these mappings."));
    if(p.variants.some(v=>v.disableScroll)) entries.push("To disable scroll up or down, start a separate “Local button playback” session. This affects all mice on Windows, macOS and X11 and only the selected USB input on Wayland. Switch away from the chosen app to scroll normally.");
  }
  if(p.desktop) {
    const scope=p.mouseInputs ? "The other "+p.desktop+" inputs use ordinary desktop mappings." :
      "Local mappings for "+p.desktop+" desktop inputs need UnSynapsed running and the linked app in focus.";
    entries.push(scope+" On Windows, macOS and X11, another device sending the same input can also trigger them.");
  }
  if(linuxInput==="usb-or-x11") entries.push("On Linux, linked game input works on X11 or Wayland. Wayland needs focus tracking, access to the selected USB input and permission to use uinput.");
  if(linuxInput==="bluetooth-or-x11") entries.push("On Linux, linked game input works on X11 or Wayland. On Wayland, scan the paired Bluetooth device first. Allow focus tracking, access to the matching input and permission to use uinput.");
  if(linuxInput==="x11") entries.push("On Linux, linked game input for this connection requires X11.");
  if(p.variants.some(v=>v.os==="windows" && v.driver)) entries.push("Some remaps require a Windows filter driver to block the original action.");
  if(p.ack?.length) entries.push("Cannot verify changes by reading back "+p.ack.join(", ")+".");
  if(p.fixedReceiver) entries.push("Also available through receiver "+p.fixedReceiver+" when this device is awake. Its USB cable takes priority.");
  if(p.children) entries.push("Wake each device to open its controls separately.");
  else if(model.extra==="Shared ID") entries.push("Several devices use this ID. It cannot identify a single model.");
  if(!p.features.length && model.extra!=="Shared ID") entries.push(p.variants.some(v=>v.access==="local") ?
    "You can edit assignments locally. This connection has no direct hardware controls." :
    "This release can identify the connection but has no hardware controls for it.");
  return entries;
}
function related(pid, name, caption) {
  const text=el("p","related");
  const link=el("a","",name);
  link.href=deviceLink(pid);
  text.append(icon("link"),link,caption);
  return text;
}
function supportRows(p) {
  const rows=el("div","support");
  function add(paths,features) {
    const keys=paths.map(v=>v.os);
    const row=el("div","support-row");
    row.dataset.os=keys.join(" ");
    const caption=el("span","systems",osNames(keys));
    if(p.kinds.length>1) caption.append(label(paths[0].kind));
    row.append(caption,features.length ? tokens(features) :
      el("span","unavailable",paths[0].access==="local"?"Local assignments only":"Identification only"));
    rows.append(row);
  }
  for(const kind of p.kinds) {
    const variants=p.variants.filter(v=>v.kind===kind);
    const groups=new Map();
    for(const feature of p.features) {
      const paths=variants.filter(v=>v.features.includes(feature));
      if(!paths.length) continue;
      const key=paths.map(v=>v.os).join(" ");
      if(!groups.has(key)) groups.set(key,{paths,features:[]});
      groups.get(key).features.push(feature);
    }
    for(const group of [...groups.values()].sort((a,b)=>b.paths.length-a.paths.length))
      add(group.paths,group.features);
    for(const access of ["local","id"]) {
      const missing=variants.filter(v=>v.access===access && !v.features.length);
      if(missing.length) add(missing,[]);
    }
  }
  return rows;
}
function detail(m,p) {
  const block=el("section","path");
  block.id="entry-"+p.pid;
  const top=el("div","details-top");
  const copy=action(copyLabel,"copy",()=>share(copy,p.pid));
  copy.setAttribute("aria-label",copyLabel+" for "+m.name+" "+p.pid);
  copy.prepend(icon("link"));
  for(const kind of p.kinds) top.append(label(kind));
  top.append(el("code","",p.panel || "ID "+p.pid),copy);
  block.append(top);
  block.append(supportRows(p));
  for(const note of notes(m,p)) block.append(el("p","notes",note));
  for(const child of p.children || []) block.append(related(child.pid, child.name, " ("+child.pid+")"));
  if(p.storage && m.memory) {
    const mem=m.memory;
    const headline=el("div","memory");
    const slots=(mem.reportedOnly?"Up to ":"")+mem.slots+" profile slot"+(mem.slots===1?"":"s");
    headline.append(el("strong","","Onboard memory"),el("span","",
      [slots,mem.macros?"Compatible macros":"No macro storage",
        mem.switch?"Physical profile switch":"",mem.navigation?"Assignable profile switching":""].filter(Boolean).join("   ·   ")));
    block.append(headline);
  }
  if(p.paired) {
    const limits=[];
    if(p.dpi) limits.push(p.dpi.toLocaleString("en-US")+" DPI");
    if(p.rates?.length) limits.push(Math.max(...p.rates).toLocaleString("en-US")+" Hz");
    block.append(related(p.paired,p.partner,"When paired, the mouse supports up to "+limits.join(" and ")+"."));
  }
  if(p.panel) block.append(related(m.id,m.name+" ("+m.id+")","See the main entry for monitor controls."));
  if(m.docks && p.storage) for(const dock of m.docks) {
    block.append(related(dock.pid,dock.name,dock.rate?"Up to "+dock.rate.toLocaleString("en-US")+" Hz when paired with this dock.":"Compatible dock"));
  }
  const checks=p.variants.filter(v=>v.tested);
  for(const v of checks) {
    const tested=el("p","checks checked");
    tested.append(icon("check"),systems[v.os]+" hardware checks · "+v.tested);
    block.append(tested);
  }
  if(!checks.length) {
    const note=el("p","checks");
    note.append(icon("info"),"No physical test recorded for this connection.");
    block.append(note);
  }
  return block;
}
function openGroup(row,group,show) {
  const button=row.firstElementChild;
  row.classList.toggle("selected",show);
  button.setAttribute("aria-expanded",String(show));
  if(!show) {
    row.querySelector(".details")?.remove();
    return;
  }
  const body=el("div","details"), picker=el("div","picker");
  const choices=group.models.flatMap(m=>m.paths.map(p=>({m,p})));
  function choose({m,p}) {
    highlight=p.pid;
    for(const btn of picker.querySelectorAll("button"))
      btn.setAttribute("aria-pressed",String(btn.dataset.pid===highlight));
    const status=button.querySelector(".current-functions");
    status.textContent=p.features.length ?
      p.features.length+" function"+(p.features.length===1?"":"s")+" for "+p.pid :
      p.access==="local"?"Local assignments only":"Identification only";
    const thumb=button.querySelector("img");
    if(thumb && m.art) thumb.src="images/"+m.id+".png";
    body.querySelector(".path")?.remove();
    body.append(detail(m,p));
  }
  if(choices.length>1) {
    picker.setAttribute("role","group");
    picker.setAttribute("aria-label","Choose connection ID");
    picker.append(el("span","","Connection ID"));
    for(const choice of choices) {
      const {p}=choice;
      const option=action(undefined,"",()=>{choose(choice);syncUrl()});
      option.dataset.pid=p.pid;
      option.append(p.kinds.join(" / "),el("code","",p.pid));
      picker.append(option);
    }
    body.append(picker);
  }
  choose(choices.find(c=>c.p.pid===highlight)||choices[0]);
  row.append(body);
}
function toggle(group,btn) {
  const current=$("rows").querySelector(".selected");
  if(current) openGroup(current,null,false);
  const show=group.id!==expanded;
  expanded=show ? group.id : "";
  highlight=show ? group.paths[0].pid : "";
  if(show) {
    openGroup(btn.parentNode,group,true);
    if(btn.getBoundingClientRect().top<0) btn.scrollIntoView({block:"start"});
  }
  syncUrl();
}
function pages(total) {
  const pager=$("pager");
  pager.replaceChildren();
  if(total<=1) return;
  function add(n,text,title) {
    const btn=action(text,"",()=>{
      if(n===page) return;
      page=n;
      expanded=highlight="";
      render();
      document.querySelector(".summary").scrollIntoView({block:"start"});
      $("rows").querySelector("button")?.focus({preventScroll:true});
    });
    btn.setAttribute("aria-label",title||"Page "+n);
    if(text===String(page)) btn.setAttribute("aria-current","page");
    if(n<1||n>total) btn.disabled=true;
    pager.append(btn);
  }
  add(page-1,"←","Previous page");
  let last=0;
  for(let i=1;i<=total;i++) {
    if(i===1||i===total||Math.abs(i-page)<=1||(page===1&&i<=3)||(page===total&&i>=total-2)) {
      if(i-last>1) pager.append(el("span","","…"));
      add(i,String(i));
      last=i;
    }
  }
  add(page+1,"→","Next page");
}
function render() {
  for(const btn of $("types").querySelectorAll("button")) btn.setAttribute("aria-pressed",String(category===btn.dataset.category));
  const compact=matchMedia("(max-width: 1020px)").matches;
  const other=!categories.some(c=>c[0]===category);
  familySelect.value=category;
  more.classList.toggle("active",compact?category!=="all":other);
  moreLabel.textContent=(compact||other)?familySelect.selectedOptions[0].text:"More";
  const results=matches();
  const filtered=Boolean(query.value||category!=="all"||writable.checked);
  $("reset").hidden=!filtered;
  $("clear").hidden=!query.value;
  const entries=results.flatMap(g=>g.models);
  const products=entries.filter(m=>!m.extra).length;
  const extra=entries.length-products;
  $("count").replaceChildren(el("strong","",filtered ?
    results.length+" result"+(results.length===1?"":"s") :
    products+" products"));
  if(!filtered&&extra) $("count").append(el("span","",extra+" additional IDs"));
  if(filtered&&results.length) {
    const n=results.reduce((total,g)=>total+g.paths.length,0);
    $("count").append(el("span","",n+" connection ID"+(n===1?"":"s")));
  }
  if(highlight) {
    const index=results.findIndex(g=>g.paths.some(p=>p.pid===highlight));
    if(index>=0) {
      expanded=results[index].id;
      page=1+Math.floor(index/perPage);
    } else expanded=highlight="";
  }
  const total=Math.ceil(results.length/perPage);
  page=Math.max(1,Math.min(page,total));
  const rows=$("rows");
  rows.replaceChildren();
  for(const group of results.slice((page-1)*perPage,page*perPage)) {
    const row=el("article","row");
    row.append(summary(group));
    if(expanded===group.id) openGroup(row,group,true);
    rows.append(row);
  }
  if(!results.length) {
    const empty=el("div","empty");
    empty.append(el("h2","","No matching devices"),el("p","","Try a shorter name, a four-digit product ID or a different connection."),action("Reset filters","",reset));
    rows.append(empty);
  }
  pages(total);
  syncUrl();
}
function refresh() {
  page=1;
  expanded=highlight="";
  render();
}
function reset() {
  query.value="";
  category="all";
  writable.checked=false;
  refresh();
  query.focus();
}
function restore() {
  const params=new URLSearchParams(location.hash.slice(1));
  query.value=(params.get("q")||"").slice(0,96);
  const type=params.get("category");
  category=categories.some(c=>c[0]===type)||families.includes(type)?type:"all";
  writable.checked=params.has("controls");
  page=parseInt(params.get("page"),10)||1;
  expanded="";
  highlight=(params.get("id")||"").toUpperCase();
  if(!/^[A-F\d]{4}$/.test(highlight)) highlight="";
  if(highlight && !params.has("q") && !params.has("category") && !params.has("page") &&
     !params.has("controls")) query.value=highlight;
  render();
  const row=$("rows").querySelector(".selected");
  if(row) requestAnimationFrame(()=>{
    if(row.getBoundingClientRect().top>innerHeight*.62 || row.getBoundingClientRect().top<0)
      row.scrollIntoView({block:"start"});
  });
}
query.oninput=refresh;
writable.onchange=refresh;
$("clear").onclick=()=>{query.value="";refresh();query.focus()};
$("reset").onclick=reset;
document.addEventListener("keydown",e=>{
  if(e.key==="/"&&e.target!==query&&e.target.tagName!=="SELECT"&&!e.ctrlKey&&!e.metaKey&&!e.altKey) {
    e.preventDefault();query.focus();query.select();
  }
  if(e.key==="Escape"&&e.target===query) $("clear").click();
});
window.addEventListener("hashchange",restore);
matchMedia("(max-width: 1020px)").addEventListener("change",render);
restore();
