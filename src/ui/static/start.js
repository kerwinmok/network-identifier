'use strict';
// Wires up the controls and the event stream once every other script has loaded.

function start() {
  setTheme(localStorage.getItem('theme') || (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'));
  for (const button of document.querySelectorAll('[data-help]')) bindHelp(button, button.dataset.help);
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
  for (const id of ['closest', 'widest', 'best', 'active']) $(id).lastElementChild.addEventListener('click', () => reveal($(id).network));
  tipOn($('best').lastElementChild, () => ($('best').network ? scoreTip($('best').network) : ['', [], 'No network to score yet.']));
  const resized = new ResizeObserver(renderMaps);
  resized.observe($('spectrum'));
  resized.observe($('radar'));
  setInterval(renderStatus, 1000);

  const events = new EventSource('/events');
  events.onopen = () => { state.lost = false; renderStatus(); };
  events.onerror = () => { state.lost = true; renderStatus(); };
  events.addEventListener('scan', (e) => {
    state.scan = JSON.parse(e.data);
    renderBanner(); renderCards(); renderTable(); renderMaps(); renderAdapter(); renderStatus();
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
