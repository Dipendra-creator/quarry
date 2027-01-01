/* The opening: a crayon box with one crayon for every database. Scrolling makes them draw Quarry, and then the drawing works. */
{
const $ = (s, e = document) => e.querySelector(s), $$ = (s, e = document) => [...e.querySelectorAll(s)], W = WAX;
gsap.registerPlugin(ScrollTrigger);
const still = matchMedia('(prefers-reduced-motion: reduce)').matches, touch = matchMedia('(hover: none)').matches;
const hero = $('#top'), stick = $('.stick', hero), win = $('#win'), sheet = $('#sheet'), scrap = $('#scrap'), kit = $('#kit'), clamp = gsap.utils.clamp(0, 1), mix = gsap.utils.interpolate;
const seg = (p, a, b) => clamp((p-a)/(b-a)), ez = t => t*t*(3-2*t);

/* ---------- eleven crayons ---------- */
const DB = window.QDB = [['PostgreSQL','#0f8f7e'],['MySQL','#f2711c'],['SQL Server','#4a58c9'],['SQLite','#f0b400'],['MongoDB','#57a639'],['Redis','#e23b3b'],['MariaDB','#8a5a3c'],['CockroachDB','#7b4bb3'],['TiDB','#e0559a'],['ClickHouse','#2c8fd6'],['YugabyteDB','#4a4c55']];
const CR = DB.map(([name, col], i) => ({ name, col, i, b: 0, up: 0, pop: still ? 1 : 0, tx: 0, ty: 0, x: 0, y: 0, el: null }));
const PEN = { name: 'pencil', b: 0, up: 0, pop: 1, tx: 0, ty: 0, x: 0, y: 0, el: null };
const back = document.createElement('canvas'), front = document.createElement('canvas'); back.className = 'bx0'; front.className = 'bx1'; kit.append(back, front);
CR.forEach(c => { const b = document.createElement('button'); b.type = 'button'; b.className = 'cr'; b.setAttribute('aria-label', `Draw with the ${c.name} crayon`); b.append(c.cv = document.createElement('canvas')); kit.append(b); c.el = b; });
{ const d = document.createElement('div'); d.className = 'cr pen'; d.append(PEN.cv = document.createElement('canvas')); kit.append(d); PEN.el = d; }

/* ---------- made-up data ---------- */
const CAT = ['Books', 'Garden', 'Kitchen', 'Toys'], COL = CAT.map((_, i) => DB[i][1]);
const RAW = [[208,195,217,241,206,197,229,219,239,227,165,183,202,226,253,190],[110,94,117,111,158,103,115,92,98,96,115,156,152,101,123,140],[97,119,124,111,136,131,113,124,131,119,144,132,163,81,147,117],[175,185,208,180,207,186,202,246,208,184,231,222,204,218,196,216]];
const month = i => `${2025+(i/12|0)}-${String(i%12+1).padStart(2, '0')}`, rows = [];
for (let i = 0; i < 16; i++) CAT.forEach((c, k) => rows.push([month(i), c, RAW[k][i]*100 + (i*37+k*53) % 97, i, k]));
const LIMITS = [0, 12000, 18000, 22000]; let lim = 0;

/* ---------- the window ---------- */
$('#panes').innerHTML = `<div class="pt p-title"><span class="db">PostgreSQL : shop</span><span class="pill"><b>Read only</b><span>Full access</span></span></div>
<div class="pt p-side"><h4>Connections</h4>${DB.map(([x], i) => `<span class="${i ? '' : 'on'}">${x}</span>`).join('')}</div>
<div class="pt p-sql"><pre><i>select</i> month, category, revenue\n<i>from</i> monthly_revenue\n<i>where</i> revenue > <button class="num" type="button" aria-label="Change the limit"></button>\n<i>order by</i> month;</pre><div class="run"><span id="ms" role="status"></span><button type="button" class="btn teal" id="go">Run</button></div></div>
<div class="pt p-grid"></div>
<div class="pt p-chart"><div class="key">${CAT.map((c, i) => `<span style="--c:${COL[i]}">${c}</span>`).join('')}</div><canvas id="plot" role="img" aria-label="Line chart of revenue by month for four categories"></canvas></div>`;
const P = Object.fromEntries(['title', 'side', 'sql', 'grid', 'chart'].map(n => [n, $('.p-'+n, win)])), plot = $('#plot');
let ww, wh, vw, vh, small, tall, bw, bh, cw, cl, box = {}, G = {}, A, chart = [], E = 14;
const size = () => { vw = innerWidth; vh = still ? innerHeight : stick.clientHeight; small = vw < 800; tall = vw <= 900;
  ww = Math.round(small ? Math.min(vw-28, 600) : Math.min(980, vw*.9, vh*1.24)); wh = Math.round(small ? Math.min(vh-196, 570) : Math.min(ww*.66, vh-190)); const T = 48;
  const put = (n, x, y, w, h) => { G[n] = [x, y, w, h]; Object.assign(P[n].style, { left: x+'px', top: y+'px', width: w+'px', height: h+'px' }); };
  Object.assign(win.style, { width: ww+'px', height: wh+'px', marginLeft: -ww/2+'px', marginTop: -wh/2-(small ? 14 : 12)+'px' }); put('title', 0, 0, ww, T); P.side.hidden = small;
  if (small) { const a = 166, b = Math.round((wh-T-a)*.57); put('sql', 0, T, ww, a); put('chart', 0, T+a, ww, b); put('grid', 0, T+a+b, ww, wh-T-a-b); G.side = null; }
  else { const s = Math.round(ww*.20), a = Math.max(176, Math.round(wh*.35)), g = Math.round((ww-s)*.42); put('side', 0, T, s, wh-T); put('sql', s, T, ww-s, a); put('grid', s, T+a, g, wh-T-a); put('chart', s+g, T+a, ww-s-g, wh-T-a); }
  /* the drawing of the window: first in pencil, then in colour */
  W.fit(sheet, ww+E*2, wh+E*2).translate(E, E); W.seed(77); const L = (a, b, c, d, w = 1.9) => W.strokes(a, b, c, d, w, W.lead);
  const g = G.grid, c = G.chart, lines = [...L(0, 0, ww, 0, 2.6), ...L(ww, 0, ww, wh, 2.6), ...L(ww, wh, 0, wh, 2.6), ...L(0, wh, 0, 0, 2.6), ...L(0, T, ww, T), ...(G.side ? L(G.side[2], T, G.side[2], wh) : []), ...L(ww, g[1] < c[1] ? g[1] : c[1], G.side ? G.side[2] : 0, g[1] < c[1] ? g[1] : c[1]), ...(small ? L(0, g[1], ww, g[1]) : L(c[0], c[1], c[0], wh)), ...L(g[0], g[1]+30, g[0]+g[2], g[1]+30, 1.4)];
  for (let y = g[1]+57; y < g[1]+g[3]-8; y += 27) lines.push(...L(g[0]+6, y, g[0]+g[2]-6, y, .8));
  const cols = [W.colour('#ffd95e', 2, 2, ww-4, T-4, 13, -.9, 3, .92), W.colour('#ffc08f', g[0]+3, g[1]+3, g[2]-6, 25, 11, -.8, 1, .92)]; if (G.side) cols.push(W.colour('#aedcf4', 3, T+4, G.side[2]-6, wh-T-8, 17, -.95, 9, .85)); else cols.push(W.colour('#d4efe4', 3, T+4, ww-6, G.sql[3]-8, 17, -.95, 0, .7));
  const paper = [{ f: x => { x.fillStyle = '#fffefb'; x.fillRect(0, 0, ww, wh); }, x: 0, y: 0, who: 'pencil' }];
  A = W.play(sheet, [...paper, ...lines, ...W.weave(...cols)], 1, Math.ceil((lines.length+1+cols.reduce((a, q) => a+q.length, 0))/8)); A.cut = (lines.length+1)/A.ops.length;
  A.starts = Object.fromEntries(cols.filter(col => col.length).map(col => [col[0].who, col[0]]));
  /* the box and its crayons */
  bw = Math.round(tall ? Math.max(110, Math.min(vw*.62, 360, (vh-$('.playline').offsetTop-$('.playline').offsetHeight-10)/1.44)) : Math.min(430, vw*.32, vh*.56)); bh = Math.round(bw*.62); cw = Math.round((bw-22)/6.25); cl = Math.round(bw*1.12);
  W.carton(bw, bh+bw*.07, 1, back); W.carton(bw, bh, 0, front); CR.forEach(c => W.crayon(c.col, c.name, cw, cl, c.cv)); PEN.w = Math.round(cw*.5); W.pencil(PEN.w, Math.round(cl*1.05), PEN.cv);
  box.x = tall ? vw/2-bw/2 : Math.min(vw*.735, vw/2+440)-bw/2; box.y = tall ? vh-bh*.86 : Math.min(vh*.93, vh*.5+bw*.76)-bh;
  W.fit(scrap, vw, vh); delete scrap.dataset.drawn; draw(); };

/* ---------- rows and chart ---------- */
const sizePlot = () => { const w = G.chart[2]-8, h = G.chart[3]-42; const x = W.fit(plot, w, h); return [x, w, h]; };
const draw = () => { const hit = rows.filter(r => r[2] > LIMITS[lim]); $('.num', win).textContent = LIMITS[lim]; $('#ms').textContent = `${hit.length} rows`;
  const n = Math.max(2, Math.floor((G.grid[3]-32)/27)); P.grid.innerHTML = '<div><span>month</span><span>category</span><span>revenue</span></div>' + hit.slice(0, n).map(r => `<div><span>${r[0]}</span><span>${r[1]}</span><span>${r[2].toLocaleString('en-US')}</span></div>`).join('');
  const [c, w, h] = sizePlot(), X = i => 44+i*(w-62)/15, Y = v => h-28-(v/27000)*(h-38), L = LIMITS[lim]; W.seed(8);
  chart = CAT.map((_, k) => { const ops = []; for (let i = 0; i < 16; i++) { const a = hit.find(q => q[3] === i && q[4] === k), b = hit.find(q => q[3] === i+1 && q[4] === k); if (!a) continue; const bx = b ? X(i+1) : X(i)+3, by = b ? Y(b[2]) : Y(a[2]), m = b ? 3 : 1; if (!b && i && hit.some(q => q[3] === i-1 && q[4] === k)) continue;
      for (let j = 0; j < m; j++) ops.push([X(i)+(bx-X(i))*j/m, Y(a[2])+(by-Y(a[2]))*j/m, X(i)+(bx-X(i))*(j+1)/m, Y(a[2])+(by-Y(a[2]))*(j+1)/m]); } return ops; });
  chart.base = () => { c.clearRect(0, 0, w, h); W.seed(8); [0, 10000, 20000].forEach(v => W.line(c, 44, Y(v), w-14, Y(v), v ? .8 : 1.7, v ? '#a9a8a6' : W.lead, .8)); W.line(c, 44, 4, 44, h-26, 1.7); if (L) for (let i = 0; i < 15; i++) W.line(c, 48+i*(w-66)/15, Y(L), 48+(i+.55)*(w-66)/15, Y(L), 2, '#d9480f', .6);
    c.fillStyle = '#55545a'; c.font = '13px Shantell,system-ui'; c.textAlign = 'right'; (h < 100 ? [0, 20000] : [0, 10000, 20000]).forEach(v => c.fillText(v/1000+'K', 38, Y(v)+4)); [0, 5, 10, 15].forEach(i => { c.textAlign = i === 15 ? 'right' : i ? 'center' : 'left'; c.fillText(month(i), i === 15 ? w-8 : i ? X(i) : 40, h-8); }); };
  chart.ink = (k, a, b) => { for (let i = a; i < b; i++) { W.seed(k*100+i+3); W.mark(c, COL[k], small ? 4.6 : 5.6, ...chart[k][i], 0, 1.15); } };
  chart.done = [0, 0, 0, 0]; chart.base(); };
const chartTo = p => { chart.forEach((ops, k) => { const n = Math.round(p*ops.length); if (n > chart.done[k]) { chart.ink(k, chart.done[k], n); chart.done[k] = n; } }); };
let busy = null;
const run = () => {
  busy?.kill();
  draw();
  if (still) return chartTo(1);
  const trace = { p: 0 };
  busy = gsap.timeline({ onComplete: () => { busy = null; } })
    .to(trace, { p: 1, duration: 1.3, ease: 'power1.inOut', onUpdate: () => chartTo(trace.p) }, .2)
    .from([...P.grid.children].slice(1), { opacity: 0, x: -10, duration: .22, stagger: .045 }, .18);
};

/* ---------- where everything is, every frame ---------- */
const S = { p: 0 };
const sketch = .075, colour = .315, finish = .565;
const liftAt = (p, start, end) => seg(p, start-.045, start) * (1-seg(p, end, end+.04));
const home = c => { const k = c.i, f = k < 6, n = f ? k : k-6, x = f ? 11+cw*.02+n*(bw-22)/6 : 11+cw*.55+n*(bw-22)/5.35, tilt = [-2.2, 1.2, -.8, 1.4, -1, 2.4, -3, 1.8, -1.4, 2, 3.2][k]; return [box.x+x, box.y+(f ? -cl*.545 : -cl*.73)+[0, 8, -5, 4, -7, 3, 2, -8, 5, -3, 4][k]*bw/400, tilt]; };
const place = (el, x, y, r) => { el.style.transform = `translate3d(${x.toFixed(1)}px,${y.toFixed(1)}px,0) rotate(${r.toFixed(2)}deg)`; };
const frame = (t, dt) => { const p = S.p, wx = vw/2-ww/2, wy = vh/2-wh/2-(small ? 14 : 12), sink = ez(seg(p, .015, .2))*(vh-box.y+cl), beat = Math.floor(t*6);
  // The drawing and its tools share one playhead, including when reversing.
  A.to(seg(p, sketch, colour)*A.cut + seg(p, colour, finish)*(1-A.cut));
  sheet.style.opacity = p >= sketch ? 1 : 0;
  place(back, box.x-W.M, box.y-bw*.07-W.M+sink, 0); place(front, box.x-W.M, box.y-W.M+sink, 0);
  const lift = liftAt(p, colour, finish);
  const tilt = mix(-24, 18, seg(p, colour, finish));
  const resting = p < .06;
  if (kit.classList.contains('rest') !== resting) {
    kit.inert = !resting;
    kit.classList.toggle('rest', resting);
    if (!resting && flying) underline(pick, false);
  }
  CR.forEach(c => {
    if (busy && c.i < 4) {
      const ops = chart[c.i], q = ops[Math.max(0, chart.done[c.i]-1)];
      if (q) {
        const x = wx+G.chart[0]+4, y = wy+G.chart[1]+38;
        const offset = chart.done[c.i] ? 2 : 0;
        return step(c, x+q[offset], y+q[offset+1], 30+c.i*7, sink, dt, t, beat);
      }
    }
    if (c === flying?.crayon) return step(c, c.tx, c.ty, 34, sink, dt, t, beat);
    const o = A.tip[c.i] || A.starts[c.i];
    const angle = c.i === 3 ? tilt : c.i === 9 ? -12 : small ? tilt+6 : 31;
    step(c, wx+(o?.x || 0), wy+(o?.y || 0), angle, sink, dt, t, beat, o ? lift : 0);
  });
  const o = A.tip.pencil;
  step(PEN, wx+(o?.x || 0), wy+(o?.y || 0), 30, sink, dt, t, beat, liftAt(p, sketch, colour));
};
const step = (c, gx, gy, a, sink, dt, t, beat, lift = 0) => {
  // Only timed actions (underline and chart) need a separate flight animation.
  const moving = (busy && chart[c.i]?.length) || c === flying?.crayon;
  c.b += ((moving ? 1 : 0)-c.b)*(1-Math.exp(-dt/70));
  if (c.b < .002) c.b = 0;
  if (c.b > .998) c.b = 1;
  if (moving || lift) { c.x = gx; c.y = gy; }
  const pen = c === PEN, [hx, hy, hr] = pen ? [vw+260, vh*.7, 20] : home(c);
  const b = ez(Math.max(lift, c.b)), w = pen ? PEN.w : cw;
  const hy1 = hy+sink-c.up*cl*.13+(1-c.pop)*cl*.8;
  const boil = still || b > .05 ? 0 : ((beat*7+(c.i || 0)*5) % 5-2)*.16;
  const wob = b > .9 ? Math.sin(t*23+(c.i || 0))*1.6 : 0;
  const X = mix(hx, c.x-w/2, b), Y = mix(hy1, c.y, b)-Math.sin(Math.PI*b)*vh*.10;
  place(c.el, X-W.M, Y-W.M, mix(hr+boil, a+wob, b));
  if (!pen) c.el.style.pointerEvents = b > .05 ? 'none' : '';
  c.el.style.zIndex = b > .45 || pen ? 6 : c.i < 6 ? 2 : 1;
};

/* ---------- drawing on the page ---------- */
let pick = 0;
const pen = i => {
  pick = i;
  if (touch) return;
  const c = document.createElement('canvas');
  c.width = c.height = 40;
  const x = c.getContext('2d'); x.translate(3, 3); x.rotate(-.65); x.drawImage(CR[i].cv, -9, -2, 18, 18*CR[i].cv.height/CR[i].cv.width); stick.style.cursor = `url(${c.toDataURL()}) 3 3, crosshair`; };
const word = $('#word'), under = $('#ul'); let flying = null, chosen = false;
const underline = (i, animate = !still) => {
  // Stop the previous flight without changing the scroll animation's crayon state.
  if (flying) {
    flying.timeline.kill();
    flying = null;
  }
  const w = word.offsetWidth+16, h = 26, c = CR[i], x = W.fit(under, w, h), ops = []; W.seed(i+40); let px = 4, py = 12; for (let j = 1; j <= 14; j++) { const nx = 4+(w-10)*j/14, ny = 12+Math.sin(j*.8+i)*2.4-j*.15; ops.push([px, py, nx, ny]); px = nx; py = ny; } for (let j = 1; j <= 9; j++) { const nx = w-6-(w*.62)*j/9, ny = 13+j*.75; ops.push([px, py, nx, ny]); px = nx; py = ny; }
  const ink = (a, b) => { for (let j = a; j < b; j++) { W.seed(j+i*50); W.mark(x, c.col, 7.5, ...ops[j], 0, 1.1); } }; if (!animate) return ink(0, ops.length);
  const r = under.getBoundingClientRect(), s = stick.getBoundingClientRect();
  let n = 0;
  const X0 = r.left-s.left, Y0 = r.top-s.top; c.tx = X0+4; c.ty = Y0+12; if (c.b < .05) { c.x = c.tx; c.y = c.ty; }
  const timeline = gsap.timeline({ onComplete: () => { flying = null; } });
  flying = { crayon: c, timeline };
  timeline.to({}, { duration: .5 }).to({ q: 0 }, { q: 1, duration: .75, ease: 'power1.inOut', onUpdate() { const m = Math.round(this.targets()[0].q*ops.length); if (m > n) { ink(n, m); n = m; const o = ops[m-1]; c.tx = X0+o[2]; c.ty = Y0+o[3]; } } }).to({}, { duration: .12 }); };
CR.forEach((c, i) => {
  c.el.addEventListener('pointerenter', () => { if (!touch) gsap.to(c, { up: 1, duration: .35, ease: 'back.out(2.5)', overwrite: 'auto' }); });
  c.el.addEventListener('pointerleave', () => gsap.to(c, { up: 0, duration: .4, overwrite: 'auto' }));
  c.el.addEventListener('focus', () => gsap.to(c, { up: 1, duration: .3, overwrite: 'auto' }));
  c.el.addEventListener('blur', () => gsap.to(c, { up: 0, duration: .3, overwrite: 'auto' }));
  c.el.addEventListener('click', () => {
    if (S.p >= .06) return;
    chosen = true;
    pen(i);
    underline(i);
  });
});

// Only capture touch gestures that start on a crayon. Swiping the paper still scrolls.
let stroke = null;
const preventScroll = e => { if (!e.ctrlKey && e.cancelable) e.preventDefault(); };
const at = e => {
  const r = stick.getBoundingClientRect();
  return [e.clientX-r.left, e.clientY-r.top];
};
stick.addEventListener('pointerdown', e => {
  if (!vw || stroke || !e.isPrimary || e.button || S.p >= .06) return;
  const button = e.target.closest('button.cr');
  if (!button && (e.pointerType === 'touch' || e.target.closest('a,button') || at(e)[1] > vh)) return;
  e.preventDefault();
  const crayon = button && CR.find(c => c.el === button);
  (button || stick).setPointerCapture(e.pointerId);
  stroke = { id: e.pointerId, last: at(e), crayon };
  window.addEventListener('wheel', preventScroll, { passive: false });
});
stick.addEventListener('pointermove', e => {
  if (!stroke || stroke.id !== e.pointerId) return;
  const q = at(e), last = stroke.last;
  if (Math.hypot(q[0]-last[0], q[1]-last[1]) < 5) return;
  if (stroke.crayon) {
    chosen = true;
    pen(stroke.crayon.i);
    stroke.crayon = null;
    // A drag ends on the paper, so it won't also fire the button's click animation.
    stick.setPointerCapture(e.pointerId);
    underline(pick, false);
  }
  W.mark(scrap.getContext('2d'), CR[pick].col, 13, ...last, ...q, 0, 1);
  if (!scrap.dataset.drawn) scrap.dataset.drawn = 'true';
  stroke.last = q;
});
const endStroke = e => {
  if (!stroke || (e.pointerId != null && e.pointerId !== stroke.id)) return;
  if (e.type === 'lostpointercapture' && stick.hasPointerCapture(stroke.id)) return;
  stroke = null;
  window.removeEventListener('wheel', preventScroll);
};
for (const name of ['pointerup', 'pointercancel', 'lostpointercapture']) stick.addEventListener(name, endStroke);
window.addEventListener('blur', endStroke);

/* ---------- start ---------- */
const words = v => gsap.set($$('.pt', win), { opacity: v });
const begin = () => { size(); pen(0); if (still) { kit.classList.add('rest'); win.classList.add('live'); A.to(1); chartTo(1); S.p = 0; sheet.style.opacity = 1; frameStill(); underline(0); return; }
  hero.classList.add('on'); kit.classList.add('rest'); win.inert = true; gsap.ticker.add((t, dt) => { if (seen && !document.hidden) frame(t, dt); });
  gsap.from([back, front], { opacity: 0, duration: .35 }); CR.forEach((c, i) => gsap.to(c, { pop: 1, duration: .8, ease: 'back.out(1.7)', delay: .15+[0, 5, 2, 7, 1, 8, 3, 9, 4, 6, 10][i]*.055 })); gsap.delayedCall(1.25, () => !chosen && underline(0, S.p < .05));
  words(0);
  gsap.set('#under', { autoAlpha: 0 });
  let ran = false;
  const tl = gsap.timeline({
    defaults: { ease: 'none' },
    scrollTrigger: { trigger: hero, start: 'top top', end: 'bottom bottom', scrub: .1 },
    onUpdate() {
      const hidden = S.p <= finish + .04;
      if (win.inert !== hidden) {
        win.inert = hidden;
        win.classList.toggle('live', !hidden);
      }
      if (S.p > finish + .05 && !ran) { ran = true; run(); }
      if (S.p < finish && ran) {
        ran = false;
        busy?.kill();
        busy = null;
        draw();
      }
    }
  });
  tl.to(S, { p: 1, duration: 1 }, 0)
    .fromTo('.intro', { y: 0, opacity: 1 }, { y: () => -vh*.5, opacity: 0, duration: .125 }, 0)
    .to(scrap, { opacity: 0, duration: .06 }, .03)
    .set('.intro', { visibility: 'hidden' }, .13)
    .to($$('.pt', win), { opacity: 1, duration: .05, stagger: .012 }, finish-.035)
    .to('#under', { autoAlpha: 1, duration: .05 }, finish+.055);
};
const frameStill = () => { place(back, box.x-W.M, box.y-bw*.07-W.M, 0); place(front, box.x-W.M, box.y-W.M, 0); CR.forEach(c => { const [x, y, r] = home(c); place(c.el, x-W.M, y-W.M, r); c.el.style.zIndex = c.i < 6 ? 2 : 1; }); PEN.el.hidden = true; };
let seen = true; new IntersectionObserver(e => { seen = e[0].isIntersecting; }).observe(hero);
let lw = innerWidth, lh = innerHeight; addEventListener('resize', () => { if (innerWidth === lw && (touch || innerHeight === lh)) return; lw = innerWidth; lh = innerHeight; size(); underline(pick, false); if (still) { A.to(1); frameStill(); } chartTo(1); });
$('#go').onclick = run; $('.num', win).onclick = () => { lim = (lim+1) % LIMITS.length; run(); };
const fonts = Promise.race([Promise.allSettled(['400', '600', '800'].map(w => document.fonts.load(w+' 20px Shantell'))), new Promise(r => setTimeout(r, 2500))]); window.QREADY = fonts.then(begin);

/* ---------- the box again, beside the install card ---------- */
QREADY.then(() => { const bench = $('#bench'); if (!bench || innerWidth <= 900) return; const copy = c => { const n = document.createElement('canvas'); n.width = c.width; n.height = c.height; n.style.width = c.style.width; n.style.height = c.style.height; n.getContext('2d').drawImage(c, 0, 0); bench.append(n); return n; };
  bench.style.width = bw+'px'; bench.style.height = bh+'px'; const b0 = copy(back), cs = CR.map(c => { const n = copy(c.cv), [x, y, r] = home(c); n.style.zIndex = c.i < 6 ? 2 : 1; return [n, x-box.x, y-box.y, r]; }), b1 = copy(front); b1.style.zIndex = 3; place(b0, -W.M, -bw*.07-W.M, 0); place(b1, -W.M, -W.M, 0);
  const set = v => cs.forEach(([n, x, y, r], i) => { const k = ez(seg(v, .16+i*.022, .36+i*.022)); place(n, x-W.M+(1-k)*(i % 2 ? 60 : -40), y-W.M-(1-k)*vh*.75, r+(1-k)*(i % 2 ? 24 : -18)); }); set(still ? 1 : 0); if (!still) ScrollTrigger.create({ trigger: '#install', start: 'top bottom', end: 'bottom top', onUpdate: s => set(s.progress) }); });
}
