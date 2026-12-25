import { GlassEngine } from '../glass/GlassEngine.js';
import { icon } from '../js/icons.js';

const $=s=>document.querySelector(s);
const input=$('#query'), list=$('#results'), status=$('#status'), notice=$('output');
const buttons=Array.from(document.querySelectorAll('[data-filter]'));
const channel=window.chrome?.webview, pending=new Map();
let id=0, generation=0, version, selected=-1, filter='all', rows=[], visible=false, preview=false;
let debounce, notification, statusRefresh, scanning=false, composing=false;
let compact=false, explorerMode=false, dialogMode=false, lastScheduledText='', switchTimer, highlightTimer, lastHighlightedKey='';
let itemNodes=[], dragState=null, suppressClickUntil=0;
function clearDrag(){
  if(dragState?.row) dragState.row.classList.remove('dragging');
  dragState=null;
}
const dockOpen=$('#dock-open'), folders=$('#folders'), switched=$('#switched');
let lastText, lastFilter, lostSelection=false, hasSnapshot=false;
const glass=new GlassEngine($('#glass'),()=>{});
$('#lens').innerHTML=icon('search',20);
$('#settings').innerHTML=icon('settings',16);
const eye='<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7"><path d="M2 12Q12-4 22 12Q12 28 2 12Z"/><circle cx="12" cy="12" r="3"/></svg>';
function call(method,params={}){
  return new Promise((resolve,reject)=>{
    const key=++id;
    const timer=setTimeout(()=>{pending.delete(key);reject(Error('操作超时'));},15000);
    pending.set(key,{resolve,reject,timer,method});
    channel.postMessage({id:key,method,params});
  });
}
function toast(e){
  if(!visible || e?.name==='AbortError') return;
  notice.textContent=e.message||e;
  notice.hidden=false;
  clearTimeout(notification);
  notification=setTimeout(()=>notice.hidden=true,2100);
}
function updateStatus(s){
  scanning=s.Scanning;
  hasSnapshot=s.HasSnapshot;
  status.classList.toggle('busy',scanning);
  status.classList.toggle('warn',!!s.Error||s.Truncated);
  status.disabled=scanning||preview;
  status.title=s.Error||(scanning?'正在刷新目录':'点击重建索引');
  status.lastChild.textContent=(s.Error?'索引异常':s.Truncated?'已达上限':scanning?'索引中':'已索引')+
    ' · '+(s.FileCount+s.FolderCount).toLocaleString();
}
function element(tag,cls,text){
  const node=document.createElement(tag);
  if(cls) node.className=cls;
  if(text!=null) node.textContent=text;
  return node;
}
function label(hit,hidePath){
  const box=element('div','label'), title=element('strong');
  let pos=0;
  for(const [start,length] of hit.MatchRanges){
    title.append(hit.Name.slice(pos,start),element('mark','',hit.Name.slice(start,start+length)));
    pos=start+length;
  }
  title.append(hit.Name.slice(pos));
  box.append(title);
  if(!hidePath){
    let parent=hit.ParentPath||hit.FullPath;
    if(preview) parent=parent.replace(/^.*\\samples(?=\\|$)/i,'示例文件');
    if(parent.length>64) parent=parent.slice(0,3)+'…'+parent.slice(-56);
    box.append(element('small','',hit.Kind==='app'?'启动台  /  '+parent:parent));
  }
  return box;
}
function scheduleHighlight(index){
  if(!explorerMode||!visible||compact||!Number.isInteger(version)||!rows[index]?.InCurrentFolder) return;
  const key=version+':'+index;
  if(key===lastHighlightedKey) return;
  lastHighlightedKey=key;
  clearTimeout(highlightTimer);
  highlightTimer=setTimeout(()=>call('highlight',{row:index,version}).catch(()=>{}),40);
}
function select(i){
  if(!rows.length||!itemNodes.length) return;
  lostSelection=false;
  itemNodes[selected]?.setAttribute('aria-selected','false');
  selected=(i+rows.length)%rows.length;
  const row=itemNodes[selected];
  if(!row) return;
  row.setAttribute('aria-selected','true');
  input.setAttribute('aria-activedescendant',row.id);
  row.scrollIntoView({block:'nearest'});
  if(explorerMode&&rows[selected]?.InCurrentFolder) scheduleHighlight(selected);
}
async function action(method,i=selected){
  if(!Number.isInteger(version)||!rows[i]) return;
  try{
    await call(method,{row:i,version});
    if(method==='copyPath') toast('已复制路径');
  }catch(e){toast(e);}
}
function setGlyph(glyph,hit,src,isLocal){
  const fallback=()=>glyph.innerHTML=icon(hit.Kind==='app'?'grid':hit.Kind==='folder'?'folder':'office',isLocal?20:25);
  if(!src){ fallback(); return; }
  let image=glyph.querySelector('img');
  if(image){
    image.onerror=fallback;
    if(image.getAttribute('src')!==src) image.src=src;
    return;
  }
  image=new Image();
  image.alt='';
  image.draggable=false;
  image.onerror=fallback;
  image.src=src;
  glyph.replaceChildren(image);
}
function render(result){
  clearDrag();
  const same=lastText===input.value && lastFilter===filter;
  const prior=same && rows[selected];
  if(!same) lostSelection=false;
  lastText=input.value;
  lastFilter=filter;
  rows=result.rows;
  itemNodes=[];
  version=result.version;
  lastHighlightedKey='';
  selected=-1;
  list.replaceChildren();
  list.scrollTop=0;
  input.setAttribute('aria-expanded',String(!!rows.length));
  input.removeAttribute('aria-activedescendant');
  const emptyGlobal=!explorerMode && !dialogMode && !compact && !input.value.trim();
  document.documentElement.toggleAttribute('data-empty',emptyGlobal);
  if(emptyGlobal){
    input.setAttribute('aria-expanded','false');
    $('#count').textContent='';
    return;
  }
  const localCount=explorerMode?rows.filter(r=>r.InCurrentFolder).length:0;
  const otherCount=rows.length-localCount;
  if(explorerMode && input.value.trim()){
    $('#count').textContent=localCount
      ?(otherCount?'本夹 '+localCount+' · 其他 '+otherCount:'本夹 '+localCount+' 项')
      :'其他 '+rows.length+' 项';
  }else if(input.value.trim()){
    $('#count').textContent=rows.length+' 项';
  }else{
    $('#count').textContent=rows.length?'最近使用 · '+rows.length:'';
  }
  let dividerAdded=false;
  rows.forEach((hit,i)=>{
    const isLocal=explorerMode && !!hit.InCurrentFolder;
    if(explorerMode && localCount>0 && !isLocal && !dividerAdded){
      dividerAdded=true;
      list.append(element('div','divider','其他位置'));
    }
    const row=element('div',isLocal?'item local':'item'), glyph=element('span','glyph');
    row.id='hit-'+i;
    row.setAttribute('role','option');
    row.setAttribute('aria-selected','false');
    row.title=hit.FullPath;
    setGlyph(glyph,hit,result.icons[hit.icon],isLocal);
    const type=hit.Kind==='folder'?'文件夹':hit.Kind==='app'?'应用':hit.Extension.slice(1,9).toUpperCase()||'文件';
    const peek=element('button','peek');
    peek.innerHTML=eye;
    peek.title='快览 · Ctrl+P';
    peek.setAttribute('aria-label','快览 '+hit.Name);
    peek.onclick=e=>{e.stopPropagation();action('preview',i);};
    row.append(glyph,label(hit,isLocal),element('span','kind',type),peek);
    row.onpointerenter=()=>{if(explorerMode) select(i);};
    row.onpointerdown=e=>{
      if(e.button!==0) return;
      e.preventDefault();
      if(preview||compact||e.target.closest('.peek')) return;
      dragState={index:i,pointerId:e.pointerId,x:e.clientX,y:e.clientY,started:false,row};
      try{row.setPointerCapture(e.pointerId);}catch{}
    };
    row.onclick=()=>{
      if(performance.now()<suppressClickUntil) return;
      action('open',i);
    };
    list.append(row);
    itemNodes.push(row);
  });
  if(rows.length){
    const index=prior?rows.findIndex(r=>r.Kind===prior.Kind &&
      (r.Kind==='app'?r.AppId===prior.AppId:r.FullPath===prior.FullPath)):0;
    if(prior) lostSelection=index<0;
    if(!lostSelection) select(index);
  }
  else list.append(element('div','empty',scanning?'正在建立索引…':input.value.trim()?'无匹配结果':'输入文件名或拼音首字母'));
}
const frame=()=>new Promise(resolve=>requestAnimationFrame(resolve));
async function search(seq){
  if(!visible||compact||seq!==generation) return;
  try{
    const result=await call('query',{text:input.value,filter});
    if(!visible||seq!==generation) return;
    render(result);
    if(explorerMode||dialogMode){
      const hasDivider=!!list.querySelector('.divider');
      const rowH=rows.reduce((sum,r)=>sum+(r.InCurrentFolder?36:46),0);
      const targetH=rows.length
        ?Math.min(340,Math.max(112,80+rowH+(hasDivider?22:0)))
        :112;
      await call('setHeight',{height:targetH});
    }else if(!input.value.trim()){
      await call('setHeight',{height:58});
    }else{
      await call('setHeight',{height:Math.min(480,128+Math.max(1,rows.length)*48)});
    }
    if(preview){
      await Promise.all([document.fonts.ready,...Array.from(document.images,i=>i.decode().catch(()=>{}))]);
      await frame(); await frame(); await glass.pending; await frame();
      if(explorerMode && seq===generation && list.querySelector('.item.local mark')) window.__explorerReady=true;
      else if(!explorerMode && seq===generation && list.querySelector('mark') && rows.length>1) window.__searchReady=true;
    }
  }catch(e){if(seq===generation) toast(e);}
}
function cancelQueries(){
  for(const [key,task] of pending){
    if(task.method!=='query') continue;
    clearTimeout(task.timer);
    pending.delete(key);
    task.reject(new DOMException('已取消','AbortError'));
  }
}
function schedule(delay=35){
  if(!visible||compact) return;
  lastScheduledText=input.value;
  clearTimeout(statusRefresh);
  clearTimeout(debounce);
  cancelQueries();
  version=null;
  const seq=++generation;
  debounce=setTimeout(()=>search(seq),delay);
}
function choose(mode){
  filter=mode;
  for(const b of buttons) b.setAttribute('aria-pressed',String(mode===b.dataset.filter));
  input.focus();
  schedule(0);
}
for(const b of buttons) b.onclick=()=>choose(b.dataset.filter);
function drawChips(items){
  folders.replaceChildren();
  items.forEach(({name,path},index)=>{
    const b=element('button');
    b.innerHTML=icon('folder',15);
    b.append(element('span','',name));
    b.title=path;
    b.onclick=e=>{
      e.stopPropagation();
      call('jumpFolder',{index}).catch(toast);
    };
    folders.append(b);
  });
}
function showSwitch(path){
  clearTimeout(switchTimer);
  switched.hidden=!path;
  if(!path) return;
  switched.textContent='已自动切换至 '+(path.split(/[\\/]/).filter(Boolean).at(-1)||path);
  if(!preview) switchTimer=setTimeout(()=>switched.hidden=true,3000);
}
$('header').addEventListener('click',e=>{
  if(compact&&!e.target.closest('#folders')) call('expand').catch(toast);
});
folders.onwheel=e=>{folders.scrollLeft+=e.deltaY;};
function shown(state,focus){
  composing=false;
  visible=true;
  preview=state.preview;
  compact=state.compact;
  dialogMode=!!state.dialog;
  explorerMode=!!state.explorer && !compact;
  document.documentElement.toggleAttribute('data-compact',compact);
  document.documentElement.toggleAttribute('data-explorer',explorerMode);
  document.documentElement.toggleAttribute('data-dialog',dialogMode);
  if(preview && explorerMode) window.__explorerReady=false;
  folders.hidden=dockOpen.hidden=!compact;
  showSwitch(compact?state.switchedFolder:null);
  const corner=(explorerMode||dialogMode)?Math.min(10,state.glass.CornerRadius):Math.min(14,state.glass.CornerRadius);
  glass.apply(Object.assign({},state.glass,{CornerRadius:corner}));
  glass.load(state.backdrop);
  updateStatus(state.status);
  buttons[2].hidden=!state.folders;
  buttons[3].hidden=!state.apps;
  if(compact){
    document.documentElement.removeAttribute('data-empty');
    generation++;
    cancelQueries();
    clearTimeout(debounce); clearTimeout(statusRefresh);
    rows=[]; itemNodes=[]; version=null; selected=-1;
    list.replaceChildren();
    input.blur();
    drawChips(state.chips||[]);
    if(preview){
      window.__dockReady=false;
      Promise.all([document.fonts.ready,glass.pending]).then(()=>frame()).then(()=>frame()).then(()=>{window.__dockReady=true;});
    }
    return;
  }
  const isGlobal=!explorerMode && !dialogMode;
  if((focus && (state.initialText!=null || isGlobal))||buttons.some(b=>b.hidden&&b.dataset.filter===filter)){
    filter='all';
    for(const b of buttons) b.setAttribute('aria-pressed',String(b.dataset.filter===filter));
  }
  if(focus){
    if(state.initialText!=null) input.value=state.initialText;
    else if(isGlobal && !preview) input.value='';
    else if(preview) input.value='暮色';
    input.focus();
    if(state.initialText!=null || isGlobal) input.setSelectionRange(input.value.length,input.value.length);
    else if(!preview) input.select();
  }
  document.documentElement.toggleAttribute('data-empty',isGlobal && !input.value.trim());
  schedule(0);
}
channel?.addEventListener('message',({data:m})=>{
  if(m.type==='icons'){
    if(!visible||compact||!m.data||m.data.version!==version||!Array.isArray(m.data.items)) return;
    for(const {row,src} of m.data.items){
      const node=itemNodes[row], hit=rows[row];
      if(node&&hit&&src) setGlyph(node.querySelector('.glyph'),hit,src,explorerMode&&!!hit.InCurrentFolder);
    }
    return;
  }
  if(m.id!=null){
    const task=pending.get(m.id);
    if(!task) return;
    pending.delete(m.id);
    clearTimeout(task.timer);
    if(m.ok) task.resolve(m.data);
    else task.reject(Error(m.error));
    return;
  }
  if(m.type==='shown') shown(m.data,true);
  if(m.type==='appendInput'&&visible&&!compact){
    input.value+=m.data;
    input.setSelectionRange(input.value.length,input.value.length);
    schedule(20);
  }
  if(m.type==='contextChanged'&&visible&&!compact) schedule(0);
  if(m.type==='chips'&&compact) drawChips(m.data);
  if(m.type==='switched'&&compact) showSwitch(m.data);
  if(m.type==='navigationFailed') toast('未能切换目录，请检查窗口和路径');
  if(m.type==='settingsChanged'&&visible) shown(m.data,false);
  if(m.type==='backdropChanged'&&visible) glass.load(m.data);
  if(m.type==='status'&&visible){
    const hadSnapshot=hasSnapshot, wasScanning=scanning;
    updateStatus(m.data);
    if(!compact&&((!hadSnapshot&&m.data.HasSnapshot)||(wasScanning&&!m.data.Scanning))){
      clearTimeout(statusRefresh);
      statusRefresh=setTimeout(()=>schedule(0),100);
    }
  }
  if(m.type==='dragEnded') clearDrag();
  if(m.type==='hidden'){
    clearDrag();
    visible=compact=explorerMode=dialogMode=composing=false;
    document.documentElement.removeAttribute('data-explorer');
    document.documentElement.removeAttribute('data-dialog');
    document.documentElement.removeAttribute('data-empty');
    input.value='';
    lastText='';
    filter='all';
    for(const b of buttons) b.setAttribute('aria-pressed',String(b.dataset.filter===filter));
    lastScheduledText='';
    lastHighlightedKey='';
    clearTimeout(switchTimer); clearTimeout(highlightTimer);
    generation++;
    clearTimeout(debounce); clearTimeout(statusRefresh);
    glass.load(null);
    rows=[]; itemNodes=[]; selected=-1; lostSelection=false; version=null; list.replaceChildren(); notice.hidden=true;
    for(const task of pending.values()){ clearTimeout(task.timer); task.reject(new DOMException('已关闭','AbortError')); }
    pending.clear();
  }
});
input.oncompositionstart=()=>{composing=true;};
input.oncompositionend=()=>{composing=false;schedule(0);};
input.oninput=()=>schedule(35);
input.onkeyup=input.onchange=()=>{if(input.value!==lastScheduledText) schedule(20);};
$('#settings').onclick=()=>call('openSettings').catch(toast);
status.onclick=()=>{input.focus();call('rebuildIndex').catch(toast);};
window.addEventListener('keydown',e=>{
  if(!visible||compact||e.isComposing||composing||e.keyCode===229) return;
  const key=e.key.toLowerCase();
  if(key==='escape') call('hide').catch(toast);
  else if(key==='arrowup'||key==='arrowdown') select(key==='arrowup'?(selected<0?-1:selected-1):selected+1);
  else if(key==='enter') action(e.ctrlKey?'reveal':'open');
  else if((e.altKey&&key===' ')||(e.ctrlKey&&key==='p')) action('preview');
  else if(e.ctrlKey&&key==='c'&&input.selectionStart===input.selectionEnd) action('copyPath');
  else if(key==='tab'){
    const modes=buttons.filter(b=>!b.hidden).map(b=>b.dataset.filter);
    choose(modes[(modes.indexOf(filter)+(e.shiftKey?-1:1)+modes.length)%modes.length]);
  }else return;
  e.preventDefault();
});
let pointer=null,raf=0;
function stop(){
  if(pointer==null) return;
  pointer=null;cancelAnimationFrame(raf);raf=0;
  call('endDrag').catch(toast);
}
for(const bar of document.querySelectorAll('header,nav')){
  bar.onpointerdown=e=>{
    if(compact||e.button!==0||pointer!=null||e.target.closest('button,input')) return;
    bar.setPointerCapture(pointer=e.pointerId);
    call('beginDrag').catch(toast);
  };
  bar.onpointermove=e=>{
    if(pointer===e.pointerId&&!raf) raf=requestAnimationFrame(()=>{raf=0;call('dragMove').catch(toast);});
  };
  bar.onpointerup=bar.onpointercancel=bar.onlostpointercapture=stop;
}
window.addEventListener('blur',stop);
window.addEventListener('pointermove',e=>{
  if(!dragState||dragState.started||e.pointerId!==dragState.pointerId) return;
  if((e.buttons&1)===0){clearDrag();return;}
  const dx=e.clientX-dragState.x, dy=e.clientY-dragState.y;
  if(dx*dx+dy*dy>=36){
    const current=dragState;
    current.started=true;
    suppressClickUntil=performance.now()+450;
    select(current.index);
    current.row.classList.add('dragging');
    try{current.row.releasePointerCapture(e.pointerId);}catch{}
    call('startDrag',{row:current.index,version}).catch(err=>{clearDrag();toast(err);});
  }
});
function endRowDrag(e){
  if(!dragState||e.pointerId!==dragState.pointerId) return;
  if(dragState.started) suppressClickUntil=performance.now()+300;
  clearDrag();
}
window.addEventListener('pointerup',endRowDrag);
window.addEventListener('pointercancel',endRowDrag);
// 预热时页面不可见。宿主在导航完成且需要显示时发送 shown，避免重复初始化覆盖输入。
