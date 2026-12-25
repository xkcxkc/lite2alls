const host = window.chrome?.webview;
const reads = new Set(['getState','getSearchIndexStatus','getUpdateStatus','refreshBackdrop','getStartupStatus','testGestureStroke','logClientError','beginResize','toggleMaximize','setRecordingHotkey']);
const pending = new Map();
export const events = new EventTarget();
export let preview = true;
let serial = 0;

host?.addEventListener('message', ({data}) => {
  if (data.id == null) {
    events.dispatchEvent(new CustomEvent(data.type, {detail:data}));
    return;
  }
  const task = pending.get(data.id);
  if (!task) return;
  pending.delete(data.id);
  clearTimeout(task.timer);
  if (data.ok) {
    if (task.method === 'getState') preview = data.data.preview !== false;
    task.resolve(data.data);
  } else task.reject(Error(data.error || '操作失败'));
});

export function rpc(method, params = {}, files) {
  if (preview && !reads.has(method)) return Promise.reject(Error('预览模式下不会执行此操作'));
  if (!host) return Promise.reject(Error('请通过 Lite2alls 打开此页面'));
  const id = ++serial;
  return new Promise((resolve,reject) => {
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(Error('宿主响应超时 · ' + method));
    }, /^(pick|setStartup|migrate|launch|relaunchAsAdmin|commit|import|preview|checkUpdate|applyUpdate)/.test(method) ? 300000 : 15000);
    pending.set(id,{method,timer,resolve,reject});
    try {
      const request = {id, method, params};
      if (files) host.postMessageWithAdditionalObjects(request, files);
      else host.postMessage(request);
    } catch (err) {
      clearTimeout(timer);
      pending.delete(id);
      reject(err);
    }
  });
}

export function report(message) {
  rpc('logClientError',{message}).catch(()=>{});
}

const holds = new Set();
export function holdBlur(source, hold) {
  const before = holds.size;
  if (hold) holds.add(source);
  else holds.delete(source);
  if (!preview && !!before !== !!holds.size)
    rpc('holdBlur',{hold:!!holds.size}).catch(()=>report('失焦保护失败'));
}

export function bindDrag(el) {
  let id = null, raf;
  const fail = () => report('窗口拖动失败');
  el.addEventListener('pointerdown', e => {
    if (preview || e.button || id !== null || e.target.closest('button,input,label,select,.segment')) return;
    el.setPointerCapture(e.pointerId);
    id = e.pointerId;
    rpc('beginDrag').catch(fail);
  });
  el.addEventListener('pointermove', e => {
    if (id !== e.pointerId || raf) return;
    raf = requestAnimationFrame(() => { raf = 0; rpc('dragMove').catch(fail); });
  });
  function finish(e) {
    if (id === null || (e.pointerId != null && id !== e.pointerId)) return;
    cancelAnimationFrame(raf);
    raf = 0;
    id = null;
    rpc('endDrag').catch(fail);
  }
  for (const name of ['pointerup','pointercancel','lostpointercapture']) el.addEventListener(name,finish);
  window.addEventListener('blur',finish);
}

export function bindDrop(zone, target, done) {
  let levels = 0;
  const external = e => e.dataTransfer.types.includes('Files');
  function clear() {
    levels = 0;
    zone.hidden = true;
    holdBlur('files',false);
  }
  window.addEventListener('dragenter',e => {
    if (!external(e)) return;
    e.preventDefault();
    levels++;
    holdBlur('files',true);
    zone.hidden = false;
  });
  window.addEventListener('dragover',e => {
    if (!external(e)) return;
    e.preventDefault();
    const cat = target(e);
    zone.textContent = cat ? '松开以添加到「'+cat.Name+'」' : '请先打开启动台';
    e.dataTransfer.dropEffect = cat ? 'copy' : 'none';
  });
  window.addEventListener('dragleave',e => { if (levels && --levels === 0) clear(); });
  window.addEventListener('dragend',clear);
  window.addEventListener('drop',async e => {
    if (!external(e)) return;
    e.preventDefault();
    try {
      const cat = target(e);
      const files = Array.from(e.dataTransfer.files);
      if (cat && files.length) {
        const added = preview ? files.map(f=>({Id:crypto.randomUUID(),Name:f.name,LaunchCount:0}))
          : await rpc('addAppFromPaths',{categoryId:cat.Id},files);
        done(cat,added);
      }
    } finally { clear(); }
  });
}
