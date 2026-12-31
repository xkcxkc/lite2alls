import { GlassEngine } from '../../glass/GlassEngine.js';
import { call, subscribe } from './bridge.js';
import { $, el, group, icon, button, segment, size, extension, fileIcon, openFile, reveal, toast } from './ui.js';
import { reader, documentView } from './readers.js';
import { media, info, imageView, cadView, message } from './media.js';
import { officeView } from './office.js';
import { folderView } from './folder.js';
import { settingsDrawer } from './settingsDrawer.js';

const stage = $('stage'), tools = $('tools'), identity = $('identity');
const report = message => call('logClientError',{message}).catch(() => {});
const glass = new GlassEngine($('glass'),report);
{
  const EDGES = ['n','s','w','e','nw','ne','sw','se'];
  const layer = el('div','resize-layer');
  layer.setAttribute('aria-hidden','true');
  for (const edge of EDGES) {
    const h = el('div','resize-handle resize-'+edge);
    h.onpointerdown = e => {
      if (!e.isPrimary || e.button !== 0) return;
      e.preventDefault(); e.stopPropagation();
      call('beginResize',{edge}).catch(toast);
    };
    layer.append(h);
  }
  layer.append(el('div','resize-grip'));
  document.body.append(layer);
}
const folders = new Map();
let settings, ctx, pinned = false, opened = false, hidden = false, initialized = false, hookActive = false, previewMode = false;
let target, echoed, history = [], revision = 0, generation = 0, stepping = false;
const drawer = settingsDrawer({toggle,apply:g => glass.apply(g),update});
const pin = button('置顶固定','pin',async () => {
  pin.disabled = true;
  try { setPin(await call('setPinned',{pinned:!pinned})); }
  finally { pin.disabled = false; }
});
const hide = () => call('hideWindow');
const open = button('用默认程序打开','open',openFile);
const locate = button('在资源管理器中显示','folder',reveal);
const close = button('关闭','close',hide);
close.className = 'close';
const gear = button('设置','settings',() => toggle(true));
$('actions').append(open,locate,pin,gear,close);

function setPin(value) {
  pinned = value;
  pin.ariaPressed = String(value);
  pin.title = value ? '取消置顶' : '置顶固定';
}

function arrows() {
  if (hidden || !settings) return;
  const inputFocused = opened || !!document.activeElement?.matches('input,textarea,select,[contenteditable=true]');
  const kind = ctx?.p?.metadata.Kind;
  const hasSiblings = (ctx?.p?.nav?.Total || 0) > 1;
  const allow = !!kind && settings.EnableArrowNavigation && !inputFocused && hasSiblings;
  call('setArrowCapture',{allow,inputFocused}).catch(toast);
}
async function stepSibling(delta) {
  if (stepping || hidden || opened || !ctx?.p?.nav || ctx.p.nav.Total <= 1) return;
  stepping = true;
  try { await call('navigateSibling', { delta }); }
  catch (e) { toast(e); }
  finally { stepping = false; }
}
function toggle(value, silent = false) {
  if (opened === value) return;
  opened = value;
  if (!silent) {
    call('setOverlaySuppressed',{suppressed:value}).then(() => ctx?.office?.schedule()).catch(toast);
    arrows();
  }
  drawer.display(value,silent);
  if (!value && !silent) { gear.focus(); arrows(); }
}
function update(value) {
  settings = value;
  drawer.sync(value);
  arrows();
}
$('scrim').onclick = () => toggle(false);
document.addEventListener('focusin',arrows);
document.addEventListener('focusout',() => queueMicrotask(arrows));
window.addEventListener('keydown',e => {
  if (e.key === 'Escape' && !e.defaultPrevented) {
    if (opened) toggle(false);
    else hide().catch(toast);
    return;
  }
  if (!hookActive && !opened && !hidden && settings?.EnableArrowNavigation && !e.defaultPrevented &&
      !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey &&
      !document.activeElement?.matches('input,textarea,select,[contenteditable=true]')) {
    const kind = ctx?.p?.metadata.Kind;
    const vertical = kind === 'Image' || kind === 'InfoOnly';
    if (e.key === 'ArrowLeft' || (vertical && e.key === 'ArrowUp')) {
      e.preventDefault();
      stepSibling(-1);
    } else if (e.key === 'ArrowRight' || (vertical && e.key === 'ArrowDown')) {
      e.preventDefault();
      stepSibling(1);
    }
  }
});
const bar = $('bar');
let dragging = null, dragFrame = 0;
bar.onpointerdown = e => {
  if (!e.isPrimary || e.button || e.target.closest('button,input')) return;
  bar.setPointerCapture(e.pointerId);
  dragging = e.pointerId;
  call('beginDrag').catch(toast);
};
bar.onpointermove = e => {
  if (dragging !== e.pointerId || dragFrame) return;
  dragFrame = requestAnimationFrame(() => {
    dragFrame = 0;
    call('dragMove').catch(toast);
    ctx?.office?.schedule();
  });
};
function endDrag() {
  if (dragging === null) return;
  dragging = null;
  cancelAnimationFrame(dragFrame);
  dragFrame = 0;
  call('endDrag').catch(toast);
}
bar.onlostpointercapture = bar.onpointercancel = bar.onpointerup = endDrag;
bar.ondblclick = e => {
  if (e.target.closest('button,input')) return;
  call('toggleMaximize').then(() => ctx?.office?.schedule()).catch(toast);
};
window.addEventListener('blur',endDrag);

async function navigate(path, stack, mode, transient = false, orderedPaths) {
  const request = {path,stack,mode,transient};
  target = request;
  const before = revision;
  try {
    const params = orderedPaths?.length ? {path,orderedPaths} : {path};
    const result = mode ? await call('setWordPreviewMode',{mode}) : await call('previewPath',params);
    if (before === revision && target === request) {
      changed(result);
      echoed = {path,token:result.token,mode:result.wordMode,until:performance.now()+3000};
    }
    return result;
  } finally { if (target === request) target = null; }
}
function visit(path, orderedPaths) {
  return navigate(path,[...history,ctx.p.metadata.FullPath],undefined,false,orderedPaths);
}
async function rowAction(path, explorer) {
  const folder = ctx.p.metadata.FullPath, stack = history;
  const result = await navigate(path,[...stack,folder],undefined,true);
  // 行操作 RPC 只接受当前目标。宿主切走时禁止对后来的文件执行操作。
  if (ctx?.p?.metadata.FullPath !== path || ctx.p.token !== result.token || target) return;
  const current = ctx;
  try { await (explorer ? reveal() : openFile()); }
  finally {
    if (ctx === current && !target && !hidden) {
      try { await navigate(folder,stack); }
      catch (e) {
        if (ctx === current && !hidden) render(result);
        throw e;
      }
    }
  }
}
function changed(p) {
  if (!settings) return;
  const last = echoed;
  echoed = null;
  if (last && performance.now() < last.until && last.path === p.metadata.FullPath &&
      last.token === p.token && last.mode === p.wordMode && target?.path !== last.path) return;
  revision++;
  const request = target?.path === p.metadata.FullPath ? target : null;
  history = request?.stack || [];
  target = null;
  hidden = false;
  render(p,request?.transient);
}

function render(p,transient = false) {
  ctx?.controller.abort();
  const controller = new AbortController();
  const meta = el('span','chip truncate');
  ctx = {p,stage,tools,meta,controller,signal:controller.signal,settings};
  stage.replaceChildren();
  stage.scrollTop = 0;
  identity.replaceChildren();
  tools.replaceChildren();
  open.disabled = locate.disabled = !p;
  arrows();
  if (!p) {
    delete stage.dataset.kind;
    identity.append(icon('eye'),el('strong','','Lite2alls 快览'));
    stage.append(group('center welcome',icon('eye'),el('h2','','Lite2alls · 快览')));
    return;
  }
  const m = p.metadata;
  stage.dataset.kind = m.Kind;
  if (history.length) {
    const back = button('返回文件夹','back',() => navigate(history.at(-1),history.slice(0,-1)),'返回文件夹');
    back.className = 'back';
    identity.append(back);
  }
  const name = el('strong','truncate',m.Name || m.FullPath);
  name.title = m.FullPath;
  meta.textContent = extension(m)+' · '+size(m.Size);
  identity.append(fileIcon(m,p.icon),name,meta);
  if (p.nav && p.nav.Total > 1) {
    identity.append(el('span','chip nav-index',(p.nav.Index + 1)+' / '+p.nav.Total));
  }
  // 行操作临时激活宿主目标，期间避免自动播放或启动原生叠加层。
  if (transient) {
    stage.append(group('center',el('i','spinner')));
    return;
  }
  ctx.ready = show(ctx).catch(e => {
    if (ctx?.p !== p || e.name === 'AbortError') return;
    message(stage,'无法显示此文件',e.message,p.useOffice);
    report('预览失败 · '+m.Kind);
  });
  if (p.nav && p.nav.Total > 1) {
    const labelPrev = m.Kind === 'Folder' ? '上一个文件夹 (←)' : '上一个文件 (←)';
    const labelNext = m.Kind === 'Folder' ? '下一个文件夹 (→)' : '下一个文件 (→)';
    const prev = el('button','nav-chevron prev','‹');
    prev.type = 'button';
    prev.title = labelPrev;
    prev.ariaLabel = labelPrev;
    prev.disabled = !p.nav.CanPrev;
    prev.onclick = () => stepSibling(-1);
    const next = el('button','nav-chevron next','›');
    next.type = 'button';
    next.title = labelNext;
    next.ariaLabel = labelNext;
    next.disabled = !p.nav.CanNext;
    next.onclick = () => stepSibling(1);
    if (previewMode) { prev.classList.add('peek'); next.classList.add('peek'); }
    stage.append(prev,next);
  }
}
async function show(view) {
  const {p} = view;
  const m = p.metadata;
  if (m.Kind === 'WordDocx') {
    tools.append(segment({fast:'极速阅读',office:'Office 原样'},p.wordMode,mode => {
      if (mode !== p.wordMode) return navigate(m.FullPath,history,mode);
    }));
  }
  if (p.useOffice) {
    const app = /^\.xl/i.test(m.Extension) ? 'Excel' : /^\.pp/i.test(m.Extension) ? 'PowerPoint' : 'Word';
    view.meta.textContent = app+' · Office 原样';
    view.office = officeView(view,() => opened || hidden);
    return;
  }
  switch (m.Kind) {
    case 'Image': return imageView(view);
    case 'Cad': return cadView(view);
    case 'Pdf': case 'Audio': case 'Video': return media(view);
    case 'Html': case 'Markdown': case 'TextCode': return p.text?.IsBinary ? info(view) : reader(view);
    case 'WordDocx': return documentView(view);
    case 'Folder':
      if (!folders.has(m.FullPath)) {
        if (folders.size >= 64) folders.delete(folders.keys().next().value);
        folders.set(m.FullPath,{query:'',sortBy:'name',desc:false,top:0});
      }
      return folderView(view,visit,rowAction,folders.get(m.FullPath));
    default: return info(view);
  }
}

async function initialize(state, name) {
  if (!state) return;
  initialized = true;
  hidden = false;
  settings = state.settings;
  hookActive = !!state.hookActive;
  previewMode = !!state.preview;
  drawer.initialize(state);
  setPin(state.pinned);
  glass.resize();
  const pending = glass.load(state.backdrop);
  const p = state.current;
  if (!ctx || ctx.p?.token !== p?.token || ctx.p?.metadata.FullPath !== p?.metadata.FullPath) {
    history = [];
    render(p);
  }
  toggle(name === 'settings' || state.settingsOpen);
  await Promise.all([pending,ctx.ready]);
  await Promise.allSettled([...document.images].map(img => img.decode()));
  await document.fonts.ready;
  await new Promise(resolve => requestAnimationFrame(resolve));
  window.__rightPeekReady = true;
}

function clear() {
  hidden = true;
  echoed = null;
  generation++;
  revision++;
  target = null;
  history = [];
  folders.clear();
  ctx?.controller.abort();
  ctx = null;
  toggle(false,true);
  stage.replaceChildren();
  tools.replaceChildren();
  identity.replaceChildren();
  $('toast').classList.remove('show');
  glass.load(null);
  dragging = null;
  cancelAnimationFrame(dragFrame);
  dragFrame = 0;
}

window.__rightPeekSetView = (name,state) => initialize(state,name);
subscribe({
  ready: state => initialize(state).catch(toast),
  previewChanged: changed,
  viewChanged: async ({settingsOpen}) => {
    hidden = false;
    const id = ++generation;
    try {
      if (settings) toggle(settingsOpen);
      const state = await call('getState');
      if (id === generation) await initialize(state);
    } catch (e) { toast(e); }
  },
  settingsChanged: update,
  backdropChanged: frame => { if (settings) glass.load(frame); ctx?.office?.schedule(); },
  folderStats: data => ctx?.stats?.(data),
  officeError: data => ctx?.office?.fail(data),
  hidden: clear
});
window.addEventListener('pagehide',clear);
window.addEventListener('error',() => report('页面脚本异常'));
window.addEventListener('unhandledrejection',e => {
  if (e.reason?.name !== 'AbortError') report('异步操作异常');
});
call('getState').then(state => {
  if (!initialized && !hidden) return initialize(state);
}).catch(toast);
window.addEventListener('focus',() => {
  if (!hidden && initialized && !settings.Glass.LowMemoryMode) call('refreshBackdrop').then(frame => glass.load(frame)).catch(toast);
});
