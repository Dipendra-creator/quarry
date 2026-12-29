/* The quarry: a small WebGL2 scene made of boxes, one shadow map and one mirrored
   pass for the lake. No library. The page moves `cam`, `dusk` and `lift`, and calls render(). */
(() => {
const V = {
  sub: (a, b) => [a[0]-b[0], a[1]-b[1], a[2]-b[2]],
  cross: (a, b) => [a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]],
  dot: (a, b) => a[0]*b[0]+a[1]*b[1]+a[2]*b[2],
  norm: a => { const l = Math.hypot(...a) || 1; return [a[0]/l, a[1]/l, a[2]/l]; }
};
const mul = (a, b) => { const o = new Float32Array(16);
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) { let s = 0; for (let k = 0; k < 4; k++) s += a[k*4+r]*b[c*4+k]; o[c*4+r] = s; } return o; };
const persp = (fov, asp, n, f) => { const t = 1/Math.tan(fov/2); return new Float32Array([t/asp,0,0,0, 0,t,0,0, 0,0,(f+n)/(n-f),-1, 0,0,2*f*n/(n-f),0]); };
const ortho = (s, n, f) => new Float32Array([1/s,0,0,0, 0,1/s,0,0, 0,0,-2/(f-n),0, 0,0,-(f+n)/(f-n),1]);
const look = (e, t) => { const z = V.norm(V.sub(e, t)), x = V.norm(V.cross([0,1,0], z)), y = V.cross(z, x);
  return { m: new Float32Array([x[0],y[0],z[0],0, x[1],y[1],z[1],0, x[2],y[2],z[2],0, -V.dot(x,e),-V.dot(y,e),-V.dot(z,e),1]), x, y, z }; };
let seed = 11;
const rnd = (a = 1, b) => { seed = (seed*16807) % 2147483647; const r = seed/2147483647; return b === undefined ? r*a : a + r*(b-a); };

const SUN = V.norm([-0.52, 0.74, 0.55]);
const BENCH = 11, H = 2.7, STEP = 1.9, BACK = 12, SIDE = 13.5, FRONT = 52, WATER = -0.5;
/* From the bottom of the pit to the rim. */
const NAMES = ['MongoDB', 'Redis', 'ClickHouse', 'TiDB', 'YugabyteDB', 'CockroachDB', 'SQLite', 'SQL Server', 'MariaDB', 'MySQL', 'PostgreSQL'];

const NOISE = `
float h21(vec2 p){p=fract(p*vec2(123.34,456.21));p+=dot(p,p+45.32);return fract(p.x*p.y);}
float vn(vec2 p){vec2 i=floor(p),f=fract(p);f=f*f*(3.-2.*f);return mix(mix(h21(i),h21(i+vec2(1,0)),f.x),mix(h21(i+vec2(0,1)),h21(i+vec2(1,1)),f.x),f.y);}
float fbm(vec2 p){return vn(p)*.55+vn(p*2.1+3.7)*.3+vn(p*4.3+9.1)*.15;}`;
const LIGHT = `
uniform sampler2DShadow uShadow;uniform mat4 uSunM;uniform vec3 uSun;uniform float uDusk;uniform vec3 uEye;
vec3 sunCol(){return mix(vec3(1.16,1.09,.98),vec3(1.46,.90,.52),uDusk);}
vec3 skyAmb(){return mix(vec3(.56,.62,.65),vec3(.27,.34,.44),uDusk);}
vec3 fogCol(){return mix(vec3(.88,.92,.92),vec3(.95,.70,.52),uDusk);}
float shade(vec3 w,vec3 n){vec4 s=uSunM*vec4(w+n*.09,1.);vec3 q=s.xyz*.5+.5;if(q.x<0.||q.y<0.||q.x>1.||q.y>1.||q.z>1.)return 1.;
 float t=1./float(textureSize(uShadow,0).x),r=0.;q.z-=.0009;
 r+=texture(uShadow,q+vec3(-t,-t,0)*.8);r+=texture(uShadow,q+vec3(t,-t,0)*.8);r+=texture(uShadow,q+vec3(-t,t,0)*.8);r+=texture(uShadow,q+vec3(t,t,0)*.8);return r*.25;}
vec3 lit(vec3 c,vec3 w,vec3 n){float d=max(dot(n,uSun),0.);float s=d>0.?shade(w,n):0.;
 vec3 l=sunCol()*d*s*mix(.86,.80,uDusk)+skyAmb()*(.68+.32*n.y);
 l+=vec3(.10,.42,.38)*smoothstep(11.,0.,w.y)*(.55-.45*n.y)*mix(.42,.26,uDusk);
 c*=l;float f=1.-exp(-max(distance(w,uEye)-22.,0.)*mix(.0062,.0085,uDusk));return mix(c,fogCol(),clamp(f,0.,.75));}`;
const VS = `#version 300 es
layout(location=0)in vec3 p;layout(location=1)in vec3 nn;
layout(location=2)in vec4 r0;layout(location=3)in vec4 r1;layout(location=4)in vec4 r2;layout(location=5)in vec4 mat;layout(location=6)in vec4 siz;
uniform mat4 uVP;uniform float uFlip;out vec3 w;out vec3 n;out vec3 lp;flat out vec4 vm;flat out vec4 vs;out vec3 ln;
void main(){vec4 q=vec4(p,1.);w=vec3(dot(r0,q),dot(r1,q),dot(r2,q));n=normalize(vec3(dot(r0.xyz,nn),dot(r1.xyz,nn),dot(r2.xyz,nn)));
 lp=p*siz.xyz;ln=nn;vm=mat;vs=siz;vec3 g=w;if(uFlip>.5)g.y=2.*(${WATER.toFixed(2)})-g.y;gl_Position=uVP*vec4(g,1.);}`;
const FS = `#version 300 es
precision highp float;precision highp sampler2DShadow;in vec3 w;in vec3 n;in vec3 lp;in vec3 ln;flat in vec4 vm;flat in vec4 vs;uniform float uFlip;out vec4 o;
${NOISE}${LIGHT}
void main(){if(uFlip>.5&&w.y<${WATER.toFixed(2)})discard;vec3 N=normalize(n);vec3 c=vm.rgb;vec3 a=abs(ln);
 if(vm.w<.5){vec2 uv=a.y>.6?w.xz:(a.x>.6?w.zy:w.xy);float sd=vs.w;
  c*=mix(.93,1.04,sd);
  float v=fbm(uv*vec2(.30,.42)+sd*17.);float ve=1.-smoothstep(0.,.085,abs(v-.5));ve*=vn(uv*1.3+sd*50.);c=mix(c,c*vec3(.70,.77,.79),ve*.62);
  float v2=fbm(uv*vec2(.9,.7)+sd*31.+5.);c*=.955+.09*v2;
  vec3 e=vs.xyz*.5-abs(lp);
  if(a.y<.6){float saw=vn(vec2(uv.x*.25+sd*9.,uv.y*13.));c*=.965+.055*saw;
   float up=lp.y+vs.y*.5;c*=mix(.66,1.,smoothstep(-.1,1.5,up));
   if(sd>.58){float g=abs(fract(uv.x*2.6)-.5);float top=smoothstep(vs.y*.46,vs.y*.60,up);c*=1.-.26*top*smoothstep(.17,.06,g);}
   float dr=smoothstep(.62,.86,vn(vec2(uv.x*1.7+sd*40.,uv.y*.10)));c=mix(c,c*vec3(.93,.80,.64),dr*.42*smoothstep(0.,.9,up/vs.y));
   float ed=min(a.x>.6?e.z:e.x,e.y);c*=mix(.58,1.,smoothstep(.0,.05,ed));c+=.075*smoothstep(.13,.05,e.y)*step(0.,lp.y)*smoothstep(0.,.05,ed);
  }else{float du=fbm(uv*1.6+2.);c=mix(c,vec3(.80,.77,.70),.34*smoothstep(.35,.75,du));float ed=min(e.x,e.z);c+=.08*smoothstep(.14,.02,ed);}
 }else if(vm.w<1.5){c*=.96+.06*vn(w.xy*3.);}
 else{float du=fbm(w.xz*.35);c*=.86+.26*du;c=mix(c,c*vec3(.93,.90,.84),vn(w.xz*2.));}
 o=vec4(lit(c,w,N),1.);}`;
const SVS = `#version 300 es
layout(location=0)in vec3 p;layout(location=2)in vec4 r0;layout(location=3)in vec4 r1;layout(location=4)in vec4 r2;uniform mat4 uVP;
void main(){vec4 q=vec4(p,1.);gl_Position=uVP*vec4(dot(r0,q),dot(r1,q),dot(r2,q),1.);}`;
const SFS = `#version 300 es
precision mediump float;void main(){}`;
const QVS = `#version 300 es
layout(location=0)in vec3 p;layout(location=1)in vec2 t;uniform mat4 uVP;uniform float uFlip;out vec3 w;out vec2 uv;
void main(){w=p;uv=t;vec3 g=p;if(uFlip>.5)g.y=2.*(${WATER.toFixed(2)})-g.y;gl_Position=uVP*vec4(g,1.);}`;
const DFS = `#version 300 es
precision highp float;precision highp sampler2DShadow;in vec3 w;in vec2 uv;uniform sampler2D uTex;out vec4 o;${NOISE}${LIGHT}
void main(){float a=texture(uTex,uv).r;float wear=fbm(w.xy*3.1);a*=.62+.38*smoothstep(.30,.52,wear);a*=smoothstep(.10,.22,vn(w.xy*vec2(1.2,11.)));
 o=vec4(lit(vec3(.035,.30,.27),w,vec3(0,0,1)),a*.93);}`;
const KVS = `#version 300 es
out vec2 q;void main(){q=vec2((gl_VertexID<<1)&2,gl_VertexID&2)*2.-1.;gl_Position=vec4(q,.9999,1.);}`;
const KFS = `#version 300 es
precision highp float;in vec2 q;uniform vec3 uX,uY,uZ,uSun;uniform vec2 uT;uniform float uDusk,uFlip,uEyeY;out vec4 o;${NOISE}
float ridge(float a,float s,float k){return (vn(vec2(a*s,k))*.6+vn(vec2(a*s*2.3,k+4.))*.27+vn(vec2(a*s*6.1,k+9.))*.13);}
void main(){vec3 d=normalize(uX*q.x*uT.x+uY*q.y*uT.y-uZ);if(uFlip>.5)d.y=-d.y;float y=d.y,az=atan(d.x,-d.z);
 vec3 hi=mix(vec3(.42,.66,.72),vec3(.13,.33,.42),uDusk),lo=mix(vec3(.92,.95,.93),vec3(1.,.76,.52),uDusk);
 vec3 c=mix(lo,hi,pow(smoothstep(-.02,.62,y),.72));vec3 md=vec3(.80,.60,.62);vec3 dk=y<.17?mix(lo,md,smoothstep(0.,.17,y)):mix(md,vec3(.20,.40,.52),smoothstep(.17,.62,y));c=mix(c,dk,uDusk);
 float cl=fbm(vec2(az*2.2,y*9.)+3.);c=mix(c,mix(vec3(1.),vec3(1.,.72,.55),uDusk),.42*smoothstep(.52,.80,cl)*smoothstep(.02,.16,y));
 float el=y+uEyeY*.0009;
 float m1=.035+.115*ridge(az,3.2,2.);vec3 far=mix(vec3(.70,.80,.81),vec3(.62,.44,.42),uDusk);c=mix(c,mix(far,lo,smoothstep(m1,-.01,el)*.55),smoothstep(.0015,-.0015,el-m1));
 float m2=.005+.085*ridge(az+4.,5.,7.);vec3 mid=mix(vec3(.55,.67,.68),vec3(.36,.31,.35),uDusk);c=mix(c,mix(mid,lo,smoothstep(m2,-.02,el)*.45),smoothstep(.0015,-.0015,el-m2));
 o=vec4(c,1.);}`;
const WFS = `#version 300 es
precision highp float;precision highp sampler2DShadow;in vec3 w;in vec2 uv;uniform sampler2D uTex;uniform vec2 uRes;uniform float uTime;uniform vec4 uRip[6];out vec4 o;${NOISE}${LIGHT}
void main(){vec2 p=w.xz;float t=uTime;vec2 g=vec2(0.);
 g+=vec2(cos(p.x*1.1+t*.7+vn(p*.5)*4.),cos(p.y*1.4-t*.6+vn(p*.6+9.)*4.))*.030;
 g+=(vec2(vn(p*2.3+t*.35),vn(p*2.3-t*.30+20.))-.5)*.085;
 for(int i=0;i<6;i++){vec4 r=uRip[i];float a=t-r.z;if(a>0.&&a<4.){vec2 d=p-r.xy;float l=length(d)+.001,f=l-a*2.6;float e=exp(-f*f*2.2)*exp(-a*.9)*r.w;g+=d/l*cos(f*7.)*e*.30;}}
 vec3 N=normalize(vec3(-g.x,1.,-g.y));vec3 v=normalize(uEye-w);float fr=.10+.90*pow(1.-max(dot(vec3(0,1,0),v),0.),3.4);
 vec2 sc=gl_FragCoord.xy/uRes;vec3 re=texture(uTex,clamp(sc+g*vec2(.55,.9)*.55,.002,.998)).rgb;
 float edge=smoothstep(0.,3.2,min(10.5-abs(p.x),p.y+9.5));
 vec3 body=mix(vec3(.30,.74,.67),vec3(.045,.47,.43),edge);body=mix(body,body*vec3(.55,.66,.68),uDusk);
 float s=shade(w,vec3(0,1,0));body*=mix(.62,1.,s);
 vec3 c=mix(body,re,clamp(fr,.0,mix(.86,.62,uDusk)));vec3 h=normalize(v+uSun);c+=sunCol()*pow(max(dot(N,h),0.),260.)*s*1.1;
 c+=vec3(.03,.07,.06)*smoothstep(.05,.14,length(g));o=vec4(c,1.);}`;

window.Quarry3D = canvas => {
  const gl = canvas.getContext('webgl2', { antialias: true, alpha: false, powerPreference: 'high-performance' });
  if (!gl) return null;
  const prog = (v, f) => { const p = gl.createProgram();
    for (const [t, s] of [[gl.VERTEX_SHADER, v], [gl.FRAGMENT_SHADER, f]]) { const x = gl.createShader(t); gl.shaderSource(x, s); gl.compileShader(x);
      if (!gl.getShaderParameter(x, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(x)); gl.attachShader(p, x); }
    gl.linkProgram(p); if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(p));
    const u = {}, c = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS);
    for (let i = 0; i < c; i++) { const n = gl.getActiveUniform(p, i).name; u[n.replace('[0]', '')] = gl.getUniformLocation(p, n); }
    return { p, u }; };
  const P = { box: prog(VS, FS), sh: prog(SVS, SFS), decal: prog(QVS, DFS), sky: prog(KVS, KFS), water: prog(QVS, WFS) };

  /* ---------- instances ---------- */
  const items = [], stones = [];
  const put = (i, c, s, ax = [1,0,0], ay = [0,1,0], az = [0,0,1]) => { const d = i.d;
    for (let r = 0; r < 3; r++) { d[r*4] = ax[r]*s[0]; d[r*4+1] = ay[r]*s[1]; d[r*4+2] = az[r]*s[2]; d[r*4+3] = c[r]; } };
  const box = (c, s, col, kind = 0, rot = 0) => { const it = { d: new Float32Array(20), c, s, col };
    const k = Math.cos(rot), n = Math.sin(rot); put(it, c, s, [k,0,-n], [0,1,0], [n,0,k]);
    it.d.set([...col, kind, ...s, rnd()], 12); items.push(it); return it; };
  const beam = (a, b, t, col) => { const it = { d: new Float32Array(20) }; it.d.set([...col, 1, t, t, 1, .5], 12); items.push(it); it.set = (p, q) => {
      const z = V.sub(q, p), l = Math.hypot(...z), zn = V.norm(z), x = V.norm(V.cross(Math.abs(zn[1]) > .95 ? [1,0,0] : [0,1,0], zn)), y = V.cross(zn, x);
      put(it, [(p[0]+q[0])/2, (p[1]+q[1])/2, (p[2]+q[2])/2], [t, t, l], x, y, zn); }; it.set(a, b); return it; };

  const tone = () => { const r = rnd(); return r > .86 ? [.80,.825,.81] : r > .7 ? [.90,.885,.845] : [.93,.935,.92]; };
  const M = document.createElement('canvas').getContext('2d'); M.font = '800 100px Archivo, Arial Black, sans-serif';
  const labels = [], TH = 1.42;
  const runs = (from, to, hole) => { const out = []; let x = from; while (x < to - .4) { let l = rnd(2.1, 5.6);
      if (hole && x < hole[0] && x + l > hole[0] - 1.1) l = hole[0] - x; else if (hole && Math.abs(x - hole[0]) < .01) l = hole[1] - hole[0];
      if (to - x - l < 1.3) l = to - x; out.push([x, l, hole && Math.abs(x - hole[0]) < .01]); x += l; } return out; };
  for (let k = 0; k < BENCH; k++) {
    const y = k*H, z = -(BACK + k*STEP), hw = SIDE + k*STEP, dp = STEP + 2.2;
    const tw = M.measureText(NAMES[k]).width/100*TH*1.02, ox = (k % 2 ? 1 : -1)*rnd(.4, 1.9);
    labels.push({ k, x: ox, y: y + H*.5, z: z + .035, w: tw });
    const stone = (c, s, dir) => { const it = box(c, s, tone()); it.dir = dir; it.pull = 0; it.want = 0; it.bench = k; stones.push(it); };
    for (const [x, l, lab] of runs(-hw, hw, [ox - tw/2 - .55, ox + tw/2 + .55])) {
      const j = lab ? 0 : rnd(-.34, .30), g = .05;
      if (!lab && rnd() > .74) { stone([x+l/2, y+H*.25, z-dp/2+j], [l-g, H/2-g, dp], [0,0,1]); stone([x+l/2, y+H*.75, z-dp/2+rnd(-.5,.1)], [l-g, H/2-g, dp], [0,0,1]); }
      else if (!lab && rnd() > .95) continue;
      else stone([x+l/2, y+H/2, z-dp/2+j], [l-g, H-g, dp], [0,0,1]);
    }
    for (const sgn of [-1, 1]) for (const [q, l] of runs(z, FRONT)) { const j = rnd(-.34, .30);
      if (rnd() > .955) continue; stone([sgn*(hw + dp/2 - j), y+H/2, q+l/2], [dp, H-.05, l-.05], [-sgn,0,0]); }
    box([0, y+H/2, z-dp-1.1], [hw*2+8, H, 2.4], [.55,.60,.59]);
    for (const s of [-1, 1]) box([s*(hw+dp+1.1), y+H/2, (FRONT+z)/2], [2.4, H, FRONT-z], [.55,.60,.59]);
  }
  const TOP = BENCH*H, bz = -(BACK + (BENCH-1)*STEP) - 1.6, bx = SIDE + (BENCH-1)*STEP + 1.6, G = [.86,.84,.775];
  box([0, TOP-.35, bz-60], [320, .9, 120], G, 2); for (const s of [-1, 1]) box([s*(bx+70), TOP-.35, 0], [140, .9, 160], G, 2);
  /* floor round the lake */
  box([0, -1.5, -11.2], [60, 3, 3.4], [.90,.90,.87]); for (const s of [-1, 1]) box([s*(10.5+10), -1.5, 25], [20, 3, 72], [.90,.90,.87]);
  /* loose blocks */
  for (let i = 0; i < 30; i++) { const s = [rnd(1,2.8), rnd(.8,1.5), rnd(.9,1.8)], side = rnd() > .5 ? 1 : -1;
    if (i < 12) box([side*rnd(11.2,12.6), s[1]/2, rnd(-9,28)], s, tone(), 0, rnd(-.5,.5));
    else if (i < 22) { const k = 1 + Math.floor(rnd(9)); const t = [rnd(.7,1.4), rnd(.5,1), rnd(.6,1)]; box([rnd(-SIDE-k*STEP+3, SIDE+k*STEP-3), k*H+t[1]/2, -(BACK+k*STEP)+STEP*.55], t, tone(), 0, rnd(-.6,.6)); }
    else { const t = [rnd(1.2,3), rnd(1,1.8), rnd(1.2,2.4)]; box([rnd(-30,30), TOP+.1+t[1]/2, bz-rnd(3,22)], t, tone(), 0, rnd(-1,1)); } }
  /* a wheel loader on the second ledge, for scale */
  const OR = [.93,.40,.06], DK = [.10,.14,.14];
  { const x = -7.6, y = 0, z = -10.1; box([x, y+.85, z], [2.3,.7,1.0], OR, 1); box([x+.35, y+1.5, z], [.9,.8,.9], DK, 1); box([x+.35, y+1.95, z], [1.05,.12,1.05], OR, 1);
    for (const a of [-.75,.75]) for (const b of [-.5,.5]) box([x+a, y+.36, z+b], [.72,.72,.3], DK, 1); beam([x-1, y+1, z], [x-2.1, y+.5, z], .22, OR); box([x-2.35, y+.4, z], [.55,.6,1.5], OR, 1); }
  /* tower crane */
  const CX = 12.3, CZ = -4, CT = 38, mw = .62;
  box([CX, .35, CZ], [3, .7, 3], [.62,.66,.65], 1);
  for (const a of [-1,1]) for (const b of [-1,1]) beam([CX+a*mw, .6, CZ+b*mw], [CX+a*mw, CT, CZ+b*mw], .15, OR);
  for (let i = 0; i < 22; i++) { const y0 = .7 + i*1.69, y1 = y0 + 1.69, f = i % 2 ? 1 : -1;
    beam([CX-f*mw, y0, CZ+mw], [CX+f*mw, y1, CZ+mw], .09, OR); beam([CX+mw, y0, CZ-f*mw], [CX+mw, y1, CZ+f*mw], .09, OR); beam([CX-mw, y0, CZ-f*mw], [CX-mw, y1, CZ+f*mw], .09, OR); }
  const cab = box([CX, CT-.2, CZ], [1.7,1.5,1.7], OR, 1);
  const JL = 22, jib = [], J = (a, b, t, c = OR) => { const it = beam([0,0,0],[1,0,0], t, c); it.a = a; it.b = b; jib.push(it); return it; };
  J([-7,.6,.5],[JL,.6,.5],.13); J([-7,.6,-.5],[JL,.6,-.5],.13); J([0,1.9,0],[JL,1.5,0],.13);
  for (let i = 0; i < 14; i++) { const x = i*JL/14, f = i % 2 ? .5 : -.5; J([x,.6,f],[x+JL/28,1.72,0],.07); J([x+JL/28,1.72,0],[x+JL/14,.6,-f],.07); }
  J([0,.6,0],[0,4.4,0],.2); J([0,4.4,0],[-6.6,.7,0],.07); J([0,4.4,0],[JL*.62,1.7,0],.07);
  const weight = beam([0,0,0],[1,0,0], 1.5, [.42,.47,.46]); weight.a = [-7,-.1,0]; weight.b = [-5,-.1,0]; jib.push(weight);
  const rope = beam([0,0,0],[0,1,0], .06, DK), rope2 = beam([0,0,0],[0,1,0], .05, DK), rope3 = beam([0,0,0],[0,1,0], .05, DK);
  const load = box([0,0,0], [3.1,1.7,1.7], [.96,.96,.945]); load.d[19] = .3;

  const N = items.length, data = new Float32Array(N*20); items.forEach((it, i) => { it.i = i; data.set(it.d, i*20); });
  const cube = []; for (const [n, u, v] of [[[0,0,1],[1,0,0],[0,1,0]],[[0,0,-1],[-1,0,0],[0,1,0]],[[1,0,0],[0,0,-1],[0,1,0]],[[-1,0,0],[0,0,1],[0,1,0]],[[0,1,0],[1,0,0],[0,0,-1]],[[0,-1,0],[1,0,0],[0,0,1]]])
    for (const [a, b] of [[-1,-1],[1,-1],[1,1],[-1,-1],[1,1],[-1,1]]) cube.push(...[0,1,2].map(i => (n[i]+u[i]*a+v[i]*b)/2), ...n);
  const buf = (d, m = gl.STATIC_DRAW) => { const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b); gl.bufferData(gl.ARRAY_BUFFER, d, m); return b; };
  const vao = gl.createVertexArray(); gl.bindVertexArray(vao); buf(new Float32Array(cube));
  gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0,3,gl.FLOAT,false,24,0); gl.enableVertexAttribArray(1); gl.vertexAttribPointer(1,3,gl.FLOAT,false,24,12);
  const ibuf = buf(data, gl.DYNAMIC_DRAW);
  for (let i = 0; i < 5; i++) { gl.enableVertexAttribArray(2+i); gl.vertexAttribPointer(2+i,4,gl.FLOAT,false,80,i*16); gl.vertexAttribDivisor(2+i,1); }
  const upd = it => { gl.bindBuffer(gl.ARRAY_BUFFER, ibuf); gl.bufferSubData(gl.ARRAY_BUFFER, it.i*80, it.d, 0, 12); };
  const quads = v => { const a = gl.createVertexArray(); gl.bindVertexArray(a); buf(new Float32Array(v)); gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0,3,gl.FLOAT,false,20,0); gl.enableVertexAttribArray(1); gl.vertexAttribPointer(1,2,gl.FLOAT,false,20,12); return a; };

  /* painted names */
  const A = document.createElement('canvas'); A.width = 1024; A.height = BENCH*128; const cx = A.getContext('2d'); cx.fillStyle = '#000'; cx.fillRect(0,0,1024,A.height); cx.fillStyle = '#fff'; cx.textBaseline = 'middle';
  const lv = []; labels.forEach((l, i) => { cx.font = '800 118px Archivo, Arial Black, sans-serif'; const w = cx.measureText(NAMES[i]).width; const px = Math.min(118, 118*990/w);
    cx.font = `800 ${px}px Archivo, Arial Black, sans-serif`; const tw = cx.measureText(NAMES[i]).width; cx.fillText(NAMES[i], 10, i*128+66);
    const sc = l.w/tw, x0 = l.x-l.w/2-10*sc, x1 = x0+(tw+20)*sc, h = 64*sc, u1 = (tw+20)/1024, v0 = i/BENCH, v1 = (i+1)/BENCH;
    lv.push(x0,l.y-h,l.z,0,v1, x1,l.y-h,l.z,u1,v1, x1,l.y+h,l.z,u1,v0, x0,l.y-h,l.z,0,v1, x1,l.y+h,l.z,u1,v0, x0,l.y+h,l.z,0,v0); });
  const dvao = quads(lv), tex = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, tex); gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,gl.RGBA,gl.UNSIGNED_BYTE,A); gl.generateMipmap(gl.TEXTURE_2D);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
  const af = gl.getExtension('EXT_texture_filter_anisotropic'); if (af) gl.texParameterf(gl.TEXTURE_2D, af.TEXTURE_MAX_ANISOTROPY_EXT, 4);
  const wv = [[-10.5,-9.6],[10.5,-9.6],[10.5,61],[-10.5,-9.6],[10.5,61],[-10.5,61]].flatMap(([x,z]) => [x,WATER,z,0,0]), wvao = quads(wv);

  /* shadow map and mirror */
  const small = Math.min(screen.width, screen.height) < 700, SM = small ? 1536 : 2048;
  const stex = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, stex); gl.texStorage2D(gl.TEXTURE_2D,1,gl.DEPTH_COMPONENT24,SM,SM);
  for (const [k, v] of [[gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE],[gl.TEXTURE_COMPARE_FUNC, gl.LEQUAL],[gl.TEXTURE_MIN_FILTER, gl.LINEAR],[gl.TEXTURE_MAG_FILTER, gl.LINEAR],[gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE],[gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
  const sfb = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, sfb); gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, stex, 0); gl.drawBuffers([gl.NONE]); gl.readBuffer(gl.NONE);
  const mid = [0, 15, 4], sunE = mid.map((v, i) => v + SUN[i]*90), sunM = mul(ortho(48, 10, 175), look(sunE, mid).m);
  const mtex = gl.createTexture(), mdep = gl.createRenderbuffer(), mfb = gl.createFramebuffer(); let mw2 = 0, mh2 = 0;

  const S = { cam: { x:0, y:37, z:46, tx:0, ty:33, tz:-10, fov:50 }, dusk: 0, lift: 0, px: 0, py: 0, swing: 0, quality: 1, lite: false, labels: NAMES };
  const rip = new Float32Array(24).fill(-99); let ri = 0, basis = null, tanY = 1, asp = 1, eye = [0,0,0], now = 0, frame = 0, hot = null, lastW = 0, lastH = 0;

  S.resize = () => { const cap = small ? 1.6 : 1.5, d = Math.min(devicePixelRatio || 1, cap)*S.quality, w = Math.round(canvas.clientWidth*d), h = Math.round(canvas.clientHeight*d);
    if (!w || !h || (w === lastW && h === lastH)) return; canvas.width = lastW = w; canvas.height = lastH = h; mw2 = Math.max(2, w >> 1); mh2 = Math.max(2, h >> 1);
    gl.bindTexture(gl.TEXTURE_2D, mtex); gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,mw2,mh2,0,gl.RGBA,gl.UNSIGNED_BYTE,null);
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR],[gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE],[gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    gl.bindRenderbuffer(gl.RENDERBUFFER, mdep); gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT16, mw2, mh2);
    gl.bindFramebuffer(gl.FRAMEBUFFER, mfb); gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, mtex, 0); gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, mdep); };
  const ray = (nx, ny) => V.norm([0,1,2].map(i => basis.x[i]*nx*tanY*asp + basis.y[i]*ny*tanY - basis.z[i]));
  /* what is under the pointer: a stone to slide out, or the lake */
  S.pick = (nx, ny) => { if (!basis) return null; const d = ray(nx, ny); let best = null, bt = 1e9;
    for (const it of stones) { let a = 0, b = 1e9; for (let i = 0; i < 3; i++) { const lo = (it.c[i]-it.s[i]/2-eye[i])/d[i], hi = (it.c[i]+it.s[i]/2-eye[i])/d[i]; a = Math.max(a, Math.min(lo,hi)); b = Math.min(b, Math.max(lo,hi)); }
      if (a < b && a < bt) { bt = a; best = it; } }
    if (d[1] < 0) { const t = (WATER-eye[1])/d[1], x = eye[0]+d[0]*t, z = eye[2]+d[2]*t; if (t < bt && Math.abs(x) < 10.5 && z > -9.6) return { water: [x, z] }; }
    return best ? { stone: best, name: NAMES[best.bench] } : null; };
  S.hover = it => { if (hot && hot !== it) hot.want = 0; hot = it; if (it) it.want = .95; };
  S.ripple = (x, z, a = 1) => { rip.set([x, z, now, a], ri*4); ri = (ri+1) % 6; };

  const common = (p, vp, flip) => { gl.useProgram(p.p); const u = p.u; gl.uniformMatrix4fv(u.uVP, false, vp); if (u.uFlip) gl.uniform1f(u.uFlip, flip);
    if (u.uSunM) gl.uniformMatrix4fv(u.uSunM, false, sunM); if (u.uSun) gl.uniform3fv(u.uSun, SUN); if (u.uDusk) gl.uniform1f(u.uDusk, S.dusk); if (u.uEye) gl.uniform3fv(u.uEye, eye);
    if (u.uShadow) { gl.activeTexture(gl.TEXTURE1); gl.bindTexture(gl.TEXTURE_2D, stex); gl.uniform1i(u.uShadow, 1); } gl.activeTexture(gl.TEXTURE0); return u; };
  const world = (vp, flip) => { gl.enable(gl.DEPTH_TEST); gl.depthMask(true); gl.clear(gl.DEPTH_BUFFER_BIT);
    common(P.box, vp, flip); gl.bindVertexArray(vao); gl.drawArraysInstanced(gl.TRIANGLES, 0, 36, N);
    let u = common(P.sky, vp, flip); gl.uniform3fv(u.uX, basis.x); gl.uniform3fv(u.uY, basis.y); gl.uniform3fv(u.uZ, basis.z); gl.uniform2f(u.uT, tanY*asp, tanY); gl.uniform1f(u.uEyeY, eye[1]);
    gl.depthFunc(gl.LEQUAL); gl.drawArrays(gl.TRIANGLES, 0, 3);
    u = common(P.decal, vp, flip); gl.bindTexture(gl.TEXTURE_2D, tex); gl.uniform1i(u.uTex, 0); gl.enable(gl.BLEND); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA); gl.depthMask(false); gl.bindVertexArray(dvao); gl.drawArrays(gl.TRIANGLES, 0, BENCH*6); gl.disable(gl.BLEND); gl.depthMask(true); };

  S.render = time => { now = time; S.resize(); if (!lastW) return; asp = lastW/lastH;
    const ang = Math.PI + .30 + S.swing + Math.sin(time*.11)*.05, ca = Math.cos(ang), sa = Math.sin(ang), T = p => [CX + p[0]*ca + p[2]*sa, CT + p[1], CZ - p[0]*sa + p[2]*ca];
    for (const j of jib) { j.set(T(j.a), T(j.b)); upd(j); }
    const tr = T([7.4, .5, 0]), sw = Math.sin(time*.8)*.22, ly = 27 - S.lift*21.5, lp = [tr[0]+sw, ly, tr[2]+Math.cos(time*.63)*.14], ry = time*.10 + S.lift*1.6;
    rope.set(tr, [lp[0], ly+2.6, lp[2]]); upd(rope);
    const rc = Math.cos(ry), rs = Math.sin(ry), off = s => [lp[0]+rc*s, ly+.85, lp[2]-rs*s]; rope2.set([lp[0], ly+2.6, lp[2]], off(-1.3)); rope3.set([lp[0], ly+2.6, lp[2]], off(1.3)); upd(rope2); upd(rope3);
    put(load, lp, load.s, [rc,0,-rs], [0,1,0], [rs,0,rc]); upd(load);
    for (const it of stones) if (Math.abs(it.want-it.pull) > .002) { it.pull += (it.want-it.pull)*.14; for (let r = 0; r < 3; r++) it.d[r*4+3] = it.c[r]+it.dir[r]*it.pull; upd(it); }

    const c = S.cam; eye = [c.x + S.px*1.3, c.y - S.py*.8, c.z]; const L = look(eye, [c.tx + S.px*.3, c.ty, c.tz]); basis = L;
    const fov = c.fov*Math.PI/180; tanY = Math.tan(fov/2); const vp = mul(persp(fov, asp, .5, 420), L.m);

    gl.disable(gl.BLEND); gl.enable(gl.DEPTH_TEST); gl.depthMask(true); gl.depthFunc(gl.LEQUAL);
    if (!S.lite || frame % 4 === 0) { gl.bindFramebuffer(gl.FRAMEBUFFER, sfb); gl.viewport(0,0,SM,SM); gl.clear(gl.DEPTH_BUFFER_BIT); gl.useProgram(P.sh.p); gl.uniformMatrix4fv(P.sh.u.uVP, false, sunM); gl.bindVertexArray(vao); gl.drawArraysInstanced(gl.TRIANGLES,0,36,N); } frame++;
    gl.bindFramebuffer(gl.FRAMEBUFFER, mfb); gl.viewport(0,0,mw2,mh2); world(vp, 1);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null); gl.viewport(0,0,lastW,lastH); world(vp, 0);
    const u = common(P.water, vp, 0); gl.bindTexture(gl.TEXTURE_2D, mtex); gl.uniform1i(u.uTex, 0); gl.uniform2f(u.uRes, lastW, lastH); gl.uniform1f(u.uTime, time); gl.uniform4fv(u.uRip, rip); gl.bindVertexArray(wvao); gl.drawArrays(gl.TRIANGLES,0,6); };
  S.lost = false; canvas.addEventListener('webglcontextlost', e => { e.preventDefault(); S.lost = true; });
  return S;
};
})();
