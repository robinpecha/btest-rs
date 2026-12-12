// BTest UI — plain JS on top of the Tauri commands in src-tauri/src/lib.rs.
'use strict';

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const listen = (ev, cb) => T.event.listen(ev, e => cb(e.payload));
const $ = id => document.getElementById(id);

// ── helpers ──────────────────────────────────────────────────────────────────────────────────────

let toastTimer = 0;
function toast(msg, bad) {
  const el = $('toast');
  el.textContent = msg;
  el.classList.toggle('bad', !!bad);
  el.classList.remove('hidden');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.add('hidden'), bad ? 6000 : 3000);
}
const errText = e => (typeof e === 'string' ? e : (e && e.message) || String(e));

function mbit(v) {
  if (v == null || !isFinite(v)) return '–';
  if (v >= 1000) return v.toFixed(0);
  if (v >= 100) return v.toFixed(0);
  if (v >= 10) return v.toFixed(1);
  return v.toFixed(2);
}
function bytes(n) {
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (n >= 1000 && i < u.length - 1) { n /= 1000; i++; }
  return (i ? n.toFixed(1) : n) + ' ' + u[i];
}
function dateTime(ms) {
  const d = new Date(ms);
  const p = n => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}
const DIR = { down: '↓ Download', up: '↑ Upload', both: '⇅ Both' };
function settingsLine(s) {
  return `${s.proto.toUpperCase()} ${DIR[s.direction] || s.direction}`;
}
function esc(s) {
  return String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

function segInit(id, onChange) {
  const el = $(id);
  el.addEventListener('click', e => {
    const b = e.target.closest('button');
    if (!b || el.classList.contains('locked')) return;
    segSet(id, b.dataset.v);
    onChange && onChange(b.dataset.v);
  });
}
function segSet(id, v) {
  for (const b of $(id).querySelectorAll('button')) b.classList.toggle('on', b.dataset.v === String(v));
}
function segGet(id) {
  const b = $(id).querySelector('button.on');
  return b ? b.dataset.v : null;
}

function summaryHtml(sum, settings, err) {
  if (!sum) return '';
  const rows = [];
  const stat = (label, key, cls) => {
    const s = sum[key];
    if (!s) return;
    rows.push(`<tr><td>${label}</td><td class="${cls}">${mbit(s.avg)}</td><td class="${cls}">${mbit(s.max)}</td><td class="${cls}">${mbit(s.min)}</td></tr>`);
  };
  stat('↓ RX', 'rx', 'rx');
  stat('↑ TX', 'tx', 'tx');
  let html = `<table class="sum"><thead><tr><th>Mbit/s</th><th>avg</th><th>max</th><th>min</th></tr></thead><tbody>${rows.join('')}</tbody></table>`;
  const extra = [];
  extra.push(['Duration', sum.durationS.toFixed(1) + ' s']);
  if (sum.rxBytes) extra.push(['Received', bytes(sum.rxBytes)]);
  if (sum.txBytes) extra.push(['Sent', bytes(sum.txBytes)]);
  if (sum.lossPct != null) extra.push(['UDP loss', `${sum.lossPct.toFixed(2)} % (${sum.lost} of ${sum.lost + sum.rxPackets} packets)`]);
  extra.push(['CPU phone', `avg ${sum.localCpuAvg} % · max ${sum.localCpuMax} %`]);
  if (sum.remoteCpuMax > 0 || (settings && settings.mode !== 'server')) {
    extra.push(['CPU remote', `avg ${sum.remoteCpuAvg} % · max ${sum.remoteCpuMax} %`]);
  }
  html += `<table class="sum"><tbody>${extra.map(([k, v]) => `<tr><td>${k}</td><td>${esc(v)}</td></tr>`).join('')}</tbody></table>`;
  if (err) html += `<p class="err">${esc(err)}</p>`;
  return html;
}

// ── tabs ─────────────────────────────────────────────────────────────────────────────────────────

let currentTab = 'test';
function showTab(name) {
  currentTab = name;
  for (const b of document.querySelectorAll('.tabs button')) b.classList.toggle('active', b.dataset.tab === name);
  for (const s of document.querySelectorAll('.tab')) s.classList.toggle('active', s.id === 'tab-' + name);
  if (name === 'history') loadHistory();
  if (name === 'server') refreshServer();
  if (name === 'profiles') loadProfiles();
  window.scrollTo(0, 0);
  requestAnimationFrame(redrawAll);
}
document.querySelector('.tabs').addEventListener('click', e => {
  const b = e.target.closest('button');
  if (b) showTab(b.dataset.tab);
});

// ── profiles ─────────────────────────────────────────────────────────────────────────────────────

let profiles = [];
let settings = null;
let editing = null; // profile being edited (view) or null for a new one

async function loadProfiles() {
  profiles = await invoke('profiles_list');
  const sel = $('t-profile');
  const keep = sel.value || (settings && settings.lastProfile);
  sel.innerHTML = profiles.length
    ? profiles.map(p => `<option value="${esc(p.id)}">${esc(p.name)} (${esc(p.host)})</option>`).join('')
    : '<option value="">— add a profile first —</option>';
  if (keep && profiles.some(p => p.id === keep)) sel.value = keep;

  const list = $('p-list');
  list.innerHTML = profiles.map(p => `
    <li data-id="${esc(p.id)}">
      <div class="main"><div class="t1">${esc(p.name)}</div>
        <div class="t2">${esc(p.host)}:${p.port}${p.user ? ' · ' + esc(p.user) : ''}${p.hasPassword ? ' · 🔒' : ''}</div></div>
      <button data-act="edit">Edit</button><button data-act="del" class="danger">✕</button>
    </li>`).join('');
}

function editProfile(p) {
  editing = p || null;
  $('p-form-title').textContent = p ? 'Edit profile' : 'New profile';
  $('p-name').value = p ? p.name : '';
  $('p-host').value = p ? p.host : '';
  $('p-port').value = p ? p.port : 2000;
  $('p-user').value = p ? p.user : '';
  $('p-pass').value = '';
  $('p-pass').placeholder = p && p.hasPassword ? 'stored — leave empty to keep' : '';
  $('p-clear').checked = false;
  $('p-clear-row').classList.toggle('hidden', !(p && p.hasPassword));
}

$('p-list').addEventListener('click', async e => {
  const b = e.target.closest('button');
  if (!b) return;
  const id = b.closest('li').dataset.id;
  const p = profiles.find(x => x.id === id);
  if (b.dataset.act === 'edit') {
    editProfile(p);
    $('p-host').scrollIntoView({ behavior: 'smooth', block: 'center' });
  } else if (b.dataset.act === 'del' && confirm(`Delete profile “${p.name}”?`)) {
    await invoke('profile_delete', { id });
    if (editing && editing.id === id) editProfile(null);
    loadProfiles();
  }
});

$('p-save').addEventListener('click', async () => {
  const pass = $('p-pass').value;
  let password = null;
  if ($('p-clear').checked) password = '';
  else if (pass) password = pass;
  const profile = {
    id: editing ? editing.id : null,
    name: $('p-name').value,
    host: $('p-host').value,
    port: parseInt($('p-port').value, 10) || 0,
    user: $('p-user').value,
    password,
  };
  try {
    const saved = await invoke('profile_save', { profile });
    $('p-pass').value = '';
    toast('Profile saved');
    await loadProfiles();
    $('t-profile').value = saved.id;
    editProfile(profiles.find(p => p.id === saved.id));
  } catch (e) {
    toast(errText(e), true);
  }
});
$('p-new').addEventListener('click', () => editProfile(null));

// ── test settings ────────────────────────────────────────────────────────────────────────────────

function applyProtoUi() {
  const udp = segGet('t-proto') === 'udp';
  for (const el of document.querySelectorAll('.udp-only')) el.classList.toggle('hidden', !udp);
  for (const el of document.querySelectorAll('.tcp-only')) el.classList.toggle('hidden', udp);
}

segInit('t-proto', v => {
  // UDP without a rate limit floods the link: suggest 100 Mbit/s when switching.
  if (v === 'udp' && !(parseFloat($('t-rate').value) > 0)) $('t-rate').value = 100;
  applyProtoUi();
  saveSettingsSoon();
});
segInit('t-dir', saveSettingsSoon);
segInit('t-dur', v => {
  $('t-dur-custom-row').classList.toggle('hidden', v !== 'custom');
  saveSettingsSoon();
});
for (const id of ['t-dur-custom', 't-interval', 't-rate', 't-psize', 't-conns']) {
  $(id).addEventListener('change', saveSettingsSoon);
}
$('t-profile').addEventListener('change', () => {
  invoke('settings_set', { lastProfile: $('t-profile').value }).catch(() => {});
});

function readSettings() {
  const dur = segGet('t-dur');
  const durationS = dur === 'custom' ? Math.max(1, parseInt($('t-dur-custom').value, 10) || 20) : parseInt(dur, 10);
  const interval = Math.min(5, Math.max(0.5, parseFloat($('t-interval').value) || 1));
  return {
    proto: segGet('t-proto') || 'tcp',
    direction: segGet('t-dir') || 'down',
    durationS: isFinite(durationS) ? durationS : 20,
    intervalMs: Math.round(interval * 1000),
    rateMbps: Math.max(0, parseFloat($('t-rate').value) || 0),
    packetSize: parseInt($('t-psize').value, 10) || 0,
    connections: Math.min(20, Math.max(1, parseInt($('t-conns').value, 10) || 1)),
  };
}

function writeSettings(t) {
  segSet('t-proto', t.proto);
  segSet('t-dir', t.direction);
  if ([10, 20, 30, 60, 0].includes(t.durationS)) {
    segSet('t-dur', t.durationS);
    $('t-dur-custom-row').classList.add('hidden');
  } else {
    segSet('t-dur', 'custom');
    $('t-dur-custom').value = t.durationS;
    $('t-dur-custom-row').classList.remove('hidden');
  }
  $('t-interval').value = t.intervalMs / 1000;
  $('t-rate').value = t.rateMbps;
  $('t-psize').value = t.packetSize || '';
  $('t-conns').value = t.connections;
  applyProtoUi();
}

let saveTimer = 0;
function saveSettingsSoon() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => invoke('settings_set', { test: readSettings() }).catch(() => {}), 400);
}

// ── client test ──────────────────────────────────────────────────────────────────────────────────

const live = { run: null, samples: [], span: 0, startedAt: 0, durationS: 0, settings: null, timer: 0 };

function setRunningUi(running) {
  const b = $('t-start');
  b.textContent = running ? 'Stop' : 'Start';
  b.classList.toggle('stop', running);
  b.classList.toggle('primary', !running);
  for (const id of ['t-proto', 't-dir', 't-dur']) $(id).classList.toggle('locked', running);
  $('t-profile').disabled = running;
}

function tickTime() {
  if (live.run == null) return;
  const el = (performance.now() - live.startedAt) / 1000;
  $('r-time').textContent = live.durationS > 0 ? `${Math.min(el, live.durationS).toFixed(0)} / ${live.durationS} s` : `${el.toFixed(0)} s`;
}

async function startTest() {
  const profileId = $('t-profile').value;
  if (!profileId) {
    toast('Add a router profile first', true);
    showTab('profiles');
    return;
  }
  const s = readSettings();
  live.samples = [];
  live.settings = s;
  live.durationS = s.durationS;
  live.span = s.durationS > 0 ? s.durationS : 30;
  $('t-summary').innerHTML = '';
  $('r-rx').textContent = s.direction === 'up' ? '–' : '0';
  $('r-tx').textContent = s.direction === 'down' ? '–' : '0';
  $('r-state').textContent = 'Connecting…';
  $('r-time').textContent = '';
  drawLive();
  // keep the readout and the graph in view on small screens
  document.querySelector('#tab-test .live').scrollIntoView({ behavior: 'smooth', block: 'end' });
  try {
    live.run = await invoke('test_start', { profileId, settings: s });
    live.startedAt = performance.now();
    setRunningUi(true);
    clearInterval(live.timer);
    live.timer = setInterval(tickTime, 250);
  } catch (e) {
    $('r-state').textContent = 'Idle';
    toast(errText(e), true);
  }
}

$('t-start').addEventListener('click', async () => {
  if (live.run != null) {
    $('r-state').textContent = 'Stopping…';
    await invoke('test_stop').catch(() => {});
  } else {
    startTest();
  }
});

function drawLive() {
  const s = live.settings || readSettings();
  drawGraph($('t-graph'), live.samples, {
    span: live.span,
    showRx: s.direction !== 'up',
    showTx: s.direction !== 'down',
  });
}

listen('btest://sample', p => {
  const s = p.sample;
  if (p.mode === 'client') {
    if (live.run != null && p.run !== live.run) return;
    live.samples.push(s);
    if (live.durationS === 0 && s.t > live.span * 0.9) live.span = Math.ceil((s.t * 1.5) / 30) * 30;
    const dir = (live.settings || {}).direction;
    if (dir !== 'up') $('r-rx').textContent = mbit(s.rx);
    if (dir !== 'down') $('r-tx').textContent = mbit(s.tx);
    $('r-state').textContent = 'Running';
    drawLive();
  } else {
    if (srv.run != null && p.run !== srv.run) return;
    srv.samples.push(s);
    $('s-rx').textContent = srv.dir === 'up' ? '–' : mbit(s.rx);
    $('s-tx').textContent = srv.dir === 'down' ? '–' : mbit(s.tx);
    drawServer();
  }
});

listen('btest://client', p => {
  if (p.phase === 'running') {
    if (live.run == null) live.run = p.run;
    return;
  }
  if (live.run != null && p.run !== live.run) return;
  live.run = null;
  clearInterval(live.timer);
  setRunningUi(false);
  const r = p.record;
  const why = r ? { duration: 'Finished', user: 'Stopped', peer: 'Ended by router', error: 'Error' }[r.endedBy] || 'Finished' : 'Failed';
  $('r-state').textContent = why;
  if (r) {
    $('r-rx').textContent = r.summary.rx ? mbit(r.summary.rx.avg) : '–';
    $('r-tx').textContent = r.summary.tx ? mbit(r.summary.tx.avg) : '–';
    $('r-time').textContent = `avg · ${r.summary.durationS.toFixed(0)} s`;
    $('t-summary').innerHTML = summaryHtml(r.summary, r.settings, p.error);
  } else {
    $('t-summary').innerHTML = `<p class="err">${esc(p.error || 'Test failed')}</p>`;
  }
  if (p.error) toast(p.error, true);
  if (currentTab === 'history') loadHistory();
});

// ── history ──────────────────────────────────────────────────────────────────────────────────────

let historyList = [];
let detail = null;

async function loadHistory() {
  historyList = await invoke('history_list');
  $('h-empty').classList.toggle('hidden', historyList.length > 0);
  $('h-list').innerHTML = historyList.map(h => {
    const rx = h.summary.rx ? `<span class="rx">↓ ${mbit(h.summary.rx.avg)}</span>` : '';
    const tx = h.summary.tx ? `<span class="tx">↑ ${mbit(h.summary.tx.avg)}</span>` : '';
    const loss = h.summary.lossPct != null ? `<div class="t2">loss ${h.summary.lossPct.toFixed(1)} %</div>` : '';
    return `<li data-id="${esc(h.id)}">
      <div class="main"><div class="t1">${esc(h.name)}${h.mode === 'server' ? ' ⇠ ' + esc(h.host) : ''}</div>
        <div class="t2">${dateTime(h.startedMs)} · ${settingsLine(h.settings)} · ${h.summary.durationS.toFixed(0)} s${h.error ? ' · ⚠' : ''}</div></div>
      <div class="vals">${rx} ${tx}<div class="t2">Mbit/s</div>${loss}</div>
    </li>`;
  }).join('');
}

$('h-list').addEventListener('click', async e => {
  const li = e.target.closest('li');
  if (!li) return;
  try {
    detail = await invoke('history_get', { id: li.dataset.id });
  } catch (err) {
    toast(errText(err), true);
    return;
  }
  $('h-list-view').classList.add('hidden');
  $('h-detail-view').classList.remove('hidden');
  $('h-title').textContent = detail.mode === 'server' ? `Server mode ⇠ ${detail.host}` : detail.name;
  $('h-sub').textContent = `${dateTime(detail.startedMs)} · ${detail.mode === 'server' ? 'client ' + detail.host : detail.host + ':' + detail.port} · ${settingsLine(detail.settings)}` +
    (detail.settings.rateMbps ? ` · limit ${detail.settings.rateMbps} Mbit/s` : '') +
    ` · interval ${detail.settings.intervalMs / 1000} s`;
  $('h-summary').innerHTML = summaryHtml(detail.summary, { mode: detail.mode }, detail.error);
  requestAnimationFrame(drawDetail);
  window.scrollTo(0, 0);
});

function drawDetail() {
  if (!detail) return;
  const d = detail.settings.direction;
  drawGraph($('h-graph'), detail.samples, { span: detail.summary.durationS, showRx: d !== 'up', showTx: d !== 'down' });
}

$('h-back').addEventListener('click', () => {
  detail = null;
  $('h-detail-view').classList.add('hidden');
  $('h-list-view').classList.remove('hidden');
});
$('h-share').addEventListener('click', () => {
  if (detail) invoke('history_share_csv', { id: detail.id }).catch(e => toast(errText(e), true));
});
$('h-export-all').addEventListener('click', () => {
  if (!historyList.length) return toast('History is empty');
  invoke('history_share_csv', { id: null }).catch(e => toast(errText(e), true));
});
$('h-delete').addEventListener('click', async () => {
  if (!detail || !confirm('Delete this test?')) return;
  await invoke('history_delete', { id: detail.id }).catch(e => toast(errText(e), true));
  $('h-back').click();
  loadHistory();
});
$('h-clear').addEventListener('click', async () => {
  if (!historyList.length || !confirm('Delete the whole history?')) return;
  await invoke('history_clear').catch(e => toast(errText(e), true));
  loadHistory();
});

// ── server mode ──────────────────────────────────────────────────────────────────────────────────

const srv = { running: false, info: null, run: null, dir: 'both', samples: [] };

function serverAuthUi() {
  const none = $('s-auth').value === 'none';
  for (const el of document.querySelectorAll('.auth-only')) el.classList.toggle('hidden', none);
  renderCommand();
}
$('s-auth').addEventListener('change', serverAuthUi);
segInit('s-cmd-proto', renderCommand);
segInit('s-cmd-dir', renderCommand);
segSet('s-cmd-proto', 'tcp');
segSet('s-cmd-dir', 'both');

function renderCommand() {
  const info = srv.info;
  const addr = info && info.addresses.length ? info.addresses[0] : '<phone-ip>';
  const port = parseInt($('s-port').value, 10) || 2000;
  const auth = $('s-auth').value;
  const user = $('s-user').value.trim();
  const proto = segGet('s-cmd-proto');
  let cmd = `/tool bandwidth-test address=${addr} protocol=${proto} direction=${segGet('s-cmd-dir')} duration=20s`;
  if (proto === 'udp') cmd += ' local-tx-speed=100M remote-tx-speed=100M';
  if (auth !== 'none') cmd += ` user=${user || '<user>'} password=<password>`;
  if (port !== 2000) cmd += `\n# RouterOS always connects to port 2000 — use port 2000 for RouterOS clients`;
  $('s-cmd').textContent = cmd;
}

function renderServer() {
  const info = srv.info;
  srv.running = !!(info && info.running);
  const b = $('s-toggle');
  b.textContent = srv.running ? 'Stop server' : 'Start server';
  b.classList.toggle('stop', srv.running);
  b.classList.toggle('primary', !srv.running);
  for (const id of ['s-port', 's-auth', 's-user', 's-pass']) $(id).disabled = srv.running;
  $('s-state').textContent = srv.running ? `Listening on port ${info.port}` : 'Stopped';
  const addrs = info ? info.addresses : [];
  $('s-addrs').innerHTML = addrs.length
    ? 'Phone IP: ' + addrs.map(a => `<b>${esc(a)}</b>`).join(', ')
    : '<span class="hint">No network address (connect to Wi-Fi)</span>';
  renderCommand();
}

async function refreshServer() {
  try {
    srv.info = await invoke('server_info');
  } catch (e) {
    return;
  }
  renderServer();
}

$('s-toggle').addEventListener('click', async () => {
  if (srv.running) {
    await invoke('server_stop').catch(() => {});
    return;
  }
  const pass = $('s-pass').value;
  try {
    srv.info = await invoke('server_start', {
      port: parseInt($('s-port').value, 10) || 2000,
      auth: $('s-auth').value,
      user: $('s-user').value,
      password: pass ? pass : null,
    });
    $('s-pass').value = '';
    $('s-pass').placeholder = $('s-auth').value !== 'none' ? 'stored — leave empty to keep' : '';
    renderServer();
  } catch (e) {
    toast(errText(e), true);
  }
});

$('s-copy').addEventListener('click', async () => {
  const text = $('s-cmd').textContent;
  try {
    await navigator.clipboard.writeText(text);
    toast('Command copied');
  } catch (e) {
    const r = document.createRange();
    r.selectNodeContents($('s-cmd'));
    const sel = getSelection();
    sel.removeAllRanges();
    sel.addRange(r);
    const ok = document.execCommand && document.execCommand('copy');
    toast(ok ? 'Command copied' : 'Select the command and copy it');
  }
});

function serverLog(text, bad) {
  const li = document.createElement('li');
  li.textContent = `${new Date().toLocaleTimeString()}  ${text}`;
  if (bad) li.className = 'e';
  const log = $('s-log');
  log.prepend(li);
  while (log.children.length > 30) log.lastChild.remove();
}

function drawServer() {
  drawGraph($('s-graph'), srv.samples, { span: 30, showRx: srv.dir !== 'up', showTx: srv.dir !== 'down' });
}

listen('btest://server', p => {
  switch (p.kind) {
    case 'listening':
      refreshServer();
      serverLog('Server started');
      break;
    case 'stopped':
      srv.run = null;
      refreshServer();
      serverLog('Server stopped');
      $('s-peer').textContent = '';
      break;
    case 'session':
      srv.run = p.run;
      srv.dir = p.direction;
      srv.samples = [];
      $('s-rx').textContent = p.direction === 'up' ? '–' : '0';
      $('s-tx').textContent = p.direction === 'down' ? '–' : '0';
      $('s-peer').textContent = `${p.proto.toUpperCase()} ${DIR[p.direction]} ⇠ ${p.peer}`;
      serverLog(`Test from ${p.peer}: ${p.proto.toUpperCase()} ${DIR[p.direction]}`);
      drawServer();
      break;
    case 'finished': {
      const r = p.record;
      const parts = [];
      if (r && r.summary.rx) parts.push(`↓ ${mbit(r.summary.rx.avg)}`);
      if (r && r.summary.tx) parts.push(`↑ ${mbit(r.summary.tx.avg)}`);
      serverLog(`Finished ${p.peer}: ${parts.join(' ')} Mbit/s avg${p.error ? ' — ' + p.error : ''}`, !!p.error);
      $('s-peer').textContent = 'Last: ' + (parts.join(' ') || '–') + ' Mbit/s';
      break;
    }
    case 'error':
      serverLog(`${p.peer || ''} ${p.error || 'error'}`, true);
      break;
  }
});

// ── settings & quick test ────────────────────────────────────────────────────────────────────────

function applyTheme(theme) {
  if (theme === 'light') document.documentElement.dataset.theme = 'light';
  else delete document.documentElement.dataset.theme;
  $('o-light').checked = theme === 'light';
  redrawAll();
}
$('o-light').addEventListener('change', async () => {
  const theme = $('o-light').checked ? 'light' : 'dark';
  applyTheme(theme);
  invoke('settings_set', { theme }).catch(() => {});
});
$('o-pin').addEventListener('click', async () => {
  try {
    const ok = await invoke('shortcut_pin');
    toast(ok ? 'Confirm the shortcut on the home screen' : 'This launcher does not support pinned shortcuts');
  } catch (e) {
    toast(errText(e), true);
  }
});

async function quickTest() {
  if (live.run != null) return;
  try {
    settings = await invoke('settings_get');
  } catch (e) {
    return;
  }
  await loadProfiles();
  const id = settings.lastProfile && profiles.some(p => p.id === settings.lastProfile) ? settings.lastProfile : (profiles[0] || {}).id;
  if (!id) {
    toast('Quick test: add a router profile first', true);
    showTab('profiles');
    return;
  }
  writeSettings(settings.test);
  $('t-profile').value = id;
  showTab('test');
  startTest();
}

async function checkLaunchAction() {
  try {
    const a = await invoke('launch_action_take');
    if (a === 'quick-test') quickTest();
  } catch (e) { /* not on Android */ }
}

function redrawAll() {
  if (currentTab === 'test') drawLive();
  if (currentTab === 'history') drawDetail();
  if (currentTab === 'server') drawServer();
}
window.addEventListener('resize', redrawAll);
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) checkLaunchAction();
});
window.addEventListener('focus', checkLaunchAction);
// The tile/shortcut can arrive while the app is already in the foreground (onNewIntent).
setInterval(() => { if (!document.hidden) checkLaunchAction(); }, 1500);

async function init() {
  try {
    settings = await invoke('settings_get');
  } catch (e) {
    toast(errText(e), true);
    return;
  }
  applyTheme(settings.theme);
  writeSettings(settings.test);
  $('s-port').value = settings.serverPort;
  $('s-auth').value = settings.serverAuth;
  $('s-user').value = settings.serverUser;
  $('s-pass').placeholder = settings.serverHasPassword ? 'stored — leave empty to keep' : '';
  serverAuthUi();
  await loadProfiles();
  if (!profiles.length) {
    editProfile(null);
    showTab('profiles');
  }
  const st = await invoke('status').catch(() => null);
  if (st) {
    srv.info = st.server;
    renderServer();
    if (st.clientRun != null) {
      live.run = st.clientRun;
      live.startedAt = performance.now();
      live.span = 30;
      setRunningUi(true);
      $('r-state').textContent = 'Running';
    }
  }
  drawLive();
  checkLaunchAction();
}

init();
