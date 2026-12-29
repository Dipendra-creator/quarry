{
const $ = (s, e = document) => e.querySelector(s), $$ = (s, e = document) => [...e.querySelectorAll(s)];
const still = matchMedia('(prefers-reduced-motion: reduce)').matches, touch = matchMedia('(hover: none)').matches;
const root = document.documentElement; if (!still) root.classList.add('js');
gsap.registerPlugin(ScrollTrigger); ScrollTrigger.config({ ignoreMobileResize: true });
const kw = s => s.replace(/\b(select|from|join|on|where|group by|order by|as|desc|update|set|insert into|values|delete|create index concurrently|create index)\b/gi, '<i>$1</i>');

/* ---------- blocks that rise between two bands ---------- */
let sd = 5; const rnd = () => (sd = sd*16807 % 2147483647)/2147483647;
$$('.band').forEach(b => { if (b.id === 'more') return; const n = innerWidth < 700 ? 7 : 13, d = document.createElement('div'); d.className = 'steps'; d.setAttribute('aria-hidden', 'true');
  d.innerHTML = Array.from({ length: n }, () => `<i style="flex:${(.6+rnd()*1.3).toFixed(2)};height:${Math.round(22+rnd()*78)}%"></i>`).join(''); b.prepend(d);
  if (!still) gsap.from(d.children, { yPercent: 112, ease: 'power2.out', stagger: { each: .05, from: 'random' }, scrollTrigger: { trigger: b, start: 'top 112%', end: 'top 58%', scrub: .5 } }); });

/* ---------- navigation ---------- */
{ const nav = $('#nav'); let last = 0; addEventListener('scroll', () => { const y = scrollY; nav.classList.toggle('solid', y > $('#top').offsetHeight - 80); nav.classList.toggle('away', y > 120 && y > last); if (Math.abs(y-last) > 4) last = y; }, { passive: true });
  nav.addEventListener('focusin', () => nav.classList.remove('away')); }

/* ---------- databases ---------- */
const DB = [['PostgreSQL','Tested live against a real server'],['MySQL','Tested live against a real server'],['MariaDB','Shares the MySQL driver'],['SQL Server','2012 and newer, and Azure SQL'],['SQLite','Built in, nothing to install'],['CockroachDB','Tested live on version 26'],['YugabyteDB','Passes the PostgreSQL live tests'],['TiDB','Tested live on version 7.5'],['ClickHouse','New. Rows are read-only in the grid'],['Redis','And Valkey. As JSON or in the grid'],['MongoDB','And Atlas. As JSON or in the grid']];
{ const mix = gsap.utils.interpolate(['#f5f7f3', '#d5dcd2', '#bcae92', '#8fb5a9', '#1c7f71', '#0b6a5f', '#06302c']);
  $('#strata').innerHTML = DB.map(([n, t], i) => { const k = i/(DB.length-1); return `<li style="--c:${mix(k)};--t:${k > .65 ? '#fff' : '#10201d'};--n:${[5,3,7,4,6,3,5,4,7,3,5][i]}"><div class="wrap"><b>${n}</b><span>${t}</span></div></li>`; }).join('');
  if (!still) $$('#strata li').forEach((li, i) => gsap.fromTo($('b', li), { x: () => innerWidth*(i % 2 ? .13 : .02)*(innerWidth < 600 ? .8 : 1) }, { x: () => innerWidth*(i % 2 ? -.005 : .10), ease: 'none', scrollTrigger: { trigger: li, start: 'top bottom', end: 'bottom top', scrub: .6, invalidateOnRefresh: true } })); }

/* ---------- the 3D quarry ---------- */
const hero = $('#top'), fin = $('#install'), pit = $('#pit'); let Q = null;
const boot = async () => {
  try { await Promise.race([document.fonts.load('800 60px Archivo'), new Promise(r => setTimeout(r, 2500))]); Q = Quarry3D(pit); } catch (e) { console.warn('No 3D here:', e.message); Q = null; }
  if (!Q) { pit.replaceWith(Object.assign(document.createElement('div'), { id: 'pit' })); return; }
  window.quarry = Q;
  const tall = () => innerWidth/innerHeight < .75;
  const pose = (p, zone) => { const c = Q.cam, m = gsap.utils.interpolate, T = tall();
    if (zone === 'fin') { const e = gsap.parseEase('sine.out')(p); Q.dusk = 1; Q.swing = 0; Q.lift = .55 + .25*p; Object.assign(c, { x: m(9, -3, e), y: m(15, 2.6, e), z: m(38, 25, e), tx: m(-2, 1, e), ty: m(9, 7.4, e), tz: -12, fov: T ? 66 : 52 }); return; }
    const a = gsap.parseEase('sine.inOut')(gsap.utils.clamp(0, 1, p/.40)), b = gsap.parseEase('sine.inOut')(gsap.utils.clamp(0, 1, (p-.28)/.40));
    Q.swing = m(T ? -1.75 : 2.55, 0, gsap.parseEase('sine.inOut')(gsap.utils.clamp(0, 1, p/.5))); const k = [[T ? 0 : -5, 37, 46, T ? 0 : -5, T ? 37.5 : 41.5, -10], [T ? 1.5 : 5, 20, 30, 0, 13, -14], [0, T ? 4.6 : 3.4, 24, 0, T ? 3.6 : 5.4, -12]], v = k[0].map((x, i) => m(m(x, k[1][i], a), k[2][i], b));
    Q.dusk = 0; Q.lift = gsap.utils.clamp(0, 1, p*1.35); Object.assign(c, { x: v[0], y: v[1], z: v[2], tx: v[3], ty: v[4], tz: v[5], fov: m(T ? 60 : 50, T ? 58 : 50, b) }); };
  let zone = 'hero', p0 = 0, on = true;
  const heroST = ScrollTrigger.create({ trigger: hero, start: 'top top', end: 'bottom bottom' }), finST = ScrollTrigger.create({ trigger: fin, start: 'top bottom', end: 'bottom bottom' });
  const zoneOf = () => { const f = fin.getBoundingClientRect(), h = hero.getBoundingClientRect(); return f.top < innerHeight + 100 ? 'fin' : h.bottom > -100 ? 'hero' : null; };
  if (still) { const draw = () => { const z = zoneOf(); if (z) { pose(z === 'fin' ? 1 : 0, z); Q.render(3); } }; draw(); let l = null; addEventListener('scroll', () => { const z = zoneOf(); if (z && z !== l) { l = z; draw(); } }, { passive: true }); addEventListener('resize', draw); return; }
  pit.addEventListener('webglcontextrestored', () => { const q = Q.quality; try { Q = Quarry3D(pit); Q.quality = q; } catch { Q.lost = true; } });
  /* pointer: parallax, stones that slide out, ripples */
  const PT = { px: 0, py: 0 }, tag = $('#tag'), qx = gsap.quickTo(PT, 'px', { duration: 1.1, ease: 'power3' }), qy = gsap.quickTo(PT, 'py', { duration: 1.1, ease: 'power3' }), tx = gsap.quickTo(tag, 'x', { duration: .25 }), ty = gsap.quickTo(tag, 'y', { duration: .25 });
  let lastR = 0, tagT; const at = (e, tap) => { const nx = e.clientX/innerWidth*2-1, ny = 1-e.clientY/pit.clientHeight*2; if (!touch) { qx(nx); qy(-ny); }
    if (e.target.closest('a,button,.win,.block')) { Q.hover(null); gsap.to(tag, { autoAlpha: 0, duration: .15 }); return; }
    const h = Q.pick(nx, ny); Q.hover(h && h.stone || null);
    if (h && h.water) { const t = performance.now(); if (tap || t-lastR > 170) { lastR = t; Q.ripple(...h.water, tap ? 1.6 : .55); } }
    if (h && h.stone && zone === 'hero') { const d = DB.find(x => x[0] === h.name); if (tag.dataset.n !== h.name) { tag.dataset.n = h.name; tag.innerHTML = `<b>${d[0]}</b>${d[1]}`; } const X = Math.min(e.clientX+16, innerWidth-tag.offsetWidth-10), Y = Math.max(70, e.clientY-64); if (tag.style.opacity < .1) gsap.set(tag, { x: X, y: Y }); tx(X); ty(Y); gsap.to(tag, { autoAlpha: 1, duration: .2 });
      if (tap && touch) { clearTimeout(tagT); tagT = setTimeout(() => { gsap.to(tag, { autoAlpha: 0 }); Q.hover(null); }, 1800); } } else gsap.to(tag, { autoAlpha: 0, duration: .15 }); };
  for (const s of [hero, fin]) { if (!touch) { s.addEventListener('pointermove', e => at(e)); s.addEventListener('pointerleave', () => { Q.hover(null); gsap.to(tag, { autoAlpha: 0 }); }); } s.addEventListener('click', e => at(e, true)); }
  window.splash = () => { for (let i = 0; i < 5; i++) gsap.delayedCall(i*.09, () => Q.ripple((i-2)*2.4, 6+Math.random()*3, 1.3)); };
  /* draw only while it can be seen, and lower the resolution if the device is slow */
  let sum = 0, cnt = 0; const s0 = performance.now()/1000;
  gsap.ticker.add((t, dt) => { if (Q.lost || document.hidden) return; zone = zoneOf(); pit.style.visibility = zone ? '' : 'hidden'; if (!zone) return;
    const want = zone === 'fin' ? finST.progress : heroST.progress; p0 = Math.abs(want-p0) > .5 ? want : p0+(want-p0)*Math.min(1, dt/95); if (Math.abs(want-p0) < 1e-4) p0 = want;
    pose(p0, zone); Q.px = PT.px; Q.py = PT.py; Q.render(performance.now()/1000-s0+2);
    if (!window.QUARRY_FIXED && dt < 200) { sum += dt; if (++cnt === 40) { const a = sum/cnt; if (a > 23) { if (Q.quality > .55) Q.quality *= .82; else Q.lite = true; } sum = cnt = 0; } } });
};
boot();

/* ---------- hero ---------- */
if (!still) {
  gsap.set('.rise,.under', { visibility: 'visible' }); gsap.set('.under', { autoAlpha: 0 });
  gsap.from('.intro > *', { yPercent: 60, opacity: 0, duration: .9, ease: 'power3.out', stagger: .1 });
  gsap.from('.hint', { y: 90, duration: .8, ease: 'power3.out', delay: .7 });
  let wet = false;
  gsap.timeline({ defaults: { ease: 'none' }, scrollTrigger: { trigger: hero, start: 'top top', end: 'bottom bottom', scrub: .4, onUpdate: s => { const w = s.progress > .56; if (w !== wet) { wet = w; window.splash && splash(); } } } })
    .fromTo('.intro h1', { y: 0 }, { y: () => -innerHeight*.75, duration: .26 }, 0).fromTo('.intro p', { y: 0 }, { y: () => -innerHeight*.95, duration: .26 }, 0).fromTo('.intro .cta', { y: 0 }, { y: () => -innerHeight*1.15, duration: .26 }, 0)
    .to('.hint', { autoAlpha: 0, duration: .04 }, .02).set('.intro', { visibility: 'hidden' }, .27)
    .fromTo('.win', { yPercent: 104, scale: .9 }, { yPercent: 0, scale: 1, duration: .28, ease: 'power2.out' }, .55).to('.under', { autoAlpha: 1, duration: .08 }, .74).to({}, { duration: .18 }, .82);
}

/* ---------- headings settle like blocks ---------- */
if (!still) $$('.band h2').forEach(h => { if (h.closest('#join')) return; gsap.from(h, { y: -44, rotate: -1.6, transformOrigin: '100% 100%', duration: .75, ease: 'back.out(1.5)', scrollTrigger: { trigger: h, start: 'top 94%' } }); });

/* ---------- join ---------- */
{ const C = { pg: '#0b7a6e', my: '#ea650f', xl: '#4d5bc4' }, D = '#c94f06';
  const R = [['Pune','Asha Rao',634,'105,564.97','90,000',117],['Toronto','Chloe Smith',630,'106,455.04','100,000',106],['Osaka','Yuki Tanaka',527,'87,666.64','85,000',103],['Lisbon','Tomas Costa',555,'93,087.06','95,000',98],['Oslo','Ingrid Berg',453,'76,702.60','80,000',96],['Lima','Diego Lopez',404,'67,956.92','90,000',76],['Lagos','Kofi Okafor',468,'80,137.48','110,000',73]];
  const src = [['orders','PostgreSQL',C.pg,[['id 1','51.55'],['id 2','25.25'],['id 3','162.69'],['id 4','70.36']]],['customers','MySQL',D,[['Ama','Oslo'],['Omar','Pune'],['Yuki','Lagos'],['Nils','Lima']]],['sales_targets','Excel file',C.xl,[['Pune','90,000'],['Osaka','85,000'],['Oslo','80,000'],['Lima','90,000']]]];
  $('#srcs').innerHTML = src.map(([t, e, c, r]) => `<div class="src" style="--c:${c}"><h3>${e}<small>${t}</small></h3>${r.map(x => `<div><span>${x[0]}</span><span>${x[1]}</span></div>`).join('')}</div>`).join('');
  const T = (t, c) => `<b style="background:${c}">${t}</b>`;
  $('#joinsql').innerHTML = [['l','select t.city, t.manager, count(*) as orders,'],['l','       sum(o.total) as sold, t.target,'],['l','       round(100.0 * sum(o.total) / t.target)'],['s0','from @0 o'],['s1','join @1 c on c.id = o.customer_id'],['s2','join @2 t on t.city = c.city'],['l','group by t.city, t.manager, t.target']].map(([c, t]) => `<span class="${c}">${kw(t).replace('@0', T('orders', C.pg)).replace('@1', T('customers', D)).replace('@2', T('sales_targets', C.xl))}</span>`).join('');
  $('#res').innerHTML = `<div class="r"><span>city</span><span class="h">manager</span><span class="n h">orders</span><span class="n">sold</span><span class="n">target</span><span class="n">percent</span></div>` + R.map(r => `<div class="r"><span class="c" data-s="1">${r[0]}</span><span class="c h" data-s="2">${r[1]}</span><span class="c n h" data-s="0">${r[2]}</span><span class="c n" data-s="0">${r[3]}</span><span class="c n" data-s="2">${r[4]}</span><span class="n pc"><i style="--v:${r[5]/120};--k:${r[5] >= 100 ? '#a5d8ce' : '#f6c9a4'}"></i><b>${r[5]}%</b></span></div>`).join('');
  if (!still) { const S = $$('#srcs .src'), rowsOf = i => $$('div', S[i]).filter(d => d.offsetParent);
    const off = (el, ax) => { const s = +el.dataset.s, rr = rowsOf(s), row = [...el.parentNode.parentNode.children].indexOf(el.parentNode), f = rr[row % rr.length], stage = $('.stage'), pos = (n) => { let x = 0, y = 0; while (n && n !== stage) { x += n.offsetLeft; y += n.offsetTop; n = n.offsetParent; } return ax ? y : x; }; return pos(f) - pos(el); };
    const line = i => $(`#joinsql .s${i}`), tl = gsap.timeline({ defaults: { ease: 'none' }, scrollTrigger: { trigger: '#join', start: 'top 60%', end: 'bottom bottom', scrub: .5, invalidateOnRefresh: true } });
    tl.from(S, { y: () => -innerHeight*.5, rotate: i => [-9, 5, 8][i], opacity: 0, stagger: .05, duration: .14, ease: 'power3.out' }, .04).fromTo('#res', { opacity: .35 }, { opacity: 1, duration: .1 }, .2).to('#joinsql .l', { opacity: 1, duration: .1 }, .74);
    gsap.set('#res .c,#res .pc b', { opacity: 0 }); gsap.set('#res .pc i', { scaleX: 0 }); gsap.set('#joinsql span', { opacity: .28 });
    [0, 1, 2].forEach(i => { const cs = $$(`#res .c[data-s="${i}"]`); gsap.set(cs, { backgroundColor: src[i][2], color: '#fff', zIndex: 3 }); const t0 = .24 + i*.17; tl.to(line(i), { opacity: 1, duration: .05 }, t0);
      tl.fromTo(cs, { x: (j, e) => off(e, 0), y: (j, e) => off(e, 1), immediateRender: false }, { x: 0, y: 0, duration: .09, ease: 'power2.inOut', stagger: { amount: .1 } }, t0).to(cs, { opacity: 1, duration: .01, stagger: { amount: .1 } }, t0+.002).to(cs, { backgroundColor: 'rgba(252,251,249,0)', color: '#1f1c18', duration: .02, stagger: { amount: .1 } }, t0+.085);
      tl.to(S[i], { y: 6, duration: .03, yoyo: true, repeat: 1 }, t0); });
    tl.to('#res .pc i', { scaleX: 1, duration: .14, stagger: .012, ease: 'power2.out' }, .78).to('#res .pc b', { opacity: 1, duration: .05, stagger: .012 }, .82).to({}, { duration: .06 }, .97); } }

/* ---------- miniature grid: read-only, staged edits, commit, undo ---------- */
{ const m = $('#mini'); let full = false, id = 6, saved = null, note = '';
  let rows = [[1,'Coffee',250],[2,'Tea',120],[3,'Mug',399],[4,'Kettle',1450],[5,'Filter papers',90]].map(([i, n, p]) => ({ id: i, name: n, price: p, o: p }));
  const E = s => String(s).replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`), q = s => `'${String(s).replace(/'/g, "''")}'`;
  const sql = () => rows.flatMap(r => r.add ? [`insert into products (id, name, price) values (${r.id}, ${q(r.name)}, ${r.price});`] : r.del ? [`delete from products where id = ${r.id};`] : r.price !== r.o ? [`update products set price = ${r.price} where id = ${r.id};`] : []);
  m.innerHTML = `<div class="bar"><span class="db">PostgreSQL : shop : public <em>(production)</em></span><div class="sw" role="group" aria-label="Access"><button id="ro">Read only</button><button id="fa" class="full">Full access</button></div></div>
   <table class="g"><thead><tr><th>id<small>int4</small></th><th>name<small>text</small></th><th class="n">price<small>numeric</small></th><th><span style="position:absolute;opacity:0">Delete</span></th></tr></thead><tbody id="gb"></tbody></table><pre class="prev" id="gp" aria-live="polite"></pre>
   <div class="foot"><button class="btn plain" id="ga">+ Row</button><button class="btn plain" id="gd">Discard</button><button class="btn teal" id="gc">Commit</button><button class="btn plain" id="gu">Undo last save</button></div>
   <div class="dlg" id="gx" hidden><div role="dialog" aria-modal="true" aria-labelledby="gxh"><h3 id="gxh">Full access</h3><p>shop is tagged production. Allow changes to its data and structure?</p><div class="btns"><button class="btn plain" id="gn">Cancel</button><button class="btn teal" id="gy">Allow changes</button></div></div></div>`;
  const say = (t, el) => { note = t; draw(); if (!still && el) gsap.fromTo(el, { x: -7 }, { x: 0, duration: .5, ease: 'elastic.out(1.2,.25)' }); };
  const priceCell = r => `<button class="cell n" data-e="${r.id}" aria-label="Edit the price of ${E(r.name)}, now ${r.price}">${r.price}</button>`, isMod = r => !r.add && !r.del && r.price !== r.o;
  const foot = () => { const s = sql(); $('#ro').setAttribute('aria-pressed', !full); $('#fa').setAttribute('aria-pressed', full);
    $('#gp').innerHTML = s.length ? `<u>-- ${s.length} staged, not sent yet</u>\n` + s.map(x => kw(E(x))).join('\n') : `<u>-- ${note || (full ? 'Tap a price to change it.' : 'Read only. Try to change a price.')}</u>`;
    $('#gc').disabled = $('#gd').disabled = !s.length; $('#gc').textContent = s.length ? `Commit ${s.length}` : 'Commit'; $('#ga').disabled = !full; $('#gu').disabled = !(saved && full && !s.length); };
  const draw = () => { $('#gb').innerHTML = rows.map(r => `<tr class="${r.add ? 'add' : r.del ? 'del' : ''}"><td>${r.id}</td><td>${E(r.name)}</td><td class="n e ${isMod(r) ? 'mod' : ''}">${priceCell(r)}</td><td class="e"><button class="x" data-x="${r.id}" aria-label="${r.del ? 'Keep' : 'Delete'} ${E(r.name)}">${r.del ? '↺' : '×'}</button></td></tr>`).join(''); foot(); };
  const locked = el => { say('This connection is read only. Switch to Full access to edit.'); if (!still) { gsap.fromTo($(`[data-e="${el}"]`), { x: -7 }, { x: 0, duration: .5, ease: 'elastic.out(1.2,.25)' }); gsap.fromTo('.sw', { scale: 1.08 }, { scale: 1, duration: .5 }); } };
  const edit = r => { const b = $(`[data-e="${r.id}"]`), i = document.createElement('input'); i.className = 'cell n'; i.type = 'text'; i.inputMode = 'numeric'; i.value = r.price; i.setAttribute('aria-label', `Price of ${r.name}`); b.replaceWith(i); i.focus(); i.select(); const td = i.parentNode, was = r.price; let done = false;
    const read = () => { const v = i.value.trim(); if (/^\d{1,7}(\.\d{1,2})?$/.test(v)) { r.price = +v; note = ''; } else note = 'A price is a number, like 260 or 9.50.'; td.classList.toggle('mod', isMod(r)); foot(); };
    const end = ok => { if (done) return; done = true; if (!ok) { r.price = was; note = ''; } td.classList.toggle('mod', isMod(r)); if (td.isConnected) td.innerHTML = priceCell(r); foot(); };
    i.oninput = read; i.onblur = () => end(true); i.onkeydown = e => { if (e.key === 'Enter' || e.key === 'Escape') { e.preventDefault(); end(e.key === 'Enter'); $(`[data-e="${r.id}"]`).focus(); } }; };
  m.addEventListener('click', e => { const b = e.target.closest('button'); if (!b) return; const r = rows.find(x => x.id === +(b.dataset.e || b.dataset.x));
    if (b.dataset.e) return full ? r.del || edit(r) : locked(b.dataset.e);
    if (b.dataset.x) { if (!full) return locked(b.dataset.x); if (r.add) rows = rows.filter(x => x !== r); else r.del = !r.del; note = ''; return draw(); }
    if (b.id === 'ro') { if (sql().length) return say('Commit or discard your changes before switching to read-only.', $('#gp')); full = false; note = ''; return draw(); }
    if (b.id === 'fa' && !full) { $('#gx').hidden = false; if (!still) gsap.from('#gx > div', { y: -50, rotate: -2, duration: .45, ease: 'back.out(1.6)' }); $('#gy').focus({ preventScroll: true }); }
    if (b.id === 'gn') { $('#gx').hidden = true; $('#fa').focus({ preventScroll: true }); }
    if (b.id === 'gy') { full = true; note = ''; $('#gx').hidden = true; draw(); $('#fa').focus({ preventScroll: true }); }
    if (b.id === 'ga') { rows.push({ id: id++, name: ['Teapot','Sugar bowl','Spoon','Tray'][id % 4], price: 180, o: null, add: true }); note = ''; draw(); }
    if (b.id === 'gd') { rows = rows.filter(x => !x.add); rows.forEach(x => { x.price = x.o; x.del = false; }); say('Discarded. Nothing was sent.'); }
    if (b.id === 'gc') { const n = sql().length; saved = rows.filter(x => !x.add).map(x => ({ id: x.id, name: x.name, price: x.o, o: x.o })); rows = rows.filter(x => !x.del).map(x => ({ id: x.id, name: x.name, price: x.price, o: x.price })); say(`Committed ${n} ${n === 1 ? 'change' : 'changes'}. You can still undo.`); if (!still) gsap.fromTo('#gb tr', { opacity: .25 }, { opacity: 1, duration: .4, stagger: .05 }); }
    if (b.id === 'gu') { rows = saved; saved = null; say('Undone. The rows are back as they were.'); if (!still) gsap.from('#gb tr', { x: -14, duration: .4, stagger: .04 }); } });
  $('#gx').addEventListener('keydown', e => { if (e.key === 'Escape') $('#gn').click(); if (e.key === 'Tab') { e.preventDefault(); (document.activeElement.id === 'gy' ? $('#gn') : $('#gy')).focus(); } });
  draw(); if (!still) gsap.from(m, { y: 90, rotate: 2.2, duration: 1, ease: 'power3.out', scrollTrigger: { trigger: m, start: 'top 92%' } }); }

/* ---------- 400,000 rows ---------- */
{ const c = $('#slab').getContext('2d'), W = 800, HH = 500, im = c.createImageData(W, HH), d = im.data;
  const g = Array.from({ length: 41*26 }, rnd), n = (x, y) => { const a = x/20, b = y/20, i = a|0, j = b|0, u = a-i, v = b-j, s = u*u*(3-2*u), t = v*v*(3-2*v), G = (p, q) => g[(q % 26)*41+(p % 41)]; return (G(i,j)*(1-s)+G(i+1,j)*s)*(1-t)+(G(i,j+1)*(1-s)+G(i+1,j+1)*s)*t; };
  for (let y = 0, k = 0; y < HH; y++) for (let x = 0; x < W; x++, k += 4) { const r = rnd(), b = n(x, y), v = Math.abs(n(x*.16+y*.11+60, y*.24+x*.05+30)-.5), t = 112+b*34+(r-.5)*52+(r > .97 ? 70 : r < .05 ? -46 : 0)+(v < .02 ? 30*(1-v/.02) : 0), w = r > .5 && r < .515; d[k] = w ? 205 : t*.92; d[k+1] = w ? 158 : t; d[k+2] = w ? 118 : t*.97; d[k+3] = 255; }
  c.putImageData(im, 0, 0);
  const f = $('#flow'), x = f.getContext('2d'), out = $('#riskout'), lock = $('.lock'), S = { mode: 'idle', p: 0, done: 0 }; let P = [], acc = 0, live = false, w = 0, h = 0;
  const size = () => { const r = f.getBoundingClientRect(), k = Math.min(2, devicePixelRatio || 1); w = r.width; h = r.height; f.width = w*k; f.height = h*k; x.setTransform(k, 0, 0, k, 0, 0); };
  const step = (t, dt) => { if (!live) return; const s = Math.min(dt, 60)/1000, blocked = S.mode === 'plain'; acc += s*15; while (acc > 1) { acc--; P.push({ x: -8, y: h*(.14+.8*Math.random()), tx: w*(.2+.75*Math.random()), hit: 0 }); }
    x.clearRect(0, 0, w, h); let q = 0; for (const p of P) { if (blocked && p.x < 24 && !p.hit) { p.x = Math.min(p.x+s*260, 10+(q % 3)*8); q++; } else if (!p.hit) { p.x += s*w*.9; if (p.x >= p.tx) { p.x = p.tx; p.hit = .0001; S.done++; } } else p.hit += s*1.6;
      x.globalAlpha = p.hit ? Math.max(0, 1-p.hit) : 1; x.fillStyle = '#ff8a3c'; if (p.hit) { x.beginPath(); x.arc(p.x, p.y, 4+p.hit*20, 0, 7); x.strokeStyle = '#ffb27d'; x.lineWidth = 2; x.stroke(); } else { x.fillRect(p.x-7, p.y-3.5, 14, 7); } }
    x.globalAlpha = 1; P = P.filter(p => p.hit < 1).slice(-400);
    if (S.mode === 'plain') out.textContent = `Building the index. ${q} writes are waiting. Reads still work.`; else if (S.mode === 'safe') out.textContent = `Building the index. ${S.done} writes went through meanwhile.`; };
  const run = mode => { gsap.killTweensOf(S); S.mode = mode; S.done = 0; S.p = 0; gsap.to(lock, { opacity: mode === 'plain' ? 1 : 0, duration: .2 }); if (!still && mode === 'plain') gsap.fromTo('.slab', { x: -10 }, { x: 0, duration: .5, ease: 'elastic.out(1.4,.3)' });
    gsap.to(S, { p: 1, duration: mode === 'plain' ? 6 : 8, ease: 'none', onUpdate: () => gsap.set('.scan', { xPercent: -101+S.p*101, x: 0, borderColor: mode === 'plain' ? '#ff6b57' : '#5eead4', backgroundColor: mode === 'plain' ? '#b23a2c66' : '#1fa5943d' }),
      onComplete: () => { S.mode = 'idle'; gsap.to(lock, { opacity: 0 }); out.textContent = mode === 'plain' ? 'Index built. Every write had to wait until it was done, and now they rush in together. In Quarry you would have been asked first.' : 'Index built. It takes longer this way, but no write had to wait.'; } });
    if (still) { gsap.getTweensOf(S)[0].progress(1); out.textContent = mode === 'plain' ? 'With this one, every write waits until the index is built.' : 'With this one, the build takes longer but no write has to wait.'; } };
  $('#runany').onclick = () => run('plain'); $('#runsafe').onclick = () => run('safe');
  gsap.set('.scan', { x: 0, xPercent: -101 });
  if (!still) { new IntersectionObserver(e => { live = e[0].isIntersecting; if (live) size(); }, { rootMargin: '80px' }).observe(f); new ResizeObserver(size).observe(f); gsap.ticker.add(step);
    gsap.fromTo('.slab', { yPercent: 14 }, { yPercent: -7, ease: 'none', scrollTrigger: { trigger: '.slabrow', start: 'top bottom', end: 'bottom top', scrub: .5 } });
    gsap.from('#riskask', { x: () => innerWidth < 900 ? 0 : 160, y: () => innerWidth < 900 ? 90 : 0, opacity: 0, rotate: 3, duration: .8, ease: 'back.out(1.5)', scrollTrigger: { trigger: '#riskask', start: 'top 88%' } }); } }

/* ---------- AI: the gate and the chat ---------- */
{ const g = $('#gate'); g.innerHTML = `<g fill="none" stroke="#ffffff55" stroke-width="2"><path d="M96 46H384M96 124H384" stroke-dasharray="2 7"/></g><g fill="#fff"><text x="0" y="90">The AI</text><text x="394" y="82">Your</text><text x="394" y="101">database</text><text x="96" y="26">Reads</text><text x="96" y="156">Changes</text></g><g id="dots"></g><g id="bar"><rect x="235" y="98" width="11" height="52" rx="2" fill="#ffb27d"/></g><rect x="229" y="150" width="23" height="8" rx="2" fill="#ffb27d"/>`;
  const dots = $('#dots'), dot = (y, c) => { const r = document.createElementNS('http://www.w3.org/2000/svg', 'rect'); for (const [k, v] of Object.entries({ width: 15, height: 11, rx: 2, x: 92, y: y-5.5, fill: c })) r.setAttribute(k, v); dots.append(r); return r; };
  const reads = gsap.timeline({ paused: true, repeat: -1 }); if (!still) for (let i = 0; i < 5; i++) reads.fromTo(dot(46, '#bff3e8'), { x: 0, opacity: 0 }, { keyframes: [{ opacity: 1, duration: .15 }, { x: 280, duration: 2.1, ease: 'none' }, { opacity: 0, duration: .15 }] }, i*.52);
  const chg = dot(124, '#ffb27d'); gsap.set(chg, { opacity: still ? 1 : 0, x: still ? 118 : 0 });
  const chat = $('#chat'), P = [`<div class="msg me">Which customers haven’t ordered in the last 60 days?</div>`, `<div class="tool">schema_overview</div>`, `<div class="tool">run_sql: a read, runs right away</div>`, `<div class="msg">Two of them: <b>Robin</b>, whose last order was 95 days ago, and <b>Jordan</b>, who has never ordered.</div>`, `<div class="msg me">Mark them as inactive.</div>`,
    `<div class="okc" role="group" aria-label="Approval"><h3>Allow the AI assistant to change “Demo shop”?</h3><p>It wants to run:</p><pre class="stmt">${kw('update customers set active = 0 where id in (2, 4);')}</pre><div class="btns"><button class="btn plain" id="deny">Deny</button><button class="btn teal" id="allow">Allow</button></div></div>`];
  let tl; const play = first => { chat.innerHTML = P.join(''); wire(); if (still) return; const k = [...chat.children]; tl && tl.kill(); gsap.killTweensOf(chg); gsap.set(chg, { x: 0, opacity: 0 }); gsap.set('#bar', { rotate: 0, transformOrigin: '50% 100%' });
    tl = gsap.timeline(); k.forEach((e, i) => tl.from(e, { y: 26, autoAlpha: 0, duration: .45, ease: 'power3.out' }, [0, .7, 1.2, 1.9, 2.9, 3.7][i])); tl.to(chg, { opacity: 1, duration: .2 }, 3.5).to(chg, { x: 124, duration: .9, ease: 'power2.out' }, 3.5); };
  const end = yes => { $('.okc', chat).outerHTML = `<div class="tool">${yes ? 'update customers: 2 rows changed' : 'refused, nothing was run'}</div><div class="msg">${yes ? 'Done. Robin and Jordan are inactive now.' : 'You refused the change, so both customers are as they were.'}</div><button class="btn plain" id="again" style="align-self:flex-start;border:1px solid #dad3c7;background:#fff">Ask again</button>`;
    $('#again').onclick = () => play(); $('#again').focus({ preventScroll: true }); if (still) return gsap.set(chg, { x: yes ? 280 : 0 }); gsap.killTweensOf(chg); gsap.from([...chat.children].slice(-3), { y: 20, opacity: 0, stagger: .15, duration: .4 });
    if (yes) { gsap.to('#bar', { rotate: 82, transformOrigin: '50% 100%', duration: .45, ease: 'back.out(1.8)' }); gsap.to(chg, { x: 280, duration: 1, delay: .3, ease: 'power1.in' }); gsap.to('#bar', { rotate: 0, delay: 1.7, duration: .5, ease: 'bounce.out' }); } else { gsap.fromTo('#bar', { x: 0 }, { x: 5, yoyo: true, repeat: 3, duration: .06 }); gsap.to(chg, { x: 0, opacity: 0, duration: .8, ease: 'power2.in' }); } };
  const wire = () => { $('#deny').onclick = () => { tl && tl.progress(1); end(false); }; $('#allow').onclick = () => { tl && tl.progress(1); end(true); }; };
  play(); if (!still) { tl.pause(0); let once = false; ScrollTrigger.create({ trigger: chat, start: 'top 72%', onEnter: () => { if (!once) { once = true; tl.play(); } } }); ScrollTrigger.create({ trigger: '#ai', start: 'top bottom', end: 'bottom top', onToggle: s => s.isActive ? reads.play() : reads.pause() });
    gsap.fromTo(chat, { y: 70 }, { y: -40, ease: 'none', scrollTrigger: { trigger: '#ai', start: 'top bottom', end: 'bottom top', scrub: .6 } }); } }

/* ---------- history ---------- */
{ const X = ['#c9b994','#e6dfcd','#9fb9ae','#d9a184','#a9d3c8','#dfe7e2','#b9c7ad','#d8cba6'], rod = $('#rod'), ring = $('#ring'), r = $('#ver'), card = $('#vcard');
  let V = [{ t: '16:52:30', p: 250, by: 'import.py', what: 'Added' }, { t: '16:52:36', p: 260, by: 'the shop', what: 'Changed' }, { t: '16:52:37', p: 270, by: 'the shop', what: 'Changed' }, { t: '16:52:39', p: 0, by: 'an UPDATE without WHERE', what: 'Changed' }], cur = 3;
  const place = (v, d = .45) => gsap.to(ring, { left: `${(v+.5)/V.length*100}%`, duration: still ? 0 : d, ease: 'power3.out', overwrite: true });
  const show = i => { cur = i; const v = V[i], last = i === V.length-1, now = V[V.length-1].p; r.setAttribute('aria-valuetext', `${v.what} at ${v.t}, price ${v.p}`);
    card.innerHTML = `<dl><dt>Row</dt><dd>Coffee, id 1</dd></dl><dl><dt>${v.what}</dt><dd>${v.t}</dd></dl><dl><dt>Price</dt><dd>${i ? `<s>${V[i-1].p}</s>` : ''}${v.p}</dd></dl><dl><dt>By</dt><dd>${v.by}</dd></dl>${last || v.p === now ? `<span class="small">${last ? (now ? 'This is the row as it is now.' : 'This is the row now, and the price is wrong. Drag back to a good one.') : 'Same price as now.'}</span>` : '<button class="btn teal" id="back">Restore this version</button>'}`;
    const b = $('#back'); if (b) b.onclick = () => { V = V.slice(-6); V.push({ t: '16:58:0' + Math.min(9, V.length), p: v.p, by: 'you, in Quarry', what: 'Restored' }); core(); r.value = V.length-1; show(V.length-1); place(V.length-1, .8); if (!still) gsap.from(rod.lastElementChild, { flex: 0, duration: .7, ease: 'power3.out' }); r.focus({ preventScroll: true }); }; };
  const core = () => { r.max = V.length-1; rod.innerHTML = V.map((v, i) => `<i style="--c:${v.p ? X[(v.p/10+i) % X.length|0] : '#c0543f'};--t:${v.p ? '#1d2a26' : '#fff'}">${v.p}</i>`).join(''); };
  core(); show(3); place(3, 0);
  r.addEventListener('input', () => { show(+r.value); place(+r.value); });
  if (!still) gsap.from('.core', { x: () => innerWidth*.9, rotate: 2, duration: 1.2, ease: 'power3.out', scrollTrigger: { trigger: '#history', start: 'top 62%' }, onComplete: () => { if (cur === 3 && +r.value === 3) gsap.timeline().to(ring, { left: '62.5%', duration: .5, ease: 'power2.inOut' }).to(ring, { left: '87.5%', duration: .5, ease: 'power2.inOut' }); } }); }

/* ---------- pictures ---------- */
{ const reel = $('#reel'), go = d => { const w = $('figure', reel).offsetWidth + parseFloat(getComputedStyle(reel).columnGap || 0); reel.scrollBy({ left: d*w, behavior: still ? 'auto' : 'smooth' }); };
  $('#prev').onclick = () => go(-1); $('#next').onclick = () => go(1); reel.addEventListener('keydown', e => { if (e.key === 'ArrowRight') { e.preventDefault(); go(1); } if (e.key === 'ArrowLeft') { e.preventDefault(); go(-1); } });
  if (!still) gsap.from('#reel figure', { x: 160, duration: 1, stagger: .08, ease: 'power3.out', scrollTrigger: { trigger: reel, start: 'top 90%' } }); }

/* ---------- install ---------- */
{ const G = 'https://raw.githubusercontent.com/Dipendra-creator/quarry/main/', tabs = [$('#t-unix'), $('#t-win')], pick = w => { tabs.forEach((t, i) => { t.setAttribute('aria-selected', i === w); t.tabIndex = i === w ? 0 : -1; }); $('#inst code').textContent = w ? `irm ${G}install.ps1 | iex` : `curl -fsSL ${G}install.sh | sh`; $('#script').href = `https://github.com/Dipendra-creator/quarry/blob/main/install.${w ? 'ps1' : 'sh'}`; };
  tabs.forEach((t, i) => { t.onclick = () => pick(i); t.onkeydown = e => { if (/Arrow(Left|Right)/.test(e.key)) { pick(1-i); tabs[1-i].focus(); } }; }); pick(/Win/.test(navigator.platform) ? 1 : 0);
  $$('.copy').forEach(b => b.onclick = () => { const c = $('code', b.parentNode), ok = t => { b.textContent = t; setTimeout(() => b.textContent = 'Copy', 1800); }, sel = () => { const s = getSelection(), r = document.createRange(); r.selectNodeContents(c); s.removeAllRanges(); s.addRange(r); ok('Selected'); }; try { navigator.clipboard.writeText(c.textContent).then(() => ok('Copied'), sel); } catch { sel(); } });
  if (!still) gsap.from('.block', { y: 200, ease: 'none', scrollTrigger: { trigger: fin, start: 'top 80%', end: 'top 10%', scrub: .5 } }); }
addEventListener('load', () => ScrollTrigger.refresh()); document.fonts.ready.then(() => ScrollTrigger.refresh());
}
