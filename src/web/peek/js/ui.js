import { call } from './bridge.js';

export const $ = id => document.getElementById(id);
export function el(tag, cls = '', text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text != null) node.textContent = text;
  return node;
}
export function group(cls, ...children) {
  const node = el('div', cls);
  node.append(...children);
  return node;
}

const paths = {
  open: 'M13 4h7v7M20 4 10 14M10 5H6a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-4',
  folder: 'M2.5 8.5h19m-19 0V6a2 2 0 0 1 2-2h5l2.4 2.3h7.6a2 2 0 0 1 2 2V18a2 2 0 0 1-2 2h-15a2 2 0 0 1-2-2Z',
  pin: 'm14 3 7 7-2.5.6-4.3 4.3-.2 3.6-8.5-8.5 3.6-.2 4.3-4.3zM10 14l-7 7',
  settings: 'M9.4 4.6 10 2h4l.6 2.6 2 .9 2.4-1.2 2 3.5-2 1.9.3 2.2 2.2 1.6-1.3 3.8-2.7-.2-1.7 1.5-.2 2.7-3.6.7-1.4-2.3-2.2-.6-2.3 1.4-2.7-3 1.2-2.4-.7-2.2L1.6 12l.5-3.9 2.7-.6 1.5-1.8-.1-1.1 1.2-.8Z M15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0',
  close: 'M6 6l12 12M18 6 6 18',
  copy: 'M8 10q0-2 2-2h9q2 0 2 2v9q0 2-2 2h-9q-2 0-2-2ZM4 15q-1 0-1-2V5q0-2 2-2h8q2 0 2 1',
  back: 'M20 12H4m7-7-7 7 7 7',
  next: 'm9 6 6 6-6 6',
  plus: 'M5 12h14M12 5v14',
  minus: 'M5 12h14',
  fit: 'M4 9V4h5m6 0h5v5m0 6v5h-5m-6 0H4v-5',
  rotate: 'M4 10a8 8 0 1 1 1 7M4 4v6h6',
  grid: 'M4 4h16v16H4zM12 4v16M4 12h16M5 5h6v6H5zm8 8h6v6h-6z',
  search: 'M17 10.5a6.5 6.5 0 1 1-13 0 6.5 6.5 0 1 1 13 0ZM16 16l5 5',
  note: 'M9 17V6l11-3v12M9 9l11-3M9 17a3 2.5 0 1 1-6 1 3 2.5 0 1 1 6-1M20 15a3 2.5 0 1 1-6 1 3 2.5 0 1 1 6-1',
  warn: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM12 7v6m0 3v.5',
  check: 'M4 12l5 5L20 6',
  eye: 'M2 12Q12-3 22 12 12 27 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0'
};

export function icon(name) {
  const box = el('span','icon');
  box.ariaHidden = 'true';
  box.innerHTML = '<svg viewBox="0 0 24 24"><path d="' + paths[name] + '"/></svg>';
  return box;
}

let timeout;
export function toast(message) {
  if (message?.name === 'AbortError') return;
  const node = $('toast');
  node.textContent = message?.message || message;
  node.classList.add('show');
  clearTimeout(timeout);
  timeout = setTimeout(() => node.classList.remove('show'), 3200);
}

export function button(title, symbol, action, label = '') {
  const b = el('button');
  b.type = 'button';
  b.title = title;
  b.setAttribute('aria-label', title);
  if (symbol) b.append(icon(symbol));
  if (label) b.append(el('span','label',label));
  b.onclick = async e => {
    e.stopPropagation();
    try { await action(e); } catch (error) { toast(error); }
  };
  return b;
}
export function segment(values, selected, change) {
  const node = group('segment');
  node.select = value => {
    for (const b of node.children) b.setAttribute('aria-pressed', b.value === value);
  };
  for (const [key, label] of Object.entries(values)) {
    const b = button(label, null, () => change(key), label);
    b.value = key;
    node.append(b);
  }
  node.select(selected);
  return node;
}
export function size(bytes) {
  if (!Number.isFinite(bytes)) return '—';
  const unit = Math.min(4, Math.floor(Math.log2(Math.max(1, bytes))/10));
  return +(bytes / 1024 ** unit).toFixed(unit ? 1 : 0) + ' ' + ['B','KB','MB','GB','TB'][unit];
}
export function date(raw) {
  const d = new Date(Number(raw?.match?.(/Date\((-?\d+)/)?.[1]) || raw);
  if (isNaN(d)) return '—';
  const two = n => String(n).padStart(2,'0');
  return d.getFullYear() + '/' + two(d.getMonth()+1) + '/' + two(d.getDate()) + '  ' + two(d.getHours()) + ':' + two(d.getMinutes());
}
export const extension = m => m.Extension?.replace(/^\./,'').toUpperCase() || '文件';
const cache = new Map();
export function fileIcon(m, url) {
  const folder = m.IsDirectory || m.Kind === 'Folder';
  const ext = folder ? '' : (m.Name.match(/\.([^.]+)$/)?.[1] || 'FILE').toUpperCase();
  const key = folder ? 'folder' : ['EXE','ICO','LNK','FILE'].includes(ext) ? m.FullPath : ext;
  if (/^\/icons\/[\da-f]{16}\.png$/i.test(url)) {
    if (cache.size >= 128) cache.delete(cache.keys().next().value);
    cache.set(key, url);
  }
  const node = group('fileIcon');
  function fallback() {
    node.classList.add(folder ? 'dir' : 'doc');
    if (!folder) {
      const hue = /^(XLSX?|CSV|JSON|TSV)$/.test(ext) ? 155 : /^(PPTX?|PDF)$/.test(ext) ? 8 :
        /^(PNG|JPG|WEBP|GIF|MP4|MP3)$/.test(ext) ? 278 : /^(JS|CS|PY|TS)$/.test(ext) ? 32 : 214;
      node.style.setProperty('--hue', hue);
      node.replaceChildren(el('b','',ext.slice(0,4)));
    } else node.replaceChildren();
  }
  if (!cache.has(key)) fallback();
  else {
    const img = el('img');
    img.alt = '';
    img.onerror = fallback;
    img.src = cache.get(key);
    node.append(img);
  }
  return node;
}
export const openFile = () => call('openWithDefault');
export const reveal = () => call('revealInExplorer');
export async function copy(text) {
  if (!text) return toast('没有可复制的内容');
  await call('copyText', {text});
  toast('已复制到剪贴板');
}
export function fileActions(office = false, path) {
  const open = office ? '用 Office 打开' : '用默认程序打开';
  const primary = button(open, 'open', openFile, open);
  primary.className = 'primary';
  const actions = group('buttons', primary, button('在资源管理器中显示', 'folder', reveal, '在资源管理器中显示'));
  if (path) actions.append(button('复制路径','copy',() => copy(path),'复制路径'));
  return actions;
}
