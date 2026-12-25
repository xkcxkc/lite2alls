// 与宿主 GB2312 一级字分区、字母顺序一致，按需建立反查表。
let table;
function initial(c) {
  if (/^[a-z0-9]$/i.test(c)) return c.toLowerCase();
  if (c.charCodeAt(0)<128) return '';
  if (!table) {
    const first = [1601,1637,1833,2078,2274,2302,2433,2594,2787,3106,3212,3472,3635,3722,3730,3858,4027,4086,4390,4558,4684,4925,5249];
    const decoder = new TextDecoder('gbk');
    table = new Map();
    let i = 0;
    for (let row=16;row<=55;row++) for(let col=1;col<=(row===55?89:94);col++){
      if (row*100+col >= first[i+1]) i++;
      table.set(decoder.decode(Uint8Array.of(160+row,160+col)),'abcdefghjklmnopqrstwxyz'[i]);
    }
  }
  return table.get(c) || '';
}

function rank(q,text='') {
  const value = (text||'').toLowerCase();
  const start = value.indexOf(q);
  if (start>=0) return {score:value===q?1200:start?1000:1100, hits:Array.from(q,(_,i)=>start+i)};
  if (!/^[a-z0-9]+$/.test(q)) return null;
  let keys = '';
  const map = [];
  for(let i=0;i<value.length;i++){
    const k = initial(value[i]);
    if (k) { keys+=k; map.push(i); }
  }
  const index = keys.indexOf(q);
  if(index>=0) return {score:800,hits:map.slice(index,index+q.length)};
  if(value.startsWith('uu') && ('yy'+keys.slice(2)).startsWith(q)) return {score:750,hits:map.slice(0,q.length)};
  const hits = [];
  let pos = -1;
  for(const c of q) {
    pos = keys.indexOf(c,pos+1);
    if(pos<0) return null;
    hits.push(map[pos]);
  }
  return {score:500,hits};
}
export function match(query, app, category) {
  const q = query.trim().toLowerCase();
  if (!q) return {score:1,hits:[]};
  const name = rank(q,app.Name);
  const score = Math.max(name?.score||0,(rank(q,app.TargetPath)?.score||0)-80,(rank(q,category)?.score||0)-120);
  return {score,hits:name?.hits||[]};
}
