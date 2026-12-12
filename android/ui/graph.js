// Minimal canvas line chart for rx/tx throughput (Mbit/s over seconds). No dependencies.
'use strict';

function cssVar(name) {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

function niceMax(v) {
  if (!(v > 0)) return 10;
  const p = Math.pow(10, Math.floor(Math.log10(v)));
  for (const m of [1, 2, 2.5, 5, 10]) {
    if (v <= m * p) return m * p;
  }
  return 10 * p;
}

function fmtAxis(v) {
  if (v >= 1000) return (v / 1000).toFixed(v % 1000 ? 1 : 0) + 'G';
  if (v >= 10 || v === 0) return String(Math.round(v));
  return v.toFixed(1);
}

/**
 * Draws samples ({t, rx, tx}) on a canvas.
 * opts: {span: seconds shown on the x axis (0 = auto), showRx, showTx}
 */
function drawGraph(canvas, samples, opts) {
  opts = opts || {};
  const dpr = window.devicePixelRatio || 1;
  const w = canvas.clientWidth, h = canvas.clientHeight;
  if (!w || !h) return;
  if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
  }
  const ctx = canvas.getContext('2d');
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);

  const showRx = opts.showRx !== false, showTx = opts.showTx !== false;
  const lastT = samples.length ? samples[samples.length - 1].t : 0;
  const span = Math.max(opts.span || 0, lastT, 5);
  let maxV = 0;
  for (const s of samples) {
    if (showRx) maxV = Math.max(maxV, s.rx);
    if (showTx) maxV = Math.max(maxV, s.tx);
  }
  const yMax = niceMax(maxV * 1.08);

  const padL = 38, padR = 14, padT = 20, padB = 20;
  const pw = w - padL - padR, ph = h - padT - padB;
  const X = t => padL + (t / span) * pw;
  const Y = v => padT + ph - (v / yMax) * ph;

  ctx.font = '11px system-ui, sans-serif';
  ctx.fillStyle = cssVar('--muted');
  ctx.strokeStyle = cssVar('--grid');
  ctx.lineWidth = 1;
  ctx.textAlign = 'right';
  ctx.textBaseline = 'middle';
  for (let i = 0; i <= 4; i++) {
    const v = (yMax * i) / 4, y = Math.round(Y(v)) + 0.5;
    ctx.beginPath(); ctx.moveTo(padL, y); ctx.lineTo(w - padR, y); ctx.stroke();
    ctx.fillText(fmtAxis(v), padL - 4, y);
  }
  ctx.textAlign = 'center';
  ctx.textBaseline = 'top';
  const step = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800, 3600].find(s => span / s <= 6) || 7200;
  for (let t = 0; t <= span + 0.001; t += step) {
    const x = Math.round(X(t)) + 0.5;
    ctx.beginPath(); ctx.moveTo(x, padT); ctx.lineTo(x, padT + ph); ctx.stroke();
    ctx.fillText(t >= 60 && t % 60 === 0 ? (t / 60) + 'm' : t + 's', x, padT + ph + 4);
  }
  ctx.textAlign = 'left';
  ctx.fillText('Mbit/s', 2, 2);

  function line(key, color) {
    if (!samples.length) return;
    ctx.strokeStyle = color;
    ctx.lineWidth = 2;
    ctx.lineJoin = 'round';
    ctx.beginPath();
    ctx.moveTo(X(samples[0].t), Y(samples[0][key]));
    for (const s of samples) ctx.lineTo(X(s.t), Y(s[key]));
    if (samples.length === 1) ctx.lineTo(X(samples[0].t) + 2, Y(samples[0][key]));
    ctx.stroke();
  }
  if (showRx) line('rx', cssVar('--rx'));
  if (showTx) line('tx', cssVar('--tx'));
}

window.drawGraph = drawGraph;
