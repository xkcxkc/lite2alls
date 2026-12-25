import { el, toast } from './ui.js';
import { highlight } from './highlight.js';

// 链接作为普通按钮，不向文档注入 href，也不请求外部图片。
function link(label, target) {
  const node = el('button','link',label);
  node.title = target;
  node.onclick = () => toast('离线预览已阻止跳转 · ' + target.slice(0,180));
  return node;
}
const inlinePattern = /`([^`\n]+)`|!?\[([^\]\n]{1,1024})\]\(([^)\n]{1,4096})\)|(\*\*|__|~~|\*|_)(?=\S)(.{1,2048}?)\4/g;
function inline(parent, value, depth = 0) {
  if (depth >= 4 || value.length > 65536) { parent.append(value); return parent; }
  let pos = 0;
  for (const m of value.matchAll(inlinePattern)) {
    parent.append(value.slice(pos,m.index));
    if (m[1]) parent.append(el('code','',m[1]));
    else if (m[3]) parent.append(link(m[2] || m[3],m[3]));
    else {
      const tag = m[4] === '~~' ? 'del' : m[4].length === 2 ? 'strong' : 'em';
      parent.append(inline(el(tag), m[5], depth+1));
    }
    pos = m.index + m[0].length;
  }
  parent.append(value.slice(pos));
  return parent;
}
const cells = s => s.trim().replace(/^\||\|$/g,'').split(/(?<!\\)\|/).map(c => c.trim().replace(/\\\|/g,'|'));
const list = /^\s*([-*+]|\d+[.)])\s+(.+)/;
const fence = /^ {0,3}(`{3,}|~{3,})\s*(\S*)/;
const heading = /^(#{1,6})\s+(.+)/;
const divider = s => s?.includes('|') && cells(s).every(c => /^:?-{3,}:?$/.test(c));

export function markdown(source, depth = 0) {
  const root = el('article','prose');
  const lines = source.split(/\r\n?|\n/);
  let i = 0;
  while (i < lines.length) {
    const line = lines[i++];
    if (!line.trim()) continue;
    let m;
    if ((m = line.match(fence))) {
      const body = [];
      while (i < lines.length && !lines[i].trim().startsWith(m[1])) body.push(lines[i++]);
      i++;
      const pre = el('pre');
      const code = el('code');
      code.innerHTML = highlight(body.join('\n'),m[2]);
      pre.append(code);
      root.append(pre);
    } else if ((m = line.match(heading))) {
      root.append(inline(el('h'+m[1].length),m[2]));
    } else if (/^>/.test(line) && depth < 6) {
      const body = [line];
      while (lines[i]?.startsWith('>')) body.push(lines[i++]);
      const quote = el('blockquote');
      quote.append(...Array.from(markdown(body.map(s => s.replace(/^> ?/,'')).join('\n'),depth+1).childNodes));
      root.append(quote);
    } else if (line.includes('|') && divider(lines[i])) {
      const table = el('table');
      const align = cells(lines[i++]).map(c => c.endsWith(':') ? (c.startsWith(':') ? 'center' : 'right') : 'left');
      function row(s,head) {
        const tr = el('tr');
        cells(s).forEach((v,j) => {
          const cell = inline(el(head ? 'th' : 'td'),v);
          cell.style.textAlign = align[j] || 'left';
          tr.append(cell);
        });
        table.append(tr);
      }
      row(line,true);
      while (lines[i]?.includes('|')) row(lines[i++],false);
      const wrap = el('div','tableWrap');
      wrap.append(table);
      root.append(wrap);
    } else if ((m = line.match(list))) {
      const ordered = /^\d/.test(m[1]);
      const block = el(ordered ? 'ol' : 'ul');
      if (ordered) block.start = parseInt(m[1],10);
      i--;
      while ((m = lines[i]?.match(list)) && /^\d/.test(m[1]) === ordered) {
        const item = el('li');
        const task = m[2].match(/^\[([ xX])\]\s+/);
        if (task) {
          const box = el('input');
          box.type = 'checkbox';
          box.disabled = true;
          box.checked = task[1] !== ' ';
          item.className = 'task';
          item.append(box);
        }
        inline(item,m[2].slice(task?.[0].length || 0));
        block.append(item);
        i++;
      }
      root.append(block);
    } else if (/^(?:-{3,}|\*{3,})$/.test(line)) root.append(el('hr'));
    else {
      const body = [line];
      while (lines[i]?.trim() && !/^(#|>)/.test(lines[i]) && !list.test(lines[i]) &&
             !fence.test(lines[i]) && !divider(lines[i+1])) body.push(lines[i++]);
      root.append(inline(el('p'),body.join('\n')));
    }
  }
  return root;
}

// template 内的内容保持惰性，只将白名单节点重建到活动文档。
export function word(doc) {
  const paper = el('article','prose paper');
  const tpl = el('template');
  tpl.innerHTML = doc.Html;
  function append(parent, node, depth) {
    if (depth > 48) return;
    if (node.nodeType === 3) { parent.append(node.data); return; }
    const tag = node.localName;
    if (tag === 'a') return parent.append(link(node.textContent,node.getAttribute('href') || ''));
    if (tag === 'img') {
      const url = node.getAttribute('src');
      if (/^data:image\/(png|jpeg|gif|bmp|webp);base64,[a-z0-9+/=]+$/i.test(url)) {
        const img = el('img');
        img.alt = '文档插图';
        img.src = url;
        parent.append(img);
      }
      return;
    }
    if (!/^(h[1-6]|p|span|br|em|strong|u|s|ul|ol|li|table|thead|tbody|tr|th|td)$/.test(tag)) return;
    const clean = el(tag);
    if (tag === 'td') clean.colSpan = node.colSpan;
    for (const child of node.childNodes) append(clean,child,depth+1);
    parent.append(clean);
  }
  for (const child of tpl.content.childNodes) append(paper,child,0);
  for (const message of doc.Warnings || []) paper.append(el('p','muted',message));
  if (!paper.hasChildNodes()) paper.append('此文档暂无可阅读的内容，请尝试 Office 原样预览。');
  return paper;
}
