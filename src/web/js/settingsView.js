import { rpc, preview } from './bridge.js';
import { icon, esc } from './icons.js';

const geekPath='D:\\geekdesk\\Data';
const specialKeys = {
  ' ':'Space',ArrowUp:'Up',ArrowDown:'Down',ArrowRight:'Right',ArrowLeft:'Left',
  CapsLock:'CapsLock',ScrollLock:'Scroll',PrintScreen:'PrintScreen',ContextMenu:'Apps',
  Backquote:'Oemtilde',Minus:'OemMinus',Equal:'Oemplus',BracketLeft:'OemOpenBrackets',
  BracketRight:'OemCloseBrackets',Backslash:'OemPipe',Semicolon:'OemSemicolon',
  Quote:'OemQuotes',Comma:'Oemcomma',Period:'OemPeriod',Slash:'OemQuestion',
  NumpadMultiply:'Multiply',NumpadAdd:'Add',NumpadSubtract:'Subtract',NumpadDivide:'Divide',
  NumpadDecimal:'Decimal',NumpadEnter:'Enter'
};
function formatHotkey(e) {
  const key = specialKeys[e.code] || specialKeys[e.key] || e.code.match(/^Key([A-Z])$/)?.[1] ||
    e.code.match(/^Digit(\d)$/)?.[1] || e.code.replace('Numpad','NumPad') || e.key;
  return [e.ctrlKey && 'Ctrl',e.altKey && 'Alt',e.shiftKey && 'Shift',e.metaKey && 'Win',key].filter(Boolean).join('+');
}

export async function geekImport(ctx,path) {
  if(preview) return ctx.toast('预览模式不读取外部配置');
  const source=path?{path}:{};
  const summary=await rpc('previewGeekDeskImport',source);
  ctx.modal('GeekDesk 导入预览',`<p class="filepath">${esc(path||geekPath)}</p>
    <div class="totals">${[[summary.TotalApps,'应用'],[summary.EmbeddedPngCount,'内嵌 PNG'],[summary.SkippedEncryptedCount,'跳过加密'],[summary.DuplicateCount,'重复']].map(([n,label])=>`<span><strong>${n}</strong>${label}</span>`).join('')}</div>
    <div class="summary scroll">${summary.Categories.map(c=>`<div class="inline">${icon('folder')}${esc(c.Name)}<span class="spacer"></span>${c.AppCount} 项</div>`).join('')}</div>
    ${summary.Warnings.map(w=>'<small>'+esc(w)+'</small>').join('')}
    <label class="inline"><input type="checkbox" name="overwrite">覆盖已有的同源条目</label>`,
    async form=>{
      const data=await rpc('commitGeekDeskImport',{...source,overwrite:form.elements.overwrite.checked});
      ctx.toast(`已新增 ${data.ImportedApps} 项，更新 ${data.UpdatedApps} 项`);
    },'确认导入');
}

async function rightInk(ctx) {
  const path=await rpc('pickFile',{kind:'json'});
  if(!path) return;
  ctx.modal('导入 RightInk 手势',`<p class="filepath">${esc(path)}</p>
    <label class="inline"><input type="checkbox" name="overwrite">覆盖同名规则和模板</label>`,async form=>{
    await rpc('importRightInkJson',{path,overwrite:form.elements.overwrite.checked});
    ctx.toast('已导入手势配置');
  },'导入');
}

async function legacySuite(ctx, source, label) {
  if(preview) return ctx.toast('预览模式不读取外部配置');
  ctx.modal('导入 '+label+' 配置',`<p>将只读导入本机已有的 ${esc(label)} 数据，不会修改或删除原目录。</p>
    <label class="inline"><input type="checkbox" name="overwrite">覆盖当前冲突项（并同步玻璃外观参数）</label>`,
    async form=>{
      const res=await rpc('importLegacySuite',{source,overwrite:form.elements.overwrite.checked});
      ctx.toast(res.Message||'导入完成');
      await ctx.loadState();
    },'立即导入');
}

const sections=[
  ['material','layers','外观与玻璃材质'],
  ['engine','gesture','手势引擎'],
  ['quickpeek','search','文件快览'],
  ['quicksearch','search','全局快速搜索'],
  ['migration','import','数据导入与迁移'],
  ['system','system','系统与更新']
];
const button=(id,label,key)=>`<button id="${id}">${key?icon(key,15):''}${label}</button>`;
const row=(name,control,detail='')=>`<div class="setting"><div>${name}${detail?`<small>${detail}</small>`:''}</div>${control}</div>`;
const toggle=(group,key,value,label)=>`<input type="checkbox" role="switch" aria-label="${label}" data-group="${group}" data-key="${key}" ${value?'checked':''}>`;
const section=(index,body)=>`<section id="${sections[index][0]}"><h2>${sections[index][2]}</h2><div class="panel">${body}</div></section>`;

export function settingsView(ctx) {
  const {rail,toolbar,content,$,state,signal}=ctx;
  const {Gesture:g,Glass:glass,Peek:peek,Search:search}=state;
  const update=state.Update||{AutoCheck:true,MirrorPrefix:''};
  const appVer=ctx.version||'1.2.5';
  const privilege=ctx.elevated?'当前：管理员权限（支持在管理员窗口内使用手势）':
    '当前：标准用户（如需在管理员权限客户端如部分游戏客户端内使用手势，可提权重启）';
  toolbar.innerHTML='<h1>偏好设置</h1><span class="subtitle">Lite2alls</span><span class="spacer"></span><small>'+(preview?'本地预览':'更改自动保存')+'</small>';
  rail.innerHTML=`<div class="eyebrow">统一设置</div><div class="settings-nav">${sections.map(([id,key,title])=>
    `<button data-anchor="${id}">${icon(key,18)}${title}</button>`).join('')}</div>`;
  function range(name,group,key,min,max,step=1,suffix='',inverse=false){
    const current=state[group][key];
    const value=inverse?1-current:current;
    return row(name,`<div class="range"><input type="range" aria-label="${name}" data-key="${key}" data-group="${group}" min="${min}" max="${max}" step="${step}" value="${value}" data-inverse="${inverse}" data-unit="${suffix}"><output></output></div>`);
  }
  const caps=[1000000,2000000,5000000,0];
  if(!caps.includes(search.MaxIndexedFiles)) caps.unshift(search.MaxIndexedFiles);
  const capOptions=caps.map(n=>`<option value="${n}" ${search.MaxIndexedFiles===n?'selected':''}>${n?n/10000+' 万':'不限'}</option>`).join('');
  const colors=['#F59E42','#FF6961','#A875EE','#4288FA','#18AC98'];
  if(/^#[a-f\d]{6}$/i.test(g.TrailColor)&&!colors.includes(g.TrailColor)) colors.push(g.TrailColor);
  content.innerHTML=`<div class="settings scroll">
    ${section(0,`
      <div class="materials">
        <button data-mode="liquid"><i></i><strong>Liquid Glass</strong><small>液态玻璃（启动台与快览同步）</small>${icon('check')}</button>
        <button data-mode="frosted"><i></i><strong>Frosted</strong><small>经典毛玻璃</small>${icon('check')}</button>
      </div>
      ${row('外观色调','<div class="segment"><button data-tone-choice="auto">自动自适应</button><button data-tone-choice="dark">深邃玻璃</button><button data-tone-choice="light">亮透玻璃</button></div>')}
      ${range('模糊强度','Glass','BlurRadius',0,Math.max(64,glass.BlurRadius),1,' px')}
      ${range('折射强度','Glass','RefractionStrength',0,1,.01,'%')}
      ${range('色散程度','Glass','DispersionStrength',0,1,.01,'%')}
      ${range('玻璃通透度','Glass','TintOpacity',0,1,.01,'%',true)}
      ${range('圆角半径','Glass','CornerRadius',8,36,1,' px')}
      ${range('网格列数','Launcher','Columns',4,7,1,' 列')}
      ${range('图标大小','Launcher','IconSize',40,64,1,' px')}
      ${row('拖动与缩放时实时折射',toggle('Glass','LiveDragRefraction',glass.LiveDragRefraction,'拖动与缩放时实时折射'))}
    `)}
    ${section(1,`
      ${row('启用全局鼠标手势',toggle('Gesture','Enabled',g.Enabled,'启用全局鼠标手势'))}
      ${range('起笔距离','Gesture','StartDistance',1,Math.max(60,g.StartDistance),1,' px')}
      ${range('长按恢复右键','Gesture','TimeoutMs',1,Math.max(3000,g.TimeoutMs),1,' ms')}
      ${range('匹配灵敏度','Gesture','Sensitive',0,100)}
      ${row('全屏时放行右键',toggle('Gesture','IgnoreFullScreen',g.IgnoreFullScreen,'全屏放行'),'全屏游戏/播放器等自动放行右键；下方名单内的程序全屏仍保持启用手势')}
      <div class="exclude"><form id="fs-allow-form" class="inline"><label for="fs-process">全屏仍启用手势</label><span class="spacer"></span>
        <input id="fs-process" placeholder="chrome.exe" required><button title="添加进程">${icon('plus')}</button></form>
        <div id="fs-allow-chips" class="chips"></div></div>
      ${row('轨迹主色',`<div class="inline">${colors.map(c=>`<button class="swatch" style="--color:${c}" data-color="${c}" title="${c}">${icon('check',14)}</button>`).join('')}</div>`)}
      <div class="exclude"><form id="exclude-form" class="inline"><label for="process">排除进程</label><span class="spacer"></span>
        <input id="process" placeholder="Photoshop.exe" required><button title="添加进程">${icon('plus')}</button></form>
        <div id="exclude-chips" class="chips"></div></div>
    `)}
    ${section(2,`
      ${row('启用文件快览 (QuickPeek)',toggle('Peek','Enabled',peek.Enabled,'启用文件快览'),'快览和快速搜索都关闭时自动卸载键盘钩子')}
      ${row('快捷键预设','<div class="segment presets"><button data-hotkey="Space">纯空格 Space</button><button data-hotkey="Ctrl+Space">Ctrl+Space</button><button data-hotkey="Alt+Space">Alt+Space</button></div>')}
      ${row('自定义快览快捷键','<input id="peek-hotkey" class="record-input" readonly aria-label="录制自定义快览快捷键" title="点击录制，Esc 取消">','在资源管理器或桌面选中文件后按下即可预览')}
      ${row('Word 默认模式','<div class="segment"><button data-word-mode="fast">极速玻璃阅读</button><button data-word-mode="office">Office 原样预览</button></div>')}
      ${row('按内容自动调整窗口大小',toggle('Peek','AutoSizeByContent',peek.AutoSizeByContent,'按内容自动调整窗口大小'),'图片紧凑贴合，PDF/Word/PPT 宽敞整页显示')}
      ${row('HTML 默认渲染预览',toggle('Peek','HtmlDefaultRendered',peek.HtmlDefaultRendered,'HTML 默认渲染预览'),'可在快览右上角手动切换「渲染 / 源码」')}
      ${row('方向键切换同目录文件',toggle('Peek','EnableArrowNavigation',peek.EnableArrowNavigation,'方向键切换同目录文件'),'进程内自然排序，零延迟翻看图片与文档')}
      ${row('失焦自动关闭快览',toggle('Peek','CloseOnBlur',peek.CloseOnBlur,'失焦自动关闭快览'),'关闭后需手动关闭（Esc/空格/×），或选中新文件按空格直接替换')}
      ${row('默认置顶快览窗口',toggle('Peek','PinByDefault',peek.PinByDefault,'默认置顶快览窗口'))}
      ${row('快捷测试',button('open-recent-peek','打开最近文件快览','search'))}
    `)}
    ${section(3,`
      ${row('启用全局快速搜索',toggle('Search','Enabled',search.Enabled,'启用全局快速搜索'),'连续轻按两次 Ctrl 呼出或隐藏搜索框')}
      ${range('双击 Ctrl 间隔','Search','DoubleCtrlIntervalMs',150,800,10,' ms')}
      ${row('资源管理器直接键入搜索',toggle('Search','ExplorerTypeToSearch',search.ExplorerTypeToSearch,'资源管理器直接键入搜索'))}
      ${row('上传/保存窗口底部自动悬挂搜索栏',toggle('Search','FileDialogDock',search.FileDialogDock,'上传/保存窗口底部自动悬挂搜索栏'))}
      ${row('快速切换目录（Quick Switch）',toggle('Search','QuickSwitch',search.QuickSwitch,'快速切换目录'),'从文件对话框切到资源管理器，15 秒内返回即可跳转')}
      <div class="search-pairs">
      ${row('包含启动台应用',toggle('Search','IncludeApps',search.IncludeApps,'包含启动台应用'))}
      ${row('显示文件夹结果',toggle('Search','IncludeFolders',search.IncludeFolders,'显示文件夹结果'))}
      ${row('索引隐藏项目',toggle('Search','ShowHidden',search.ShowHidden,'索引隐藏项目'))}
      ${row('失焦自动关闭',toggle('Search','CloseOnBlur',search.CloseOnBlur,'失焦自动关闭'))}
      </div>
      ${row('索引上限','<select id="search-limit" aria-label="索引上限">'+capOptions+'</select>')}
      ${row('本地索引','<div class="inline">'+button('reindex','立即重建索引','refresh')+button('open-search','打开搜索框','search')+'</div>','<span id="index-status">正在读取…</span>')}
      ${row('搜索目录','<div class="inline">'+button('add-root','添加目录','plus')+button('auto-roots','恢复默认目录')+'</div>','留空时使用个人文件夹、开始菜单和非系统固定盘')}
      <div id="search-roots"></div>
      <div class="exclude"><div class="inline"><label for="excluded-dirs">排除目录名（逗号或换行分隔）</label>
        <span class="spacer"></span>${button('save-excludes','保存排除列表','check')}</div>
        <textarea id="excluded-dirs" rows="3">${esc(search.ExcludeDirNames.join(', '))}</textarea></div>
    `)}
    ${section(4,`
      ${row('GeekDesk 安全导入',button('scan','只读预览','import'),'默认来源 '+geekPath)}
      ${row('从 GeekDesk 备份恢复',button('bak','选择 .bak 备份'))}
      ${row('导入 RightInk 手势配置',button('ink','选择 JSON / ZIP'))}
      ${row('一键迁移旧版 RightDesk',button('imp-rd','只读导入','import'),'合并应用分类、手势规则与图标缓存')}
      ${row('一键迁移旧版 RightPeek',button('imp-rp','只读导入','import'),'导入快捷键与预览行为设置')}
      ${row('本地目录','<div class="inline">'+button('data','数据目录','folder')+button('logs','日志目录','folder')+'</div>')}
    `)}
    ${section(5,`
      ${row('运行权限',ctx.elevated?'':button('relaunch-admin','以管理员身份重启'),privilege)}
      ${row('在线更新 · v'+esc(appVer),'<div class="inline update-actions">'+button('check-update','检查更新','refresh')+'<button id="apply-update" class="primary" hidden>立即更新并重启</button>'+button('open-release','发布页')+'</div>','<span id="update-status">点击检查是否有新版本</span>')}
      <div id="update-progress" hidden><i></i></div>
      <pre id="update-notes" hidden></pre>
      ${row('启动时静默检查更新',toggle('Update','AutoCheck',update.AutoCheck!==false,'启动时静默检查更新'),'每天最多检查一次，发现新版本仅在托盘轻提示')}
      ${row('GitHub 加速镜像（可选）','<div class="inline mirror-row"><input id="update-mirror" value="'+esc(update.MirrorPrefix||'')+'" placeholder="留空直连或走系统代理" autocomplete="off" spellcheck="false">'+button('save-mirror','保存','check')+'</div>','仅在直连受阻时填镜像前缀')}
      ${row('开机自启','<input id="startup" type="checkbox" role="switch" aria-label="开机自启" disabled>','<span id="startup-status">正在查询注册表…</span>')}
      <div id="conflicts"></div>
      ${row('迁移公共启动项',button('migrate','备份并迁移'),'仅移动 MouseInc.exe.lnk，保留原程序')}
      ${row('低内存自动休眠',toggle('Glass','LowMemoryMode',glass.LowMemoryMode,'低内存自动休眠'))}
      ${row('Lite2alls · v'+esc(appVer),button('refresh','刷新背景','refresh'),`启动台 · 鼠标手势 · 文件快览 · 快速搜索 · ${document.documentElement.dataset.gpu?'WebGL2 液态玻璃':'CSS 磨砂'}`)}
      ${row('退出后台运行',button('quit','退出 Lite2alls','power'))}
    `)}
  </div>`;
  const pane=$('.settings');
  const anchors=rail.querySelectorAll('[data-anchor]');
  const groups=Array.from(pane.children);
  function follow(){
    const tail=pane.scrollTop+pane.clientHeight>=pane.scrollHeight-2;
    const index=tail?groups.length-1:Math.max(0,groups.findLastIndex(el=>el.offsetTop<=pane.scrollTop+32));
    anchors.forEach((b,i)=>b.setAttribute('aria-pressed',i===index));
  }
  anchors.forEach((b,i)=>b.onclick=()=>pane.scrollTo({top:groups[i].offsetTop-5,behavior:'smooth'}));
  pane.onscroll=follow;
  if (ctx.anchor) {
    const idx = sections.findIndex(([id]) => id === ctx.anchor);
    if (idx >= 0) pane.scrollTop = groups[idx].offsetTop - 5;
    ctx.anchor = null;
  }
  follow();

  function choices(selector,field,group,key,onChange) {
    const buttons=pane.querySelectorAll(selector);
    const sync=()=>buttons.forEach(b=>b.setAttribute('aria-pressed',b.dataset[field]===ctx.state[group][key]));
    for(const b of buttons) b.onclick=()=>{ctx.patch(group,{[key]:b.dataset[field]},true);sync();onChange?.();};
    sync();
  }
  choices('[data-mode]','mode','Glass','MaterialMode');
  choices('[data-tone-choice]','toneChoice','Glass','Appearance');
  choices('[data-color]','color','Gesture','TrailColor');
  choices('[data-word-mode]','wordMode','Peek','WordPreviewMode');

  const hotkeyInput=$('#peek-hotkey');
  const hotkeyPresets=pane.querySelectorAll('[data-hotkey]');
  let recording=false;
  const syncHotkey=()=>{
    const cur=ctx.state.Peek.TriggerHotkey||'Space';
    hotkeyPresets.forEach(b=>b.setAttribute('aria-pressed',b.dataset.hotkey===cur.replace(/\s/g,'')));
    if(!recording) hotkeyInput.value=cur.replace(/\s*\+\s*/g,' + ');
  };
  hotkeyPresets.forEach(b=>b.onclick=()=>{
    ctx.patch('Peek',{TriggerHotkey:b.dataset.hotkey},true);
    syncHotkey();
  });
  const stopRec=(notify=true)=>{
    if(!recording) return;
    recording=false;
    if(notify) rpc('setRecordingHotkey',{active:false}).catch(()=>{});
    syncHotkey();
    hotkeyInput.blur();
  };
  hotkeyInput.onfocus=()=>{
    recording=true;
    hotkeyInput.value='请按组合键 · Esc 取消';
    rpc('setRecordingHotkey',{active:true}).catch(()=>stopRec(false));
  };
  hotkeyInput.onblur=()=>stopRec();
  signal.addEventListener('abort',()=>stopRec(),{once:true});
  hotkeyInput.onkeydown=e=>{
    e.stopPropagation();
    if(e.key==='Tab' && !e.ctrlKey && !e.altKey && !e.metaKey) return;
    e.preventDefault();
    if(e.repeat || /^(Control|Meta|Alt|Shift|AltGraph)$/.test(e.key)) return;
    if(e.key==='Escape' && !e.ctrlKey && !e.altKey && !e.metaKey) return stopRec();
    const key=formatHotkey(e);
    stopRec();
    ctx.patch('Peek',{TriggerHotkey:key},true);
    syncHotkey();
  };
  syncHotkey();

  for(const input of pane.querySelectorAll('[data-key]')){
    const {group,key,unit,inverse}=input.dataset;
    const slider=input.type==='range';
    const update=()=>{
      if(!slider) return;
      const val=input.valueAsNumber;
      input.nextElementSibling.textContent=(unit==='%'?Math.round(val*100):val)+unit;
      input.style.setProperty('--progress',100*(val-input.min)/(input.max-input.min)+'%');
    };
    input.oninput=()=>{
      update();
      const v=slider?input.valueAsNumber:input.checked;
      ctx.patch(group,{[key]:inverse==='true'?+(1-v).toFixed(2):v},!slider);
    };
    update();
  }
  function bindProcessChips(formSel,inputSel,chipsSel,key){
    const input=$(inputSel), box=$(chipsSel);
    function save(names){
      ctx.patch('Gesture',{[key]:names},true);
      render();
    }
    function render(){
      box.replaceChildren();
      for(const name of ctx.state.Gesture[key]){
        const b=document.createElement('button');
        b.innerHTML=esc(name)+icon('close',13);
        b.onclick=()=>save(ctx.state.Gesture[key].filter(n=>n!==name));
        box.append(b);
      }
    }
    $(formSel).onsubmit=e=>{
      e.preventDefault();
      const text=input.value.trim(), names=ctx.state.Gesture[key];
      if(!text || /[\\/:*?"<>|]/.test(text)) return ctx.toast('请输入进程文件名');
      if(!names.some(n=>n.toLowerCase()===text.toLowerCase())) save([...names,text]);
      input.value='';
    };
    render();
  }
  bindProcessChips('#fs-allow-form','#fs-process','#fs-allow-chips','FullScreenAllowProcesses');
  bindProcessChips('#exclude-form','#process','#exclude-chips','ExcludeProcesses');
  $('#open-recent-peek').onclick=()=>preview?ctx.toast('预览模式不弹出独立快览'):rpc('openQuickPeekRecent').catch(e=>ctx.toast(e.message));
  bindSearchSettings(ctx,signal);
  bindUpdateSettings(ctx,signal);
  const admin=$('#relaunch-admin');
  if(admin) admin.onclick=async()=>{
    if(preview) return ctx.toast('预览模式不执行提权重启');
    admin.disabled=true;
    try{
      if(!await ctx.flush()) return;
      const result=await rpc('relaunchAsAdmin');
      if(!result || !result.Ok) ctx.toast((result && result.ErrorMessage)||'以管理员身份重启失败');
    }catch(err){ ctx.toast(err.message); }
    finally{ admin.disabled=false; }
  };
  $('#scan').onclick=()=>ctx.geek();
  $('#bak').onclick=async()=>{ const path=await rpc('pickFile',{kind:'bak'});if(path) await ctx.geek(path); };
  $('#ink').onclick=()=>rightInk(ctx);
  $('#imp-rd').onclick=()=>legacySuite(ctx,'rightdesk','RightDesk');
  $('#imp-rp').onclick=()=>legacySuite(ctx,'rightpeek','RightPeek');
  async function folder(request) {
    const result=await request;
    if(!result?.Ok) ctx.toast(result?.ErrorMessage||'无法打开目录');
  }
  $('#data').onclick=()=>folder(rpc('openDataFolder'));
  $('#logs').onclick=()=>folder(rpc('openLogFolder'));
  $('#refresh').onclick=()=>rpc('refreshBackdrop');
  $('#quit').onclick=()=>ctx.confirm('退出 Lite2alls？','退出后将停止启动台、手势、快览与搜索。',async()=>{
    if(preview) return ctx.toast('预览模式不退出宿主');
    if(!await ctx.flush()) return false;
    rpc('quitApp').catch(()=>{});
  },'退出');
  const startup=$('#startup'), status=$('#startup-status');
  let info;
  ctx.conflictUpdate=()=>{
    if(signal.aborted) return;
    $('#conflicts').innerHTML=['RightInk','MouseInc','GeekDesk','RightDesk','RightPeek'].map(name=>{
      const running=ctx.conflicts.some(p=>p.toLowerCase().includes(name.toLowerCase()));
      return row(name,`<small class="status ${running?'warn':''}">${running?'运行中':'未运行'}</small>`,
        info?.[name]?'检测到启动项':'');
    }).join('');
  };
  function display(value) {
    if(signal.aborted) return;
    info=value;
    startup.checked=info.Enabled;
    startup.disabled=false;
    status.textContent=info.ErrorMessage || ('注册表'+(info.Registered?'已登记':'未登记')+' · Windows '+(info.DisabledByWindows?'已禁用':'未禁用'));
    ctx.conflictUpdate();
  }
  ctx.conflictUpdate();
  rpc('getStartupStatus').then(display).catch(err=>status.textContent=err.message);
  startup.onchange=async()=>{
    startup.disabled=true;
    const enabled=startup.checked;
    if(preview) { display({...info,Enabled:enabled,Registered:enabled});return; }
    try { display(await rpc('setStartupEnabled',{enabled})); }
    catch(err){ display(info);ctx.toast(err.message); }
  };
  $('#migrate').onclick=async()=>{
    const backup=await rpc('migrateOldStartup');
    ctx.toast(backup?'备份已保存到 '+backup:'未执行迁移（已取消或未找到公共快捷方式）');
    display(await rpc('getStartupStatus'));
  };
}

function bindSearchSettings(ctx,signal) {
  const {$}=ctx, roots=$('#search-roots'), status=$('#index-status');
  const open=$('#open-search'), rebuild=$('#reindex');
  $('#search-limit').onchange=e=>ctx.patch('Search',{MaxIndexedFiles:Number(e.target.value)},true);
  function renderRoots() {
    roots.replaceChildren();
    ctx.state.Search.CustomRoots.forEach((path,i)=>{
      const line=document.createElement('div');
      line.className='inline';
      line.innerHTML='<span class="filepath">'+esc(path)+'</span><button>移除</button>';
      line.lastChild.onclick=()=>saveRoots(ctx.state.Search.CustomRoots.filter((_,j)=>i!==j));
      roots.append(line);
    });
  }
  function saveRoots(CustomRoots){
    ctx.patch('Search',{CustomRoots},true);
    renderRoots();
  }
  renderRoots();
  $('#auto-roots').onclick=()=>saveRoots([]);
  $('#add-root').onclick=async()=>{
    const path=await rpc('pickFolder');
    if(!path || signal.aborted) return;
    const list=ctx.state.Search.CustomRoots;
    if(!list.some(p=>p.toLowerCase()===path.toLowerCase())) saveRoots([...list,path]);
  };
  $('#save-excludes').onclick=async()=>{
    const list=$('#excluded-dirs').value.split(/[,，;；\r\n]+/).map(n=>n.trim()).filter(Boolean);
    ctx.patch('Search',{ExcludeDirNames:list},true);
    if(await ctx.flush()) ctx.toast('已保存排除列表');
  };
  let timer;
  async function refresh(){
    clearTimeout(timer);
    if(signal.aborted) return;
    try {
      const s=await rpc('getSearchIndexStatus');
      if(signal.aborted) return;
      const phase=s.Scanning?'索引中':s.Truncated?'已达上限':'已索引';
      status.textContent=!s.Enabled?'已暂停':s.Error||phase+' '+s.FileCount.toLocaleString()+' 个文件 · '+s.FolderCount.toLocaleString()+' 个目录';
      rebuild.disabled=!s.Enabled||s.Scanning||preview;
      open.disabled=!s.Enabled||preview;
    } catch(e){ status.textContent=e.message; }
    if(!signal.aborted && !preview) timer=setTimeout(refresh,1600);
  }
  signal.addEventListener('abort',()=>clearTimeout(timer),{once:true});
  rebuild.onclick=async()=>{ if(await ctx.flush()){await rpc('rebuildSearchIndex');refresh();} };
  open.onclick=async()=>{ if(await ctx.flush()) await rpc('openQuickSearch'); };
  refresh();
}

function bindUpdateSettings(ctx,signal) {
  const {$}=ctx;
  const statusEl=$('#update-status'), checkBtn=$('#check-update'), applyBtn=$('#apply-update'), releaseBtn=$('#open-release');
  const progressBox=$('#update-progress'), progressBar=progressBox.firstChild, notesBox=$('#update-notes');
  const mirrorInput=$('#update-mirror'), saveMirrorBtn=$('#save-mirror');
  function renderStatus(s){
    if(signal.aborted||!s) return;
    const busy=s.Phase==='checking'||s.Phase==='downloading'||s.Phase==='verifying'||s.Phase==='applying';
    const available=s.Phase==='available';
    const showProgress=s.Phase==='downloading'||s.Phase==='verifying'||s.Phase==='applying';
    checkBtn.disabled=busy||preview;
    applyBtn.hidden=!available;
    applyBtn.disabled=busy||preview||s.WritableInstallDir===false;
    progressBox.hidden=!showProgress;
    if(showProgress) progressBar.style.width=Math.max(4,Math.min(100,s.Progress||0))+'%';
    if(available&&s.ReleaseNotes){
      notesBox.textContent=s.ReleaseNotes.trim();
      notesBox.hidden=false;
    }else if(!showProgress){
      notesBox.hidden=true;
    }
    let text=s.Message;
    if(!text){
      if(s.WritableInstallDir===false) text='当前程序目录无写入权限，可点击「发布页」手动更新';
      else if(s.LastCheckedUtc){
        const d=new Date(s.LastCheckedUtc);
        text=isNaN(d.getTime())?'点击检查是否有新版本':'上次检查：'+d.toLocaleString('zh-CN');
      }else text='点击检查是否有新版本';
    }
    statusEl.textContent=text;
    statusEl.className=s.Phase==='error'?'destructive':(available?'on':'');
  }
  ctx.updateStatusChange=renderStatus;
  rpc('getUpdateStatus').then(renderStatus).catch(err=>{ if(!signal.aborted) statusEl.textContent=err.message; });
  checkBtn.onclick=async()=>{
    if(preview) return ctx.toast('预览模式不联网检查更新');
    await ctx.flush();
    try{ renderStatus(await rpc('checkUpdate')); }
    catch(err){ if(!signal.aborted){ statusEl.textContent=err.message; ctx.toast(err.message); } }
  };
  applyBtn.onclick=async()=>{
    if(preview) return ctx.toast('预览模式不执行更新');
    if(!await ctx.flush()) return;
    try{ renderStatus(await rpc('applyUpdate')); }
    catch(err){ if(!signal.aborted){ statusEl.textContent=err.message; ctx.toast(err.message); } }
  };
  releaseBtn.onclick=()=>preview?ctx.toast('预览模式不打开外部页面'):rpc('openReleasePage').catch(err=>ctx.toast(err.message));
  saveMirrorBtn.onclick=async()=>{
    if(preview) return ctx.toast('预览模式不保存镜像设置');
    try{
      const saved=await rpc('saveUpdateSettings',{MirrorPrefix:mirrorInput.value.trim()});
      ctx.state.Update=saved;
      mirrorInput.value=saved.MirrorPrefix||'';
      ctx.toast(saved.MirrorPrefix?'已保存加速镜像':'已清空镜像，使用直连或系统代理');
    }catch(err){ ctx.toast(err.message); }
  };
}
