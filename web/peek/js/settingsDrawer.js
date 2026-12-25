import { call } from './bridge.js';
import { $, el, icon, group, button, segment, toast } from './ui.js';

const special = {
  ' ':'Space',ArrowUp:'Up',ArrowDown:'Down',ArrowRight:'Right',ArrowLeft:'Left',
  CapsLock:'CapsLock',ScrollLock:'Scroll',PrintScreen:'PrintScreen',ContextMenu:'Apps',
  Backquote:'Oemtilde',Minus:'OemMinus',Equal:'Oemplus',BracketLeft:'OemOpenBrackets',
  BracketRight:'OemCloseBrackets',Backslash:'OemPipe',Semicolon:'OemSemicolon',
  Quote:'OemQuotes',Comma:'Oemcomma',Period:'OemPeriod',Slash:'OemQuestion',
  NumpadMultiply:'Multiply',NumpadAdd:'Add',NumpadSubtract:'Subtract',NumpadDivide:'Divide',
  NumpadDecimal:'Decimal',NumpadEnter:'Enter',AudioVolumeUp:'VolumeUp',AudioVolumeDown:'VolumeDown',
  AudioVolumeMute:'VolumeMute',MediaTrackNext:'MediaNextTrack',MediaTrackPrevious:'MediaPreviousTrack'
};
function hotkey(e) {
  const key = special[e.code] || special[e.key] || e.code.match(/^Key([A-Z])$/)?.[1] ||
    e.code.match(/^Digit(\d)$/)?.[1] || e.code.replace('Numpad','NumPad') || e.key;
  return [e.ctrlKey && 'Ctrl',e.altKey && 'Alt',e.shiftKey && 'Shift',e.metaKey && 'Win',key].filter(Boolean).join('+');
}

export function settingsDrawer({toggle,apply,update}) {
  const drawer = $('drawer');
  const body = group('settingsBody');
  const controls = new Map();
  let settings, recording = false, screenshot = false, startupVersion = 0;
  drawer.append(group('drawerTitle',icon('settings'),el('h2','','设置'),button('关闭设置','close',() => toggle(false))),body);
  function section(title) { body.append(el('h3','',title)); }
  function row(label,node) { body.append(group('setting',el('span','',label),node)); }
  async function save(patch) {
    try { update(await call('saveSettings',patch)); }
    catch (e) { sync(settings); toast(e); }
  }
  function switcher(label,key) {
    const input = el('input','switch');
    input.type = 'checkbox';
    input.ariaLabel = label;
    row(label,input);
    if (key) {
      controls.set(key,v => { input.checked = v; });
      input.onchange = () => save({[key]:input.checked});
    }
    return input;
  }
  section('快览与快捷键');
  switcher('启用快览','Enabled');
  const presets = segment({Space:'纯空格 Space','Ctrl+Space':'Ctrl + Space','Alt+Space':'Alt + Space'},'',key => save({TriggerHotkey:key}));
  presets.classList.add('presets');
  body.append(presets);
  const record = el('input','record');
  record.readOnly = true;
  record.ariaLabel = '录制自定义快捷键';
  record.title = '点击录制，按 Esc 取消';
  row('自定义快捷键',record);
  function syncKey(value) {
    presets.select(value.replace(/\s/g,''));
    if (!recording) record.value = value.replace(/\s*\+\s*/g,' + ');
  }
  controls.set('TriggerHotkey',syncKey);
  function stop(notify = true) {
    if (!recording) return;
    recording = false;
    if (notify) call('setRecordingHotkey',{active:false}).catch(toast);
    syncKey(settings.TriggerHotkey);
    record.blur();
  }
  record.onfocus = () => {
    recording = true;
    record.value = '请按组合键 · Esc 取消';
    call('setRecordingHotkey',{active:true}).catch(e => { stop(); toast(e); });
  };
  record.onblur = () => stop();
  window.addEventListener('blur',() => stop());
  record.onkeydown = e => {
    e.stopPropagation();
    if (e.key === 'Tab' && !e.ctrlKey && !e.altKey && !e.metaKey) return;
    e.preventDefault();
    if (e.repeat || /^(Control|Meta|Alt|Shift|AltGraph)$/.test(e.key)) return;
    if (e.key === 'Escape' && !e.ctrlKey && !e.altKey && !e.metaKey) return stop();
    const key = hotkey(e);
    stop();
    record.value = key;
    save({TriggerHotkey:key});
  };

  section('预览行为');
  const mode = segment({fast:'极速玻璃阅读',office:'Office 原样预览'},'',value => save({WordPreviewMode:value}));
  row('Word 默认模式',mode);
  controls.set('WordPreviewMode',mode.select);
  switcher('按内容自动调整窗口大小','AutoSizeByContent');
  switcher('HTML 默认渲染预览','HtmlDefaultRendered');
  switcher('方向键切换上下文件','EnableArrowNavigation');
  switcher('失焦自动关闭','CloseOnBlur');
  switcher('默认置顶','PinByDefault');

  section('外观与玻璃材质');
  const materials = segment({liquid:'Liquid Glass',frosted:'Frosted'},'',v => save({Glass:{MaterialMode:v}}));
  materials.className = 'materials';
  for (const b of materials.children) b.prepend(group('swatch',icon('eye')));
  body.append(materials);
  const tone = segment({auto:'自动自适应',dark:'深邃玻璃',light:'亮透玻璃'},'',v => save({Glass:{Appearance:v}}));
  tone.classList.add('presets');
  body.append(tone);
  const sliders = new Map();
  for (const [key,label] of Object.entries({BlurRadius:'模糊强度',RefractionStrength:'折射强度',DispersionStrength:'色散程度',TintOpacity:'玻璃通透度'})) {
    const input = el('input');
    input.type = 'range';
    input.ariaLabel = label;
    input.max = key === 'BlurRadius' ? 256 : 100;
    const output = el('output');
    row(label,group('slider',input,output));
    function paint() {
      output.textContent = input.value + (key === 'BlurRadius' ? ' px' : '%');
      input.style.setProperty('--fill',input.value/input.max*100+'%');
    }
    function value() {
      const v = input.valueAsNumber;
      return key === 'BlurRadius' ? v : (key === 'TintOpacity' ? 100-v : v)/100;
    }
    input.oninput = () => { paint(); apply({...settings.Glass,[key]:value()}); };
    input.onchange = () => save({Glass:{[key]:value()}});
    sliders.set(key,v => {
      input.value = key === 'BlurRadius' ? v : Math.round((key === 'TintOpacity' ? 1-v : v)*100);
      paint();
    });
  }
  section('系统与自启');
  const startup = switcher('开机自启');
  const status = el('p','muted');
  body.append(status);
  function showStartup(s) {
    if (!s) return;
    startup.checked = s.enabled;
    startup.disabled = screenshot;
    status.textContent = (s.registered ? '注册表已登记' : '注册表未登记')+
      (s.disabled ? ' · Windows 已禁用，请在「启动应用」中恢复' : s.enabled ? ' · 已生效' : ' · 未启用');
    status.title = s.command || '';
  }
  startup.onchange = async () => {
    const id = ++startupVersion;
    startup.disabled = true;
    const enabled = startup.checked;
    startup.checked = !enabled;
    try {
      const s = await call('setStartupEnabled',{enabled});
      if (id === startupVersion) showStartup(s);
    } catch (e) { toast(e); }
    finally { startup.disabled = screenshot; }
  };
  const openFull = button('打开 Lite2alls 完整设置','settings',() => call('openMainSettings'),'打开 Lite2alls 完整设置');
  const quit = button('退出 Lite2alls',null,() => call('quitApp'),'退出 Lite2alls');
  quit.className = 'danger';
  body.append(group('footer',openFull,button('打开日志目录','folder',() => call('openLogFolder'),'打开日志目录')),
    group('footer',quit),
    el('p','version','Lite2alls · 快览模块'));
  function sync(value) {
    settings = value;
    for (const [key,set] of controls) set(value[key]);
    materials.select(value.Glass.MaterialMode);
    tone.select(value.Glass.Appearance);
    for (const [key,set] of sliders) set(value.Glass[key]);
    apply(value.Glass);
  }
  return {
    sync,
    initialize(state) {
      screenshot = state.preview;
      showStartup(state.startup);
      sync(state.settings);
    },
    display(open,hidden) {
      if (!open) stop(!hidden);
      drawer.inert = !open;
      $('window').classList.toggle('settingsOpen',open);
      $('stage').inert = $('bar').inert = open;
      if (open) {
        body.scrollTop = 0;
        drawer.querySelector('button').focus({preventScroll:true});
        const id = ++startupVersion;
        call('getStartupStatus').then(s => { if (id === startupVersion) showStartup(s); }).catch(toast);
      }
    }
  };
}
