{
  const form = document.getElementById('engine-check');
  const result = form.querySelector('output');
  const prompt = result.textContent;
  const join = new Intl.ListFormat('en', { type: 'conjunction' });
  function update() {
    const selected = [...form.querySelectorAll('input:checked')];
    if (!selected.length) {
      result.textContent = prompt;
      return;
    }
    const missing = selected.filter(input => input.hasAttribute('data-unsupported'));
    const names = missing.filter(input => input.value !== 'Other').map(input => input.value);
    const notes = [];
    const count = selected.length - missing.length;
    if (count && !missing.length) {
      notes.push(count === 1 ? `Quarry supports ${selected[0].value}.` : `Quarry supports all ${count} selected databases.`);
    } else if (count) {
      notes.push(`Quarry supports ${count} of ${selected.length} selected databases.`);
    }
    if (names.length) notes.push(`Keep another client for ${join.format(names)}.`);
    if (names.length < missing.length) notes.push('Check the engine behind your service against the list below.');
    if (selected.some(input => input.value === 'ClickHouse')) notes.push('The ClickHouse grid is read-only.');
    result.textContent = notes.join(' ');
  }
  form.addEventListener('change', update);
  form.addEventListener('reset', () => { result.textContent = prompt; });
  window.addEventListener('pageshow', update);
  form.hidden = false;
}

{
  const finder = document.querySelector('.finder');
  const query = finder.querySelector('input');
  const category = finder.querySelector('select');
  const status = finder.querySelector('[role="status"]');
  const clear = finder.querySelector('button');
  const shortcuts = document.querySelector('#directory .jump');
  const normalize = text => text.toLowerCase().replace(/[^a-z0-9]/g, '');
  const groups = [...document.querySelectorAll('.group')].map(group => ({
    group,
    entries: [...group.querySelectorAll('.client')].map(entry => ({
      entry, text: normalize(entry.textContent), extraCategory: entry.dataset.category
    }))
  }));
  const total = groups.reduce((n, group) => n + group.entries.length, 0);

  function filter() {
    const terms = query.value.trim().split(/\s+/).map(normalize);
    let matches = 0;
    for (const {group, entries} of groups) {
      const inCategory = !category.value || category.value === group.id;
      let visible = 0;
      for (const {entry, text, extraCategory} of entries) {
        entry.hidden = (!inCategory && extraCategory !== category.value) || !terms.every(term => text.includes(term));
        if (!entry.hidden) visible++;
      }
      group.hidden = !visible;
      matches += visible;
    }
    status.textContent = matches ? `${matches} of ${total} clients` : 'No matches. Try another name or clear the filters.';
    shortcuts.hidden = !!(category.value || query.value.trim());
    clear.disabled = !shortcuts.hidden;
  }

  function resetFilters() {
    query.value = category.value = '';
    filter();
  }

  // A link from browser history can point to an entry hidden by a later search.
  function revealTarget() {
    const target = document.getElementById(location.hash.slice(1));
    if (target?.closest('.group') && target.closest('[hidden]')) {
      resetFilters();
      target.scrollIntoView();
    }
  }
  query.addEventListener('input', filter);
  category.addEventListener('change', filter);
  clear.addEventListener('click', () => {
    resetFilters();
    query.focus();
  });
  window.addEventListener('hashchange', revealTarget);
  window.addEventListener('pageshow', () => {
    filter();
    revealTarget();
  });
  filter();
  finder.hidden = false;
}
