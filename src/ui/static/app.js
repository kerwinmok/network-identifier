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
