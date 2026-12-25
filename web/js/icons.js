export const esc = value => String(value ?? '').replace(/[&<>"']/g, c =>
  ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'})[c]);

const paths = {
  grid:'M4 3h5q1 0 1 1v5q0 1-1 1H4q-1 0-1-1V4q0-1 1-1Zm11 0h5q1 0 1 1v5q0 1-1 1h-5q-1 0-1-1V4q0-1 1-1ZM4 14h5q1 0 1 1v5q0 1-1 1H4q-1 0-1-1v-5q0-1 1-1Zm11 0h5q1 0 1 1v5q0 1-1 1h-5q-1 0-1-1v-5q0-1 1-1Z',
  gesture:'M3 16C5 9 10 1 13 4S7 19 10 20s5-10 7-8 0 6 4 3',
  settings:'M10 2h4l.7 2.5 2 .9 2.4-1.1 2.1 3.5-1.9 2V13l2 2-2 3.5-2.6-.7-2 1.1L14 22h-4l-.9-3-2-1-2.4.7-2-3.5 1.8-2v-3l-1.8-2L5 4.6l2.2 1 2-.9ZM16 12a4 4 0 1 0-8 0 4 4 0 1 0 8 0Z',
  system:'M5 4h14q2 0 2 2v9q0 2-2 2H5q-2 0-2-2V6q0-2 2-2ZM12 17v3m-4 0h8',
  tool:'M21 7a6 6 0 0 1-7.8 7.5l-6.5 6.2a2.5 2.5 0 0 1-3.4-3.5l6.3-6.4A6 6 0 0 1 17 3l-4 4 4 4Z',
  chat:'M20 15a8 8 0 1 0-15-1L3 20l6-1.5A8 8 0 0 0 20 15ZM8 11h.1m3.8 0h.1m4 0h.1',
  code:'m7 7-5 5 5 5m10-10 5 5-5 5m-3-14-4 18',
  office:'M9 7V5q0-2 2-2h2q2 0 2 2v2M4 7h16q2 0 2 2v9q0 2-2 2H4q-2 0-2-2V9q0-2 2-2Zm-2 5q10 3 20 0m-10 1v2',
  media:'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM10 8l6 4-6 4Z',
  game:'M8 6h8q4 0 5 6t-1 7q-2 1-5-3H9q-3 4-5 3t-1-7q1-6 5-6Zm-2 5h4m-2-2v4m7-2h.1m2.5 2h.1',
  folder:'M3 6q0-2 2-2h5l2 3h7q2 0 2 2v9q0 2-2 2H5q-2 0-2-2Z',
  star:'m12 2 3 6 7 1-5 5 1.2 7-6.2-3.3L5.8 21 7 14 2 9l7-1Z',
  plus:'M5 12h14M12 5v14', close:'M6 6l12 12M6 18 18 6',
  search:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0Zm-2 5 6 6',
  import:'M12 3v12m-5-5 5 5 5-5M3 15v3q0 3 3 3h12q3 0 3-3v-3',
  edit:'M4 16 17 3l4 4-13 13-5 1Zm10-10 4 4',
  trash:'M3 6h18m-12 0V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7',
  shield:'M12 2 4 5v6q0 7 8 11 8-4 8-11V5ZM12 3v18M4 11h16',
  open:'M13 4h7v7m0-7L10 14m0-9H6q-2 0-2 2v11q0 2 2 2h11q2 0 2-2v-4',
  arrow:'m9 5 7 7-7 7',check:'m4 12 5 5L20 6',
  layers:'M2 7l10-5 10 5-10 5Zm0 5 10 5 10-5M2 17l10 5 10-5',
  refresh:'M20 11a8 8 0 1 0-1 5m1-12v7h-7',
  power:'M12 2v10M6 5a9 9 0 1 0 12 0'
};
export function icon(key,size=17) {
  return `<svg width="${size}" height="${size}" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="${paths[key] || paths.folder}"/></svg>`;
}

const groups = [
  ['system',/系统|system|monitor/i],['tool',/工具|tool|wrench/i],['chat',/社交|通讯|聊天|chat|social/i],
  ['code',/开发|编程|code|dev/i],['office',/办公|文档|office|work/i],['media',/影音|视频|音乐|media|play/i],
  ['game',/游戏|game/i],['star',/收藏|常用|star|favorite/i],['layers',/设计|图形|design/i]
];
export const categoryIcon = cat => icon(groups.find(([,re])=>re.test(cat.IconKey))?.[0] ||
  groups.find(([,re])=>re.test(cat.Name))?.[0] || 'folder',18);

export function badge(app) {
  const name = app.Name || '?';
  let hash = 7;
  for (const c of name) hash = (hash*31 + c.codePointAt(0)) >>> 0;
  const img = /^[a-f\d]{16}$/i.test(app.IconHash) ? `<img src="/icons/${app.IconHash}.png" alt="" decoding="async">` : '';
  return `<span class="badge" style="--h:${hash%360}">${img}<b>${esc([...name][0].toUpperCase())}</b>${app.RunAsAdmin?'<i>'+icon('shield',12)+'</i>':''}</span>`;
}
document.addEventListener('error',e=>{
  if (e.target.matches?.('.badge img')) e.target.remove();
},true);
