import { spawnSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join, posix } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = dirname(fileURLToPath(import.meta.url));
const files = new Set();
const errors = [];
let scripts = 0, refs = 0, external = 0;

function walk(dir = '') {
  for (const item of readdirSync(join(root, dir), { withFileTypes: true })) {
    const file = posix.join(dir, item.name);
    if (item.isDirectory()) walk(file);
    else if (item.isFile()) files.add(file);
  }
}

function read(file) {
  if (files.has(file)) return readFileSync(join(root, file), 'utf8');
  errors.push('缺少文件 ' + file);
  return '';
}

function checkPath(file, value, module = false) {
  const url = value.trim();
  if (!module && /^(?:#|data:|blob:)/i.test(url)) return;
  refs++;
  if (module && !/^\.\.?\//.test(url)) {
    errors.push(file + ' 模块路径必须为相对路径 ' + url);
    return;
  }
  const clean = decodeURIComponent(url.split(/[?#]/)[0]);
  const target = clean.startsWith('/') ? posix.normalize(clean.slice(1)) : posix.join(posix.dirname(file), clean);
  if (!files.has(target)) errors.push(file + ' 引用的本地文件不存在 ' + url);
}

function checkGlass() {
  const shaders = read('glass/shaders.js');
  const engine = read('glass/GlassEngine.js').replace(/\/\*[\s\S]*?\*\/|\/\/.*/g, '');
  const uniforms = new Map(), locations = new Map(), assigned = new Set();
  for (const stage of ['vertex', 'fragment']) {
    const pattern = new RegExp('export\\s+const\\s+' + stage + '\\s*=\\s*\x60([^\x60]*)\x60');
    const source = shaders.match(pattern)?.[1]?.replace(/\/\*[\s\S]*?\*\/|\/\/.*/g, '') ?? '';
    if (!/^#version\s+300\s+es\s*[\r\n]/.test(source)) errors.push(stage + ' 缺少 GLSL ES 3.00 声明');
    for (const [, type, names] of source.matchAll(/\buniform\s+(?:(?:lowp|mediump|highp)\s+)?(\w+)\s+([^;]+);/g)) {
      for (const name of names.split(',').map(s => s.trim())) uniforms.set(name, type);
    }
  }
  for (const [, key, name] of engine.matchAll(/(\w+)\s*:\s*gl\.getUniformLocation\s*\(\s*program\s*,\s*['"](\w+)['"]\s*\)/g)) {
    if (!uniforms.has(name)) errors.push('获取了未声明的 uniform ' + name);
    locations.set(key, name);
  }
  for (const [, , key] of engine.matchAll(/\bgl\.(uniform\w+)\s*\(\s*(?:this\.)?u\.(\w+)\s*,/g)) assigned.add(key);
  for (const [key, name] of locations) if (!assigned.has(key)) errors.push(name + ' 缺少赋值');
  for (const name of uniforms.keys()) if (![...locations.values()].includes(name)) errors.push(name + ' 未获取地址');
  console.log('GLSL ES 3.00 uniform 声明 ' + uniforms.size + '，取址 ' + locations.size + '，赋值 ' + assigned.size);
}

walk();
for (const entry of ['index.html', 'peek.html', 'search.html']) {
  const html = read(entry);
  if (!/<script\b[^>]*\bsrc\s*=/i.test(html)) errors.push(entry + ' 缺少脚本引用');
  if (!/<link\b[^>]*\brel\s*=\s*["']stylesheet["']/i.test(html)) errors.push(entry + ' 缺少样式表引用');
}
for (const file of files) {
  if (file === 'validate.mjs' || !/\.(?:m?js|html?|css|svg|json|glsl)$/i.test(file)) continue;
  const source = read(file);
  for (const [url] of source.matchAll(/(?:https?:|(?<=["'(\x60=]))\/\/[^\s'"<>)\x60]+/gi)) {
    external++;
    errors.push(file + ' 包含外部 URL ' + url);
  }
  if (/\.m?js$/i.test(file)) {
    scripts++;
    const check = spawnSync(process.execPath, ['--check', '--input-type=module'], { input: source, encoding: 'utf8', windowsHide: true });
    if (check.status !== 0) errors.push(file + ' 语法错误: ' + (check.stderr || check.error?.message));
    const code = source.replace(/\/\*[\s\S]*?\*\/|^\s*\/\/.*$/gm, '');
    for (const [, path] of code.matchAll(/(?:^|[;\r\n])\s*(?:import|export)\s+(?:[^;'"\r\n]*?\bfrom\s+)?['"]([^'"]+)['"]/gm))
      checkPath(file, path, true);
  }
  if (/\.html?$/i.test(file)) {
    for (const [, path] of source.matchAll(/\b(?:href|src|poster)\s*=\s*["']([^"']*)["']/gi)) checkPath(file, path);
  }
  if (/\.css$/i.test(file)) {
    const css = source.replace(/\/\*[\s\S]*?\*\//g, '');
    for (const [, path] of css.matchAll(/(?:\burl\(\s*["']?|@import\s*["'])([^"')]+)["']?/gi)) checkPath(file, path);
  }
}
checkGlass();
console.log('JS 语法检查 ' + scripts + ' 个文件，本地引用 ' + refs + ' 处，外部 URL ' + external + ' 个');
if (errors.length) {
  for (const e of errors) console.error('错误：' + e);
  process.exitCode = 1;
} else {
  console.log('Lite2alls 离线静态校验通过');
}
