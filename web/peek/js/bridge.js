const channel = window.chrome?.webview;
const pending = new Map();
let serial = 0;

export function call(method, params = {}) {
  return new Promise((resolve, reject) => {
    if (!channel) return reject(Error('请通过 RightPeek 打开此页面'));
    const id = ++serial;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(Error('宿主响应超时'));
    }, method === 'setStartupEnabled' ? 300000 : 60000);
    pending.set(id, {resolve, reject, timer});
    try { channel.postMessage({id, method, params}); }
    catch (error) { settle({id, error: error.message}); }
  });
}

function settle({id, ok, result, error}) {
  const job = pending.get(id);
  if (!job) return;
  pending.delete(id);
  clearTimeout(job.timer);
  if (ok) job.resolve(result);
  else job.reject(Error(error || '操作未完成'));
}

function clear() {
  for (const {reject, timer} of pending.values()) {
    clearTimeout(timer);
    reject(new DOMException('预览已关闭', 'AbortError'));
  }
  pending.clear();
}

export function subscribe(events) {
  channel?.addEventListener('message', ({data}) => {
    if (!data || typeof data !== 'object') return;
    if (!data.type) return settle(data);
    if (data.type === 'hidden') clear();
    if (Object.hasOwn(events, data.type)) events[data.type](data.data);
  });
  window.addEventListener('pagehide', clear);
}
