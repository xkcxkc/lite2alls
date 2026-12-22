import { call } from './bridge.js';
import { el, group, button, segment, copy, size, toast } from './ui.js';
import { markdown, word } from './markdown.js';
import { highlight } from './highlight.js';

export function csvRows(text, separator) {
  const rows = [];
  let row = [], value = '', quoted = false;
  let count = 0;
  for (let i = 0; i < text.length; i++) {
    if (row.length >= 1024 || count > 250000) return null;
    const c = text[i];
    if (c === '"' && (quoted || !value)) {
      if (quoted && text[i+1] === '"') { value += c; i++; }
      else quoted = !quoted;
    } else if (!quoted && c === separator) {
      row.push(value);
      count++;
      value = '';
    } else if (!quoted && (c === '\n' || c === '\r')) {
      if (c === '\r' && text[i+1] === '\n') i++;
      row.push(value);
      count++;
      rows.push(row);
      row = [];
      value = '';
    } else value += c;
  }
  if (value || row.length || text.endsWith('"')) rows.push([...row,value]);
  return rows;
}

function spreadsheet(text, sep) {
  const table = el('table','csv');
  const rows = csvRows(text,sep);
  if (!rows) return null;
  let i = 0;
  const scroll = group('scroll spreadsheet',table);
  function append() {
    const chunk = document.createDocumentFragment();
    const end = Math.min(rows.length,i+300);
    let budget = 12000;
    for (; i < end && budget > 0; i++) {
      budget -= rows[i].length;
      const tr = el('tr');
      for (const value of rows[i]) tr.append(el(i ? 'td' : 'th','',value));
      chunk.append(tr);
    }
    table.append(chunk);
  }
  append();
  scroll.onscroll = () => {
    if (scroll.scrollHeight - scroll.scrollTop < scroll.clientHeight + 600 && i < rows.length) append();
  };
  return scroll;
}

function codeView(lines, language) {
  const block = el('pre','source');
  const scroll = group('scroll editor',block);
  const height = 23;
  const virtual = lines.length > 1800;
  const longest = lines.reduce((a,b) => a.length > b.length ? a : b,'');
  block.style.setProperty('--gutter',Math.max(4,String(lines.length).length+2)+'ch');
  if (virtual) block.style.minWidth = 'calc(' + longest.length + 'ch + 90px)';
  let old = -1;
  function paint() {
    const first = virtual ? Math.max(0,Math.floor(scroll.scrollTop / height)-40) : 0;
    if (old === first) return;
    old = first;
    const end = virtual ? Math.min(lines.length,first+100+Math.ceil(scroll.clientHeight/height)) : lines.length;
    block.style.paddingBlock = (first*height+14)+'px '+((lines.length-end)*height+14)+'px';
    const chunk = document.createDocumentFragment();
    for (let i=first;i<end;i++) {
      const line = el('span','line');
      line.dataset.index = i+1;
      line.innerHTML = highlight(lines[i],language);
      chunk.append(line);
    }
    block.replaceChildren(chunk);
  }
  paint();
  if (virtual) scroll.onscroll = paint;
  return scroll;
}

export function reader({p,stage,tools,meta,signal,settings}) {
  const {metadata:m,text:t} = p;
  const md = m.Kind === 'Markdown';
  const html = m.Kind === 'Html';
  let mode = html ? (settings?.HtmlDefaultRendered === false ? 'source' : 'render') : (md || t.IsCsv ? 'read' : 'source');
  let chunk = t, text = t.Text, tabs;
  function render(top = 0) {
    const lines = text.split(/\r\n?|\n/);
    meta.textContent = (html ? 'HTML · ' : '') + t.EncodingName + ' · ' + (text ? lines.length : 0).toLocaleString() + ' 行';
    if (html && mode === 'render') {
      const frame = el('iframe', 'html-frame');
      frame.setAttribute('sandbox', 'allow-scripts');
      frame.setAttribute('referrerpolicy', 'no-referrer');
      frame.title = m.Name || 'HTML 预览';
      const loaded = new Promise(resolve => {
        frame.addEventListener('load', () => resolve(), { once: true });
        frame.addEventListener('error', () => resolve(), { once: true });
        setTimeout(resolve, 1500);
      });
      frame.src = /^\/__html\?token=[A-F0-9]+$/i.test(p.url) ? p.url : '';
      stage.replaceChildren(frame);
      return loaded;
    }
    const scroll = mode === 'source' ? codeView(lines,m.Language) : md ?
      group('scroll reading',markdown(text)) : spreadsheet(text,m.Extension === '.tsv' ? '\t' : ',');
    if (!scroll) {
      mode = 'source';
      tabs.select(mode);
      toast('表格规模过大，已切换到源码');
      return render(top);
    }
    stage.replaceChildren(scroll);
    scroll.scrollTop = top;
    if (!chunk.HasMore) return;
    scroll.classList.add('partial');
    const label = '已加载前 ' + size(chunk.NextOffset) + ' · 加载更多';
    const more = button(label,null,async () => {
      more.disabled = true;
      try {
        const next = await call('loadMoreText',{token:p.token,offset:chunk.NextOffset});
        if (signal.aborted) return;
        if (next.NextOffset <= chunk.NextOffset) throw Error('无法继续读取此文件');
        text += next.Text;
        chunk = next;
        render(stage.firstChild.scrollTop);
      } finally { more.disabled = false; }
    },label);
    more.className = 'float more';
    stage.append(more);
  }
  if (html || md || t.IsCsv) {
    const labels = html ? {render:'渲染',source:'源码'} : {read:md?'渲染':'表格',source:'源码'};
    tabs = segment(labels,mode,key => {
      mode = key;
      tabs.select(key);
      render();
    });
    tools.append(tabs);
  }
  if (!md) tools.append(button('复制','copy',() => copy(text),'复制'));
  return render();
}

export async function documentView({stage,p,meta}) {
  const doc = p.docx;
  meta.textContent = 'DOCX · '+doc.ParagraphCount+' 段 · '+doc.TableCount+' 表';
  const page = word(doc);
  stage.append(group('scroll reading document',page));
  await Promise.allSettled([...page.querySelectorAll('img')].map(img => img.decode()));
}
