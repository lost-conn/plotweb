window.__cap = async function (name) {
  const css = [];
  const links = [];
  for (const sh of document.styleSheets) {
    try {
      css.push([...sh.cssRules].map((r) => r.cssText).join('\n'));
    } catch (e) {
      if (sh.href) links.push(sh.href);
    }
  }
  // Mark invisible subtrees on the live DOM so the clone can drop them.
  for (const el of document.body.querySelectorAll('*')) {
    const cs = getComputedStyle(el);
    if (cs.display === 'none') el.setAttribute('data-cap-drop', '');
  }
  const clone = document.body.cloneNode(true);
  document.body.querySelectorAll('[data-cap-drop]').forEach((el) => el.removeAttribute('data-cap-drop'));
  const walker = document.createTreeWalker(clone, NodeFilter.SHOW_COMMENT);
  const comments = []; while (walker.nextNode()) comments.push(walker.currentNode);
  comments.forEach((c) => c.remove());
  // Mirror live form state into attributes so the static copy shows it.
  const live = document.body.querySelectorAll('input, textarea, select');
  const copies = clone.querySelectorAll('input, textarea, select');
  live.forEach((el, i) => {
    const c = copies[i];
    if (!c) return;
    if (el.tagName === 'TEXTAREA') c.textContent = el.value;
    else if (el.type === 'checkbox' || el.type === 'radio') { if (el.checked) c.setAttribute('checked', ''); else c.removeAttribute('checked'); }
    else if (el.tagName === 'SELECT') { [...c.options].forEach((o, j) => { if (j === el.selectedIndex) o.setAttribute('selected', ''); else o.removeAttribute('selected'); }); }
    else if (el.type !== 'password' && el.value) c.setAttribute('value', el.value);
  });
  clone.querySelectorAll('[data-cap-drop]').forEach((el) => el.remove());
  clone.querySelectorAll('script, noscript, #loading, link[rel=modulepreload], link[rel=preload]').forEach((n) => n.remove());
  // Canvas elements can't be serialized meaningfully; note their size.
  clone.querySelectorAll('canvas').forEach((n) => n.setAttribute('data-was-canvas', ''));
  const htmlAttrs = {};
  for (const a of document.documentElement.attributes) htmlAttrs[a.name] = a.value;
  const bodyAttrs = {};
  for (const a of document.body.attributes) bodyAttrs[a.name] = a.value;
  const payload = {
    name,
    url: location.pathname,
    vw: innerWidth,
    vh: innerHeight,
    scrollH: document.documentElement.scrollHeight,
    htmlAttrs,
    bodyAttrs,
    bodyBg: getComputedStyle(document.body).backgroundColor,
    links,
    css: css.join('\n'),
    body: clone.innerHTML,
  };
  const r = await fetch('http://127.0.0.1:8124/' + name + '.json', { method: 'POST', body: JSON.stringify(payload) });
  return name + ': ' + (await r.text()) + ' css=' + payload.css.length + ' body=' + payload.body.length + ' ' + innerWidth + 'x' + innerHeight + ' scrollH=' + payload.scrollH;
};
'ok';
