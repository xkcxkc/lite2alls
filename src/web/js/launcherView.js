import { rpc, preview } from './bridge.js';
import { icon, categoryIcon, badge, esc } from './icons.js';
import { match } from './pinyin.js';

export function formatDisplayLabel(name, hits=[]) {
  const clean = (name || '未命名').replace(/(?:\.(?:exe|lnk))+\s*$/i,'').trim();
  let html = '', i = 0;
  for(const c of clean) {
    if(i && (/[_\-.]/.test(clean[i-1]) || /[a-z\d][A-Z]/.test(clean.slice(i-1,i+1)) ||
      /[A-Z][A-Z][a-z]/.test(clean.slice(i-1,i+2)))) html+='<wbr>';
    html += hits.includes(i) ? '<mark>'+esc(c)+'</mark>' : esc(c);
    i+=c.length;
  }
  return html;
}

function categoryDialog(ctx,cat) {
  ctx.modal(cat?'重命名分类':'新建分类',`<label>分类名称<input required name="title" value="${esc(cat?.Name)}" maxlength="80"></label>`,async form=>{
    const name = form.elements.title.value.trim();
    if (!name) throw Error('请输入分类名称');
    if (!preview) return cat ? rpc('renameCategory',{categoryId:cat.Id,name}) : rpc('addCategory',{name});
    const l = ctx.state.Launcher;
    if (cat) cat.Name=name;
    else {
      const Id=crypto.randomUUID();
      l.Categories.push({Id,Name:name,Items:[]});
      l.LastCategoryId=Id;
    }
    ctx.redraw();
  });
}

function editApp(ctx,cat,entry) {
  const input = (key,text)=>`<label>${text}<input name="${key}" value="${esc(entry?.[key])}" ${key==='TargetPath'?'required':''}></label>`;
  let hash = entry?.IconHash, added;
  const form = ctx.modal(entry?'编辑应用':'添加应用',`
    <div class="row"><div id="icon-preview">${badge(entry || {Name:'+'})}</div>${input('Name','显示名称')}<button type="button" id="pick-icon">选图标</button></div>
    <div class="row">${input('TargetPath','目标路径')}<button type="button" id="pick-file">选文件</button></div>
    ${input('Arguments','启动参数')}${input('WorkingDirectory','工作目录')}
    <label class="inline"><input name="admin" type="checkbox" ${entry?.RunAsAdmin?'checked':''}>始终以管理员身份运行</label>`,
    async f=>{
      const fields = Object.fromEntries(new FormData(f));
      const path = fields.TargetPath.trim();
      if (!path) throw Error('请选择应用或填写路径');
      if(!entry && !added) {
        added = preview ? {Id:crypto.randomUUID(),Name:path.split(/[\\/]/).pop(),LaunchCount:0,TargetPath:path}
          : (await rpc('addAppFromPaths',{categoryId:cat.Id,paths:[path]}))[0];
        if(!added?.Id) throw Error('未能添加应用，请检查路径');
        f.elements.TargetPath.readOnly=true;
        f.querySelector('#pick-file').disabled=true;
      }
      const base = entry || added;
      const app = {Name:fields.Name.trim() || base.Name, RunAsAdmin:!!fields.admin};
      if(entry && path!==entry.TargetPath) app.TargetPath=path;
      if(hash) app.IconHash=hash;
      for(const k of ['Arguments','WorkingDirectory']){
        if(fields[k] !== (entry?.[k] || '')) app[k]=fields[k];
      }
      if(preview) {
        Object.assign(base,app);
        if(added) cat.Items.push(base);
        ctx.redraw();
      } else if(Object.keys(app).some(k=>base[k]!==app[k])) {
        try { await rpc('updateApp',{appId:base.Id,app}); }
        catch(err){ throw Error((added?'应用已添加，属性未保存。':'')+err.message); }
      }
    });
  form.querySelector('#pick-file').onclick=async()=>{
    const path=await rpc('pickFile',{kind:'app'});
    if(path) form.elements.TargetPath.value=path;
  };
  form.querySelector('#pick-icon').onclick=async()=>{
    const next=await rpc('pickIcon');
    if(!next) return;
    hash=next;
    form.querySelector('#icon-preview').innerHTML=badge({Name:form.elements.Name.value,IconHash:hash});
  };
}

async function launch(ctx,app,location=false) {
  if(preview) return ctx.toast('预览模式 · '+app.Name);
  const params={appId:app.Id};
  const result=location?await rpc('openAppLocation',params):await rpc('launchApp',params);
  if(!result?.Ok) ctx.toast(result?.ErrorMessage || '启动失败，请检查目标路径');
}

function move(ctx,app,from,to) {
  if(from===to) return;
  if(!preview) return rpc('moveApp',{appId:app.Id,categoryId:to.Id});
  from.Items.splice(from.Items.indexOf(app),1);
  to.Items.push(app);
  ctx.redraw();
}

function appMenu(ctx,e,app,cat) {
  const appId=app.Id;
  const destinations=ctx.state.Launcher.Categories.filter(c=>c!==cat);
  ctx.menu(e,[
    ['打开','open',()=>launch(ctx,app)],
    ['以管理员身份运行','shield',()=>app.RunAsAdmin?launch(ctx,app):
      ctx.confirm('启用管理员启动？','宿主会保存此设置，后续启动也将请求管理员权限。可在编辑应用中关闭。',async()=>{
        if(!preview) await rpc('updateApp',{appId,app:{RunAsAdmin:true}});
        else {app.RunAsAdmin=true;ctx.redraw();}
        await launch(ctx,app);
      },'保存并启动',false)],
    ['打开所在位置','folder',()=>launch(ctx,app,true)],
    ['编辑应用','edit',()=>editApp(ctx,cat,app)],
    ['移动到分类','arrow',()=>destinations.length?ctx.menu(e,destinations.map(c=>[c.Name,'folder',()=>move(ctx,app,cat,c)])):categoryDialog(ctx)],
    ['移除','trash',()=>ctx.confirm('移除应用？','仅从启动台移除「'+app.Name+'」，保留本地文件。',()=>{
      if(!preview) return rpc('deleteApp',{appId});
      cat.Items.splice(cat.Items.indexOf(app),1);
      ctx.redraw();
    },'移除'),true]
  ]);
}

export function launcherView(ctx) {
  const {rail,toolbar,content,$,tip,signal}=ctx;
  const l=ctx.state.Launcher, cats=l.Categories;
  let current=cats.find(c=>c.Id===l.LastCategoryId) || cats[0];
  let drag, selected=-1, rows=[], tipTimer;
  const sorts={Manual:'手动',MostUsed:'常用',Name:'名称'};
  rail.innerHTML=`<div class="eyebrow">应用分类</div><div class="categories scroll"><i class="pill"></i></div>
    <button class="new-cat">${icon('plus')}新建分类</button>`;
  toolbar.innerHTML=`<label class="search">${icon('search',18)}<input id="query" placeholder="搜索应用或拼音首字母" value="${esc(ctx.query)}" autocomplete="off" spellcheck="false"><kbd>Ctrl F</kbd><button type="button" title="清除搜索">${icon('close',14)}</button></label>
    <div class="segment sort" aria-label="排序">${Object.entries(sorts).map(([k,v])=>`<button data-sort="${k}">${v}</button>`).join('')}</div>
    <button id="add" title="添加应用">${icon('plus')}<span>添加</span></button>
    <button class="round" id="import" title="预览 GeekDesk 导入">${icon('import',18)}</button>`;
  content.innerHTML=`<div class="grid-scroll scroll"><div id="grid"></div></div>`;
  const list=$('.categories'), grid=$('#grid'), query=$('#query');
  $('#add').onclick=()=>current?editApp(ctx,current):categoryDialog(ctx);
  $('#import').onclick=()=>ctx.geek();
  $('.new-cat').onclick=()=>categoryDialog(ctx);
  const buttons=[];
  function activate(){
    const index=cats.indexOf(current);
    buttons.forEach((b,i)=>b.setAttribute('aria-pressed',i===index));
    list.firstChild.hidden=index<0;
    if(index>=0) list.firstChild.style.transform='translateY('+buttons[index].offsetTop+'px)';
  }
  function reorder(array,item,target,cat) {
    if(item===target) return;
    const copy=array.slice();
    copy.splice(array.indexOf(item),1);
    copy.splice(array.indexOf(target),0,item);
    const ids=copy.map(a=>a.Id);
    if(!preview) return cat?rpc('reorderApps',{categoryId:cat.Id,ids}):rpc('reorderCategories',{ids});
    array.splice(0,array.length,...copy);
    ctx.redraw();
  }
  function draggable(el,payload,onDrop) {
    el.draggable=true;
    el.ondragstart=e=>{
      drag=payload;
      clearTimeout(tipTimer);
      tip.hidden=true;
      e.dataTransfer.setData('text/plain',payload.app?.Id||payload.cat.Id);
      e.dataTransfer.effectAllowed='move';
    };
    el.ondragover=e=>{
      if(!drag) return;
      e.preventDefault();
      el.classList.add('over');
    };
    el.ondragleave=()=>el.classList.remove('over');
    el.ondragend=()=>{ drag=null; el.classList.remove('over'); };
    el.ondrop=e=>{
      if(!drag) return;
      e.preventDefault();
      el.classList.remove('over');
      const source=drag;
      drag=null;
      onDrop(source);
    };
  }
  for(const cat of cats){
    const b=document.createElement('button');
    b.dataset.cat=cat.Id;
    b.className='cat';
    b.innerHTML=categoryIcon(cat)+'<span>'+esc(cat.Name)+'</span><small>'+cat.Items.length+'</small>';
    b.onclick=()=>{
      current=cat;
      ctx.patch('Launcher',{LastCategoryId:cat.Id},true);
      activate();
      query.value='';
      render();
    };
    b.oncontextmenu=e=>ctx.menu(e,[
      ['重命名','edit',()=>categoryDialog(ctx,cat)],
      ['删除分类','trash',()=>ctx.confirm('删除「'+cat.Name+'」？','此分类及其中的 '+cat.Items.length+' 个条目将一并删除。',()=>{
        if(!preview) return rpc('deleteCategory',{categoryId:cat.Id});
        cats.splice(cats.indexOf(cat),1);
        if(!cats.length) cats.push({Id:crypto.randomUUID(),Name:'常用',Items:[]});
        if(current===cat) l.LastCategoryId=cats[0].Id;
        ctx.redraw();
      }),true]
    ]);
    draggable(b,{cat},src=>src.app?move(ctx,src.app,src.cat,cat):reorder(cats,src.cat,cat));
    buttons.push(b);
    list.append(b);
  }
  activate();
  buttons[cats.indexOf(current)]?.scrollIntoView({block:'nearest'});
  for(const b of toolbar.querySelectorAll('[data-sort]')) b.onclick=()=>{
    l.SortMode=b.dataset.sort;
    ctx.patch('Launcher',{SortMode:l.SortMode},true);
    render();
  };
  function select(i,focus=false) {
    grid.children[selected]?.classList.remove('selected');
    selected=i;
    const el=grid.children[i];
    el?.classList.add('selected');
    el?.scrollIntoView({block:'nearest'});
    if(focus) el?.focus({preventScroll:true});
  }
  function render(){
    for(const b of toolbar.querySelectorAll('[data-sort]')) b.setAttribute('aria-pressed',l.SortMode===b.dataset.sort);
    ctx.query=query.value;
    const q=query.value.trim();
    $('.search button').hidden=!query.value;
    $('.search kbd').hidden=!!query.value;
    rows=(q?cats:current?[current]:[]).flatMap(cat=>cat.Items.map(app=>({cat,app,...match(q,app,cat.Name)}))).filter(r=>r.score);
    rows.sort((a,b)=>b.score-a.score || (l.SortMode==='MostUsed'?b.app.LaunchCount-a.app.LaunchCount:
      l.SortMode==='Name'?String(a.app.Name).localeCompare(b.app.Name,'zh-CN'):0));
    clearTimeout(tipTimer);
    tip.hidden=true;
    grid.replaceChildren();
    grid.parentElement.scrollTop=0;
    selected=-1;
    for(const {app,cat,hits} of rows){
      const tile=document.createElement('button');
      tile.className='tile';
      tile.innerHTML=badge(app)+`<span class="label">${formatDisplayLabel(app.Name,hits)}</span>`;
      tile.onclick=()=>launch(ctx,app);
      tile.oncontextmenu=e=>appMenu(ctx,e,app,cat);
      tile.onpointerenter=()=>{
        tipTimer=setTimeout(()=>{
          if(!tile.matches(':hover')||drag||!$('#menu').hidden||$('dialog').open) return;
          const r=tile.getBoundingClientRect();
          tip.innerHTML=`<strong>${esc(app.Name)}</strong><span>${esc(app.TargetPath || app.LnkPath)}</span><small>${esc(cat.Name)} · 启动 ${app.LaunchCount||0} 次</small>`;
          ctx.float(tip,r.left,r.bottom-4);
        },400);
      };
      tile.onpointerleave=()=>{clearTimeout(tipTimer);tip.hidden=true;};
      draggable(tile,{cat,app},src=>{
        if(!src.app) return;
        if(q || l.SortMode!=='Manual') return ctx.toast('清空搜索并切换到手动排序后即可重排');
        return reorder(cat.Items,src.app,app,cat);
      });
      grid.append(tile);
    }
    if(!rows.length) grid.innerHTML=`<div class="empty">${icon(q?'search':'grid',32)}<h2>${q?'没有匹配的应用':'在这里收纳常用应用'}</h2>
      <span>${q?'试试应用名称、路径或拼音首字母':'拖入程序、文件、快捷方式或文件夹，或点击上方的「添加」'}</span></div>`;
    else if(q) select(0);
  }
  query.oninput=render;
  $('.search button').onclick=()=>{ query.value='';render();query.focus(); };
  signal.addEventListener('abort',()=>clearTimeout(tipTimer));
  ctx.keys=e=>{
    const key=e.key;
    if(key==='Escape' && query.value){ query.value='';render();return true; }
    if(e.ctrlKey||e.altKey||e.metaKey) return;
    if(key.length===1 && e.target!==query && key!==' '){
      query.focus();query.value+=key;render();e.preventDefault();return true;
    }
    const onTile=e.target.closest('.tile');
    if(!rows.length || (!onTile && e.target.closest('button'))) return;
    const index=onTile?Array.prototype.indexOf.call(grid.children,onTile):selected;
    const cols=Math.max(4,Math.min(7,l.Columns));
    const delta={ArrowUp:-cols,ArrowDown:cols,ArrowLeft:-1,ArrowRight:1}[key];
    if(delta && !(e.target===query && Math.abs(delta)===1 && query.value)){
      select(index<0?0:Math.max(0,Math.min(rows.length-1,index+delta)),true);
    } else if(key==='Enter') launch(ctx,rows[Math.max(0,index)].app);
    else return;
    e.preventDefault();return true;
  };
  render();
}
