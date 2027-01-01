/* Native screenshots, with the same crayons as the opening animation. */
{
  const section = document.querySelector('#themes');
  const find = selector => section.querySelector(selector);
  const shot = find('.shot'), image = find('.shot img'), enlarge = find('.theme-zoom');
  const dialog = find('dialog'), pan = find('.theme-pan'), zoom = find('.theme-magnify');
  const status = find('[role=status]');
  const selected = name => find(`[name="${name}"]:checked`).value;
  const screens = [...section.querySelectorAll('[name=screen]')];
  const label = () => {
    const theme = find('[name=look]:checked + span').textContent;
    return `${theme} · ${selected('appearance')} · ${find('[name=screen]:checked').parentElement.textContent}`;
  };

  section.querySelectorAll('.theme-layout [hidden]').forEach(el => el.hidden = false);
  const update = () => {
    const screen = selected('screen');
    const file = `img/themes/${screen}-${selected('look')}-${selected('appearance')}`;
    const description = find('[name=screen]:checked').parentElement.dataset.description;
    image.alt = `${label()}. ${description}`;
    status.textContent = label();
    if (shot.getAttribute('href') === file + '.webp') return;
    shot.href = enlarge.href = file + '.webp';
    image.srcset = `${file}-960.webp 960w, ${file}.webp 2048w`;
    image.src = shot.href;
  };
  find('.theme-layout').addEventListener('change', update);
  window.addEventListener('pageshow', update);
  image.addEventListener('load', () => {
    if (!matchMedia('(prefers-reduced-motion: reduce)').matches) {
      image.animate([{ opacity:.6 }, { opacity:1 }], { duration:200 });
    }
  });

  // Draw each crayon at its displayed size to keep the tip and wrapper in proportion.
  if (window.WAX && window.ResizeObserver) {
    const resize = new ResizeObserver(entries => {
      for (const { target, contentRect } of entries) {
        const width = Math.min(contentRect.height - 4, contentRect.width * .34);
        WAX.crayon(target.dataset.ink, '', width, contentRect.width - 2, target.querySelector('canvas'));
      }
    });
    section.querySelectorAll('[data-ink]').forEach(el => {
      const canvas = document.createElement('canvas');
      canvas.setAttribute('aria-hidden', 'true');
      el.append(canvas);
      resize.observe(el);
    });
  }

  const setZoom = (on, x = .5, y = .5) => {
    pan.classList.toggle('zoomed', on);
    zoom.textContent = on ? 'Fit to window' : 'Zoom in';
    pan.scrollLeft = pan.scrollWidth * x - pan.clientWidth / 2;
    pan.scrollTop = pan.scrollHeight * y - pan.clientHeight / 2;
  };
  // The theme picker and the feature reel share one full-size viewer.
  // Literal image links still work without scripts and when opened in a new tab.
  const reel = [...document.querySelectorAll('#reel .shot')];
  const caption = find('#theme-caption');
  const compare = find('.theme-compare');
  // Reuse the picker options so new desktop themes also work at full size.
  const choices = [];
  for (const look of section.querySelectorAll('[name=look]')) {
    for (const mode of section.querySelectorAll('[name=appearance]')) {
      const name = look.parentElement.textContent.trim() + ' · ' + mode.parentElement.textContent.trim();
      compare.add(new Option(name, look.value + '-' + mode.value));
      choices.push({ look, mode });
    }
  }
  compare.addEventListener('change', () => {
    const { look, mode } = choices[compare.selectedIndex];
    look.checked = mode.checked = true;
    update();
    // All theme variants share the same dimensions. Keep the zoom and scroll position.
    const full = pan.querySelector('img');
    full.alt = image.alt;
    full.src = shot.href;
  });
  let featureIndex = -1;
  function display() {
    const feature = reel[featureIndex];
    const source = feature ? feature.querySelector('img') : image;
    const full = new Image(Number(source.getAttribute('width')), Number(source.getAttribute('height')));
    full.alt = source.alt;
    full.src = feature ? feature.href : shot.href;
    pan.replaceChildren(full);
    caption.textContent = feature ? feature.parentElement.querySelector('b').textContent : find('[name=screen]:checked').parentElement.textContent;
    compare.hidden = !!feature;
    if (!feature) compare.value = selected('look') + '-' + selected('appearance');
    if (!dialog.open) dialog.showModal();
    setZoom(false);
  }
  function move(direction) {
    if (featureIndex === -1) {
      const i = screens.findIndex(radio => radio.checked);
      screens[(i + direction + screens.length) % screens.length].checked = true;
      update();
    } else {
      featureIndex = (featureIndex + direction + reel.length) % reel.length;
    }
    display();
  }
  for (const link of [shot, enlarge, ...reel]) {
    link.addEventListener('click', event => {
      if (!dialog.showModal || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      event.preventDefault();
      featureIndex = reel.indexOf(link);
      display();
    });
  }
  find('.screen-previous').addEventListener('click', () => move(-1));
  find('.screen-next').addEventListener('click', () => move(1));
  dialog.addEventListener('keydown', event => {
    if (event.target === compare || event.altKey || event.metaKey || event.ctrlKey || pan.classList.contains('zoomed')) return;
    if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      event.preventDefault();
      move(event.key === 'ArrowLeft' ? -1 : 1);
    }
  });
  zoom.addEventListener('click', () => {
    setZoom(!pan.classList.contains('zoomed'));
    if (pan.classList.contains('zoomed')) pan.focus({ preventScroll:true });
  });
  pan.addEventListener('click', event => {
    if (event.target === pan) return;
    const rect = event.target.getBoundingClientRect();
    setZoom(!pan.classList.contains('zoomed'), (event.clientX-rect.left)/rect.width, (event.clientY-rect.top)/rect.height);
  });
  find('.theme-close').addEventListener('click', () => dialog.close());
  dialog.addEventListener('click', event => { if (event.target === dialog) dialog.close(); });
}
