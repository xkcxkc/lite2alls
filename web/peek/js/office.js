import { call } from './bridge.js';
import { group, el } from './ui.js';
import { message } from './media.js';

export function officeView({stage,signal}, blocked) {
  let failed = false, frame = 0, revision = 0, retries = 0, retry;
  stage.append(group('center',group('loading',el('i','spinner'),el('p','','正在通过本机 Office 渲染原样预览…'))));
  function send(visible) {
    // 宿主做 DPI 和屏幕坐标转换，此处保留 CSS 像素的原始偏移和小数。
    const {x,y,width,height} = stage.getBoundingClientRect();
    return call('updateOfficeRect',{x,y,width,height,visible});
  }
  function fail(result) {
    if (failed || signal.aborted) return;
    failed = true;
    send(false).catch(() => {});
    message(stage,'Office 原样预览不可用',[result?.ErrorCode,result?.ErrorMessage || result?.message || '本机未提供可用的预览处理程序。'].filter(Boolean).join(' · '),true);
  }
  function schedule() {
    if (failed || frame || signal.aborted) return;
    frame = requestAnimationFrame(async () => {
      frame = 0;
      if (signal.aborted || failed) return;
      const id = ++revision;
      const visible = !blocked() && !document.hidden && stage.clientWidth > 0 && stage.clientHeight > 0;
      try {
        const result = await send(visible);
        if (id !== revision || signal.aborted || blocked() || !visible) return;
        clearTimeout(retry);
        if (result?.Ok === false) fail(result);
        else if (result?.Ok) retries = 0;
        else if (retries++ < 5) retry = setTimeout(schedule,250*retries);
        else fail({ErrorMessage:'等待本机 Office 预览处理程序响应超时。'});
      } catch (e) {
        if (visible && id === revision && !blocked() && e.name !== 'AbortError') fail(e);
      }
    });
  }
  const observer = new ResizeObserver(schedule);
  observer.observe(stage);
  for (const target of [window,window.visualViewport].filter(Boolean)) {
    target.addEventListener('resize',schedule,{signal});
    target.addEventListener('scroll',schedule,{signal,capture:true});
  }
  document.addEventListener('visibilitychange',schedule,{signal});
  let previous = '';
  const timer = setInterval(() => {
    const position = [screenX,screenY,devicePixelRatio].join();
    if (position !== previous) { previous = position; schedule(); }
  },250);
  signal.addEventListener('abort',() => {
    clearInterval(timer);
    clearTimeout(retry);
    observer.disconnect();
    cancelAnimationFrame(frame);
  });
  schedule();
  return {schedule,fail};
}
