'use strict';
// SSIDs come from strangers' routers, so text only ever enters the page as text nodes.

const $ = (id) => document.getElementById(id);
const DASH = '—';
const state = { scan: null, live: null, sort: 'score', down: true, open: new Set(), selected: null, band: '', query: '' };

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  return node;
}

function svg(tag, attributes) {
  const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [name, value] of Object.entries(attributes || {})) node.setAttribute(name, value);
  return node;
}

/** Writes text only when it changed, so steady values cost no layout work. */
function setText(node, text) {
  if (node.textContent !== text) node.textContent = text;
}

/** Makes `parent`'s children match `items` by key, reusing and moving existing nodes. */
function sync(parent, items, key, create, update) {
  const nodes = (parent.nodes ||= new Map());
  const wanted = new Set(items.map(key));
  for (const [id, node] of nodes) {
    if (!wanted.has(id)) { node.remove(); nodes.delete(id); }
  }
  let next = parent.firstChild;
  for (const item of items) {
    const id = key(item);
    let node = nodes.get(id);
    if (!node) nodes.set(id, (node = create(item)));
    update(node, item);
    if (node === next) next = next.nextSibling;
    else parent.insertBefore(node, next);
  }
}

const fixed = (value, digits = 0) => value.toLocaleString('en-US', { minimumFractionDigits: digits, maximumFractionDigits: digits });
const or = (value, format) => (value == null ? DASH : format(value));
const mbps = (value) => or(value, (v) => `${fixed(v, v < 10 ? 1 : 0)} Mbps`);
const ms = (value) => or(value, (v) => `${fixed(v, v < 10 ? 1 : 0)} ms`);
const dbm = (n) => `${n.rssi_estimated ? '~' : ''}${String(n.rssi).replace('-', '−')} dBm`;
const width = (n) => n.layout?.width;
const name = (n) => n.ssid || '(hidden)';

function distance(meters) {
  const digits = meters < 10 ? 1 : 0;
  return `${fixed(meters, digits)} m · ${fixed(meters * 3.281)} ft`;
}

function vendor(n) {
  if (!n.vendor) return DASH;
  return n.vendor_inferred ? `~${n.vendor}` : n.vendor;
}

function widthText(n) {
  if (!n.layout) return DASH;
  return n.layout.second ? '80+80 MHz' : `${n.layout.width} MHz`;
}

const send = (path) => fetch(path, { method: 'POST', headers: { 'X-Wifi-Identifier': '1' } }).catch(() => {});

// ---- tooltip -------------------------------------------------------------

/** Shows rows of [label, value] near a point, with an optional heading and note. */
function showTip(x, y, title, rows, note) {
  const tip = $('tip');
  tip.replaceChildren();
  if (title) tip.append(el('b', '', title));
  for (const [label, value] of rows) {
    const row = el('div');
    row.append(el('span', '', label), el('b', '', value));
    tip.append(row);
  }
  if (note) tip.append(el('p', '', note));
  tip.hidden = false;
  const box = tip.getBoundingClientRect();
  tip.style.left = `${Math.max(4, Math.min(x + 14, innerWidth - box.width - 8))}px`;
  tip.style.top = `${y + 16 + box.height > innerHeight ? Math.max(4, y - box.height - 10) : y + 16}px`;
}
const hideTip = () => { $('tip').hidden = true; };

/** Attaches a tooltip to hover and keyboard focus. `content` returns showTip's last arguments. */
function tipOn(node, content) {
  node.addEventListener('pointermove', (e) => showTip(e.clientX, e.clientY, ...content()));
  node.addEventListener('focus', () => {
    const box = node.getBoundingClientRect();
    showTip(box.left, box.bottom - 10, ...content());
  });
  node.addEventListener('pointerleave', hideTip);
  node.addEventListener('blur', hideTip);
}

function scoreTip(n) {
  const rows = n.score.parts.map((p) => [p.name, p.points == null ? 'not advertised' : `${fixed(p.points, 1)} / ${p.max}`]);
  if (n.score.weak_signal != null) rows.push(['Weak signal', `× ${fixed(n.score.weak_signal, 2)}`]);
  const partial = n.score.parts.some((p) => p.points == null);
  return [`Score ${n.score.total} / 100`, rows, partial ? 'Scaled to the parts that are known.' : ''];
}

// ---- table ---------------------------------------------------------------

const COLUMNS = [
  ['ssid', 'Network', (n) => name(n).toLowerCase(), false],
  ['score', 'Score', (n) => n.score.total, true],
  ['security', 'Security', (n) => ['open', 'weak', 'good', 'strong'].indexOf(n.security.strength), true],
  ['mac', 'BSSID', (n) => n.bssid, false],
  ['vendor', 'Vendor', (n) => n.vendor?.toLowerCase(), false],
  ['rssi', 'Signal', (n) => n.rssi, true],
  ['distance', 'Est. distance', (n) => n.distance_m, false],
  ['channel', 'Channel', (n) => n.freq, false],
  ['width', 'Width', width, true],
  ['standard', 'Standard', (n) => ['Leg', 'Wi-Fi 4', 'Wi-Fi 5', 'Wi-Fi 6 ', 'Wi-Fi 6E', 'Wi-Fi 7'].findIndex((s) => n.standard?.startsWith(s)), true],
  ['streams', 'MIMO', (n) => n.streams, true],
  ['phy', 'Max PHY', (n) => n.max_rate, true],
  ['rate', 'Est. rate', (n) => n.expected_rate, true],
  ['aps', 'Co / overlap', (n) => n.co_channel + n.overlapping, false],
  ['load', 'Load', (n) => n.load?.utilization, false],
];
const NUMERIC = new Set(['distance', 'width', 'streams', 'phy', 'rate', 'aps', 'load', 'score']);
const HINTS = {
  distance: 'Free-space estimate from signal strength. Walls make the real distance shorter.',
  phy: 'Theoretical radio link ceiling, not internet speed.',
  rate: 'Rough one-device throughput at this signal and channel load. Not a measurement.',
  aps: 'Other radios on the same channel, and on channels that partly overlap.',
  load: 'Airtime in use and connected devices (users), as reported by the access point.',
  streams: 'Spatial streams the access point advertises.',
};

function buildHead() {
  for (const [id, label, , descending] of COLUMNS) {
    const th = el('th', NUMERIC.has(id) ? 'num' : '');
    th.scope = 'col';
    th.dataset.id = id;
    const button = el('button', '', label);
    button.addEventListener('click', () => {
      state.down = state.sort === id ? !state.down : descending;
      state.sort = id;
      renderTable();
    });
    if (HINTS[id]) tipOn(button, () => ['', [], HINTS[id]]);
    th.append(button);
    $('networks').tHead.rows[0].append(th);
  }
}

function compare(a, b) {
  const value = COLUMNS.find((c) => c[0] === state.sort)[2];
  const [x, y] = [value(a), value(b)];
  // unknown values sort last in both directions
  if (x == null || y == null) return (x == null) - (y == null);
  const order = x < y ? -1 : x > y ? 1 : 0;
  return (state.down ? -order : order) || a.id.localeCompare(b.id);
}

function visible(n) {
  if (state.band && n.band !== state.band) return false;
  const text = `${n.ssid} ${n.bssid} ${n.vendor || ''}`.toLowerCase();
  return text.includes(state.query);
}

/** One entry per SSID; hidden networks cannot be told apart, so each stands alone. */
function grouped() {
  const groups = new Map();
  for (const n of state.scan.networks.filter(visible).sort(compare)) {
    const key = n.hidden ? `id:${n.id}` : `ssid:${n.ssid}`;
    if (!groups.has(key)) groups.set(key, { key, members: [] });
    groups.get(key).members.push(n);
  }
  return [...groups.values()];
}

function rows() {
  const list = [];
  for (const { key, members } of grouped()) {
    const lead = members.find((n) => n.active) || members[0];
    const several = members.length > 1;
    const open = state.open.has(key);
    list.push({ key, n: lead, count: members.length, several, open });
    if (!open) continue;
    if (!several) list.push({ key: `more:${key}`, n: lead, detail: true });
    for (const n of several ? members : []) {
      const child = `child:${n.id}`;
      const shown = state.open.has(child);
      list.push({ key: child, n, child: true, open: shown });
      if (shown) list.push({ key: `more:${child}`, n, detail: true });
    }
  }
  return list;
}

function toggle(key, n) {
  if (!state.open.delete(key)) state.open.add(key);
  state.selected = n.radio;
  renderTable();
  renderSpectrum();
}

function createRow(item) {
  const tr = el('tr', item.detail ? 'detail' : item.child ? 'child' : '');
  if (item.detail) {
    const td = el('td');
    td.colSpan = COLUMNS.length;
    const copy = el('button', '', 'Copy row');
    copy.addEventListener('click', () => copyRow(tr.item.n, copy));
    td.append(el('dl', 'more'), copy);
    tr.append(td);
    return tr;
  }
  tr.cells_ = {};
  for (const [id] of COLUMNS) {
    const td = (tr.cells_[id] = el('td', NUMERIC.has(id) ? 'num' : ''));
    tr.append(td);
  }
  const c = tr.cells_;
  const label = el('div', 'ssid');
  tr.expand = el('button');
  tr.title_ = el('b');
  tr.tags = el('span', 'ssid');
  label.append(tr.expand, tr.title_, tr.tags);
  c.ssid.append(label);
  c.mac.className = 'mac';
  const meter = el('span', 'meter');
  tr.fill = el('i');
  tr.level = el('span');
  meter.append(tr.fill);
  c.rssi.append(meter, tr.level);
  tr.lock = el('span');
  c.security.append(tr.lock);
  c.score.tabIndex = 0;
  tipOn(c.score, () => scoreTip(tr.item.n));
  tr.addEventListener('click', () => toggle(tr.item.key, tr.item.n));
  return tr;
}

function tagsFor({ n, several, count, child }) {
  const tags = [];
  if (n.active) tags.push('Connected');
  if (several) tags.push(`${count} APs`);
  if (n.wifi_direct) tags.push('Direct');
  if (n.mlo) tags.push('MLO');
  if (n.saved && !n.active && !child) tags.push('Saved');
  return tags;
}

function updateRow(tr, item) {
  tr.item = item;
  const { n } = item;
  if (item.detail) return updateDetail(tr, n);
  const c = tr.cells_;
  tr.classList.toggle('on', n.active);
  setText(tr.expand, item.open ? '▾' : '▸');
  tr.expand.setAttribute('aria-expanded', String(Boolean(item.open)));
  tr.expand.setAttribute('aria-label', `Details for ${name(n)}`);
  setText(tr.title_, name(n));
  tr.title_.title = name(n);
  sync(tr.tags, tagsFor(item), (t) => t, (t) => el('span', t === 'Connected' ? 'tag live' : 'tag', t), () => {});
  setText(c.mac, n.bssid);
  setText(c.vendor, vendor(n));
  tr.fill.style.width = `${n.quality}%`;
  setText(tr.level, `${dbm(n)} · ${n.quality}%`);
  setText(c.distance, distance(n.distance_m));
  setText(c.channel, `${n.channel} · ${n.band} GHz · ${n.freq}`);
  setText(c.width, widthText(n));
  setText(c.standard, n.standard || DASH);
  setText(c.streams, or(n.streams, (s) => `${s}×${s}`));
  setText(c.phy, or(n.max_rate, (r) => fixed(r)));
  setText(c.rate, or(n.expected_rate, (r) => fixed(r)));
  setText(c.aps, `${n.co_channel} / ${n.overlapping}`);
  setText(c.load, or(n.load, (l) => `${fixed(l.utilization)}% / ${l.stations}`));
  const { strength, label } = n.security;
  setText(tr.lock, strength === 'open' || strength === 'weak' ? `⚠ ${label}` : label);
  tr.lock.className = strength === 'open' || strength === 'weak' ? strength : '';
  setText(c.score, String(n.score.total));
}

function updateDetail(tr, n) {
  const yes = (flag, text) => (flag ? text : null);
  const roaming = [yes(n.roaming.k, '802.11k'), yes(n.roaming.v, '802.11v'), yes(n.roaming.r, '802.11r')].filter(Boolean);
  const facts = [
    ['Primary', `${n.freq} MHz`],
    ['Center', n.layout ? [n.layout.center, n.layout.second].filter(Boolean).join(' + ') + ' MHz' : DASH],
    ['Top MCS', or(n.mcs, String)],
    ['Max PHY rate', mbps(n.max_rate)],
    ['Est. rate', mbps(n.expected_rate)],
    ['Channel in use', or(n.load, (l) => `${fixed(l.utilization, 1)}%`)],
    ['Devices', or(n.load, (l) => String(l.stations))],
    ['BSS color', or(n.bss_color, String)],
    ['Beacon every', or(n.beacon_interval, (tu) => `${fixed(tu * 1.024)} ms`)],
    ['Country', n.country || DASH],
    ['Roaming', roaming.join(', ') || DASH],
    ['Multi-link (Wi-Fi 7)', n.mlo ? 'Yes' : DASH],
  ];
  if (n.vendor_inferred) facts.push(['Vendor', `${n.vendor}, inferred from a derived MAC`]);
  const list = tr.querySelector('dl');
  sync(list, facts, (f) => f[0], ([label]) => {
    const pair = el('div');
    pair.append(el('dt', '', label), el('dd'));
    return pair;
  }, (pair, [, value]) => setText(pair.lastChild, value));
}

function renderTable() {
  if (!state.scan) return;
  for (const th of $('networks').tHead.rows[0].cells) {
    if (th.dataset.id === state.sort) th.setAttribute('aria-sort', state.down ? 'descending' : 'ascending');
    else th.removeAttribute('aria-sort');
  }
  const list = rows();
  sync($('networks').tBodies[0], list, (item) => item.key, createRow, updateRow);
  const total = state.scan.networks.length;
  const shown = state.scan.networks.filter(visible).length;
  setText($('count'), shown === total ? `${total} access points` : `${shown} of ${total} access points`);
  $('empty').hidden = list.length > 0;
  setText($('empty'), total ? 'No networks match these filters.' : 'No networks heard yet. Try Rescan, or move closer to an access point.');
}

// ---- summary cards -------------------------------------------------------

function card(id, title, detail, small) {
  const [, strong, span, note] = $(id).children;
  setText(strong, title);
  setText(span, detail);
  setText(note, small);
}

function renderCards() {
  const { networks, winners } = state.scan;
  const find = (id) => networks.find((n) => n.id === id);
  const [closest, widest, best] = [find(winners.closest), find(winners.widest), find(winners.best)];
  const none = [DASH, 'Nothing heard yet', ''];
  const place = (n) => `${n.band} GHz channel ${n.channel}`;
  card('closest', ...(closest ? [name(closest), `${dbm(closest)}, est. ${distance(closest.distance_m)}`, `${place(closest)}, line of sight`] : none));
  card('widest', ...(widest ? [name(widest), `${widthText(widest)}, ${widest.standard}`, `${place(widest)}, max PHY ${mbps(widest.max_rate)}`] : none));
  card('best', ...(best ? [name(best), `Score ${best.score.total} of 100, est. ${mbps(best.expected_rate)}`, `${place(best)}, not a measurement`] : none));
  for (const [id, n] of [['closest', closest], ['widest', widest], ['best', best]]) $(id).network = n;
}

function renderActive() {
  const { link, latency, test } = state.live;
  $('active').network = state.scan?.networks.find((n) => n.active);
  if (!link) return card('active', 'Not connected', 'Join a Wi-Fi network to see live stats', '');
  const [gateway] = latency;
  const ping = gateway ? `Ping ${ms(gateway.avg_ms)}, jitter ${ms(gateway.jitter_ms)}, loss ${or(gateway.loss_pct, (l) => `${fixed(l)}%`)}` : 'No gateway to ping';
  const result = test.via_wifi && test.result;
  const measured = result ? `Measured ↓ ${mbps(result.down_mbps)} ↑ ${mbps(result.up_mbps)}. ` : '';
  card('active', link.ssid || '(hidden)', `Link ↓ ${mbps(link.rx_rate)} ↑ ${mbps(link.tx_rate)}`, measured + ping);
}

/** Scrolls the table to a network and opens it. */
function reveal(n) {
  if (!n) return;
  [state.band, state.query] = ['', ''];
  $('search').value = '';
  pressBand();
  const key = n.hidden ? `id:${n.id}` : `ssid:${n.ssid}`;
  state.open.add(key);
  state.selected = n.radio;
  renderTable();
  renderSpectrum();
  const nodes = $('networks').tBodies[0].nodes;
  (nodes.get(`child:${n.id}`) || nodes.get(key))?.scrollIntoView({ block: 'center' });
}

// ---- channel occupancy ---------------------------------------------------

const BANDS = [
  { band: '2.4', lo: 2400, hi: 2484, base: 2407, ticks: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13], few: [1, 6, 11] },
  { band: '5', lo: 5160, hi: 5900, base: 5000, ticks: [36, 52, 64, 100, 116, 132, 149, 165], wide: true },
  { band: '6', lo: 5935, hi: 7125, base: 5950, ticks: [1, 33, 65, 97, 129, 161, 193, 225], wide: true },
];
const PLOT = { height: 158, top: 14, floor: 138, left: 26 };
const levelY = (level) => PLOT.floor - ((Math.max(-95, Math.min(-30, level)) + 95) / 65) * (PLOT.floor - PLOT.top);

/** One curve per physical radio, labelled with every SSID it sends. */
function radiosIn(band) {
  const radios = new Map();
  for (const n of state.scan.networks) {
    if (n.band !== band) continue;
    const r = radios.get(n.radio);
    if (!r) radios.set(n.radio, { id: n.radio, n, names: [name(n)], active: n.active });
    else {
      if (!r.names.includes(name(n))) r.names.push(name(n));
      if (n.rssi > r.n.rssi) r.n = n;
      r.active ||= n.active;
    }
  }
  return [...radios.values()].sort((a, b) => a.n.rssi - b.n.rssi);
}

function spansOf(n) {
  if (!n.layout) return [[n.freq - 10, n.freq + 10]];
  const { center, second } = n.layout;
  const half = n.layout.width / (second ? 4 : 2);
  return [center, second].filter(Boolean).map((c) => [c - half, c + half]);
}

function curve(n, x) {
  const top = levelY(n.rssi);
  return spansOf(n).map(([lo, hi]) => {
    const [a, b] = [x(lo), x(hi)];
    const e = (b - a) / 6;
    return `M${a} ${PLOT.floor}C${a + e} ${PLOT.floor} ${a + e} ${top} ${a + 2 * e} ${top}L${b - 2 * e} ${top}C${b - e} ${top} ${b - e} ${PLOT.floor} ${b} ${PLOT.floor}`;
  }).join('');
}

function createBand({ band, wide }) {
  const box = el('div', wide ? 'band wide' : 'band');
  const plot = svg('svg', { role: 'img', 'aria-label': `${band} GHz access points by channel and signal` });
  box.parts = { plot, axis: svg('g'), curves: svg('g'), labels: svg('g'), pick: svg('path', { class: 'pick' }), cursor: svg('line', { class: 'cursor' }) };
  plot.append(...['axis', 'curves', 'labels', 'pick', 'cursor'].map((k) => box.parts[k]));
  box.append(el('h2'), el('p'), plot);
  plot.addEventListener('pointermove', (e) => probe(box, e));
  plot.addEventListener('pointerleave', () => { hideTip(); box.parts.cursor.setAttribute('visibility', 'hidden'); });
  box.parts.cursor.setAttribute('visibility', 'hidden');
  return box;
}

/** Lists everything heard at the frequency under the pointer. */
function probe(box, e) {
  const at = box.scale.invert(e.clientX - box.parts.plot.getBoundingClientRect().left);
  const here = box.radios.filter((r) => spansOf(r.n).some(([lo, hi]) => at >= lo && at <= hi)).reverse();
  const x = box.scale(at);
  for (const [k, v] of Object.entries({ x1: x, x2: x, y1: PLOT.top, y2: PLOT.floor, visibility: 'visible' })) box.parts.cursor.setAttribute(k, v);
  const lines = here.slice(0, 8).map((r) => [`${r.names[0]}${r.names.length > 1 ? ` +${r.names.length - 1}` : ''}`, `${dbm(r.n)}, ch ${r.n.channel}, ${widthText(r.n)}`]);
  showTip(e.clientX, e.clientY, `${Math.round(at)} MHz`, lines, here.length > 8 ? `and ${here.length - 8} more` : here.length ? '' : 'Nothing heard here');
}

function updateBand(box, spec) {
  const { plot, axis, curves, labels, pick } = box.parts;
  const size = plot.clientWidth || 300;
  const scale = (freq) => PLOT.left + ((freq - spec.lo) / (spec.hi - spec.lo)) * (size - PLOT.left - 4);
  scale.invert = (x) => spec.lo + ((x - PLOT.left) / (size - PLOT.left - 4)) * (spec.hi - spec.lo);
  box.scale = scale;
  box.radios = radiosIn(spec.band);
  const [title, text] = box.children;
  setText(title, `${spec.band} GHz`);
  const best = state.scan.channels.find((c) => c.band === spec.band);
  const near = best && (best.neighbours ? `${best.neighbours} neighbor${best.neighbours > 1 ? 's' : ''}` : 'clear');
  setText(text, best ? `Best: ch ${best.channel} (${best.width} MHz), ${near}${best.dfs ? ', shared with radar' : ''}` : 'Nothing heard, or not supported by this adapter');
  text.title = text.textContent;
  if (axis.size !== size) {
    axis.size = size;
    axis.replaceChildren();
    for (const level of [-50, -70, -90]) {
      const label = svg('text', { x: 0, y: levelY(level) + 3.5 });
      label.textContent = String(level).replace('-', '−');
      axis.append(svg('line', { class: 'grid', x1: PLOT.left, x2: size, y1: levelY(level), y2: levelY(level) }), label);
    }
    for (const channel of size < 230 && spec.few ? spec.few : spec.ticks) {
      const tick = svg('text', { x: scale(spec.base + channel * 5), y: PLOT.height - 6, 'text-anchor': 'middle' });
      tick.textContent = channel;
      axis.append(tick);
    }
  }
  sync(curves, box.radios, (r) => r.id, () => svg('path'), (path, r) => {
    path.setAttribute('class', r.active || r.id === state.selected ? 'curve on' : 'curve');
    path.setAttribute('d', curve(r.n, scale));
  });
  labelRadios(labels, box.radios, scale, size);
  const at = best && scale(spec.base + best.channel * 5);
  pick.setAttribute('d', best ? `M${at - 4} ${PLOT.floor + 7}L${at} ${PLOT.floor + 1}L${at + 4} ${PLOT.floor + 7}Z` : '');
}

/** Names the strongest radios and skips any label that would touch another. */
function labelRadios(group, radios, scale, size) {
  const placed = [];
  const chosen = [];
  for (const r of [...radios].reverse()) {
    const text = r.names[0].length > 18 ? `${r.names[0].slice(0, 17)}…` : r.names[0];
    const half = text.length * 2.9 + 4;
    const [lo, hi] = spansOf(r.n)[0];
    const x = Math.min(size - half, Math.max(PLOT.left + half, scale((lo + hi) / 2)));
    const y = levelY(r.n.rssi) - 4;
    if (placed.some((p) => Math.abs(p.x - x) < p.half + half && Math.abs(p.y - y) < 13)) continue;
    placed.push({ x, y, half });
    chosen.push({ id: r.id, text, x, y });
  }
  sync(group, chosen, (c) => c.id, () => svg('text', { class: 'name', 'text-anchor': 'middle' }), (node, c) => {
    node.setAttribute('x', c.x);
    node.setAttribute('y', c.y);
    setText(node, c.text);
  });
}

function renderSpectrum() {
  if (!state.scan) return;
  // a 6 GHz panel only earns its space once something is heard there
  const bands = BANDS.filter((b) => b.band !== '6' || state.scan.networks.some((n) => n.band === '6'));
  sync($('spectrum'), bands, (b) => b.band, createBand, () => {});
  for (const spec of bands) updateBand($('spectrum').nodes.get(spec.band), spec);
}

// ---- adapter -------------------------------------------------------------

function renderAdapter() {
  const { adapter } = state.scan || {};
  const link = state.live?.link;
  const facts = [];
  if (adapter) {
    facts.push(['Name', [adapter.name, adapter.description].filter(Boolean).join(', ')]);
    facts.push(['Driver', [adapter.driver, adapter.phy].filter(Boolean).join(', ') || DASH]);
    if (link) {
      facts.push(['IPv4', adapter.ipv4.length ? `${adapter.ipv4.join(', ')}, mask ${adapter.subnet || DASH}` : DASH]);
      facts.push(['IPv6', adapter.ipv6.join(', ') || DASH]);
      facts.push(['Gateway', adapter.gateway || DASH], ['DNS', adapter.dns.join(', ') || DASH]);
    } else {
      facts.push(['MAC', adapter.mac || DASH], ['State', 'Not connected to Wi-Fi']);
    }
  } else if (state.scan) facts.push(['State', 'No adapter details available']);
  const pairs = facts.flatMap(([label, value]) => [['dt', label, label], ['dd', label, value]]);
  sync($('facts'), pairs, (p) => p[0] + p[1], (p) => el(p[0]), (node, p) => {
    setText(node, p[2]);
    if (p[0] === 'dd') node.title = p[2];
  });
}

function renderSpark() {
  const samples = state.live.rssi;
  $('spark').hidden = samples.length < 2;
  if (samples.length < 2) return;
  const plot = $('spark').firstElementChild;
  const size = plot.clientWidth || 160;
  const x = (i) => 4 + (i / 29) * (size - 10);
  // zoom in on the samples, but keep at least 16 dB in view so noise stays small
  const middle = (Math.max(...samples) + Math.min(...samples)) / 2;
  const reach = Math.max(8, (Math.max(...samples) - Math.min(...samples)) / 2);
  const y = (v) => 17 - ((v - middle) / reach) * 12;
  if (!plot.line) {
    plot.append((plot.line = svg('path')), (plot.dot = svg('circle', { r: 4 })));
    plot.addEventListener('pointermove', (e) => {
      const { rssi } = state.live;
      const i = Math.round(((e.clientX - plot.getBoundingClientRect().left - 4) / (plot.clientWidth - 10)) * 29);
      const at = Math.max(0, Math.min(rssi.length - 1, i));
      const ago = rssi.length - 1 - at;
      showTip(e.clientX, e.clientY, `${String(rssi[at]).replace('-', '−')} dBm`, [], ago ? `${ago} samples ago` : 'now');
    });
    plot.addEventListener('pointerleave', hideTip);
  }
  plot.line.setAttribute('d', samples.map((v, i) => `${i ? 'L' : 'M'}${x(i).toFixed(1)} ${y(v).toFixed(1)}`).join(''));
  plot.dot.setAttribute('cx', x(samples.length - 1));
  plot.dot.setAttribute('cy', y(samples.at(-1)));
  setText($('spark').lastElementChild, `Signal ${String(samples.at(-1)).replace('-', '−')} dBm, last ${samples.length} samples`);
}

function renderLatency() {
  const list = state.live.latency;
  $('latency').hidden = !list.length;
  sync($('latency').tBodies[0], list, (l) => l.target, () => {
    const tr = el('tr');
    tr.append(el('td'), el('td'), el('td'), el('td'));
    return tr;
  }, (tr, l) => {
    const place = l.target === '1.1.1.1' ? '1.1.1.1' : `Gateway ${l.target}`;
    [place, ms(l.avg_ms), ms(l.jitter_ms), or(l.loss_pct, (p) => `${fixed(p)}%`)].forEach((text, i) => setText(tr.cells[i], text));
  });
}

function renderTest() {
  const { test } = state.live;
  setText($('test'), test.running ? 'Stop' : 'Test internet speed');
  const out = $('result');
  out.className = '';
  if (test.running) {
    const label = test.phase === 'upload' ? 'Upload' : 'Download';
    return setText(out, test.phase ? `${label} ${mbps(test.mbps)}…` : 'Connecting…');
  }
  if (test.error) {
    out.className = 'warn';
    return setText(out, test.error === 'cancelled' ? 'Stopped.' : `Test failed: ${test.error}.`);
  }
  if (!test.result) return;
  const { down_mbps, up_mbps, bytes } = test.result;
  const key = `${down_mbps}/${up_mbps}`;
  if (out.shown === key && out.firstElementChild) return;
  out.shown = key;
  out.replaceChildren('Measured ', el('b', '', `↓ ${mbps(down_mbps)}`), '  ', el('b', '', `↑ ${mbps(up_mbps)}`), ` using ${fixed(bytes / 1e6)} MB. `);
  if (!test.via_wifi) out.append(el('span', '', 'This PC sent it over another adapter, so it is not your Wi-Fi speed.'));
}

// ---- status, export and events -------------------------------------------

function renderStatus() {
  if (state.lost) return setText($('status'), 'Disconnected. Start wifi-identifier again to resume.');
  if (!state.scan) return;
  const age = Math.max(0, Math.round((Date.now() - state.scan.time) / 1000));
  const names = new Set(state.scan.networks.filter((n) => !n.hidden).map((n) => n.ssid)).size;
  const freshness = state.live?.scanning ? 'scanning…' : `updated ${age} s ago`;
  setText($('status'), `${names} networks, ${state.scan.networks.length} access points, ${freshness} via ${state.scan.backend}`);
}

function renderBanner() {
  const { error, message } = state.scan;
  $('banner').hidden = !error;
  if (!error) return;
  setText($('banner').firstElementChild, message);
  $('location').hidden = error.kind !== 'location_denied';
}

function copyRow(n, button) {
  const text = [name(n), n.bssid, vendor(n), dbm(n), `est. ${distance(n.distance_m)}`, `${n.band} GHz ch ${n.channel}`, widthText(n), n.standard || DASH, or(n.streams, (s) => `${s}x${s}`), `max PHY ${mbps(n.max_rate)}`, n.security.label, `score ${n.score.total}`].join('\t');
  navigator.clipboard.writeText(text).then(() => {
    setText(button, 'Copied');
    setTimeout(() => setText(button, 'Copy row'), 1500);
  });
}

function download(filename, type, text) {
  const link = el('a');
  link.href = URL.createObjectURL(new Blob([text], { type }));
  link.download = filename;
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 5000);
}

function toCsv() {
  const fields = {
    ssid: (n) => n.ssid, bssid: (n) => n.bssid, vendor: (n) => n.vendor, connected: (n) => n.active,
    rssi_dbm: (n) => n.rssi, rssi_is_estimate: (n) => n.rssi_estimated, quality_pct: (n) => n.quality,
    est_distance_m: (n) => n.distance_m.toFixed(1), band_ghz: (n) => n.band, channel: (n) => n.channel, freq_mhz: (n) => n.freq,
    center_mhz: (n) => n.layout?.center, width_mhz: width, standard: (n) => n.standard, streams: (n) => n.streams,
    max_phy_mbps: (n) => n.max_rate?.toFixed(1), est_rate_mbps: (n) => n.expected_rate?.toFixed(1),
    co_channel: (n) => n.co_channel, overlapping: (n) => n.overlapping, utilization_pct: (n) => n.load?.utilization.toFixed(1),
    stations: (n) => n.load?.stations, security: (n) => n.security.label, score: (n) => n.score.total,
  };
  const cell = (value) => {
    let text = value == null ? '' : String(value);
    // a network named "=cmd()" must not become a spreadsheet formula
    if (typeof value === 'string' && /^[=+@\t\r-]/.test(text)) text = `'${text}`;
    return /[",\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
  };
  const lines = state.scan.networks.map((n) => Object.values(fields).map((get) => cell(get(n))).join(','));
  return [Object.keys(fields).join(','), ...lines].join('\r\n') + '\r\n';
}

function pressBand() {
  for (const b of document.querySelectorAll('.bands button')) b.setAttribute('aria-pressed', String(b.dataset.band === state.band));
}

/** Also covers intervals set on the command line that the menu does not list. */
function showInterval(seconds) {
  const menu = $('interval');
  if (document.activeElement === menu || menu.value === String(seconds)) return;
  if (![...menu.options].some((o) => o.value === String(seconds))) menu.add(new Option(`${seconds} s`, seconds));
  menu.value = String(seconds);
}

function setTheme(theme) {
  document.documentElement.dataset.theme = theme;
}

function start() {
  setTheme(localStorage.getItem('theme') || (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'));
  buildHead();
  $('theme').addEventListener('click', () => {
    const theme = document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark';
    localStorage.setItem('theme', theme);
    setTheme(theme);
  });
  $('scan').addEventListener('click', () => send('/api/scan'));
  $('auto').addEventListener('change', (e) => send(`/api/auto?on=${e.target.checked ? 1 : 0}`));
  $('interval').addEventListener('change', (e) => send(`/api/interval?s=${e.target.value}`));
  $('test').addEventListener('click', () => send(state.live?.test.running ? '/api/test/stop' : '/api/test/start'));
  $('location').addEventListener('click', () => send('/api/location'));
  $('json').addEventListener('click', () => state.scan && download('wifi-scan.json', 'application/json', JSON.stringify(state.scan, null, 2)));
  $('csv').addEventListener('click', () => state.scan && download('wifi-scan.csv', 'text/csv', toCsv()));
  $('search').addEventListener('input', (e) => { state.query = e.target.value.trim().toLowerCase(); renderTable(); });
  for (const b of document.querySelectorAll('.bands button')) {
    b.addEventListener('click', () => { state.band = b.dataset.band; pressBand(); renderTable(); });
  }
  for (const id of ['closest', 'widest', 'best', 'active']) $(id).addEventListener('click', () => reveal($(id).network));
  tipOn($('best'), () => ($('best').network ? scoreTip($('best').network) : ['', [], 'No network to score yet.']));
  new ResizeObserver(renderSpectrum).observe($('spectrum'));
  setInterval(renderStatus, 1000);

  const events = new EventSource('/events');
  events.onopen = () => { state.lost = false; renderStatus(); };
  events.onerror = () => { state.lost = true; renderStatus(); };
  events.addEventListener('scan', (e) => {
    state.scan = JSON.parse(e.data);
    renderBanner(); renderCards(); renderTable(); renderSpectrum(); renderAdapter(); renderStatus();
    if (state.live) renderActive();
  });
  events.addEventListener('live', (e) => {
    state.live = JSON.parse(e.data);
    $('auto').checked = state.live.auto;
    showInterval(state.live.interval);
    renderActive(); renderAdapter(); renderSpark(); renderLatency(); renderTest(); renderStatus();
  });
}

start();
