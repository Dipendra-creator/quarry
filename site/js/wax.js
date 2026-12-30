/* Pencil and wax crayon, drawn on canvas. No pictures are loaded for any of this. */
window.WAX = (() => {
  let sd = 7; const seed = n => { sd = (n*7919+13) % 2147483647 || 7; }, R = () => (sd = sd*16807 % 2147483647)/2147483647, J = a => (R()-.5)*2*a;
  const cv = (w, h) => { const c = document.createElement('canvas'); c.width = Math.max(1, Math.round(w)); c.height = Math.max(1, Math.round(h)); return c; };

  /* the tooth of the paper: a tile that says where wax sticks. Wraps on both sides */
  const N = 256, tooth = new Float32Array(N*N);
  { seed(3); const lay = (cell, amp) => { const n = N/cell, g = Array.from({ length: n*n }, R); for (let y = 0; y < N; y++) for (let x = 0; x < N; x++) { const a = x/cell, b = y/cell, i = a|0, j = b|0, u = a-i, v = b-j, s = u*u*(3-2*u), t = v*v*(3-2*v), G = (p, q) => g[(q%n)*n+p%n]; tooth[y*N+x] += amp*((G(i,j)*(1-s)+G(i+1,j)*s)*(1-t)+(G(i,j+1)*(1-s)+G(i+1,j+1)*s)*t); } };
    lay(2, .46); lay(4, .3); lay(1, .16); lay(32, .10); }
  const rgb = h => [1, 3, 5].map(i => parseInt(h.slice(i, i+2), 16));
  const cache = {};
  /* grain('#rrggbb', cover): a pattern tile of that wax. cover is how much of the paper it hides */
  const grain = (hex, cover = .7, soft = .16) => { const k = hex+cover+soft; if (cache[k]) return cache[k]; const c = cv(N, N), x = c.getContext('2d'), im = x.createImageData(N, N), d = im.data, [r, g, b] = rgb(hex), t = 1-cover;
    for (let i = 0; i < N*N; i++) { const a = Math.max(0, Math.min(1, (tooth[i]-.22-t*.56)/soft)), q = (tooth[(i*7+91) % (N*N)]-.5)*34; d[i*4] = r+q; d[i*4+1] = g+q; d[i*4+2] = b+q; d[i*4+3] = a*255; } x.putImageData(im, 0, 0); return cache[k] = c; };

  /* one crayon mark from a to b: a few rough strands, so its sides and ends are uneven */
  const pats = new WeakMap(), pat = (x, col, cover, soft) => { let m = pats.get(x); if (!m) pats.set(x, m = {}); cover = Math.round(cover*20)/20; const k = col+cover+(soft || ''), z = x.getTransform().a || 1; if (m.z !== z) { for (const q in m) delete m[q]; m.z = z; } if (!m[k]) { m[k] = x.createPattern(grain(col, cover, soft), 'repeat'); m[k].setTransform(new DOMMatrix().scale(z > 1 ? 1.25/z : .9)); } return m[k]; };
  const mark = (x, col, w, ax, ay, bx, by, bow = 0, press = 1) => { const dx = bx-ax, dy = by-ay, l = Math.hypot(dx, dy) || 1, nx = -dy/l, ny = dx/l, n = Math.max(3, Math.round(w/3.2)); x.lineCap = 'round'; x.globalAlpha = .30*press; x.strokeStyle = col; x.lineWidth = w*.8; x.beginPath(); x.moveTo(ax, ay); x.quadraticCurveTo((ax+bx)/2+nx*bow, (ay+by)/2+ny*bow, bx, by); x.stroke(); x.globalAlpha = 1;
    for (let i = 0; i < n; i++) { const o = ((i+.5)/n-.5)*w+J(w*.07), edge = 1-Math.abs(o)/(w*.5); x.strokeStyle = pat(x, col, (.48+.36*Math.min(1, edge*1.7))*press, .26); x.lineWidth = w/n*(1.25+R()*.5); const s = J(w*.35), e = J(w*.35), m = o+bow+J(1.2);
      x.beginPath(); x.moveTo(ax+nx*o+dx/l*s, ay+ny*o+dy/l*s); x.quadraticCurveTo((ax+bx)/2+nx*m, (ay+by)/2+ny*m, bx+nx*o+dx/l*e, by+ny*o+dy/l*e); x.stroke(); } };
  /* the to-and-fro strokes that colour in a box */
  const hatch = (X, Y, W, H, w = 12, ang = -.95, loose = 3) => { const out = [], c = Math.cos(ang), s = Math.sin(ang), cx = X+W/2, cy = Y+H/2, D = (Math.abs(W*s)+Math.abs(H*c))/2; let flip = 0;
    for (let o = -D+w*.4; o < D; o += w*(.70+R()*.16)) { let a = -1e9, b = 1e9; const px = cx-s*o, py = cy+c*o; for (const [p, q, lo, hi] of [[px, c, X, X+W], [py, s, Y, Y+H]]) { if (Math.abs(q) < 1e-6) continue; const t1 = (lo-p)/q, t2 = (hi-p)/q; a = Math.max(a, Math.min(t1, t2)); b = Math.min(b, Math.max(t1, t2)); }
      if (b-a < 2) continue; a += J(loose)+w*.2; b += J(loose)-w*.2; if (b <= a) b = a+1; const p = [px+c*a, py+s*a, px+c*b, py+s*b]; out.push(flip++ % 2 ? [p[2], p[3], p[0], p[1]] : p); } return out; };
  const fill = (x, col, X, Y, W, H, w, ang, press) => hatch(X, Y, W, H, w, ang).forEach(m => mark(x, col, (w || 12), ...m, J(2), press));

  /* a graphite line: two thin passes that wander a little */
  const lead = '#3a3a40';
  const line = (x, ax, ay, bx, by, w = 1.6, col = lead, wob = 1.3, passes = 2) => { const dx = bx-ax, dy = by-ay, l = Math.hypot(dx, dy) || 1, nx = -dy/l, ny = dx/l, n = Math.max(1, Math.round(l/70)); x.lineCap = 'round'; x.lineJoin = 'round';
    for (let k = 0; k < passes; k++) { x.strokeStyle = pat(x, col, k ? .62 : .9, .4); x.lineWidth = w*(k ? .8 : 1); const e = Math.min(7, l*.06)*R(); let px = ax-dx/l*e+nx*J(wob*.7), py = ay-dy/l*e+ny*J(wob*.7); x.beginPath(); x.moveTo(px, py);
      for (let i = 1; i <= n; i++) { const t = i/n, end = i === n ? Math.min(7, l*.06)*R() : 0, qx = ax+dx*t+nx*J(wob)+dx/l*end, qy = ay+dy*t+ny*J(wob)+dy/l*end; x.quadraticCurveTo((px+qx)/2+nx*J(wob), (py+qy)/2+ny*J(wob), qx, qy); px = qx; py = qy; } x.stroke(); } };
  const poly = (x, pts, w, col, wob, close = true) => pts.forEach((p, i) => { if (!close && i === pts.length-1) return; const q = pts[(i+1) % pts.length]; line(x, p[0], p[1], q[0], q[1], w, col, wob); });
  const box = (x, X, Y, W, H, w, col, wob) => poly(x, [[X, Y], [X+W, Y], [X+W, Y+H], [X, Y+H]], w, col, wob);

  /* a drawing that can be played forward and back. Each op is { f, x, y, who } */
  const strokes = (ax, ay, bx, by, w, col, who = 'pencil', gap = 46) => { const l = Math.hypot(bx-ax, by-ay), n = Math.max(1, Math.round(l/gap)), out = []; const ox = J(1.4), oy = J(1.4);
    for (let i = 0; i < n; i++) { const a = i/n, b = (i+1)/n, X = ax+(bx-ax)*b, Y = ay+(by-ay)*b; out.push({ f: x => line(x, ax+(bx-ax)*a+ox, ay+(by-ay)*a+oy, X+ox, Y+oy, w, col, .9), x: X, y: Y, who }); } return out; };
  const colour = (col, X, Y, W, H, w, ang, who, press) => hatch(X, Y, W, H, w, ang).map(m => ({ f: x => mark(x, col, w, ...m, J(2), press), x: m[2], y: m[3], who }));
  const weave = (...ls) => { const n = Math.max(...ls.map(l => l.length)), out = []; for (let i = 0; i < n; i++) ls.forEach(l => { const a = Math.floor(i*l.length/n), b = Math.floor((i+1)*l.length/n); for (let k = a; k < b; k++) out.push(l[k]); }); return out; };
  const play = (c, ops, salt = 0, every = 26) => { let k = 0; const x = c.getContext('2d'), tip = {}, saved = [], keep = () => { const s = cv(c.width, c.height); s.getContext('2d').drawImage(c, 0, 0); saved.push(s); }; return { tip, ops, to(p) { const n = Math.round(Math.max(0, Math.min(1, p))*ops.length); if (n === k) return; if (n < k) { for (const who in tip) delete tip[who]; x.save(); x.setTransform(1, 0, 0, 1, 0, 0); x.clearRect(0, 0, c.width, c.height); const b = Math.min(saved.length, Math.floor(n/every)); if (b) x.drawImage(saved[b-1], 0, 0); x.restore(); k = b*every; for (const o of ops.slice(0, k)) tip[o.who] = o; } while (k < n) { seed(k+salt*997+1); const o = ops[k++]; o.f(x); tip[o.who] = o; if (k % every === 0 && k/every > saved.length && saved.length < 9) keep(); } } }; };
  const fit = (c, w, h) => { const z = Math.min(2, devicePixelRatio || 1); c.width = Math.round(w*z); c.height = Math.round(h*z); c.style.width = w+'px'; c.style.height = h+'px'; const x = c.getContext('2d'); x.setTransform(z, 0, 0, z, 0, 0); return x; };

  /* one crayon, tip up. Its tip is at (w/2+M, M) */
  const M = 6, dark = (h, k) => '#'+rgb(h).map(v => Math.max(0, Math.min(255, Math.round(k < 1 ? v*k : v+(255-v)*(k-1)))).toString(16).padStart(2, '0')).join('');
  const crayon = (col, name, w, l, c = document.createElement('canvas')) => { const x = fit(c, w+M*2, l+M*2), t = w*.95; seed(name.length*31+col.charCodeAt(2)); x.translate(M, M);
    const tip = [[w*.38, 0], [w*.62, 0], [w*.80, t], [w*.20, t]], shape = p => { x.beginPath(); p.forEach((q, i) => i ? x.lineTo(...q) : x.moveTo(...q)); x.closePath(); };
    x.fillStyle = col; shape(tip); x.fill(); x.fillStyle = dark(col, 1.12); x.fillRect(1, t, w-2, l-t);
    x.save(); x.beginPath(); x.rect(1, 0, w-2, l); x.clip(); x.fillStyle = pat(x, dark(col, .8), .34, .3); x.fillRect(w*.62, t, w*.4, l); x.fillStyle = pat(x, '#ffffff', .26, .3); x.fillRect(w*.08, t, w*.24, l); x.restore();
    const d = dark(col, .52); [t+w*.16, t+w*.30, l-w*.30, l-w*.16].forEach(y => line(x, 2, y, w-2, y, w*.05, d, .5));
    line(x, w*.5, t*.2, w*.56, t*.9, w*.06, dark(col, 1.5), .5, 1);
    poly(x, tip, Math.max(1.5, w*.045), lead, .6); box(x, 0, t, w, l-t, Math.max(1.5, w*.045), lead, .8);
    if (name) { x.save(); x.translate(w*.5, t+w*.46); x.rotate(-Math.PI/2); x.textAlign = 'right'; x.textBaseline = 'middle'; x.font = `600 ${(w*.40).toFixed(1)}px Shantell,system-ui`; const lum = rgb(col).reduce((a, v, i) => a+v*[.3, .59, .11][i], 0); x.fillStyle = lum > 150 ? '#25262b' : '#fff'; x.fillText(name, 0, w*.03); x.restore(); } return c; };
  /* a plain pencil, tip up, the same way */
  const pencil = (w, l, c = document.createElement('canvas')) => { const x = fit(c, w+M*2, l+M*2), t = w*1.5; seed(5); x.translate(M, M); x.fillStyle = '#f0d3a4'; x.beginPath(); x.moveTo(w/2, 0); x.lineTo(w, t); x.lineTo(0, t); x.fill(); x.fillStyle = lead; x.beginPath(); x.moveTo(w/2, 0); x.lineTo(w*.68, t*.36); x.lineTo(w*.32, t*.36); x.fill();
    x.fillStyle = '#f6b80c'; x.fillRect(0, t, w, l-t-w*1.4); x.fillStyle = pat(x, '#c98500', .5, .3); x.fillRect(w*.66, t, w*.34, l-t-w*1.4); x.fillStyle = '#b9bec4'; x.fillRect(0, l-w*1.4, w, w*.55); x.fillStyle = '#ef8fa0'; x.fillRect(0, l-w*.85, w, w*.85);
    line(x, w*.34, t, w*.34, l-w*1.4, 1.2); poly(x, [[w/2, 0], [w, t], [0, t]], 1.6, lead, .5); box(x, 0, t, w, l-t, 1.7, lead, .8); line(x, 0, l-w*1.4, w, l-w*1.4, 1.4); line(x, 0, l-w*.85, w, l-w*.85, 1.4); return c; };

  /* the crayon box: front panel (or its back wall) */
  const TEAL = '#0f8f7e';
  const carton = (w, h, back, c = document.createElement('canvas')) => { const x = fit(c, w+M*2, h+M*2); seed(back ? 11 : 12); x.translate(M, M); const e = back ? 0 : h*.13, pts = back ? [[0, 0], [w, 0], [w, h], [0, h]] : [[0, 0], [w*.18, 0], [w*.27, e], [w*.73, e], [w*.82, 0], [w, 0], [w, h], [0, h]];
    x.beginPath(); pts.forEach((p, i) => i ? x.lineTo(...p) : x.moveTo(...p)); x.closePath(); x.fillStyle = back ? '#0a5f54' : '#3aa596'; x.fill(); x.save(); x.clip(); fill(x, back ? '#074a41' : TEAL, 0, 0, w, h, w*.05, -.9);
    if (!back) { mark(x, '#ffd23f', h*.085, 0, h*.84, w, h*.835, 2, 1.15); mark(x, '#f2711c', h*.085, 0, h*.935, w, h*.94, -2, 1.15); x.fillStyle = '#fffdf6'; x.beginPath(); x.ellipse(w/2, h*.475, w*.40, h*.235, -.02, 0, 7); x.fill(); x.restore(); x.save();
      x.fillStyle = '#25262b'; x.textAlign = 'center'; x.textBaseline = 'middle'; x.font = `800 ${w*.155}px Shantell,system-ui`; x.fillText('Quarry', w/2, h*.44); x.font = `600 ${w*.052}px Shantell,system-ui`; x.fillText('11 databases', w/2, h*.605);
      for (let k = 0; k < 2; k++) { x.strokeStyle = pat(x, lead, .8, .4); x.lineWidth = 1.7; x.beginPath(); x.ellipse(w/2+J(1.5), h*.475+J(1.5), w*.40+J(2), h*.235+J(2), -.02+J(.012), 0, 6.4); x.stroke(); } }
    x.restore(); poly(x, pts, 2.2, lead, 1.2); return c; };

  return { strokes, colour, weave, play, fit, crayon, pencil, carton, M, pat, dark, TEAL, seed, R, J, cv, grain, mark, hatch, fill, line, poly, box, lead, tooth, N };
})();
