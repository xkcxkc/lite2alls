import { rpc, preview } from './bridge.js';
import { icon, esc, badge } from './icons.js';

const actions = {ToggleLauncher:'唤起启动台',ToggleQuickSearch:'全局快速搜索',QuickPeekSelected:'快览选中文件',LaunchApp:'启动软件',Shortcut:'快捷键',OpenSettings:'打开设置'};
let uid=0;
function trace(data,w=44,h=44,live=false) {
  if(!data?.length) return '';
  const points=[];
  let x0=Infinity,x1=-Infinity,y0=Infinity,y1=-Infinity;
  for(let i=0;i<data.length;i+=2){
    const x=data[i],y=data[i+1];
    x0=Math.min(x0,x);x1=Math.max(x1,x);y0=Math.min(y0,y);y1=Math.max(y1,y);
    points.push([x,y]);
  }
  const small=w===44, pad=small?10:35;
  const scale=Math.max(.01,Math.min((w-2*pad)/(x1-x0||1),(h-2*pad)/(y1-y0||1)));
  const line=live?points:points.map(([x,y])=>[(x-(x0+x1)/2)*scale+w/2,(y-(y0+y1)/2)*scale+h/2]);
  let path='M'+line[0];
  for(let i=1;i<line.length;i++) {
    const a=line[i-1],b=line[i],c=line[i+1]||b;
    path+=' Q'+a+' '+[(a[0]+b[0])/2,(a[1]+b[1])/2];
    if(i===line.length-1) path+=' L'+c;
  }
  const id='ink'+(++uid);
  const last=line.at(-1), prev=line.at(-2)||last;
  const angle=Math.atan2(last[1]-prev[1],last[0]-prev[0])*180/Math.PI;
  return `<svg viewBox="0 0 ${w} ${h}" width="100%" height="100%" aria-hidden="true">
    <defs><linearGradient id="${id}" gradientUnits="userSpaceOnUse" x2="${w}" y2="${h}">
      <stop stop-color="#ffb340"/><stop offset="1" stop-color="#f36a22"/></linearGradient></defs>
    <g stroke="url(#${id})" stroke-width="${small?2.6:4}" stroke-linejoin="round" stroke-linecap="round" fill="none">
      <path d="${path}"/><circle cx="${line[0][0]}" cy="${line[0][1]}" r="${small?1.6:3}" fill="#ffb244"/>
    </g>
    ${line.length>1?`<path transform="translate(${last}) rotate(${angle}) scale(${small?1:1.55})" fill="#f57a23" d="M3 0-5-4.5-4 0-5 4.5Z"/>`:''}
  </svg>`;
}
function shortcut(e) {
  const names={Escape:'Esc',Backspace:'Back',' ':'Space',ArrowUp:'Up',ArrowLeft:'Left',ArrowDown:'Down',ArrowRight:'Right',
    '+':'Oemplus','=':'Oemplus','-':'OemMinus',',':'Oemcomma','.':'OemPeriod','/':'OemQuestion','[':'OemOpenBrackets',']':'OemCloseBrackets'};
  const key=/^Digit/.test(e.code)?'D'+e.code.slice(-1):/^Key/.test(e.code)?e.code.slice(-1):names[e.key]||e.key;
  return [e.ctrlKey&&'Ctrl',e.shiftKey&&'Shift',e.altKey&&'Alt',e.metaKey&&'Win',key].filter(Boolean).join('+');
}

export function gestureView(ctx) {
  const {rail,toolbar,content,$,signal}=ctx;
  const g=ctx.state.Gesture;
  const apps=ctx.state.Launcher.Categories.flatMap(c=>c.Items);
  let scope=ctx.scope||'all', current=g.Rules.find(r=>r.Id===ctx.ruleId)||g.Rules[0];
  let drawn, sequence=0, observer, recording=false;
  toolbar.innerHTML=`<h1>手势工坊</h1><span class="subtitle">RightInc</span><div class="spacer"></div>
    <small class="status ${g.Enabled?'on':''}">${g.Enabled?'引擎已启用':'引擎已暂停'}</small>`;
  rail.innerHTML=`<button class="new-rule">${icon('plus')}新建手势</button>
    <div class="segment scopes"><button data-scope="all">全部</button><button data-scope="global">全局</button><button data-scope="local">应用专属</button></div>
    <div class="rules scroll"></div>`;
  const rules=$('.rules');
  const template=sign=>g.Templates.find(t=>t.Sign===sign)?.Data;
  function list(){
    for(const b of rail.querySelectorAll('[data-scope]')){
      b.setAttribute('aria-pressed',scope===b.dataset.scope);
      b.onclick=()=>{ scope=ctx.scope=b.dataset.scope;list(); };
    }
    rules.replaceChildren();
    for(const rule of g.Rules) {
      if(scope!=='all' && (scope==='global')!==(rule.App==='*')) continue;
      const b=document.createElement('button');
      b.className='rule';
      b.setAttribute('aria-pressed',current===rule);
      b.innerHTML=`<span class="mini">${trace(template(rule.Sign))}</span>
        <span><strong>${esc(rule.Name||rule.Sign)}</strong><span class="tags"><small>${rule.App==='*'?'全局':esc(rule.App)}</small><small>${actions[rule.ActionType]||'快捷键'}</small></span></span>`;
      b.onclick=()=>{ current=rule;ctx.ruleId=rule.Id;edit();list(); };
      rules.append(b);
    }
    if(!rules.childElementCount) rules.innerHTML='<p>暂无匹配的手势</p>';
    rules.querySelector('[aria-pressed=true]')?.scrollIntoView({block:'nearest'});
  }
  $('.new-rule').onclick=()=>{current=null;edit();list();$('#rule-name').focus();};
  signal.addEventListener('abort',()=>{sequence++;observer?.disconnect();});
  function edit(){
    sequence++;
    observer?.disconnect();
    drawn=null;
    recording=false;
    const rule=current || {App:'*',ActionType:'ToggleLauncher'};
    content.innerHTML=`<div class="studio scroll">
      <div class="board"><div class="ink"></div><span class="board-label">轨迹测试</span><output hidden></output>
      <small>按住左键或右键绘制，松开测试</small><button class="round" title="还原轨迹">${icon('refresh',16)}</button></div>
      <form id="rule-form">
      <div class="fields"><label>手势名称<input id="rule-name" name="Name" value="${esc(rule.Name)}" placeholder="例如 复制" required></label>
      <label>适用程序<input name="App" value="${esc(rule.App)}" placeholder="* 或 Chrome.exe"></label>
      <label>手势代号<input name="Sign" value="${esc(rule.Sign)}" placeholder="Sign" required></label></div>
      <div class="action-row"><label>执行动作<select name="ActionType">${Object.entries(actions).map(([k,v])=>`<option value="${k}" ${rule.ActionType===k?'selected':''}>${v}</option>`).join('')}</select></label>
      <div id="binding"></div></div>
      <footer>${current?`<button type="button" class="destructive">${icon('trash',15)}删除</button>`:''}
      <span class="spacer"></span><button type="submit" class="primary">保存手势</button></footer>
      </form></div>`;
    const board=$('.board'), ink=$('.ink'), result=board.querySelector('output');
    const form=$('#rule-form'), f=form.elements;
    const redraw=()=>{
      const data=drawn||template(f.Sign.value.trim());
      ink.innerHTML=data?trace(data,ink.clientWidth,ink.clientHeight,!!drawn):'<span>在这里绘制新手势</span>';
    };
    observer=new ResizeObserver(redraw);
    observer.observe(ink);
    f.Sign.oninput=redraw;
    board.querySelector('button').onclick=()=>{sequence++;drawn=null;result.hidden=true;redraw();};
    let pointer=null, before;
    function append(e) {
      const r=board.getBoundingClientRect(),x=e.clientX-r.left,y=e.clientY-r.top;
      if(drawn.length && Math.hypot(x-drawn.at(-2),y-drawn.at(-1))<1.6) return;
      drawn.push(x,y);
      redraw();
    }
    board.onpointerdown=e=>{
      if(pointer!==null || ![0,2].includes(e.button) || e.target.closest('button')) return;
      e.preventDefault();
      sequence++;
      result.hidden=true;
      board.setPointerCapture(pointer=e.pointerId);
      before=drawn;
      drawn=[];
      append(e);
    };
    board.onpointermove=e=>{ if(pointer===e.pointerId) append(e); };
    board.onpointercancel=board.onlostpointercapture=e=>{
      if(pointer===e.pointerId){ pointer=null;drawn=before;redraw(); }
    };
    board.onpointerup=async e=>{
      if(pointer!==e.pointerId) return;
      pointer=null;
      append(e);
      if(drawn.length<4){drawn=before;redraw();return;}
      const token=++sequence;
      const m=await rpc('testGestureStroke',{points:drawn,app:f.App.value.trim()||'*'});
      if(token!==sequence) return;
      result.hidden=false;
      result.textContent=`${m.Rule?.Name||m.Rule?.Sign||'未命中'} · 得分 ${m.BestScore.toFixed(3)} / 阈值 ${m.Threshold.toFixed(3)}`;
    };
    function bind() {
      const box=$('#binding');
      recording=false;
      box.replaceChildren();
      if(f.ActionType.value==='LaunchApp'){
        const selected=rule.ActionType==='LaunchApp' ? apps.find(a=>a.Id===(rule.AppEntryId||rule.ActionValue)) : apps[0];
        box.innerHTML=`<label>目标应用<select name="AppEntryId" required>${apps.map(a=>`<option value="${esc(a.Id)}" ${a===selected?'selected':''}>${badge(a)}${esc(a.Name)}</option>`).join('')}</select></label>`;
        if(!apps.length) box.innerHTML='<small>请先在启动台添加应用</small>';
        else {
          const select=f.AppEntryId;
          if(!selected) select.prepend(new Option('原应用已移除，请重新选择','',true,true));
          select.insertAdjacentHTML('afterbegin','<button type="button"><selectedcontent></selectedcontent></button>');
        }
      }
      if(f.ActionType.value==='Shortcut'){
        box.innerHTML=`<label>快捷键或 Chrome 消息<div class="inline"><input name="ActionValue" required value="${esc(rule.ActionType==='Shortcut'?rule.ActionValue:'')}" placeholder="Ctrl+C 或 274 40022"><button type="button">录制</button></div></label>`;
        const btn=box.querySelector('button'), input=f.ActionValue;
        const stop=()=>{recording=false;btn.textContent='录制';};
        btn.onclick=()=>{input.focus();recording=true;btn.textContent='按下组合键';};
        input.onblur=stop;
        input.onkeydown=e=>{
          if(!recording) return;
          e.preventDefault();
          e.stopPropagation();
          if(['Control','Shift','Alt','Meta'].includes(e.key)) return;
          input.value=shortcut(e);
          stop();
        };
      }
    }
    bind();
    f.ActionType.onchange=bind;
    if(current) form.querySelector('.destructive').onclick=()=>{
      const ruleId=rule.Id;
      ctx.confirm('删除手势？','将移除「'+rule.Name+'」的动作绑定，其他程序的规则不受影响。',async()=>{
        if(!preview) await rpc('deleteGestureRule',{ruleId});
        else {g.Rules.splice(g.Rules.indexOf(rule),1);ctx.redraw();}
      });
    };
    form.onsubmit=async e=>{
      e.preventDefault();
      const next=Object.fromEntries([...new FormData(form)].map(([k,v])=>[k,v.trim()]));
      if(current) next.Id=rule.Id;
      next.App ||= '*';
      if(!next.Name||!next.Sign) return ctx.toast('请填写名称和代号');
      if(next.ActionType==='LaunchApp'&&!next.AppEntryId) return ctx.toast('请选择目标应用');
      if(!drawn&&!template(next.Sign)) return ctx.toast('请先绘制手势轨迹');
      if(g.Rules.some(r=>r!==rule && r.Sign===next.Sign && r.App.toLowerCase()===next.App.toLowerCase()))
        return ctx.toast('同一程序已有该手势代号');
      const points=drawn?.slice();
      const save=async()=>{
        if(!preview){
          const saved=await rpc('saveGestureRule',points?{rule:next,points}:{rule:next});
          ctx.ruleId=saved.Id;
          await ctx.loadState();
        } else {
          next.Id ||= crypto.randomUUID();
          ctx.ruleId=next.Id;
          g.Rules=g.Rules.filter(r=>r!==rule).concat(next);
          if(points) g.Templates=g.Templates.filter(t=>t.Sign!==next.Sign).concat({Sign:next.Sign,Data:points});
        }
        ctx.redraw();
        ctx.toast(preview?'预览已更新':'已保存手势');
      };
      if(points && g.Rules.some(r=>r!==rule && r.Sign===next.Sign))
        ctx.confirm('更新共享轨迹？','其他使用代号 '+next.Sign+' 的手势也会采用这条轨迹。',save,'更新',false);
      else await save();
    };
  }
  list();
  edit();
}
