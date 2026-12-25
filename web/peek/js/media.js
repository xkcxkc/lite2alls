import { el, group, button, icon, size, date, extension, fileIcon, fileActions, segment, copy } from './ui.js';
import { reader } from './readers.js';

export function message(stage, title, detail, office = false) {
  stage.replaceChildren(group('center',group('card error',icon('warn'),el('h2','',title),
    el('p','muted',detail),fileActions(office))));
}

export function info({p,stage}) {
  const m = p.metadata, ext = extension(m);
  const type = ['ZIP','RAR','7Z','TAR','GZ','XZ','BZ2'].includes(ext) ? '压缩文件' :
    ({LNK:'Windows 快捷方式',URL:'Internet 快捷方式',EXE:'应用程序',DLL:'应用程序扩展',MSI:'安装程序包'})[ext] || '文件';
  const data = el('dl');
  for (const [key,value] of Object.entries({类型:ext+' · '+type,大小:size(m.Size),修改时间:date(m.ModifiedUtc),完整路径:m.FullPath})) {
    data.append(el('dt','',key),el('dd','',value));
  }
  stage.append(group('center',group('card info',fileIcon(m,p.icon),el('h2','',m.Name),data,fileActions(false,m.FullPath))));
}

export function media({stage,p,signal}) {
  const m = p.metadata;
  if (!p.token || p.url !== '/__file?token='+p.token) throw Error('文件地址无效');
  if (m.Kind === 'Pdf') {
    const frame = el('iframe');
    frame.title = m.Name;
    frame.src = p.url + '#view=Fit&navpanes=0&pagemode=none';
    stage.append(frame);
    return;
  }
  const audio = m.Kind === 'Audio';
  const player = el(audio ? 'audio' : 'video');
  player.controls = player.autoplay = true;
  player.preload = 'metadata';
  player.addEventListener('error',() => message(stage,'无法播放此文件','当前系统可能缺少所需的解码器。'),{signal});
  if (audio) {
    const card = group('card music',group('album',icon('note')),el('h2','',m.Name.replace(/\.[^.]+$/,'')),
      el('p','muted',extension(m)+' · '+size(m.Size)),player);
    stage.append(group('center',card));
  } else stage.append(player);
  player.src = p.url;
  signal.addEventListener('abort',() => {
    player.pause();
    player.removeAttribute('src');
    player.load();
  });
}

export async function imageView({stage,p,tools,meta,signal}) {
  const img = el('img');
  img.draggable = false;
  img.alt = p.metadata.Name;
  const viewport = group('viewport',img);
  const badge = el('output','float zoom');
  const grid = button('透明棋盘格','grid',() => {
    grid.ariaPressed = String(viewport.classList.toggle('checker'));
  });
  grid.className = 'gridButton';
  if (/^\.(png|gif|webp|svg|ico|avif)$/i.test(p.metadata.Extension)) viewport.classList.add('checker');
  grid.ariaPressed = String(viewport.classList.contains('checker'));
  stage.append(viewport,badge,grid);
  if (!p.token || p.url !== '/__file?token='+p.token) throw Error('图片地址无效');
  img.src = p.url;
  await img.decode();
  if (signal.aborted) return;
  const w = img.naturalWidth, h = img.naturalHeight;
  meta.textContent = extension(p.metadata)+' · '+w+'×'+h+' · '+size(p.metadata.Size);
  let z = 1, x = 0, y = 0, angle = 0, fitted = true, drag;
  const dimensions = () => angle % 180 ? [h,w] : [w,h];
  function draw() {
    const [a,b] = dimensions();
    const limit = (v,max) => Math.max(-max,Math.min(max,v));
    x = limit(x,Math.max(0,(a*z+viewport.clientWidth)/2-40));
    y = limit(y,Math.max(0,(b*z+viewport.clientHeight)/2-40));
    img.style.transform = 'translate(-50%,-50%) translate('+x+'px,'+y+'px) rotate('+angle+'deg) scale('+z+')';
    badge.textContent = Math.round(z*100)+'%';
  }
  function fit() {
    const [a,b] = dimensions();
    fitted = true;
    z = Math.min(1,viewport.clientWidth/a,viewport.clientHeight/b);
    x = y = 0;
    draw();
  }
  function zoom(target, cx=0, cy=0) {
    fitted = false;
    const next = Math.max(.25,Math.min(6,target));
    x = cx+(x-cx)*next/z;
    y = cy+(y-cy)*next/z;
    z = next;
    draw();
  }
  function actual() { x = y = 0; zoom(1); }
  tools.append(group('cluster',button('缩小','minus',() => zoom(z/1.2)),
    button('实际大小','',actual,'100%'),button('放大','plus',() => zoom(z*1.2)),
    button('适应窗口','fit',fit,'适应'),button('顺时针旋转','rotate',() => {
      angle += 90;
      if (fitted) fit();
      else { [x,y] = [-y,x]; draw(); }
    })));
  viewport.onwheel = e => {
    e.preventDefault();
    const r = viewport.getBoundingClientRect();
    zoom(z*Math.exp(-e.deltaY*.0018),e.clientX-r.x-r.width/2,e.clientY-r.y-r.height/2);
  };
  viewport.ondblclick = () => fitted ? actual() : fit();
  viewport.onpointerdown = e => {
    if (e.button || !e.isPrimary) return;
    viewport.setPointerCapture(e.pointerId);
    drag = [e.clientX-x,e.clientY-y];
  };
  viewport.onpointermove = e => {
    if (!drag || !viewport.hasPointerCapture(e.pointerId)) return;
    x = e.clientX-drag[0]; y = e.clientY-drag[1];
    draw();
  };
  viewport.onlostpointercapture = () => { drag = null; };
  const observer = new ResizeObserver(() => fitted ? fit() : draw());
  observer.observe(viewport);
  signal.addEventListener('abort',() => observer.disconnect());
  fit();
}

export async function cadView(view) {
  const {p,stage,tools,meta,signal} = view;
  const m = p.metadata, cad = p.cad;
  const isDxf = cad?.Format === 'DXF';
  if (!cad || !cad.HasPreview) {
    const data = el('dl');
    const items = {
      类型: (cad?.Format || extension(m)) + (cad?.Version ? ' · ' + cad.Version : ''),
      大小: size(m.Size),
      修改时间: date(m.ModifiedUtc),
      说明: cad?.Notice || '未检测到内嵌缩略图',
      完整路径: m.FullPath
    };
    for (const [k,v] of Object.entries(items)) data.append(el('dt','',k),el('dd','',v));
    meta.textContent = (cad?.Format || 'CAD') + (cad?.Version ? ' · ' + cad.Version : '');
    stage.append(group('center',group('card info',fileIcon(m,p.icon),el('h2','',m.Name),data,fileActions(false,m.FullPath))));
    return;
  }

  meta.textContent = isDxf
    ? 'DXF · ' + cad.EntityCount + ' 图元 · ' + cad.LayerCount + ' 图层'
    : 'DWG · ' + (cad.Version || 'CAD') + (cad.Width ? ' · ' + cad.Width + '×' + cad.Height : '');

  let mode = 'draw';
  let darkBg = isDxf;
  const hasSource = isDxf && !!p.text && !p.text.IsBinary;

  function renderDraw() {
    tools.replaceChildren();
    if (hasSource) {
      const seg = segment({draw:'图纸',source:'源码'},'draw',k => {
        if (k === mode) return;
        mode = k;
        if (mode === 'source') renderSource();
        else renderDraw();
      });
      tools.append(seg,button('复制','copy',() => copy(p.text.Text),'复制'));
    }

    let mediaEl;
    if (isDxf && cad.SvgMarkup) {
      const box = el('div','cad-svg-box');
      box.innerHTML = cad.SvgMarkup;
      mediaEl = box.firstElementChild;
      mediaEl.setAttribute('width', String(cad.Width || 1200));
      mediaEl.setAttribute('height', String(cad.Height || 800));
    } else {
      const img = el('img');
      img.draggable = false;
      img.alt = m.Name;
      img.src = cad.ImageDataUrl;
      mediaEl = img;
    }

    const viewport = group('viewport cad-viewport ' + (darkBg ? 'cad-dark' : 'cad-light'), mediaEl);
    const badge = el('output','float zoom');
    stage.replaceChildren(viewport, badge);

    const w = cad.Width || 1000, h = cad.Height || 750;
    let z = 1, x = 0, y = 0, angle = 0, fitted = true, drag;
    const dimensions = () => angle % 180 ? [h,w] : [w,h];
    function draw() {
      const [a,b] = dimensions();
      const limit = (v,max) => Math.max(-max,Math.min(max,v));
      x = limit(x,Math.max(0,(a*z+viewport.clientWidth)/2-40));
      y = limit(y,Math.max(0,(b*z+viewport.clientHeight)/2-40));
      mediaEl.style.transform = 'translate(-50%,-50%) translate('+x+'px,'+y+'px) rotate('+angle+'deg) scale('+z+')';
      badge.textContent = Math.round(z*100)+'%';
    }
    function fit() {
      const [a,b] = dimensions();
      fitted = true;
      const vw = Math.max(100, viewport.clientWidth - 28);
      const vh = Math.max(100, viewport.clientHeight - 28);
      z = Math.min(4, Math.max(0.05, Math.min(vw/a, vh/b)));
      x = y = 0;
      draw();
    }
    function zoom(target, cx=0, cy=0) {
      fitted = false;
      const next = Math.max(0.05, Math.min(12, target));
      x = cx + (x-cx)*next/z;
      y = cy + (y-cy)*next/z;
      z = next;
      draw();
    }
    const bgToggle = button('切换图纸底色',null,() => {
      darkBg = !darkBg;
      viewport.classList.toggle('cad-dark', darkBg);
      viewport.classList.toggle('cad-light', !darkBg);
      bgToggle.textContent = darkBg ? '浅底' : '深底';
    }, darkBg ? '浅底' : '深底');
    bgToggle.className = 'cad-bg-toggle';
    tools.append(bgToggle, group('cluster',
      button('缩小','minus',() => zoom(z/1.2)),
      button('适应窗口','fit',fit,'适应'),
      button('放大','plus',() => zoom(z*1.2)),
      button('顺时针旋转','rotate',() => {
        angle += 90;
        if (fitted) fit(); else { [x,y] = [-y,x]; draw(); }
      })));

    viewport.onwheel = e => {
      e.preventDefault();
      const r = viewport.getBoundingClientRect();
      zoom(z*Math.exp(-e.deltaY*.0018), e.clientX-r.x-r.width/2, e.clientY-r.y-r.height/2);
    };
    viewport.ondblclick = () => fitted ? zoom(1) : fit();
    viewport.onpointerdown = e => {
      if (e.button || !e.isPrimary) return;
      viewport.setPointerCapture(e.pointerId);
      drag = [e.clientX-x, e.clientY-y];
    };
    viewport.onpointermove = e => {
      if (!drag || !viewport.hasPointerCapture(e.pointerId)) return;
      x = e.clientX-drag[0]; y = e.clientY-drag[1];
      draw();
    };
    viewport.onlostpointercapture = () => { drag = null; };
    const observer = new ResizeObserver(() => fitted ? fit() : draw());
    observer.observe(viewport);
    signal.addEventListener('abort',() => observer.disconnect());
    if (!isDxf && mediaEl.decode) mediaEl.decode().catch(() => {});
    fit();
  }

  function renderSource() {
    tools.replaceChildren();
    const seg = segment({draw:'图纸',source:'源码'},'source',k => {
      if (k === mode) return;
      mode = k;
      if (mode === 'draw') renderDraw();
      else renderSource();
    });
    tools.append(seg);
    reader({p,stage,tools,meta,signal,settings:view.settings});
  }

  renderDraw();
}
