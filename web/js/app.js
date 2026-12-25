import { rpc, preview, events, bindDrag, bindDrop, holdBlur, report } from './bridge.js';
import { GlassEngine } from '../glass/GlassEngine.js';
import { icon, esc } from './icons.js';
import { launcherView } from './launcherView.js';
import { gestureView } from './gestureView.js';
import { settingsView, geekImport } from './settingsView.js';
import { rpc as _rpc } from './bridge.js';

const $ = selector => document.querySelector(selector);
const html = document.documentElement;
const shell = $('#shell'), rail = $('#rail'), toolbar = $('#toolbar'), content = $('#content');
const dialog = $('dialog'), popup = $('#menu'), tip = $('#tooltip'), notice = $('#toast');
const engine = new GlassEngine($('#glass-canvas'),report);
const EDGES = ['n','s','w','e','nw','ne','sw','se'];
{
  const layer = document.createElement('div');
  layer.className = 'resize-layer';
  layer.setAttribute('aria-hidden','true');
  for (const edge of EDGES) {
    const h = document.createElement('div');
    h.className = 'resize-handle resize-' + edge;
    h.onpointerdown = e => {
      if (!e.isPrimary || e.button !== 0) return;
      e.preventDefault(); e.stopPropagation();
      _rpc('beginResize',{edge}).catch(()=>{});
    };
    layer.append(h);
  }
  const grip = document.createElement('div');
  grip.className = 'resize-grip';
  layer.append(grip);
  document.body.append(layer);
}
const views = {launcher:launcherView,gestures:gestureView,settings:settingsView};
const titles = {launcher:'启动台',gestures:'手势',settings:'设置'};
const ctx = { $, rail, toolbar, content, toast, modal, confirm, menu, float, closeMenu, tip, show, patch,
  redraw, loadState, flush, query:'', view:'launcher', anchor:null, geek:path=>geekImport(ctx,path) };
let controller, toastTimer, revision = 0;
const nextFrame = () => new Promise(resolve=>requestAnimationFrame(resolve));
window.__lite2allsReady = false;

function toast(message) {
  clearTimeout(toastTimer);
  (dialog.open ? dialog : document.body).append(notice);
  notice.textContent = message;
  notice.hidden = false;
  toastTimer = setTimeout(()=>notice.hidden=true,3300);
}
window.addEventListener('unhandledrejection', e=>{
  toast(e.reason?.message || '操作失败，请重试');
  report('页面操作失败');
});
window.addEventListener('error',e=>{ if (e.message) report('页面脚本异常'); });

function modal(title, body, submit, action='保存', danger=false) {
  closeMenu();
  tip.hidden = true;
  holdBlur('modal',true);
  document.body.append(notice);
  dialog.innerHTML = `<form><h2>${esc(title)}</h2>${body}
    <footer><button type="button" class="cancel">取消</button>
    <button class="${danger?'danger':'primary'}" type="submit">${action}</button></footer></form>`;
  const form = dialog.querySelector('form');
  const cancel = form.querySelector('.cancel');
  cancel.onclick = ()=>dialog.close();
  dialog.oncancel = e=>{ if (cancel.disabled) e.preventDefault(); };
  form.onsubmit = async e=>{
    e.preventDefault();
    if (cancel.disabled) return;
    const submitter = form.querySelector('[type=submit]');
    cancel.disabled = submitter.disabled = true;
    try {
      if (await submit(form) !== false) dialog.close();
    } catch(err){ toast(err.message); }
    finally { cancel.disabled = submitter.disabled = false; }
  };
  dialog.showModal();
  form.querySelector('input:not([type=checkbox])')?.focus();
  return form;
}
dialog.onclose = ()=>{
  if (dialog.open) return;
  document.body.append(notice);
  holdBlur('modal',false);
};
function confirm(title,message,run,action='删除',danger=true){
  modal(title,`<p>${esc(message)}</p>`,run,action,danger);
}

function float(el,x,y) {
  el.hidden = false;
  el.style.left = Math.max(8,Math.min(x,innerWidth-el.offsetWidth-8))+'px';
  el.style.top = Math.max(8,Math.min(y,innerHeight-el.offsetHeight-8))+'px';
}
function closeMenu(){ popup.hidden = true; }
function menu(e,items){
  e.preventDefault();
  tip.hidden = true;
  popup.replaceChildren();
  for(const [name,key,run,danger] of items){
    const btn = document.createElement('button');
    btn.innerHTML = icon(key)+esc(name);
    if (danger) btn.className='destructive';
    btn.setAttribute('role','menuitem');
    btn.onclick = ()=>{ closeMenu(); run(); };
    popup.append(btn);
  }
  float(popup,e.clientX,e.clientY);
  popup.firstChild?.focus({preventScroll:true});
}
document.addEventListener('contextmenu',e=>{if(!e.target.closest('input,textarea'))e.preventDefault();});
document.addEventListener('pointerdown',e=>{
  tip.hidden = true;
  if (!popup.contains(e.target)) closeMenu();
});
window.addEventListener('blur',()=>{ closeMenu(); tip.hidden=true; });
window.addEventListener('scroll',()=>{ tip.hidden=true; },true);
async function hide(){
  if (!preview) {
    await flush();
    return rpc('hideWindow');
  }
  toast('预览模式 · 窗口保持打开');
}

const nav = $('nav');
for (const [key,label] of Object.entries(titles)){
  const b = document.createElement('button');
  b.innerHTML = icon(({launcher:'grid',gestures:'gesture',settings:'settings'})[key],16)+label;
  b.dataset.view = key;
  b.onclick = ()=>show(key);
  nav.append(b);
}
for(const el of document.querySelectorAll('.drag')) {
  bindDrag(el);
  el.addEventListener('dblclick', e => {
    if (e.target.closest('button,input,select')) return;
    rpc('toggleMaximize').catch(()=>{});
  });
}
bindDrop($('#dropzone'), e=>{
  if (dialog.open || ctx.view !== 'launcher' || !ctx.state) return;
  const id = e.target.closest('[data-cat]')?.dataset.cat || ctx.state.Launcher.LastCategoryId;
  return ctx.state.Launcher.Categories.find(c=>c.Id===id);
},(cat,added)=>{
  if (preview) { cat.Items.push(...added); redraw(); }
  toast('已添加 '+added.length+' 项到「'+cat.Name+'」');
});

function appearance(){
  const {Glass,Launcher} = ctx.state;
  engine.apply(Glass);
  html.style.setProperty('--columns', Math.max(4,Math.min(7,Launcher.Columns)));
  html.style.setProperty('--size', Math.max(40,Math.min(64,Launcher.IconSize))+'px');
}
const saves = {
  Glass:p=>rpc('saveGlassSettings',p),
  Gesture:p=>rpc('saveGestureSettings',p),
  Launcher:p=>rpc('saveLauncherSettings',p),
  Peek:p=>rpc('savePeekSettings',p),
  Search:p=>rpc('saveQuickSearchSettings',p),
  Update:p=>rpc('saveUpdateSettings',p)
};
const queued = {}, sending = {};
let saveTimer, saving;
function patch(group,fields,instant=false) {
  Object.assign(ctx.state[group],fields);
  appearance();
  if (preview) return;
  Object.assign(queued[group] ||= {},fields);
  clearTimeout(saveTimer);
  if (instant) flush();
  else saveTimer = setTimeout(flush,180);
}
// 合并同组输入，串行提交。宿主回发状态时保留在途和未发送的字段。
function flush(){
  clearTimeout(saveTimer);
  if (saving) return saving;
  if (!Object.keys(queued).length) return Promise.resolve(true);
  saving = (async()=>{
    let ok=true;
    while(Object.keys(queued).length){
      const key=Object.keys(queued)[0];
      sending[key] = queued[key];
      delete queued[key];
      try { await saves[key](sending[key]); }
      catch(err) { ok=false; toast(err.message); }
      finally { delete sending[key]; }
    }
    if (!ok) await loadState();
    return ok;
  })().finally(()=>{
    saving=null;
    if (Object.keys(queued).length) flush();
  });
  return saving;
}
window.addEventListener('pagehide',flush);
document.addEventListener('visibilitychange',()=>{ if(document.hidden) flush(); });

function redraw() {
  controller?.abort();
  controller = new AbortController();
  ctx.signal = controller.signal;
  ctx.keys = ctx.conflictUpdate = ctx.updateStatusChange = null;
  tip.hidden = true;
  closeMenu();
  rail.replaceChildren();
  content.replaceChildren();
  toolbar.replaceChildren();
  content.scrollTop = 0;
  views[ctx.view](ctx);
  const close = document.createElement('button');
  close.className='round hide';
  close.title='隐藏窗口 · Esc';
  close.innerHTML=icon('close',18);
  close.onclick=hide;
  toolbar.append(close);
}
function show(view) {
  if (view === 'launcher' && ctx.settingsOnly) {
    Promise.resolve(flush()).then(() => rpc('openLauncher').catch(()=>{}));
    return;
  }
  if(!Object.hasOwn(views,view) || !ctx.state) return;
  const changed = ctx.view !== view;
  ctx.view = shell.dataset.view = view;
  nav.style.setProperty('--index',Object.keys(views).indexOf(view));
  for(const b of nav.querySelectorAll('button')) b.setAttribute('aria-pressed',b.dataset.view===view);
  redraw();
  if(changed && !matchMedia('(prefers-reduced-motion: reduce)').matches)
    content.animate([{opacity:.35,transform:'translateY(4px)'},{opacity:1,transform:'none'}],{duration:230,easing:'ease-out'});
}
async function loadState(first=false) {
  const id = ++revision;
  const data = await rpc('getState');
  if (id!==revision) return;
  const old = ctx.state;
  for(const key in saves) {
    Object.assign(data.state[key],sending[key],queued[key]);
    if(old && JSON.stringify(old[key])===JSON.stringify(data.state[key])) data.state[key]=old[key];
  }
  ctx.state = data.state;
  ctx.settingsOnly = !!data.settingsOnly;
  ctx.conflicts = data.conflicts || [];
  ctx.captureExcluded = data.captureExcluded;
  ctx.elevated = !!data.elevated;
  if (data.version) ctx.version = data.version;
  if (data.anchor) ctx.anchor = data.anchor;
  html.toggleAttribute('data-preview',preview);
  appearance();
  if (data.backdrop) engine.load(data.backdrop);
  if (first || !old) show(Object.hasOwn(views,data.view)?data.view:(ctx.settingsOnly?'settings':'launcher'));
  else if (ctx.view==='launcher' && old.Launcher!==ctx.state.Launcher) redraw();
  else if (ctx.view==='gestures' && old.Gesture!==ctx.state.Gesture) redraw();
  else if (ctx.view==='settings' && Object.keys(saves).some(k=>old[k]!==ctx.state[k])) {
    const top=$('.settings')?.scrollTop||0;
    redraw();
    if ($('.settings')) $('.settings').scrollTop=top;
  }
  else ctx.conflictUpdate?.();
}
events.addEventListener('stateChanged',()=>{ if(ctx.state && !preview) loadState(); });
events.addEventListener('searchDropAdded',({detail})=>{
  if (detail?.categoryName) toast('已添加 '+(detail.count||1)+' 项到「'+detail.categoryName+'」');
});
events.addEventListener('updateStatus',e=>{ ctx.updateStatusChange?.(e.detail.data); });
events.addEventListener('updatedNotice',e=>{ if(e.detail.version) toast('已成功更新至 Lite2alls v'+e.detail.version); });
events.addEventListener('view',e=>{
  if (e.detail.anchor) ctx.anchor = e.detail.anchor;
  show(e.detail.view);
});
events.addEventListener('conflicts',e=>{
  ctx.conflicts=e.detail.processes || [];
  ctx.conflictUpdate?.();
});
events.addEventListener('__backdrop',e=>{ if(ctx.state) engine.load(e.detail.data); });
window.__backdrop = frame=>{ if(ctx.state) return engine.load(frame); };
window.addEventListener('keydown',e=>{
  if(dialog.open || !ctx.state || e.isComposing || e.defaultPrevented) return;
  if(e.key==='Process' && ctx.view==='launcher' && e.target!==$('#query')) $('#query').focus();
  if(!popup.hidden){
    if (e.key==='Escape') closeMenu();
    if(e.key==='ArrowDown'||e.key==='ArrowUp'){
      const down = e.key==='ArrowDown';
      (down ? document.activeElement.nextElementSibling || popup.firstChild :
        document.activeElement.previousElementSibling || popup.lastChild).focus();
      e.preventDefault();
    }
    return;
  }
  if(e.ctrlKey && e.key.toLowerCase()==='f'){
    if (ctx.settingsOnly) return;
    e.preventDefault();
    if(ctx.view!=='launcher') show('launcher');
    $('#query').select();
    return;
  }
  if(ctx.keys?.(e)) return;
  if(e.key==='Escape') hide();
});

async function settle() {
  await Promise.all([engine.pending,document.fonts.ready,...Array.from(document.images,img=>img.decode().catch(()=>{}))]);
  if (ctx.settingsOnly && document.hidden) return;
  await nextFrame();
  await Promise.allSettled(document.getAnimations().filter(a=>a.effect?.getTiming().iterations!==Infinity).map(a=>a.finished));
  await engine.pending;
  await nextFrame();
  await nextFrame();
}
let boot;
window.__lite2allsSetView = async ({view,material,query,anchor}={})=>{
  await boot;
  if(['liquid','frosted'].includes(material)) ctx.state.Glass.MaterialMode=material;
  if(typeof query==='string') ctx.query=query;
  if(typeof anchor==='string' && anchor) ctx.anchor=anchor;
  engine.resize();
  appearance();
  show(view || ctx.view);
  await settle();
};
async function init(){
  try {
    await loadState(true);
    if(!engine.frame && !ctx.settingsOnly) engine.load(await rpc('refreshBackdrop').catch(()=>null));
    await settle();
    window.__lite2allsReady=true;
    if(ctx.settingsOnly) rpc('uiReady').catch(()=>{});
  } catch(err) {
    content.innerHTML=`<div class="empty"><h2>无法加载工作区</h2>${esc(err.message)}<button>重试</button></div>`;
    content.querySelector('button').onclick=()=>location.reload();
    report('初始化失败');
  }
}
boot=init();
