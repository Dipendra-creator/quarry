// A little sketchbook. Only the characters redraw while the dialog is open.
{
  const $ = id => document.getElementById(id);
  const open = $('doodle-open'), dialog = $('doodles'), W = WAX;
  const paper = $('drawing'), layer = $('friends'), scene = $('meadow');
  const motion = matchMedia('(prefers-reduced-motion: reduce)');
  const colors = ['Teal', 'Orange', 'Blue', 'Yellow', 'Green', 'Red', 'Purple', 'Graphite'];
  const palette = [0, 1, 2, 3, 4, 5, 7, 10].map(i => QDB[i][1]);
  const strokes = [], friends = [];
  let w, h, ink, ctx, selected = 0, pointer, frame, lastTime, time = 0, nextShape = 0;
  let look = null, started = false;
  const limit = 6;
  const between = (x, a, b) => Math.max(a, Math.min(b, x));
  const size = (c, width, height) => {
    const x = W.fit(c, width, height);
    c.style.width = c.style.height = '100%';
    return x;
  };

  colors.forEach((color, i) => {
    const b = document.createElement('button');
    b.type = 'button';
    b.title = color;
    b.setAttribute('aria-label', color);
    b.setAttribute('aria-pressed', i === selected);
    b.append(W.crayon(palette[i], '', 27, 92));
    b.onclick = () => {
      $('palette').children[selected].setAttribute('aria-pressed', 'false');
      selected = i;
      b.setAttribute('aria-pressed', 'true');
    };
    $('palette').append(b);
  });

  function controls() {
    $('animate-art').disabled = !strokes.length || !!pointer;
    $('undo-art').disabled = $('clear-art').disabled = (!strokes.length && !friends.length) || !!pointer;
    $('surprise').disabled = !!pointer;
    const count = friends.length;
    $('jump-art').disabled = !count;
    $('jump-art').textContent = motion.matches ? 'Pose!' : 'Jump!';
    layer.setAttribute('aria-label', count + ' doodle friends');
    $('art-status').textContent = strokes.length ? 'Ready to dance?' :
      count === limit ? 'New friends replace the oldest.' :
      count ? count + (count === 1 ? ' friend' : ' friends') + ' on the page' : 'Fresh paper!';
  }

  function landscape(x) {
    W.seed(64);
    const ground = h-28;
    for (let i = 0; i < 3; i++) W.mark(x, '#7cb957', 6, 4, ground+i*4, w-4, ground+i*4, W.J(6));
    for (let i = 1; i < w/24; i++) {
      const px = i*24+W.J(6);
      for (const lean of [-5, 0, 5]) W.line(x, px, ground, px+lean, ground-7-W.R()*7, 1.7, '#559847');
    }
    const cx = w-53, cy = 50;
    for (let i = 0; i < 12; i++) {
      const a = Math.PI*i/6;
      W.mark(x, '#f29b24', 4, cx+26*Math.cos(a), cy+26*Math.sin(a), cx+36*Math.cos(a), cy+36*Math.sin(a));
    }
    for (let y = -19; y < 20; y += 4) {
      const r = Math.sqrt(400-y*y);
      W.mark(x, '#ffca23', 7, cx-r, cy+y+2, cx+r, cy+y-2);
    }
    x.lineWidth = 2; x.strokeStyle = '#6e421c';
    x.beginPath(); x.arc(cx, cy, 8, .3, Math.PI-.3); x.stroke();
    for (const dx of [-6, 6]) W.line(x, cx+dx, cy-5, cx+dx, cy-2, 2.6, '#6e421c');
    for (const [px, py, scale] of [[56, 49, .85], [w*.57, 77, .56]]) {
      x.save(); x.translate(px, py); x.scale(scale, scale);
      for (let y = 0; y < 21; y += 4) {
        const r = Math.sqrt(21*21-y*y);
        W.mark(x, '#a7dbf4', 7, -r-22, 10-y, r+22, 10-y);
        W.mark(x, '#a7dbf4', 7, -r, -y, r, -y);
      }
      x.restore();
    }
  }

  // Keep editable strokes in paper coordinates so rotating the phone doesn't erase them.
  function line(s, i) {
    const [ax, ay] = s.points[Math.max(0, i-1)], [bx, by] = s.points[i];
    W.mark(ink, s.color, 10, ax*w, ay*h, bx*w+(i ? 0 : .5), by*h, 0, 1.1);
  }
  function redraw() {
    ink.clearRect(0, 0, w, h);
    strokes.forEach(s => s.points.forEach((_, i) => line(s, i)));
  }
  function resize() {
    if (!dialog.open) return;
    w = paper.parentNode.clientWidth;
    h = paper.parentNode.clientHeight;
    landscape(size(scene, w, h));
    ctx = size(layer, w, h);
    ink = size(paper, w, h);
    redraw();
    render();
  }

  // Trim the transparent margins once, then reuse the drawing as a sprite.
  function hatch(source) {
    const {width, height} = source;
    const pixels = source.getContext('2d').getImageData(0, 0, width, height).data;
    let left = width, top = height, right = -1, bottom = -1;
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        if (!pixels[4*(y*width+x)+3]) continue;
        left = Math.min(x, left); right = Math.max(x, right);
        top = Math.min(y, top); bottom = Math.max(y, bottom);
      }
    }
    if (right < left) return;
    // A full-screen drawing only needs enough pixels for a high-DPI character.
    const sw = right-left+1, sh = bottom-top+1;
    const ratio = Math.min(1, 320/Math.max(sw, sh));
    const art = W.cv(Math.max(1, Math.round(sw*ratio)), Math.max(1, Math.round(sh*ratio)));
    art.getContext('2d').drawImage(source, left, top, sw, sh, 0, 0, art.width, art.height);
    if (friends.length === limit) friends.shift();
    friends.push({art, phase: Math.random()*6, jump: time, x: 0, y: 0, radius: 0});
    render();
    controls();
  }

  function surprise() {
    const art = W.cv(220, 220), x = art.getContext('2d');
    const shape = nextShape++ % 4;
    const color = shape === 0 ? '#ffc928' : palette[selected];
    const petals = [5, 8, 3, 6][shape];
    const points = Array.from({length: 80}, (_, i) => {
      const a = i*Math.PI/40, wave = Math.cos(a*petals);
      const r = (shape === 0 ? 58+40*(1-Math.acos(wave)/Math.PI) : 78+17*wave) + W.J(2);
      return [110+Math.sin(a)*r, 110-Math.cos(a)*r];
    });
    x.save(); x.beginPath(); points.forEach(p => x.lineTo(...p)); x.closePath(); x.clip();
    W.fill(x, color, 0, 0, 220, 220, 17, -.68, 1.1); x.restore();
    W.poly(x, points, 4, '#343237', .6);
    hatch(art);
  }

  function oval(x, y, rx, ry, color) {
    ctx.beginPath(); ctx.ellipse(x, y, rx, ry, 0, 0, 2*Math.PI);
    ctx.fillStyle = color; ctx.fill();
  }
  function render() {
    ctx.clearRect(0, 0, w, h);
    const slot = w/Math.max(2, friends.length), dark = '#292833';
    friends.forEach((f, i) => {
      const age = (time-f.jump)/.65;
      const bounce = motion.matches || age < 0 || age >= 1 ? 0 : 4*age*(1-age);
      const beat = motion.matches ? (f.pose ? 1 : 0) : Math.sin(time*5+f.phase);
      const unit = Math.min(1.15, slot/150, h/270);
      const center = slot*(i+.5) + beat*unit*8;
      const height = bounce*h*.32+Math.abs(beat)*9*unit;
      const foot = h-28-height;
      const scale = 112/Math.max(f.art.width, f.art.height);
      const bw = f.art.width*scale, bh = f.art.height*scale;
      f.x = center; f.y = foot-(24+bh/2)*unit; f.radius = 63*unit;
      oval(center, h-26, (41-17*bounce)*unit, 5*unit, '#29482830');
      // A small spray of wax crumbs follows each hop.
      if (bounce > 0) {
        for (let j = 0; j < 10; j++) {
          const angle = Math.PI*(j+.5)/10;
          const dist = unit*(20+age*75);
          oval(center+dist*Math.cos(angle), h-30-dist*Math.sin(angle),
            2.8*unit*bounce, 4*unit*bounce, palette[j%palette.length]);
        }
      }
      ctx.save(); ctx.translate(center, foot); ctx.scale(unit, unit);
      ctx.rotate(beat*.09);
      ctx.strokeStyle = dark; ctx.lineWidth = 3.4; ctx.lineCap = 'round';
      for (const d of [-1, 1]) {
        const leg = d*15, kick = Math.max(0, d*beat)*9;
        ctx.beginPath(); ctx.moveTo(d*Math.min(12,bw*.22), -29);
        ctx.lineTo(leg, -6-kick); ctx.lineTo(leg+d*8, -4-kick); ctx.stroke();
      }
      ctx.drawImage(f.art, -bw/2, -24-bh, bw, bh);
      ctx.translate(0, -24-Math.max(18, bh*.5));
      const blink = !motion.matches && (time+f.phase)%3.4 < .12;
      const gaze = look ? Math.atan2(look[1]-f.y, look[0]-center) : Math.PI/4;
      for (const d of [-1, 1]) {
        const eye = d*11;
        const shut = blink || (motion.matches && f.pose && d < 0);
        oval(eye, -5, 12, shut ? 2 : 15, dark);
        if (!shut) {
          oval(eye, -5, 9.5, 12.5, '#fff');
          oval(eye+Math.cos(gaze)*4, -5+Math.sin(gaze)*5, 4.8, 6, dark);
        }
        oval(d*22, 9, 6, 3, '#f47a73');
      }
      ctx.beginPath(); ctx.arc(0, 8, 8, .3, Math.PI-.3); ctx.stroke();
      ctx.restore();
    });
  }
  function tick(now) {
    if (!dialog.open || motion.matches) return;
    time += Math.min(.05, (now-lastTime)/1000);
    lastTime = now;
    render();
    frame = requestAnimationFrame(tick);
  }

  const point = e => {
    const rect = paper.getBoundingClientRect();
    return [between(e.clientX-rect.left, 0, w), between(e.clientY-rect.top, 0, h)];
  };
  function addPoint(q) {
    const s = strokes.at(-1);
    s.points.push([q[0]/w, q[1]/h]);
    line(s, s.points.length-1);
  }
  paper.onpointerdown = e => {
    if (!e.isPrimary || e.button || pointer) return;
    paper.setPointerCapture(e.pointerId);
    const q = point(e);
    pointer = {id:e.pointerId, first:q, last:q, drawing:false};
    controls();
  };
  paper.onpointermove = e => {
    look = point(e);
    if (pointer?.id !== e.pointerId) return;
    if (Math.hypot(look[0]-pointer.last[0], look[1]-pointer.last[1]) < 3) return;
    if (!pointer.drawing) {
      pointer.drawing = true;
      strokes.push({color:palette[selected], points:[]});
      addPoint(pointer.first);
    }
    addPoint(look);
    pointer.last = look;
  };
  paper.onpointerleave = () => { look = null; };
  paper.onpointerup = e => {
    if (pointer?.id !== e.pointerId) return;
    const [x,y] = pointer.first;
    if (!pointer.drawing) {
      const f = friends.find(f => Math.hypot(x-f.x,y-f.y) <= f.radius);
      if (f) jump(f);
      else { strokes.push({color:palette[selected], points:[]}); addPoint(pointer.first); }
    }
    pointer = null; controls();
  };
  paper.onlostpointercapture = paper.onpointercancel = e => {
    if (pointer?.id === e.pointerId) { pointer = null; controls(); }
  };

  function jump(f, i = 0) {
    f.jump = time+i*.09;
    if (motion.matches) { f.pose = !f.pose; render(); }
  }
  $('jump-art').onclick = () => friends.forEach(jump);
  $('animate-art').onclick = () => { hatch(paper); strokes.length = 0; redraw(); controls(); };
  $('surprise').onclick = surprise;
  $('undo-art').onclick = () => {
    if (strokes.length) { strokes.pop(); redraw(); } else friends.pop();
    render(); controls();
  };
  $('clear-art').onclick = () => { strokes.length = friends.length = 0; redraw(); render(); controls(); };
  $('save-art').onclick = () => {
    const image = W.cv(paper.width, paper.height), x = image.getContext('2d');
    x.fillStyle = '#fffefb'; x.fillRect(0, 0, image.width, image.height);
    for (const c of [scene, layer, paper]) x.drawImage(c, 0, 0);
    const link = document.createElement('a');
    link.download = 'quarry-doodles.png'; link.href = image.toDataURL(); link.click();
  };
  function startMotion() {
    cancelAnimationFrame(frame);
    if (!dialog.open) return;
    controls();
    $('doodle-help').textContent = motion.matches
      ? 'Draw a friend, then bring it to life. Tap a friend to change its pose.'
      : 'Draw a friend, then bring it to life. Tap a friend to make it jump.';
    lastTime = performance.now();
    render();
    if (!motion.matches) frame = requestAnimationFrame(tick);
  }
  motion.addEventListener('change', startMotion);
  new ResizeObserver(resize).observe(paper.parentNode);
  open.onclick = () => {
    dialog.showModal();
    resize();
    if (!started) { surprise(); started = true; }
    const scrap = $('scrap');
    if (scrap.dataset.drawn) { hatch(scrap); delete scrap.dataset.drawn; }
    startMotion();
  };
  dialog.querySelector('.pad-close').onclick = () => dialog.close();
  dialog.onclose = () => { cancelAnimationFrame(frame); pointer = look = null; };
  open.hidden = false;
}
