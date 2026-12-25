// 只输出固定的 span 和转义后的文本。大文件按可见行着色。
const escapes = {'&':'&amp;', '<':'&lt;', '>':'&gt;', '"':'&quot;', "'":'&#39;'};
export const escape = text => text.replace(/[&<>"']/g, c => escapes[c]);
const keywords = new Set(('abstract as async await base bool boolean break byte case catch char class const continue decimal def default delegate do double dynamic elif else enum event except export extends extern false final finally float fn for foreach from func function get go if impl implements import in int interface internal is lambda let long match mod mut namespace new nil none null object of operator out override package params partial private protected public pub readonly record ref return self sealed set short static string struct super switch this throw throws trait true try type typeof undefined unsafe use using var virtual void while with yield ' +
  'add alter and asc begin by create database declare delete desc distinct drop end exec exists group having inner insert into join left like limit not on or order outer primary right select table then union update values when where ' +
  'echo fi done esac then param process filter local exit sudo source in range defer select chan map val auto template typename include sizeof elif pass raise assert global nonlocal del print require module readonly keyof satisfies').split(' '));
const aliases = {'c#':'csharp',cs:'csharp','c++':'cpp',js:'javascript',ts:'typescript',py:'python',rs:'rust',ps1:'powershell',sh:'bash',yml:'yaml',htm:'html'};
const token = /\/\*[\s\S]*?\*\/|\/\/[^\r\n]*|"(?:\\[^\r\n]|[^"\\\n\r])*"|'(?:\\[^\r\n]|[^'\\\n\r])*'|`[^`\n]*`|#[^\r\n]*|--[^\r\n]*|\$?[\w-]+(?:\.\d+)?/g;
const markup = /<!--[\s\S]*?-->|<\/?[\w:-]+|"[^"]*"|'[^']*'|(?<![\w:-])[\w:-]+(?=\s*=)|\/?>/g;

export function highlight(source, lang = '') {
  lang = lang.toLowerCase();
  lang = aliases[lang] || lang;
  if (!lang || /^(plaintext|txt|csv|tsv|text)$/.test(lang) || source.length > 65536) return escape(source);
  const xml = /^(xml|html|svg|vue|jsx|tsx)$/.test(lang);
  const hash = /^(python|powershell|bash|yaml|toml|ini|ruby)$/.test(lang);
  const css = /^(css|scss|less)$/.test(lang);
  const pattern = xml ? markup : token;
  let result = '', pos = 0;
  for (const match of source.matchAll(pattern)) {
    const [s] = match;
    const safe = escape(s);
    const i = match.index;
    const next = source.slice(i+s.length, i+s.length+32).trimStart()[0];
    let k = '';
    if (xml) k = s.startsWith('<!--') ? 'comment' : /^["']/.test(s) ? 'string' : /^[</>]/.test(s) ? 'kw' : 'prop';
    else if (/^\/[*/]/.test(s) || (hash && s[0] === '#') || (lang === 'sql' && s.startsWith('--'))) k = 'comment';
    else if (s[0] === '#') k = css ? 'num' : 'prop';
    else if (/^["'`]/.test(s)) k = next === ':' ? 'prop' : 'string';
    else if (/^\d/.test(s)) k = 'num';
    else if (s[0] === '$' || next === ':' || (next === '=' && /^(toml|ini)$/.test(lang))) k = 'prop';
    else if (keywords.has(s.toLowerCase())) k = 'kw';
    else if (next === '(') k = 'fn';
    else if (/^[A-Z]/.test(s) || css) k = 'type';
    result += escape(source.slice(pos,i)) + (k ? '<span class="hl-'+k+'">'+safe+'</span>' : safe);
    pos = i+s.length;
  }
  return result + escape(source.slice(pos));
}
