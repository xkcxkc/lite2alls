import { vertex, fragment } from './shaders.js';

const html = document.documentElement;
export class GlassEngine {
  constructor(canvas, report) {
    this.canvas = canvas;
    this.report = report;
    this.seq = -1;
    this.light = .7;
    this.mouse = [-500, -500];
    this.target = this.mouse.slice();
    this.pending = Promise.resolve();
    canvas.addEventListener('webglcontextlost', e => {
      e.preventDefault();
      this.fallback();
    });
    canvas.addEventListener('webglcontextrestored', () => {
      this.seq = -1;
      this.load(this.frame);
    });
    window.addEventListener('resize', () => this.resize());
    window.addEventListener('pointermove', e => {
      if (!this.active || this.settings.LowMemoryMode) return;
      this.target = [e.clientX * devicePixelRatio, e.clientY * devicePixelRatio];
      this.schedule();
    });
    this.resize();
  }

  resize() {
    const ratio = devicePixelRatio;
    html.style.setProperty('--bleed', '0px');
    this.canvas.width = Math.round(innerWidth * ratio);
    this.canvas.height = Math.round(innerHeight * ratio);
    if (this.settings) this.apply(this.settings);
  }

  apply(g) {
    this.settings = g;
    html.style.setProperty('--pixel', 1 / devicePixelRatio + 'px');
    html.dataset.tone = g.Appearance === 'auto' ? (this.light < .52 ? 'dark' : 'light') : g.Appearance;
    html.dataset.material = g.MaterialMode;
    html.style.setProperty('--radius', g.CornerRadius + 'px');
    html.style.setProperty('--blur', g.BlurRadius + 'px');
    html.style.setProperty('--tint', .52 + g.TintOpacity * .42);
    this.schedule();
  }

  setup() {
    const gl = this.canvas.getContext('webgl2', { alpha: false, antialias: false, depth: false });
    if (!gl) throw Error('无 WebGL2');
    const program = gl.createProgram();
    for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader));
      gl.attachShader(program, shader);
      gl.deleteShader(shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(program));
    gl.useProgram(program);
    this.u = {
      desk: gl.getUniformLocation(program, 'uDesk'),
      size: gl.getUniformLocation(program, 'uSize'),
      mouse: gl.getUniformLocation(program, 'uMouse'),
      radius: gl.getUniformLocation(program, 'uRadius'),
      blur: gl.getUniformLocation(program, 'uBlur'),
      refract: gl.getUniformLocation(program, 'uRefraction'),
      dispersion: gl.getUniformLocation(program, 'uDispersion'),
      light: gl.getUniformLocation(program, 'uLuminance'),
      appearance: gl.getUniformLocation(program, 'uAppearance'),
      tint: gl.getUniformLocation(program, 'uTintOpacity'),
      liquid: gl.getUniformLocation(program, 'uLiquid')
    };
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
    for (const axis of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T])
      gl.texParameteri(gl.TEXTURE_2D, axis, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    this.gl = gl;
  }

  fallback() {
    this.active = false;
    delete html.dataset.gpu;
    if (/^\/__backdrop\?seq=\d+$/.test(this.frame?.url)) {
      html.style.setProperty('--frame','url("' + this.frame.url + '")');
    } else html.style.removeProperty('--frame');
    if (this.gl?.isContextLost()) this.gl = null;
  }

  load(frame) {
    if (!frame?.url) {
      this.controller?.abort();
      this.frame = null;
      this.seq = -1;
      this.light = matchMedia('(prefers-color-scheme: dark)').matches ? .3 : .7;
      if (this.settings) this.apply(this.settings);
      this.fallback();
      return;
    }
    if (frame.seq <= this.seq) return this.pending;
    this.seq = frame.seq;
    this.frame = frame;
    this.controller?.abort();
    if (this.unavailable) {
      this.light = frame.luminance;
      this.apply(this.settings);
      this.fallback();
      return;
    }
    this.controller = new AbortController();
    this.pending = this.upload(frame, this.controller.signal);
    return this.pending;
  }

  async upload(frame, signal) {
    let bitmap;
    try {
      if (!/^\/__backdrop\?seq=\d+$/.test(frame.url)) throw Error('背景地址不匹配');
      const response = await fetch(frame.url, { signal, cache: 'no-store' });
      if (!response.ok) throw Error('背景读取失败');
      bitmap = await createImageBitmap(await response.blob());
      if (signal.aborted || this.seq !== frame.seq) return;
      if (!this.gl) {
        try { this.setup(); }
        catch (error) { this.unavailable = true; throw error; }
      }
      const gl = this.gl;
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, bitmap);
      gl.generateMipmap(gl.TEXTURE_2D);
      if (gl.getError() !== gl.NO_ERROR) throw Error('背景纹理不可用');
      this.active = true;
      this.light = frame.luminance;
      this.apply(this.settings);
      this.draw();
      html.dataset.gpu = 'true';
      html.style.removeProperty('--frame');
    } catch (err) {
      if (signal.aborted) return;
      this.light = frame.luminance;
      this.apply(this.settings);
      this.fallback();
      console.warn(err);
      this.report('背景渲染降级');
    } finally {
      bitmap?.close();
    }
  }

  schedule() {
    if (!this.active || this.raf) return;
    this.raf = requestAnimationFrame(() => {
      this.raf = 0;
      if (!this.active) return;
      let moving = false;
      this.mouse = this.mouse.map((x,i) => {
        const delta = this.target[i] - x;
        if (Math.abs(delta) < .75) return this.target[i];
        moving = true;
        return x + delta * .19;
      });
      this.draw();
      if (moving) this.schedule();
    });
  }

  draw() {
    const {gl, u, settings:g, canvas:{width:w,height:h}} = this;
    gl.viewport(0,0,w,h);
    gl.uniform1i(u.desk,0);
    gl.uniform2f(u.size,w,h);
    gl.uniform2fv(u.mouse,this.mouse);
    gl.uniform1f(u.radius,Math.min(g.CornerRadius * devicePixelRatio,Math.max(0,Math.min(w,h)/2)));
    gl.uniform1f(u.blur,g.BlurRadius);
    gl.uniform1f(u.refract,g.RefractionStrength);
    gl.uniform1f(u.dispersion,g.DispersionStrength);
    gl.uniform1f(u.light,this.light);
    gl.uniform1f(u.appearance,({auto:-1,dark:1,light:0})[g.Appearance]);
    gl.uniform1f(u.tint,g.TintOpacity);
    gl.uniform1f(u.liquid,Number(g.MaterialMode === 'liquid'));
    gl.drawArrays(gl.TRIANGLES,0,3);
  }
}
