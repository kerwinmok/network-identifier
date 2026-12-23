'use strict';
// Distance radar. A Wi-Fi card cannot sense direction, so only the distance from the
// middle carries information; the bearing just keeps the dots apart.

const RINGS = [3, 10, 30, 100];
const FARTHEST = 150;
const bearings = new Map();

/** A stable, well-spread angle: each new radio turns by the golden angle. */
function bearing(id) {
  if (bearings.size > 500) bearings.clear();
  if (!bearings.has(id)) bearings.set(id, bearings.size * 2.39996 - Math.PI / 4);
  return bearings.get(id);
}

/** Log scale, so an AP in this room and one down the street both fit. */
const reach = (meters, radius) => (Math.log1p(Math.min(meters, FARTHEST)) / Math.log1p(FARTHEST)) * radius;

function createRadar(plot) {
  const parts = { rings: svg('g'), pulse: svg('circle', { class: 'pulse' }), hint: svg('circle', { class: 'hint' }), dots: svg('g'), labels: svg('g'), you: svg('g') };
  parts.hint.setAttribute('visibility', 'hidden');
  const middle = svg('circle', { class: 'you', r: 3.5 });
  const label = svg('text', { class: 'name', y: 14, 'text-anchor': 'middle' });
  label.textContent = 'You';
  parts.you.append(middle, label);
  plot.append(...Object.values(parts));
  plot.addEventListener('pointermove', (e) => aim(plot, e));
  plot.addEventListener('pointerleave', () => { hideTip(); parts.hint.setAttribute('visibility', 'hidden'); plot.target = null; });
  plot.addEventListener('click', (e) => { aim(plot, e); reveal(plot.target?.n); });
  return parts;
}

/** Explains the dot nearest the pointer and shows the ring it could be on. */
function aim(plot, e) {
  const box = plot.getBoundingClientRect();
  const gap = (d) => Math.hypot(d.x - (e.clientX - box.left), d.y - (e.clientY - box.top));
  const near = plot.points.reduce((best, d) => (!best || gap(d) < gap(best) ? d : best), null);
  plot.target = near && gap(near) < 28 ? near : null;
  const { hint } = plot.parts;
  hint.setAttribute('visibility', plot.target ? 'visible' : 'hidden');
  if (!plot.target) return hideTip();
  const { n, names, away } = plot.target;
  hint.setAttribute('r', away);
  const others = names.length > 1 ? ` and ${names.length - 1} more` : '';
  const rows = [['Est. distance', distance(n.distance_m)], ['Signal', `${dbm(n)}, ${rating(n.rssi)}`], ['Channel', `${n.channel}, ${n.band} GHz`]];
  const where = n.distance_m > FARTHEST ? 'It is past the edge of the radar.' : 'It could be anywhere on this ring.';
  showTip(e.clientX, e.clientY, names[0] + others, rows, `${where} Direction is unknown.`);
}

function drawRings(parts, x, y, radius) {
  parts.rings.replaceChildren();
  for (const meters of RINGS) {
    const r = reach(meters, radius);
    const label = svg('text', { x, y: y - r + 3.5, 'text-anchor': 'middle', class: 'ring' });
    label.textContent = `${meters} m`;
    parts.rings.append(svg('circle', { cx: x, cy: y, r, class: 'grid' }), label);
  }
  for (const circle of [parts.hint, parts.pulse]) {
    circle.setAttribute('cx', x);
    circle.setAttribute('cy', y);
  }
  parts.pulse.setAttribute('r', radius);
  parts.pulse.style.transformOrigin = `${x}px ${y}px`;
  parts.you.setAttribute('transform', `translate(${x} ${y})`);
}

function renderRadar() {
  if (!state.scan) return;
  const plot = $('radar');
  const parts = (plot.parts ||= createRadar(plot));
  const [w, h] = [plot.clientWidth || 226, plot.clientHeight || 196];
  const [x, y, radius] = [w / 2, h / 2, Math.min(w, h) / 2 - 4];
  if (plot.size !== `${w}x${h}`) {
    plot.size = `${w}x${h}`;
    drawRings(parts, x, y, radius);
  }
  plot.points = ['2.4', '5', '6'].flatMap(radiosIn).map((r) => {
    const away = reach(r.n.distance_m, radius);
    const angle = bearing(r.id);
    return { ...r, away, x: x + away * Math.cos(angle), y: y + away * Math.sin(angle) };
  });
  sync(parts.dots, plot.points, (d) => d.id, () => svg('circle', { r: 5 }), (dot, d) => {
    dot.setAttribute('class', d.active || d.id === state.selected ? 'dot on' : 'dot');
    dot.style.transform = `translate(${d.x}px, ${d.y}px)`;
  });
  labelDots(parts.labels, plot.points, { w, x, y, radius });
  // one ripple per scan
  if (plot.time !== state.scan.time && !matchMedia('(prefers-reduced-motion: reduce)').matches) {
    parts.pulse.animate([{ transform: 'scale(0)', opacity: 0.6 }, { transform: 'scale(1)', opacity: 0 }], { duration: 1400, easing: 'ease-out' });
  }
  plot.time = state.scan.time;
}

/** Names the nearest dots, and selected ones first, wherever the text fits. */
function labelDots(group, points, { w, x, y, radius }) {
  const placed = points.map((d) => ({ left: d.x - 6, right: d.x + 6, y: d.y }));
  placed.push({ left: x - 6, right: x + 6, y }, { left: x - 12, right: x + 12, y: y + 10 });
  for (const meters of RINGS) placed.push({ left: x - 16, right: x + 16, y: y - reach(meters, radius) });
  const first = (d) => (d.active || d.id === state.selected ? 0 : 1);
  const chosen = [];
  for (const d of [...points].sort((a, b) => first(a) - first(b) || a.away - b.away)) {
    if (chosen.length === 6) break;
    const text = d.names[0].length > 14 ? `${d.names[0].slice(0, 13)}…` : d.names[0];
    const size = text.length * 5.8 + 2;
    const fits = (side) => {
      const left = side > 0 ? d.x + 9 : d.x - 9 - size;
      const clear = placed.every((p) => p.y === d.y || left >= p.right || left + size <= p.left || Math.abs(p.y - d.y) >= 11);
      return left >= 0 && left + size <= w && clear;
    };
    const side = [1, -1].find(fits);
    if (!side) continue;
    const left = side > 0 ? d.x + 9 : d.x - 9 - size;
    placed.push({ left, right: left + size, y: d.y + 0.01 });
    chosen.push({ id: d.id, text, x: d.x + side * 9, y: d.y + 3.5, anchor: side > 0 ? 'start' : 'end' });
  }
  sync(group, chosen, (c) => c.id, () => svg('text', { class: 'name' }), (node, c) => {
    node.setAttribute('text-anchor', c.anchor);
    node.style.transform = `translate(${c.x}px, ${c.y}px)`;
    setText(node, c.text);
  });
}
