export const vertex = `#version 300 es
precision highp float;
void main(){
  vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
  gl_Position = vec4(p*2.0-1.0,0.0,1.0);
}`;

export const fragment = `#version 300 es
precision highp float;
uniform sampler2D uDesk;
uniform vec2 uSize;
uniform float uRadius, uBlur, uRefraction, uDispersion, uLuminance, uAppearance, uTintOpacity, uLiquid;
out vec4 color;

const vec3 weights = vec3(.2126,.7152,.0722);
// 与 SetWindowRgn(CreateRoundRectRgn) 像素级一致的圆角矩形距离场，无外围 28px 黑边缓冲。
float shape(vec2 p) {
  vec2 q = abs(p) - (uSize * .5 - uRadius);
  return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - uRadius;
}
vec3 sampleAt(vec2 p,float lod){
  vec2 uv = clamp(p / uSize, vec2(0.0), vec2(1.0));
  return textureLod(uDesk,uv,lod).rgb;
}
vec3 diffuse(vec2 p,float r){
  if(r < .25) return sampleAt(p,0.0);
  float lod = max(0.0,log2(r*.36));
  vec2 dir = vec2(.0,1.);
  const mat2 spin = mat2(-.737369,.675490,-.675490,-.737369);
  vec3 acc = vec3(0.);
  float sum = 0.;
  for(int i=0;i<28;i++){
    float t = (float(i)+.5)/28.;
    float w = exp(-2.6*t);
    acc += sampleAt(p+dir*(r*sqrt(t)),lod)*w;
    sum += w;
    dir = spin*dir;
  }
  return acc/sum;
}
float gaussian(float x,float sigma){ return exp(-.5*x*x/(sigma*sigma)); }
void main(){
  vec2 xy = vec2(gl_FragCoord.x,uSize.y-gl_FragCoord.y);
  vec2 p = xy-uSize*.5;
  float field = shape(p);
  vec2 grad = vec2(dFdx(field),-dFdy(field));
  float len = max(length(grad),.5);
  vec2 normal = grad/len;
  float d = field/len;

  float depth = max(0.,-d);
  float slope = .94*max(0.,1.-depth/26.);
  float cosine = sqrt(1.-slope*slope);
  vec3 ray = refract(vec3(0.,0.,-1.),vec3(normal*slope,cosine),1./1.48);
  vec2 bend = ray.xy/max(.1,-ray.z)*48.*uRefraction*uLiquid;
  vec2 at = xy+bend;
  float rim = 1.-smoothstep(0.,10.,depth);
  float blur = uBlur*mix(1.,1.32,1.-uLiquid)*(1.-.72*rim*uLiquid);
  vec3 glass = diffuse(at,blur);
  float split = 1.6*rim*uDispersion*uLiquid;
  if(split>.001){
    float level = max(0.,log2(max(blur*.5,1.)));
    glass.r += (sampleAt(at+normal*split,level).r-sampleAt(at,level).r)*.55;
    glass.b += (sampleAt(at-normal*split,level).b-sampleAt(at,level).b)*.55;
  }
  glass = mix(vec3(dot(glass,weights)),glass,1.18);
  vec3 lens = glass;
  float dark = uAppearance<0. ? 1.-step(.52,uLuminance) : uAppearance;
  vec3 tint = mix(vec3(.966,.98,1.),vec3(.048,.071,.12),dark);
  float opacity = uTintOpacity+.055*(1.-uLiquid)+.05*abs(uLuminance-.5);
  glass = mix(glass,tint,clamp(opacity,.04,.97));
  float peak = max(max(glass.r,glass.g),glass.b);
  float knee = max(0.,peak-.213);
  vec3 night = glass*min(1.,(.213+.065*(1.-exp(-knee/.12)))/max(peak,.001));
  float low = min(min(glass.r,glass.g),glass.b);
  float floorLight = .774+.071*pow(clamp(low/.845,0.,1.),4.);
  vec3 day = mix(glass,vec3(1.),clamp((floorLight-low)/max(1.-low,.001),0.,1.));
  glass = mix(day,night,dark);
  glass = mix(glass,lens,.14*rim*uLiquid);

  float top = .5+.5*dot(normal,vec2(-.48,-.877));
  float fresnel = .04+.96*pow(1.-cosine,5.);
  glass *= 1.-.105*gaussian(depth-2.15,1.15);
  glass += vec3(.95,.98,1.)*(gaussian(depth-.52,.5)*(.18+.43*top)
            +(.32*fresnel+.024*top)*gaussian(depth,6.)*uLiquid);
  float noise = fract(52.982*fract(dot(xy,vec2(.06711056,.00583715))))-.5;
  float aa = uRadius < 0.5 ? 1.0 : 1.0 - smoothstep(-0.5, 0.65, d);
  color = vec4(mix(sampleAt(xy, 0.0), glass + noise * 0.01, aa), 1.0);
}`;
