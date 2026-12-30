{
const $ = (s, e = document) => e.querySelector(s), $$ = (s, e = document) => [...e.querySelectorAll(s)];
const still = matchMedia('(prefers-reduced-motion: reduce)').matches, touch = matchMedia('(hover: none)').matches;
const root = document.documentElement; if (!still) root.classList.add('js');
gsap.registerPlugin(ScrollTrigger); ScrollTrigger.config({ ignoreMobileResize: true });
const kw = s => s.replace(/\b(select|from|join|on|where|group by|order by|as|desc|update|set|insert into|values|delete|create index concurrently|create index)\b/gi, '<i>$1</i>');

let sd = 5; const rnd = () => (sd = sd*16807 % 2147483647)/2147483647, W = WAX;
/* ---------- torn edges ---------- */
$$('.band,.finale').forEach(b => { if (/^(join|engines|install)$/.test(b.id)) return; const n = 150, e = (lo, hi) => { let y = lo; return Array.from({ length: n+1 }, (_, i) => { y += (rnd()-.5)*4.4; y = Math.max(lo-hi, Math.min(lo+hi, y)); return `${(i/n*1200).toFixed(1)} ${(y+(rnd()-.5)*1.6).toFixed(1)}`; }).join('L'); };
  b.insertAdjacentHTML('afterbegin', `<svg class="torn" viewBox="0 0 1200 30" preserveAspectRatio="none" aria-hidden="true"><path fill="#fff" d="M${e(9, 5)}V30H0Z"/><path fill="${getComputedStyle(b).getPropertyValue('--b')}" d="M${e(17, 5)}V30H0Z"/></svg>`); });

/* ---------- navigation ---------- */
{ const nav = $('#nav'); let last = 0; addEventListener('scroll', () => { const y = scrollY; nav.classList.toggle('solid', y > $('#top').offsetHeight - 80); nav.classList.toggle('away', y > 120 && y > last); if (Math.abs(y-last) > 4) last = y; }, { passive: true });
  nav.addEventListener('focusin', () => nav.classList.remove('away')); }

/* ---------- databases ---------- */
{ const col = Object.fromEntries(QDB), ul = $('#strata');
  for (const li of ul.children) {
    const name = $('b', li).textContent;
    li.style.setProperty('--c', W.dark(col[name], name === 'SQLite' ? .72 : .86));
  }
  const near = new IntersectionObserver(es => es.forEach(e => { if (e.isIntersecting && !e.target.c) make(e.target); }), { rootMargin: '500px' }), make = li => { const name = $('b', li).textContent; $$('canvas', li).forEach(c => c.remove()); const w = $('.wrap', li).offsetWidth, c = document.createElement('canvas'), s = innerWidth < 700 ? 24 : 34, hand = document.createElement('canvas'), x = W.fit(c, w, 24), n = Math.ceil(w/150); c.className = 'ln'; hand.className = 'hand'; W.seed([...ul.children].indexOf(li)+60);
      let py = 12; for (let q = 0; q < n; q++) { const y = 12+W.J(2.4); W.mark(x, col[name], 11, 6+(w-14)*q/n, py, 6+(w-14)*(q+1)/n, y, W.J(2), 1.1); py = y; } W.crayon(col[name], name, s, s*5.6, hand); $('.wrap', li).append(c, hand); li.w = w; li.s = s; li.c = c; li.h = hand; if (still) hand.remove(); else at(li, li.k || 0); };
  const at = (li, k) => { li.k = k; if (!li.c) return; li.c.style.clipPath = `inset(-20px ${((1-k)*100).toFixed(2)}% -20px -20px)`; const o = Math.min(1, k*12, (1-k)*12); li.h.style.opacity = o; li.h.style.bottom = 'auto'; li.h.style.top = '0'; li.h.style.transform = `translate(${(k*li.w-li.s/2-W.M).toFixed(1)}px,${(li.offsetHeight-13-W.M-(1-o)*40).toFixed(1)}px) rotate(${(214+Math.sin(k*60)*3).toFixed(1)}deg)`; };
  QREADY.then(() => { $$('li', ul).forEach(li => near.observe(li)); let lw = innerWidth; addEventListener('resize', () => { if (innerWidth !== lw) { lw = innerWidth; $$('li', ul).forEach(li => li.c && make(li)); } }); if (!still) { $$('li', ul).forEach(li => ScrollTrigger.create({ trigger: li, start: 'top 88%', end: 'top 42%', scrub: true, onUpdate: s => at(li, s.progress), onRefresh: s => at(li, s.progress) })); ScrollTrigger.refresh(); } }); }

/* ---------- headings settle like blocks ---------- */
if (!still) $$('.band h2').forEach(h => { if (h.closest('#join')) return; gsap.from(h, { y: -44, rotate: -1.6, transformOrigin: '0% 100%', duration: .75, ease: 'back.out(1.5)', scrollTrigger: { trigger: h, start: 'top 94%' } }); });

/* ---------- join ---------- */
{ const C = { pg: '#0b7a6e', xl: '#4a58c9' }, D = '#c94f06';
  const R = [['Pune','Asha Rao',634,'105,564.97','90,000',117],['Toronto','Chloe Smith',630,'106,455.04','100,000',106],['Osaka','Yuki Tanaka',527,'87,666.64','85,000',103],['Lisbon','Tomas Costa',555,'93,087.06','95,000',98],['Oslo','Ingrid Berg',453,'76,702.60','80,000',96],['Lima','Diego Lopez',404,'67,956.92','90,000',76],['Lagos','Kofi Okafor',468,'80,137.48','110,000',73]];
  const src = [['orders','PostgreSQL',C.pg,[['id 1','51.55'],['id 2','25.25'],['id 3','162.69'],['id 4','70.36']]],['customers','MySQL',D,[['Ama','Oslo'],['Omar','Pune'],['Yuki','Lagos'],['Nils','Lima']]],['sales_targets','Excel file',C.xl,[['Pune','90,000'],['Osaka','85,000'],['Oslo','80,000'],['Lima','90,000']]]];
  $('#srcs').innerHTML = src.map(([t, e, c, r]) => `<div class="src" style="--c:${c}"><h3>${e}<small>${t}</small></h3>${r.map(x => `<div><span>${x[0]}</span><span>${x[1]}</span></div>`).join('')}</div>`).join('');
  const T = (t, c) => `<b style="background:${c}">${t}</b>`;
  $('#joinsql').innerHTML = [['l','select t.city, t.manager, count(*) as orders,'],['l','       sum(o.total) as sold, t.target,'],['l','       round(100.0 * sum(o.total) / t.target)'],['s0','from @0 o'],['s1','join @1 c on c.id = o.customer_id'],['s2','join @2 t on t.city = c.city'],['l','group by t.city, t.manager, t.target']].map(([c, t]) => `<span class="${c}">${kw(t).replace('@0', T('orders', C.pg)).replace('@1', T('customers', D)).replace('@2', T('sales_targets', C.xl))}</span>`).join('');
  $('#res').innerHTML = `<div class="r"><span>city</span><span class="h">manager</span><span class="n h">orders</span><span class="n">sold</span><span class="n">target</span><span class="n">percent</span></div>` + R.map(r => `<div class="r"><span class="c" data-s="1">${r[0]}</span><span class="c h" data-s="2">${r[1]}</span><span class="c n h" data-s="0">${r[2]}</span><span class="c n" data-s="0">${r[3]}</span><span class="c n" data-s="2">${r[4]}</span><span class="n pc"><i style="--v:${r[5]/120};--k:${r[5] >= 100 ? '#86cdbf' : '#ffb27d'}"></i><b>${r[5]}%</b></span></div>`).join('');
  if (!still) { const S = $$('#srcs .src'), rowsOf = i => $$('div', S[i]).filter(d => d.offsetParent);
    const off = (el, ax) => { const s = +el.dataset.s, rr = rowsOf(s), row = [...el.parentNode.parentNode.children].indexOf(el.parentNode), f = rr[row % rr.length], stage = $('.stage'), pos = (n) => { let x = 0, y = 0; while (n && n !== stage) { x += n.offsetLeft; y += n.offsetTop; n = n.offsetParent; } return ax ? y : x; }; return pos(f) - pos(el); };
    const line = i => $(`#joinsql .s${i}`), tl = gsap.timeline({ defaults: { ease: 'none' }, scrollTrigger: { trigger: '#join', start: 'top 60%', end: 'bottom bottom', scrub: .5, invalidateOnRefresh: true } });
    tl.from(S, { y: () => -innerHeight*.5, rotate: i => [-9, 5, 8][i], opacity: 0, stagger: .05, duration: .14, ease: 'power3.out' }, .04).fromTo('#res', { opacity: .35 }, { opacity: 1, duration: .1 }, .2).to('#joinsql .l', { opacity: 1, duration: .1 }, .74);
    gsap.set('#res .c,#res .pc b', { opacity: 0 }); gsap.set('#res .pc i', { scaleX: 0 }); gsap.set('#joinsql span', { opacity: .28 });
    [0, 1, 2].forEach(i => { const cs = $$(`#res .c[data-s="${i}"]`); gsap.set(cs, { backgroundColor: src[i][2], color: '#fff', zIndex: 3 }); const t0 = .24 + i*.17; tl.to(line(i), { opacity: 1, duration: .05 }, t0);
      tl.fromTo(cs, { x: (j, e) => off(e, 0), y: (j, e) => off(e, 1), immediateRender: false }, { x: 0, y: 0, duration: .09, ease: 'power2.inOut', stagger: { amount: .1 } }, t0).to(cs, { opacity: 1, duration: .01, stagger: { amount: .1 } }, t0+.002).to(cs, { backgroundColor: 'rgba(255,254,251,0)', color: '#26262b', duration: .02, stagger: { amount: .1 } }, t0+.085);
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
{ const c = $('#slab').getContext('2d'); c.fillStyle = '#1b1c20'; c.fillRect(0, 0, 800, 500); const io = new IntersectionObserver(e => { if (!e[0].isIntersecting) return; io.disconnect(); W.seed(14); [['#2c6fb8', 0, 0, 800, 500, 30, -.7], ['#7b4bb3', 60, 300, 420, 190, 26, -.5], ['#0f8f7e', 420, 20, 370, 230, 26, -.9], ['#e0559a', 40, 40, 230, 130, 22, -.6], ['#f0b400', 560, 330, 190, 120, 20, -.8]].forEach(a => W.fill(c, ...a)); }, { rootMargin: '900px' }); io.observe($('#slab'));
  const f = $('#flow'), x = f.getContext('2d'), out = $('#riskout'), lock = $('.lock'), S = { mode: 'idle', p: 0, done: 0 }; let P = [], acc = 0, live = false, w = 0, h = 0;
  const size = () => { const r = f.getBoundingClientRect(), k = Math.min(2, devicePixelRatio || 1); w = r.width; h = r.height; f.width = w*k; f.height = h*k; x.setTransform(k, 0, 0, k, 0, 0); };
  const step = (t, dt) => { if (!live) return; const s = Math.min(dt, 60)/1000, blocked = S.mode === 'plain'; acc += s*15; while (acc > 1) { acc--; P.push({ x: -8, y: h*(.14+.8*Math.random()), tx: w*(.2+.75*Math.random()), hit: 0 }); }
    x.clearRect(0, 0, w, h); let q = 0; for (const p of P) { if (blocked && p.x < 24 && !p.hit) { p.x = Math.min(p.x+s*260, 10+(q % 3)*8); q++; } else if (!p.hit) { p.x += s*w*.9; if (p.x >= p.tx) { p.x = p.tx; p.hit = .0001; S.done++; } } else p.hit += s*1.6;
      x.globalAlpha = p.hit ? Math.max(0, 1-p.hit) : 1; x.fillStyle = '#ffd23f'; if (p.hit) { x.beginPath(); x.arc(p.x, p.y, 4+p.hit*20, 0, 7); x.strokeStyle = '#ffe9a0'; x.lineWidth = 2; x.stroke(); } else { x.fillRect(p.x-7, p.y-3.5, 14, 7); } }
    x.globalAlpha = 1; P = P.filter(p => p.hit < 1).slice(-400);
    if (S.mode === 'plain') out.textContent = `Building the index. ${q} writes are waiting. Reads still work.`; else if (S.mode === 'safe') out.textContent = `Building the index. ${S.done} writes went through meanwhile.`; };
  const run = mode => { gsap.killTweensOf(S); S.mode = mode; S.done = 0; S.p = 0; gsap.to(lock, { opacity: mode === 'plain' ? 1 : 0, duration: .2 }); if (!still && mode === 'plain') gsap.fromTo('.slab', { x: -10 }, { x: 0, duration: .5, ease: 'elastic.out(1.4,.3)' });
    gsap.to(S, { p: 1, duration: mode === 'plain' ? 6 : 8, ease: 'none', onUpdate: () => gsap.set('.scan', { xPercent: -101+S.p*101, x: 0, borderColor: mode === 'plain' ? '#ff6b57' : '#5eead4', backgroundColor: mode === 'plain' ? '#b8321f99' : '#5eead44d' }),
      onComplete: () => { S.mode = 'idle'; gsap.to(lock, { opacity: 0 }); out.textContent = mode === 'plain' ? 'Index built. Every write had to wait until it was done, and now they rush in together. In Quarry you would have been asked first.' : 'Index built. It takes longer this way, but no write had to wait.'; } });
    if (still) { gsap.getTweensOf(S)[0].progress(1); out.textContent = mode === 'plain' ? 'With this one, every write waits until the index is built.' : 'With this one, the build takes longer but no write has to wait.'; } };
  $('#runany').onclick = () => run('plain'); $('#runsafe').onclick = () => run('safe');
  gsap.set('.scan', { x: 0, xPercent: -101 });
  if (!still) { new IntersectionObserver(e => { live = e[0].isIntersecting; if (live) size(); }, { rootMargin: '80px' }).observe(f); new ResizeObserver(size).observe(f); gsap.ticker.add(step);
    gsap.fromTo('.slab', { yPercent: 14 }, { yPercent: -7, ease: 'none', scrollTrigger: { trigger: '.slabrow', start: 'top bottom', end: 'bottom top', scrub: .5 } });
    gsap.from('#riskask', { x: () => innerWidth < 900 ? 0 : 160, y: () => innerWidth < 900 ? 90 : 0, opacity: 0, rotate: 3, duration: .8, ease: 'back.out(1.5)', scrollTrigger: { trigger: '#riskask', start: 'top 88%' } }); } }

/* ---------- AI: the gate and the chat ---------- */
{ const g = $('#gate'); g.innerHTML = `<filter id="rough"><feTurbulence type="fractalNoise" baseFrequency=".045" numOctaves="2" seed="4"/><feDisplacementMap in="SourceGraphic" scale="4"/></filter><g filter="url(#rough)" fill="none" stroke="#3a3a40" stroke-width="2.4" stroke-linecap="round"><path d="M96 46H384M96 124H384" stroke-dasharray="3 10"/><path d="M4 62H76V112H4ZM22 62V50M58 62V50M27 82v8M53 82v8" fill="#ffe28a"/><path d="M398 60c0-15 72-15 72 0V112c0 15-72 15-72 0ZM398 60c0 15 72 15 72 0M398 86c0 15 72 15 72 0" fill="#a9dccf"/></g><g fill="#26262b"><text x="22" y="136">The AI</text><text x="478" y="146" text-anchor="end">Your database</text><text x="96" y="26">Reads</text><text x="96" y="156">Changes</text></g><g id="dots"></g><g id="bar"><rect x="235" y="98" width="12" height="52" rx="3" fill="#d9480f"/></g><rect x="229" y="150" width="24" height="8" rx="2" fill="#3a3a40"/>`;
  const dots = $('#dots'), dot = (y, c) => { const r = document.createElementNS('http://www.w3.org/2000/svg', 'rect'); for (const [k, v] of Object.entries({ width: 15, height: 11, rx: 2, x: 92, y: y-5.5, fill: c })) r.setAttribute(k, v); dots.append(r); return r; };
  const reads = gsap.timeline({ paused: true, repeat: -1 }); if (!still) for (let i = 0; i < 5; i++) reads.fromTo(dot(46, '#0f8f7e'), { x: 0, opacity: 0 }, { keyframes: [{ opacity: 1, duration: .15 }, { x: 280, duration: 2.1, ease: 'none' }, { opacity: 0, duration: .15 }] }, i*.52);
  const chg = dot(124, '#d9480f'); gsap.set(chg, { opacity: still ? 1 : 0, x: still ? 118 : 0 });
  const chat = $('#chat'), P = [`<div class="msg me">Which customers haven’t ordered in the last 60 days?</div>`, `<div class="tool">schema_overview</div>`, `<div class="tool">run_sql: a read, runs right away</div>`, `<div class="msg">Two of them: <b>Robin</b>, whose last order was 95 days ago, and <b>Jordan</b>, who has never ordered.</div>`, `<div class="msg me">Mark them as inactive.</div>`,
    `<div class="okc" role="group" aria-label="Approval"><h3>Allow the AI assistant to change “Demo shop”?</h3><p>It wants to run:</p><pre class="stmt">${kw('update customers set active = 0 where id in (2, 4);')}</pre><div class="btns"><button class="btn plain" id="deny">Deny</button><button class="btn teal" id="allow">Allow</button></div></div>`];
  let tl; const play = first => { chat.innerHTML = P.join(''); wire(); if (still) return; const k = [...chat.children]; tl && tl.kill(); gsap.killTweensOf(chg); gsap.set(chg, { x: 0, opacity: 0 }); gsap.set('#bar', { rotate: 0, transformOrigin: '50% 100%' });
    tl = gsap.timeline(); k.forEach((e, i) => tl.from(e, { y: 26, autoAlpha: 0, duration: .45, ease: 'power3.out' }, [0, .7, 1.2, 1.9, 2.9, 3.7][i])); tl.to(chg, { opacity: 1, duration: .2 }, 3.5).to(chg, { x: 124, duration: .9, ease: 'power2.out' }, 3.5); };
  const end = yes => { $('.okc', chat).outerHTML = `<div class="tool">${yes ? 'update customers: 2 rows changed' : 'refused, nothing was run'}</div><div class="msg">${yes ? 'Done. Robin and Jordan are inactive now.' : 'You refused the change, so both customers are as they were.'}</div><button class="btn plain" id="again" style="align-self:flex-start">Ask again</button>`;
    $('#again').onclick = () => play(); $('#again').focus({ preventScroll: true }); if (still) return gsap.set(chg, { x: yes ? 280 : 0 }); gsap.killTweensOf(chg); gsap.from([...chat.children].slice(-3), { y: 20, opacity: 0, stagger: .15, duration: .4 });
    if (yes) { gsap.to('#bar', { rotate: 82, transformOrigin: '50% 100%', duration: .45, ease: 'back.out(1.8)' }); gsap.to(chg, { x: 280, duration: 1, delay: .3, ease: 'power1.in' }); gsap.to('#bar', { rotate: 0, delay: 1.7, duration: .5, ease: 'bounce.out' }); } else { gsap.fromTo('#bar', { x: 0 }, { x: 5, yoyo: true, repeat: 3, duration: .06 }); gsap.to(chg, { x: 0, opacity: 0, duration: .8, ease: 'power2.in' }); } };
  const wire = () => { $('#deny').onclick = () => { tl && tl.progress(1); end(false); }; $('#allow').onclick = () => { tl && tl.progress(1); end(true); }; };
  play(); if (!still) { tl.pause(0); let once = false; ScrollTrigger.create({ trigger: chat, start: 'top 72%', onEnter: () => { if (!once) { once = true; tl.play(); } } }); ScrollTrigger.create({ trigger: '#ai', start: 'top bottom', end: 'bottom top', onToggle: s => s.isActive ? reads.play() : reads.pause() });
    gsap.fromTo(chat, { y: 70 }, { y: -40, ease: 'none', scrollTrigger: { trigger: '#ai', start: 'top bottom', end: 'bottom top', scrub: .6 } }); } }

/* ---------- history ---------- */
{ const X = ['#ffd23f','#9ed3f0','#f7a97a','#a9d98b','#c9a7e6','#f4a3c4','#86cdbf','#ffe28a'], rod = $('#rod'), ring = $('#ring'), r = $('#ver'), card = $('#vcard');
  let V = [{ t: '16:52:30', p: 250, by: 'import.py', what: 'Added' }, { t: '16:52:36', p: 260, by: 'the shop', what: 'Changed' }, { t: '16:52:37', p: 270, by: 'the shop', what: 'Changed' }, { t: '16:52:39', p: 0, by: 'an UPDATE without WHERE', what: 'Changed' }], cur = 3;
  const place = (v, d = .45) => gsap.to(ring, { left: (v+.5)/V.length*rod.offsetWidth, duration: still ? 0 : d, ease: 'power3.out', overwrite: true });
  const show = i => { cur = i; const v = V[i], last = i === V.length-1, now = V[V.length-1].p; r.setAttribute('aria-valuetext', `${v.what} at ${v.t}, price ${v.p}`);
    card.innerHTML = `<dl><dt>Row</dt><dd>Coffee, id 1</dd></dl><dl><dt>${v.what}</dt><dd>${v.t}</dd></dl><dl><dt>Price</dt><dd>${i ? `<s>${V[i-1].p}</s>` : ''}${v.p}</dd></dl><dl><dt>By</dt><dd>${v.by}</dd></dl>${last || v.p === now ? `<span class="small">${last ? (now ? 'This is the row as it is now.' : 'This is the row now, and the price is wrong. Drag back to a good one.') : 'Same price as now.'}</span>` : '<button class="btn teal" id="back">Restore this version</button>'}`;
    const b = $('#back'); if (b) b.onclick = () => { V = V.slice(-6); V.push({ t: '16:58:0' + Math.min(9, V.length), p: v.p, by: 'you, in Quarry', what: 'Restored' }); core(); r.value = V.length-1; show(V.length-1); place(V.length-1, .8); if (!still) gsap.from(rod.lastElementChild, { flex: 0, duration: .7, ease: 'power3.out' }); r.focus({ preventScroll: true }); }; };
  const core = () => { r.max = V.length-1; rod.innerHTML = V.map((v, i) => `<i style="--c:${v.p ? X[(v.p/10+i) % X.length|0] : '#c23b22'};--t:${v.p ? '#26262b' : '#fff'}">${v.p}</i>`).join(''); };
  core(); show(3); place(3, 0);
  const nib = () => { const c = $('#nib'), w = c.parentNode.offsetWidth-rod.offsetWidth, h = rod.offsetHeight; if (!w || !h) return; const x = W.fit(c, w, h), p = [[0, h*.16], [w-8, h*.38], [w-8, h*.62], [0, h*.84]]; W.seed(3); x.fillStyle = '#d9553d'; x.beginPath(); p.forEach(q => x.lineTo(...q)); x.fill(); x.save(); x.clip(); W.fill(x, '#b8321f', 0, 0, w, h, 14, -.8); x.restore(); W.poly(x, p, 2.2, W.lead, 1); }; nib(); addEventListener('resize', nib);
  r.addEventListener('input', () => { show(+r.value); place(+r.value); });
  if (!still) gsap.from('.core', { x: () => innerWidth*.9, rotate: 2, duration: 1.2, ease: 'power3.out', scrollTrigger: { trigger: '#history', start: 'top 62%' }, onComplete: () => { if (cur === 3 && +r.value === 3) gsap.timeline().to(ring, { left: rod.offsetWidth*.625, duration: .5, ease: 'power2.inOut' }).to(ring, { left: rod.offsetWidth*.875, duration: .5, ease: 'power2.inOut' }); } }); }

/* ---------- pictures ---------- */
{ const reel = $('#reel'), go = d => { const w = $('figure', reel).offsetWidth + parseFloat(getComputedStyle(reel).columnGap || 0); reel.scrollBy({ left: d*w, behavior: still ? 'auto' : 'smooth' }); };
  $('#prev').onclick = () => go(-1); $('#next').onclick = () => go(1); reel.addEventListener('keydown', e => { if (e.key === 'ArrowRight') { e.preventDefault(); go(1); } if (e.key === 'ArrowLeft') { e.preventDefault(); go(-1); } });
  if (!still) gsap.from('#reel figure', { x: 160, duration: 1, stagger: .08, ease: 'power3.out', scrollTrigger: { trigger: reel, start: 'top 90%' } }); }

/* ---------- install ---------- */
{ const G = 'https://raw.githubusercontent.com/Dipendra-creator/quarry/main/', tabs = [$('#t-unix'), $('#t-win')], pick = w => { tabs.forEach((t, i) => { t.setAttribute('aria-selected', i === w); t.tabIndex = i === w ? 0 : -1; }); $('#inst').setAttribute('aria-labelledby', tabs[w].id); $('#inst code').textContent = w ? `irm ${G}install.ps1 | iex` : `curl -fsSL ${G}install.sh | sh`; $('#script').href = `https://github.com/Dipendra-creator/quarry/blob/main/install.${w ? 'ps1' : 'sh'}`; };
  tabs.forEach((t, i) => { t.onclick = () => pick(i); t.onkeydown = e => { if (/Arrow(Left|Right)/.test(e.key)) { pick(1-i); tabs[1-i].focus(); } }; }); pick(/Win/.test(navigator.platform) ? 1 : 0);
  $$('.copy').forEach(b => b.onclick = () => { const c = $('code', b.parentNode), ok = t => { b.textContent = t; setTimeout(() => b.textContent = 'Copy', 1800); }, sel = () => { const s = getSelection(), r = document.createRange(); r.selectNodeContents(c); s.removeAllRanges(); s.addRange(r); ok('Selected'); }; try { navigator.clipboard.writeText(c.textContent).then(() => ok('Copied'), sel); } catch { sel(); } });
  if (!still) gsap.from('.block', { y: 90, ease: 'none', scrollTrigger: { trigger: '#install', start: 'top 80%', end: 'top 10%', scrub: .5 } }); }
addEventListener('load', () => ScrollTrigger.refresh()); document.fonts.ready.then(() => ScrollTrigger.refresh());
}
