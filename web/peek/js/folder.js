import { call } from './bridge.js';
import { el, group, icon, button, segment, size, date, fileIcon, toast } from './ui.js';

let serial = 0;
function crumbs(path, visit, signal) {
  const bar = group('crumbs');
  const unc = path.startsWith('\\\\');
  const parts = path.split('\\').filter(Boolean);
  let target = (unc ? '\\\\'+parts.shift()+'\\' : '')+parts.shift()+'\\';
  const add = (label, value) => {
    if (bar.childElementCount) bar.append(icon('next'));
    bar.append(button(value,null,() => visit(value),label));
  };
  add(target,target);
  for (const part of parts) {
    target += (target.endsWith('\\') ? '' : '\\')+part;
    add(part,target);
  }
  bar.lastChild.disabled = true;
  const partsUI = Array.from(bar.children);
  const menu = el('select','ancestor');
  menu.ariaLabel = '选择上级目录';
  menu.append(new Option('•••',''));
  menu.onchange = () => {
    if (menu.value) visit(menu.value).catch(toast);
    menu.selectedIndex = 0;
  };
  const observer = new ResizeObserver(() => {
    menu.length = 1;
    bar.replaceChildren(...partsUI);
    if (bar.scrollWidth <= bar.clientWidth) return;
    bar.prepend(menu);
    for (let i=0;i<partsUI.length-1 && bar.scrollWidth > bar.clientWidth;i+=2) {
      const item = partsUI[i];
      menu.append(new Option(item.title,item.title));
      item.remove();
      if (i) partsUI[i-1].remove();
    }
  });
  observer.observe(bar);
  signal.addEventListener('abort',() => observer.disconnect());
  return bar;
}

export function folderView(ctx, visit, rowAction, state) {
  const {stage,p,meta,signal} = ctx;
  const path = p.metadata.FullPath;
  const direct = el('span','chip');
  const total = el('span','chip muted','正在统计…');
  const input = el('input');
  input.type = 'search';
  input.placeholder = '过滤文件';
  input.value = state.query;
  const list = group('listing');
  const columns = group('columns',...['名称','类型','大小','修改时间',''].map(x => el('span','',x)));
  const tabs = segment({name:'名称',modified:'修改时间',size:'大小'},state.sortBy,key => sort(key,true));
  const stats = group('stats',direct,total);
  stage.append(group('folderView',group('folderHead',crumbs(path,visit,signal),group('search',icon('search'),input)),
    group('folderOptions',stats,tabs),columns,list));

  let data = p.folder, request = 0;
  function draw(top = 0) {
    meta.textContent = '文件夹 · '+data.TotalDirectItems+' 项';
    const dirs = data.Items.filter(f => f.IsDirectory).length;
    direct.textContent = '共 '+data.TotalDirectItems+' 项'+(data.Truncated ? '（前 '+data.Items.length+' 项）' :
      '（'+dirs+' 文件夹 · '+(data.Items.length-dirs)+' 文件）');
    if (data.InaccessibleCount) direct.textContent += ' · '+data.InaccessibleCount+' 项受限';
    const rows = document.createDocumentFragment();
    const query = input.value.trim().toLowerCase();
    const items = data.Items.filter(f => f.Name.toLowerCase().includes(query));
    const orderedPaths = items.filter(f => !f.IsDirectory).map(f => f.FullPath);
    for (const f of items) {
      const type = f.IsDirectory ? '文件夹' : f.Name.match(/\.([^.]+)$/)?.[1]?.toUpperCase() || '文件';
      const name = el('span','truncate',f.Name);
      name.title = f.FullPath;
      const actions = group('rowActions',
        button('用默认程序打开','open',() => rowAction(f.FullPath,false)),
        button('在资源管理器中打开','folder',() => rowAction(f.FullPath,true)));
      actions.ondblclick = e => e.stopPropagation();
      const row = group('row',group('filename',fileIcon(f),name),el('span','chip truncate',type),
        el('span','bytes',f.IsDirectory?'—':size(f.Size)),el('time','',date(f.ModifiedUtc)),actions);
      row.tabIndex = 0;
      row.ariaLabel = f.Name;
      const enter = () => visit(f.FullPath,f.IsDirectory ? undefined : orderedPaths).catch(toast);
      row.onclick = () => f.IsDirectory ? row.focus() : enter();
      if (f.IsDirectory) row.ondblclick = enter;
      row.onkeydown = e => {
        if (e.target !== row) return;
        if (e.key === 'Enter') enter();
        if (e.key === 'ArrowDown') row.nextElementSibling?.focus();
        if (e.key === 'ArrowUp') row.previousElementSibling?.focus();
      };
      rows.append(row);
    }
    if (!rows.childElementCount) rows.append(el('p','empty',input.value?'没有匹配项':'此文件夹中没有可显示的项目'));
    list.replaceChildren(rows);
    list.scrollTop = top;
    tabs.select(state.sortBy);
    tabs.dataset.dir = state.desc ? '↓' : '↑';
  }
  async function sort(key, toggle) {
    const desc = toggle ? (key === state.sortBy ? !state.desc : key !== 'name') : state.desc;
    const id = ++request;
    const result = await call('listFolder',{path,sortBy:key,desc});
    if (signal.aborted || id !== request) return;
    data = result;
    Object.assign(state,{sortBy:key,desc});
    draw(toggle ? 0 : state.top);
  }
  input.oninput = () => { state.query = input.value; draw(); };
  list.onscroll = () => { state.top = list.scrollTop; };
  draw(state.top);
  if (state.sortBy !== 'name' || state.desc) sort(state.sortBy,false).catch(toast);
  const requestId = String(++serial);
  ctx.stats = data => {
    if (data.requestId !== requestId || data.path !== path) return;
    const s = data.stats;
    total.textContent = s ? (s.Capped?'已统计 ':'共计 ')+size(s.TotalBytes)+' · '+s.TotalFiles+' 个文件' : '统计失败';
    total.title = s ? '含子目录 · '+s.TotalFolders+' 个文件夹 · '+s.InaccessibleCount+' 项受限'+(s.Capped?' · 已达上限':'') : data.error;
    total.classList.add('updated');
  };
  call('computeFolderStats',{path,requestId}).catch(e => ctx.stats({path,requestId,error:e.message}));
}
