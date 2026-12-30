import { FONT_HEAD } from "./font-head.js";
import { htmlResponder } from "./html-response.js";

// GET /year: a private look back at the signed-in account's own year. The page
// holds no data; it reads /api/year with the session cookie. One clock face is
// redrawn from card to card, and the last card exports as a PNG in the browser.
// The inline script uses string concatenation, so nothing here is interpolated by accident.
const HTML = /* html */ `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
<title>Your year on the clock | clocked</title>
<meta name="robots" content="noindex" />
<meta name="theme-color" content="#17120a" />
<link rel="icon" type="image/png" href="/favicon.ico" />
${FONT_HEAD}
<style>
  :root { --bg:#17120a; --ink:#f2a950; }
  * { box-sizing:border-box; }
  html { background:var(--page,var(--bg)); }
  /* The next color, spreading out from the dial before it becomes the page color. */
  #wash { position:fixed; inset:0; z-index:-1; clip-path:circle(0); pointer-events:none; }
  body { margin:0; min-height:100dvh; display:flex; flex-direction:column; color:var(--ink); overflow-x:hidden;
    padding:max(16px,env(safe-area-inset-top)) max(20px,env(safe-area-inset-right)) max(16px,env(safe-area-inset-bottom)) max(20px,env(safe-area-inset-left));
    font:17px/1.5 "Space Grotesk",system-ui,-apple-system,"Segoe UI",sans-serif; transition:color .3s ease; }
  .sr-only { position:absolute; width:1px; height:1px; overflow:hidden; clip-path:inset(50%); white-space:nowrap; }
  [hidden] { display:none !important; }
  :focus-visible { outline:2px solid currentColor; outline-offset:3px; }

  .progress { display:flex; gap:4px; }
  .progress i { flex:1; height:3px; border-radius:2px; background:currentColor; opacity:.25; transition:opacity .3s; }
  .progress i.on { opacity:1; }
  .top { display:flex; justify-content:space-between; align-items:center; margin-top:14px; font-size:15px; }
  .top b { font-weight:700; font-size:19px; letter-spacing:-.4px; }
  .top div { display:flex; align-items:center; gap:18px; }
  .top button { min-height:40px; padding:8px 0; border:0; font-weight:400; display:inline-flex; gap:8px; }
  .bars { display:inline-flex; align-items:flex-end; gap:2px; height:13px; }
  .bars i { width:3px; height:100%; background:currentColor; transform:scaleY(.25); transform-origin:bottom; }
  .sound .bars i { animation:bar .85s ease-in-out infinite alternate; }
  .sound .bars i:nth-child(2) { animation-delay:-.35s; }
  .sound .bars i:nth-child(3) { animation-delay:-.15s; }
  @keyframes bar { to { transform:scaleY(1); } }
  .top a { color:inherit; text-underline-offset:4px; padding:8px 0; }

  main { flex:1; display:grid; grid-template-columns:minmax(0,1fr) minmax(0,1fr); align-items:center; gap:clamp(24px,5vw,80px);
    width:100%; max-width:1240px; margin:auto; padding:20px 0; }
  .figure { grid-column:2; grid-row:1; display:grid; place-items:center; }
  #dial { width:min(100%,66dvh); aspect-ratio:1; display:block; }
  #card { width:min(100%,56dvh); aspect-ratio:4/5; display:block; border-radius:14px; }
  .text { grid-column:1; grid-row:1; min-width:0; }
  .text > * { animation:rise var(--rise,.35s) cubic-bezier(.2,.7,.2,1) both; }
  .text > :nth-child(2) { animation-delay:.05s; }
  .text > :nth-child(3) { animation-delay:.1s; }
  @keyframes rise { from { opacity:0; transform:translateY(18px); } }
  .text > .word { animation:none; }
  .word > span > span { display:inline-block; white-space:nowrap; }
  .word b { display:inline-block; font-weight:inherit; animation:letter .55s cubic-bezier(.2,1.3,.4,1) both; animation-delay:calc(var(--i)*30ms + 60ms); }
  @keyframes letter { from { opacity:0; transform:translateY(.45em) rotate(5deg); } }
  .text .tune, .play { margin:16px 0 0; }
  .tune { display:none; }
  .sound .tune { display:block; }
  h1 { margin:0; font-weight:500; font-size:clamp(23px,2.7vw,36px); line-height:1.2; letter-spacing:-.02em; text-wrap:balance; }
  .big { margin:10px 0 14px; font-weight:700; font-size:clamp(60px,10vw,144px); line-height:.95; letter-spacing:-.055em; overflow-wrap:anywhere; font-variant-numeric:tabular-nums; }
  .big.word { font-size:clamp(48px,7.4vw,104px); }
  .big.range { font-size:clamp(42px,6vw,88px); white-space:nowrap; }
  .big small { font-size:.36em; font-weight:500; letter-spacing:-.02em; margin-left:.18em; }
  .sub { margin:0; max-width:44ch; font-size:clamp(16px,1.35vw,19px); text-wrap:pretty; }

  /* The working style is the reveal, so it takes the whole stage. */
  main.reveal { grid-template-columns:minmax(0,1fr); grid-template-rows:auto auto; align-content:center; gap:clamp(12px,3dvh,30px); text-align:center; }
  .reveal .figure { grid-column:1; }
  .reveal .text { grid-row:2; min-height:0; }
  .reveal #dial { width:min(86vw,44dvh); }
  .reveal .big { font-size:clamp(48px,min(15.4vw,16dvh),128px); margin:6px 0 12px; }
  .reveal .sub { margin:auto; }

  button, .button { font:inherit; font-weight:500; min-height:46px; padding:10px 20px; border-radius:10px; cursor:pointer; color:inherit;
    border:1px solid color-mix(in srgb,currentColor 45%,transparent); background:transparent; text-decoration:none; display:inline-flex; align-items:center; }
  button:hover, .button:hover { border-color:currentColor; }
  button.solid, .button.solid { background:var(--ink); color:var(--bg); border-color:var(--ink); transition:background-color .45s,color .45s; }
  .controls { display:flex; justify-content:space-between; align-items:center; width:100%; max-width:1240px; margin:0 auto; }
  .controls button { min-width:104px; justify-content:center; }
  #count { font-size:15px; font-variant-numeric:tabular-nums; }
  .options { margin:22px 0; display:grid; gap:4px; justify-items:start; }
  .options label { display:flex; align-items:center; gap:10px; min-height:40px; cursor:pointer; }
  .options input { width:19px; height:19px; accent-color:var(--ink); margin:0; }
  .actions { display:flex; flex-wrap:wrap; gap:10px; }

  @media (max-width:760px) {
    main { grid-template-columns:minmax(0,1fr); grid-template-rows:auto auto; align-content:center; align-items:start; gap:22px; padding:14px 0; }
    .figure { grid-column:1; }
    /* A steady text height keeps the dial from jumping between cards. */
    .text { grid-row:2; min-height:190px; }
    .big.word { font-size:clamp(48px,15vw,68px); }
    .big.range { font-size:clamp(40px,13vw,60px); }
    #dial { width:min(86vw,42dvh); }
    #card { width:min(62vw,34dvh); border-radius:10px; }
    .options { margin:12px 0; }
  }
  @media (prefers-reduced-motion:reduce) { *, .text > *, .word b, .sound .bars i { animation:none !important; transition:none !important; } }
</style>
</head>
<body>
<div id="wash" aria-hidden="true"></div>
<div class="progress" id="progress" aria-hidden="true"></div>
<header class="top"><b>clocked.</b><div><button type="button" id="sound" aria-pressed="false" hidden><span class="bars" aria-hidden="true"><i></i><i></i><i></i></span>Sound</button><a href="/">Back to timesheets</a></div></header>
<main id="stage">
  <div class="figure"><canvas id="dial" aria-hidden="true"></canvas><canvas id="card" width="1080" height="1350" role="img" hidden></canvas></div>
  <div class="text" id="text" aria-live="polite"><h1>Winding the clock back&hellip;</h1></div>
</main>
<nav class="controls" id="controls" aria-label="Cards" hidden><button type="button" id="prev">Back</button><span id="count"></span><button type="button" id="next" class="solid">Next</button></nav>
<script>
"use strict";
const $ = (id) => document.getElementById(id);
const still = matchMedia("(prefers-reduced-motion: reduce)");
const MONTHS = ["January","February","March","April","May","June","July","August","September","October","November","December"];
const DAYS = ["Sunday","Monday","Tuesday","Wednesday","Thursday","Friday","Saturday"];
const SITE = "clocked.easytomanage.com";
const N = 24;
/** Seconds per beat, shared by the music and the drawings. */
const BEAT = .85;

const esc = (s) => String(s).replace(/[&<>"']/g, (c) => "&#" + c.charCodeAt(0) + ";");
const num = (n) => Math.round(n).toLocaleString("en-US");
const some = (n, word) => num(n) + " " + word + (Math.round(n) === 1 ? "" : "s");
const pad = (n) => String(n).padStart(2, "0");
const clock = (min) => pad(Math.floor(min / 60) % 24) + ":" + pad(min % 60);
const span = (min) => {
  const total = Math.round(min), h = Math.floor(total / 60), m = total % 60;
  return !h ? m + "m" : m ? h + "h " + pad(m) + "m" : h + "h";
};
const sum = (list) => list.reduce((a, b) => a + b, 0);
const peak = (list) => list.indexOf(Math.max(...list));
const day = (iso, options) => new Intl.DateTimeFormat("en-US", { timeZone: "UTC", month: "long", day: "numeric", ...options }).format(new Date(iso + "T00:00:00Z"));

// ---- the clock face: 24 sectors that slide between shapes. Angles are turns from 12 o'clock.
/** Spread k sectors over the 24 slots; unused slots collapse to nothing beside them. */
function shape(specs, extra) {
  const sectors = [];
  for (let j = 0; j < specs.length; j++) {
    const s = { r0: .3, r1: 1, alpha: 1, ...specs[j] };
    const slots = Math.round((j + 1) * N / specs.length) - Math.round(j * N / specs.length);
    sectors.push(s);
    for (let i = 1; i < slots; i++) sectors.push({ ...s, from: s.to });
  }
  return { sectors, hands: null, labels: [], arts: [], ...extra };
}
/** One spoke per value, tallest reaching the rim, with the peak at full strength. */
function spokes(values, extra) {
  const max = Math.max(...values, 1), highest = peak(values), n = values.length, gap = .1 / n;
  return shape(values.map((v, i) => ({ from: i / n + gap, to: (i + 1) / n - gap, r1: v > 0 ? .34 + .5 * v / max : .31, alpha: i === highest ? 1 : .45 })), extra);
}
const around = (list, offset) => list.map((t, i) => ({ t, at: (i + offset) / list.length }));
const HOUR_LABELS = around(["00", "06", "12", "18"], 0);
const MONTH_LABELS = around(MONTHS.map((m) => m.slice(0, 3)), .5);

// ---- drawings that are not sectors. Each gets the center, the radius, its progress
// from 0 to 1, an opacity, and the seconds since its card opened. At 0 seconds every
// drawing rests in its poster pose, which is what the share image and reduced motion use.
/** Hide the sectors and show a drawing instead. */
const drawing = (draw) => shape([{ from: 0, to: 1, r0: .3, r1: .3, alpha: 0 }], { arts: [{ draw, p: 1, alpha: 1 }] });
const TAU = Math.PI * 2;
function disc(ctx, x, y, r) { ctx.beginPath(); ctx.arc(x, y, Math.max(0, r), 0, TAU); ctx.fill(); }
function line(ctx, c, turn, from, to, width) {
  const a = (turn - .25) * TAU;
  ctx.lineWidth = width; ctx.beginPath();
  ctx.moveTo(c + Math.cos(a) * from, c + Math.sin(a) * from); ctx.lineTo(c + Math.cos(a) * to, c + Math.sin(a) * to); ctx.stroke();
}
/** One tick per day of the year, January 1 at the top, with the recorded days standing out. */
function yearRing(r) {
  const start = Date.UTC(r.year, 0, 1), length = Math.round((Date.UTC(r.year + 1, 0, 1) - start) / 86400000);
  const active = new Set(r.activeDates.map((d) => Math.round((Date.parse(d + "T00:00:00Z") - start) / 86400000)));
  return (ctx, c, R, p, alpha, s) => {
    ctx.lineCap = "butt";
    for (let i = 0; i < length * p; i++) {
      const on = active.has(i), away = Math.abs((i / length - s / 9) % 1), near = Math.min(away, 1 - away);
      const lift = s ? .09 * p * Math.exp(-near * near * 900) : 0;
      ctx.globalAlpha = alpha * (on ? 1 : .35);
      line(ctx, c, i / length, R * ((on ? .66 : .78) - lift), R * (on ? .98 : .86), R * .0105);
    }
    ctx.globalAlpha = alpha; ctx.textAlign = "center"; ctx.textBaseline = "alphabetic";
    ctx.font = "700 " + R * .36 + 'px "Space Grotesk", sans-serif'; ctx.fillText(num(r.activeDays * p), c, c + R * .08);
    ctx.font = "500 " + R * .115 + 'px "Space Grotesk", sans-serif'; ctx.fillText("days", c, c + R * .25);
  };
}
const STYLE_ART = {
  /** A crescent with a few stars. */
  night(ctx, c, R, p, alpha, s) {
    ctx.save(); ctx.beginPath(); ctx.rect(0, 0, c * 2, c * 2); ctx.arc(c + R * mix(1.5, .36, p), c - R * .2, R * .68, 0, TAU); ctx.clip("evenodd");
    ctx.globalAlpha = alpha; disc(ctx, c - R * .08, c + R * .04, R * .84); ctx.restore();
    [[.3, -.42, .05], [.62, -.1, .032], [.22, .06, .026], [.7, -.62, .036], [.5, .3, .045]].forEach(([x, y, r], i) => {
      ctx.globalAlpha = alpha * Math.max(0, Math.min(1, p * 5 - i)) * (1 - .35 * (1 - Math.cos(s * (1.3 + i * .35)))); disc(ctx, c + R * x, c + R * y, R * r);
    });
  },
  /** The sun coming over the horizon, with clock ticks for rays. */
  early(ctx, c, R, p, alpha, s) {
    const horizon = c + R * .3;
    ctx.save(); ctx.beginPath(); ctx.rect(0, 0, c * 2, horizon); ctx.clip();
    ctx.globalAlpha = alpha; disc(ctx, c, horizon + R * .5 * (1 - p), R * .5);
    ctx.translate(0, horizon - c); ctx.lineCap = "butt";
    for (let i = -5; i <= 5; i++) line(ctx, c, i / 22, R * .62, R * mix(.62, (i % 2 ? .84 : .98) - .05 * (1 - Math.cos(s * 2 + (i % 2) * s)), p), R * .055);
    ctx.restore();
    [.98, .7, .42].forEach((w, i) => { ctx.globalAlpha = alpha * (1 - i * .25); ctx.fillRect(c - R * w * p, horizon + R * (.07 + i * .15), R * w * 2 * p, R * .06); });
  },
  /** Short runs with gaps between them, on three tracks. */
  sprinter(ctx, c, R, p, alpha, s) {
    ctx.lineCap = "butt"; ctx.lineWidth = R * .17;
    [[.88, [.09, .05, .12, .04, .08, .1, .05, .07]], [.63, [.13, .06, .1, .05, .14, .07]], [.38, [.16, .08, .2, .1]]].forEach(([r, runs], track) => {
      const gap = (1 - sum(runs)) / runs.length;
      let at = track * .07 + s * (track % 2 ? -.03 : .022);
      runs.forEach((run, i) => {
        ctx.globalAlpha = alpha * (i % 3 === track ? 1 : .5);
        ctx.beginPath(); ctx.arc(c, c, R * r, (at - .25) * TAU, (at - .25 + run * p) * TAU); ctx.stroke();
        at += run + gap;
      });
    });
  },
  /** Rings sinking to a solid point. */
  diver(ctx, c, R, p, alpha, s) {
    [.98, .79, .6, .42, .25].forEach((r, i) => {
      ctx.globalAlpha = alpha * (i === 4 ? 1 : .2); disc(ctx, c + R * .012 * i * Math.sin(s * 1.1), c + R * (.98 - r) * (.82 - .05 * (1 - Math.cos(s * 1.4))) * p, R * r);
    });
  },
  /** Sixty identical ticks and an arm swinging evenly to both sides. */
  metronome(ctx, c, R, p, alpha, s) {
    ctx.lineCap = "butt"; ctx.globalAlpha = alpha;
    for (let i = 0; i < 60 * p; i++) line(ctx, c, i / 60, R * .82, R * .97, R * .03);
    ctx.lineCap = "round";
    for (const swing of [-.1, -.05, .05, .1, 0]) {
      ctx.globalAlpha = alpha * (swing ? .28 : 1);
      ctx.save(); ctx.translate(0, R * .42); line(ctx, c, swing ? swing * p : .1 * p * Math.sin(s * Math.PI / BEAT), 0, R * .98, R * .05); ctx.restore();
    }
    ctx.globalAlpha = alpha; disc(ctx, c, c + R * .42, R * .1);
  },
  /** One line that never takes the same way round twice. */
  free(ctx, c, R, p, alpha, s) {
    const spin = s * .07;
    ctx.globalAlpha = alpha; ctx.lineWidth = R * .045; ctx.lineCap = ctx.lineJoin = "round"; ctx.beginPath();
    for (let i = 0; i <= 900 * p; i++) {
      const a = i / 900 * TAU * 5, r = R * (.6 + .35 * Math.cos(a * 7 / 5));
      ctx.lineTo(c + Math.cos(a + spin) * r, c + Math.sin(a + spin) * r);
    }
    ctx.stroke();
  },
};
const STYLE_COLORS = {
  night: ["#1b1640", "#f4d9ff"], early: ["#ffd166", "#3a1500"], sprinter: ["#ff6b6b", "#2a0508"],
  diver: ["#0b3d4f", "#a8f0e4"], metronome: ["#ffb3c7", "#3b0a1c"], free: ["#c8e64c", "#1d2a05"],
};

function drawDial(ctx, size, state, ink, minLabel, seconds = 0) {
  const c = size / 2, R = c * .98;
  const angle = (turn) => (turn - .25) * Math.PI * 2;
  ctx.fillStyle = ctx.strokeStyle = ink;
  for (const s of state.sectors) {
    if (s.to - s.from < .0004 || s.alpha < .01) continue;
    ctx.globalAlpha = s.alpha;
    ctx.beginPath();
    ctx.arc(c, c, s.r1 * R, angle(s.from), angle(s.to));
    ctx.arc(c, c, s.r0 * R, angle(s.to), angle(s.from), true);
    ctx.closePath(); ctx.fill();
  }
  for (const art of state.arts) if (art.alpha > .01 && art.p > 0) art.draw(ctx, c, R, art.p, art.alpha, seconds);
  if (state.hands) {
    ctx.globalAlpha = state.hands.alpha; ctx.lineCap = "round";
    for (const [turn, length, width] of [[state.hands.hour, .42, .045], [state.hands.minute, .64, .028]]) {
      ctx.lineWidth = R * width; ctx.beginPath(); ctx.moveTo(c, c);
      ctx.lineTo(c + Math.cos(angle(turn)) * R * length, c + Math.sin(angle(turn)) * R * length); ctx.stroke();
    }
    ctx.beginPath(); ctx.arc(c, c, R * .045, 0, 7); ctx.fill();
  }
  ctx.globalAlpha = state.labelAlpha ?? 1;
  ctx.font = "500 " + Math.max(R * .066, minLabel) + 'px "Space Grotesk", sans-serif';
  ctx.textAlign = "center"; ctx.textBaseline = "middle";
  for (const label of state.labels) ctx.fillText(label.t, c + Math.cos(angle(label.at)) * R * .93, c + Math.sin(angle(label.at)) * R * .93);
  ctx.globalAlpha = 1;
}

const mix = (a, b, t) => a + (b - a) * t;
const ease = (t) => 1 - Math.pow(1 - t, 4);
/** Runs a little past the mark and settles. */
const settle = (t) => 1 + 2.3 * Math.pow(t - 1, 3) + 1.3 * Math.pow(t - 1, 2);
let shown = shape([{ from: 0, to: 1, r1: .3, alpha: 0 }]), goal = shown, frame = 0, move = null;
function between(a, b, raw) {
  const t = ease(raw);
  const hidden = { hour: 0, minute: 0, alpha: 0 };
  const from = a.hands || { ...(b.hands || hidden), alpha: 0 }, to = b.hands || { ...from, alpha: 0 };
  return {
    // Sectors leave one after another, so a change sweeps clockwise around the face.
    sectors: b.sectors.map((s, i) => {
      const p = a.sectors[i], own = Math.max(0, Math.min(1, raw * 1.5 - .5 * i / N)), e = ease(own), out = { r1: mix(p.r1, s.r1, settle(own)) };
      for (const k of ["from", "to", "r0", "alpha"]) out[k] = mix(p[k], s[k], e);
      out.r1 = Math.max(out.r1, out.r0);
      return out;
    }),
    hands: a.hands || b.hands ? { hour: mix(from.hour, to.hour, t), minute: mix(from.minute, to.minute, t), alpha: mix(from.alpha, to.alpha, t) } : null,
    arts: [...a.arts.map((art) => ({ ...art, alpha: art.alpha * Math.max(0, 1 - t * 2) })), ...b.arts.map((art) => ({ ...art, p: t }))],
    labels: b.labels, labelAlpha: Math.max(0, t * 2 - 1),
  };
}
function paint(seconds = 0) {
  const canvas = $("dial"), size = Math.round(canvas.clientWidth * Math.min(devicePixelRatio || 1, 3));
  if (!size) return;
  if (canvas.width !== size) canvas.width = canvas.height = size;
  const ctx = canvas.getContext("2d");
  ctx.clearRect(0, 0, size, size);
  drawDial(ctx, size, shown, cards[at] ? cards[at].ink : "#f2a950", 12 * size / canvas.clientWidth, seconds);
}
function tick(now) {
  const { from, began, length, number } = move, raw = length ? Math.min(1, Math.max(0, now - began) / length) : 1;
  const seconds = still.matches ? 0 : Math.max(0, now - began) / 1000, card = cards[at];
  shown = raw < 1 ? between(from, goal, raw) : goal;
  if (raw === 1 && card.runs && seconds) {
    const s = seconds - length / 1000;
    shown = { ...goal, hands: { ...goal.hands, hour: goal.hands.hour + s / 120, minute: goal.hands.minute + s / 10 } };
  }
  if (number) number.textContent = num(Number(number.dataset.count) * ease(raw));
  paint(seconds);
  // Cards with nothing left to move stop drawing.
  frame = raw < 1 || (!still.matches && (goal.arts.length || card.runs)) ? requestAnimationFrame(tick) : 0;
}
function morph(next, duration) {
  cancelAnimationFrame(frame);
  move = { from: shown, began: performance.now(), length: still.matches ? 0 : duration, number: $("text").querySelector("[data-count]") };
  goal = next;
  tick(move.began);
}
/** Spread the next card's color out from the middle of its dial. */
let washing = null;
function wash(color) {
  const root = document.documentElement.style, layer = $("wash");
  if (washing) { washing.cancel(); root.setProperty("--page", layer.style.background); washing = null; }
  if (still.matches || !root.getPropertyValue("--page")) return root.setProperty("--page", color);
  const box = document.querySelector(".figure").getBoundingClientRect(), x = box.x + box.width / 2, y = box.y + box.height / 2;
  const reach = Math.hypot(Math.max(x, innerWidth - x), Math.max(y, innerHeight - y)), spot = "px at " + x + "px " + y + "px)";
  layer.style.background = color;
  const run = washing = layer.animate({ clipPath: ["circle(0" + spot, "circle(" + reach + spot] }, { duration: 650, easing: "cubic-bezier(.5,0,.2,1)" });
  run.onfinish = () => { root.setProperty("--page", color); washing = null; };
}

// ---- music, made here from oscillators. The tune is the person's own year:
// each month is one note, and a busier month is a higher one.
const SCALE = [55, 57, 60, 62, 64, 67, 69, 72, 74, 76];
const CHORDS = [[53, 57, 60, 64], [55, 59, 62, 64], [52, 55, 59, 62], [57, 60, 64, 67]];
function makeMusic(ctx, months) {
  const out = ctx.createGain(), limiter = ctx.createDynamicsCompressor(), echo = ctx.createDelay(1), feedback = ctx.createGain(), wet = ctx.createGain();
  out.connect(limiter).connect(ctx.destination);
  echo.delayTime.value = BEAT * .75; feedback.gain.value = .28; wet.gain.value = .35;
  echo.connect(feedback).connect(echo); echo.connect(wet).connect(out);
  const hertz = (note) => 440 * Math.pow(2, (note - 69) / 12), most = Math.max(...months, 1);
  const level = (at, peak, attack, length) => {
    const gain = ctx.createGain();
    gain.gain.setValueAtTime(.0001, at); gain.gain.linearRampToValueAtTime(peak, at + attack); gain.gain.exponentialRampToValueAtTime(.0001, at + length);
    gain.connect(out);
    return gain;
  };
  const tone = (type, note, at, peak, attack, length, through) => {
    const osc = ctx.createOscillator(), gain = level(at, peak, attack, length);
    osc.type = type; osc.frequency.value = hertz(note);
    if (through) osc.connect(through(gain)); else osc.connect(gain);
    osc.start(at); osc.stop(at + length + .05);
    return { osc, gain };
  };
  /** A soft, round note, closer to a felt piano than a bell. */
  const pluck = (note, at, peak) => { tone("sine", note, at, peak, .06, 2.4).gain.connect(echo); tone("triangle", note, at, peak * .1, .05, .8); };
  return {
    out,
    /** One call per eighth note. Layers: p pad, m melody, b bass. Nothing percussive, so it can sit under reading. */
    step(n, at, layers) {
      const chord = CHORDS[Math.floor(n / 16) % 4], first = n % 16 === 0, month = n % 64 / 4;
      if (layers.includes("p") && first) for (const note of chord) tone("sawtooth", note, at, .024, 2.5, BEAT * 10, (gain) => {
        const soft = ctx.createBiquadFilter(); soft.type = "lowpass"; soft.frequency.value = 450; soft.connect(gain); return soft;
      });
      if (layers.includes("b") && first) tone("sine", chord[0] - 12, at, .12, .4, BEAT * 7);
      // Twelve unhurried notes, then a rest as long as four of them.
      if (layers.includes("m") && months[month] > 0) pluck(SCALE[Math.round(months[month] / most * (SCALE.length - 1))], at, .075);
    },
    reveal(at) {
      [60, 64, 67, 72, 76].forEach((note, i) => pluck(note, at + .15 + i * .22, .06));
    },
  };
}
const sound = {
  on: false, ctx: null, music: null, n: 0, next: 0, timer: 0,
  async toggle(on = !this.on) {
    this.on = on;
    document.documentElement.classList.toggle("sound", on);
    $("sound").setAttribute("aria-pressed", String(on));
    if (on && !this.ctx) { this.ctx = new AudioContext(); this.music = makeMusic(this.ctx, recap.months); this.music.out.gain.value = 0; }
    if (!this.ctx) return;
    const gain = this.music.out.gain, now = this.ctx.currentTime;
    gain.cancelScheduledValues(now); gain.setTargetAtTime(on ? .6 : 0, now, on ? .8 : .06);
    clearInterval(this.timer);
    if (on) {
      await this.ctx.resume();
      if (!this.on) return;
      clearInterval(this.timer);
      this.timer = setInterval(() => this.fill(), 50);
    } else setTimeout(() => { if (!this.on) this.ctx.suspend(); }, 400);
  },
  /** Queue the next fifth of a second. */
  fill() {
    if (this.ctx.state !== "running") return;
    const now = this.ctx.currentTime;
    if (this.next < now) this.next = now + .05;
    for (; this.next < now + .2; this.next += BEAT / 2) this.music.step(this.n++, this.next, cards[at].layers);
  },
  cue(card, backward) {
    if (this.on && card.reveal && !backward && this.ctx.state === "running") this.music.reveal(this.ctx.currentTime);
  },
};
document.addEventListener("visibilitychange", () => { if (sound.on) document.hidden ? sound.ctx.suspend() : sound.ctx.resume(); });

// ---- cards
let recap = null, cards = [], at = 0;
const big = (value, unit) => "<p class='big'><span aria-hidden='true'><span data-count='" + value + "'>0</span>" + (unit ? "<small>" + unit + "</small>" : "") + "</span><span class='sr-only'>" + num(value) + " " + (unit || "") + "</span></p>";
/** One large answer whose letters arrive in turn. Screen readers get it whole. */
const word = (text, kind) => {
  let i = 0;
  const letters = String(text).split(" ").map((part) => "<span>" + Array.from(part, (c) => "<b style='--i:" + i++ + "'>" + esc(c) + "</b>").join("") + "</span>").join(" ");
  return "<p class='big word" + (kind || "") + "'><span aria-hidden='true'>" + letters + "</span><span class='sr-only'>" + esc(text) + "</span></p>";
};
const head = (text) => "<h1>" + esc(text) + "</h1>";
const range = (hour) => word(pad(hour) + ":00\\u2013" + pad((hour + 1) % 24) + ":00", " range");
const sub = (text) => "<p class='sub'>" + esc(text) + "</p>";
const arc = (from, to) => shape([
  { from: 0, to: 1, r0: .5, r1: .53, alpha: .4 },
  { from, to: Math.max(to, from + .004), r0: .4, r1: .8 },
]);

function style(r) {
  const total = sum(r.hours), share = (list) => Math.round(100 * sum(list) / total) + "%";
  const breaks = (r.breaks.count / r.activeDays).toFixed(1);
  return {
    night: ["Night owl", share([...r.hours.slice(21), ...r.hours.slice(0, 5)]) + " of your time landed between 21:00 and 05:00."],
    early: ["Early bird", share(r.hours.slice(5, 9)) + " of your time was on the clock between 05:00 and 09:00."],
    sprinter: ["Sprinter", "You averaged " + breaks + " recorded breaks per day, with work in short runs between them."],
    diver: ["Deep diver", "You averaged " + breaks + " recorded breaks per day."],
    metronome: ["Metronome", "Half your days started within the same 45 minutes, around " + clock(r.typicalStart) + "."],
    free: ["Free spirit", "Your start times moved around all year. No fixed routine."],
  }[r.style];
}

function build(r) {
  // The slow pace is saved for the two reveals.
  const list = [], add = (bg, ink, text, dial, extra) => list.push({ bg, ink, text, dial, pace: 800, layers: "pmb", ...extra });
  const month = peak(r.months), weekday = peak(r.weekdays), hour = peak(r.hours);
  const ticks = Array.from({ length: 12 }, (_, i) => ({ from: i / 12 - .006, to: i / 12 + .006, r0: i % 3 ? .88 : .8, r1: .96 }));

  add("#17120a", "#f2a950", head("Your year on the clock") + word(r.year) +
    sub(r.through ? "Everything clocked recorded for you, January 1 to " + day(r.through) + ". Only you can see this." : "Everything clocked recorded for you. Only you can see this.") +
    (window.AudioContext ? "<p class='play'><button type='button' id='play'>Play with sound</button></p>" : ""),
    shape(ticks, { hands: { hour: 10.15 / 12, minute: 9 / 60 + 1, alpha: 1 } }), { runs: true, layers: "p" });

  add("#f2a950", "#1c1306", head("You were on the clock for") + big(Math.round(r.totalMinutes / 60), "hours") +
    sub("That is " + some(r.totalMinutes / 1440, "full day") + ", spread over " + some(r.activeDays, "day") + " at " + span(r.totalMinutes / r.activeDays) + " each on average."),
    drawing(yearRing(r)), { pace: 1300, layers: "pm" });

  add("#1d2b53", "#ffd9a0", head("Your busiest month") + word(MONTHS[month]) +
    sub(span(r.months[month]) + ", or " + Math.round(100 * r.months[month] / r.totalMinutes) + "% of the year.") + "<p class='sub tune'>The tune you are hearing is these twelve months, one note each.</p>",
    spokes(r.months, { labels: MONTH_LABELS }));

  add("#c9f0d8", "#0d2b1e", head("Your busiest weekday") + word(DAYS[weekday]) +
    sub("Your " + DAYS[weekday] + "s added up to " + span(r.weekdays[weekday]) + "."),
    spokes(r.weekdays, { labels: around(DAYS.map((d) => d.slice(0, 3)), .5) }));

  add("#ff7a4d", "#260f07", head("Your busiest hour") + range(hour) +
    sub("A typical day started around " + clock(r.typicalStart) + " and wrapped up around " + clock(r.typicalEnd) + "."),
    spokes(r.hours, { labels: HOUR_LABELS }));

  const l = r.longestDay;
  add("#5335e0", "#ffffff", head("Your longest day was " + day(l.date, { weekday: "long" })) + word(span(l.minutes)) +
    sub("First clock-in at " + clock(l.startMin) + ", last clock-out at " + clock(l.endMin) + "."),
    { ...arc(l.startMin / 1440, l.endMin / 1440), labels: HOUR_LABELS });

  if (r.breaks.count) {
    const worked = r.totalMinutes / (r.totalMinutes + r.breaks.minutes);
    add("#f6ead7", "#3a2410", head("You stepped away for a break") + big(r.breaks.count, r.breaks.count === 1 ? "time" : "times") +
      sub("That was " + (r.breaks.minutes < 60 ? span(r.breaks.minutes) : some(r.breaks.minutes / 60, "hour")) + " of breathing room."),
      shape([{ from: 0, to: worked - .004, r0: .55, r1: .75, alpha: .35 }, { from: worked, to: .996, r0: .45, r1: .92 }]),
      { layers: "p" }); // the music takes a break too
  }

  if (r.timeOff) {
    const start = Date.UTC(r.year, 0, 1), length = Date.UTC(r.year + 1, 0, 1) - start, o = r.timeOff;
    const from = (Date.parse(o.start) - start) / length;
    add("#8fd0ff", "#06253a", head("Your longest break from work was") + big(o.days, "days") +
      sub("Nothing recorded from " + day(o.start) + " to " + day(o.end) + "."),
      { ...arc(from, from + o.days * 86400000 / length), labels: MONTH_LABELS }, { layers: "pm" });
  }

  const [name, why] = style(r);
  add(...STYLE_COLORS[r.style], head("Your working style") + word(name) + sub(why), drawing(STYLE_ART[r.style]), { pace: 1300, reveal: true });

  add("#17120a", "#f2a950", head("Take it with you") +
    "<div class='options'><label><input type='checkbox' id='showHours' checked> Show my total hours</label>" +
    "</div>" +
    "<div class='actions'><button type='button' class='solid' id='save'>Save image</button><button type='button' id='share' hidden>Share</button></div><p class='sr-only' id='said' role='status'></p>",
    null);
  return list;
}

// ---- share image
const saved = { hours: true };
function drawCard() {
  const r = recap, ctx = $("card").getContext("2d"), [bg, ink] = STYLE_COLORS[r.style], W = 1080, M = 76, art = 750;
  const font = (weight, size) => { ctx.font = weight + " " + size + 'px "Space Grotesk", sans-serif'; };
  const fit = (text, width) => { if (ctx.measureText(text).width <= width) return text; while (text && ctx.measureText(text + "\\u2026").width > width) text = text.slice(0, -1); return text + "\\u2026"; };
  ctx.fillStyle = bg; ctx.fillRect(0, 0, W, 1350);
  ctx.save(); ctx.translate((W - art) / 2, 318); drawDial(ctx, art, drawing(STYLE_ART[r.style]), ink, 30); ctx.restore();
  ctx.fillStyle = ink; ctx.textBaseline = "alphabetic"; ctx.textAlign = "left";
  font(700, 46); ctx.fillText("clocked.", M, 112);
  ctx.textAlign = "right"; ctx.fillText("My " + r.year, W - M, 112);
  ctx.textAlign = "left";
  const [name] = style(r);
  font(700, 150); ctx.letterSpacing = "-7px"; ctx.fillText(name, M - 7, 268); ctx.letterSpacing = "0px";
  const stats = [];
  if (saved.hours) stats.push(["On the clock", some(r.totalMinutes / 60, "hour")]);
  stats.push(["Busiest month", MONTHS[peak(r.months)]], ["Usual start", clock(r.typicalStart)]);
  const column = (W - 2 * M) / stats.length;
  stats.forEach(([label, value], i) => {
    font(500, 27); ctx.fillText(label, M + column * i, 1134);
    font(700, 42); ctx.fillText(fit(value, column - 20), M + column * i, 1184);
  });
  font(500, 24); ctx.fillText(SITE, M, 1298);
  $("card").setAttribute("aria-label", "Share image preview. " + name + ". " + stats.map((s) => s.join(": ")).join(", ") + ".");
}
const cardFile = () => new Promise((done, fail) => $("card").toBlob((blob) => blob ? done(new File([blob], "clocked-" + recap.year + ".png", { type: "image/png" })) : fail(new Error("no image")), "image/png"));
function wireShare() {
  $("showHours").checked = saved.hours;
  $("showHours").onchange = (e) => { saved.hours = e.target.checked; drawCard(); };
  $("save").onclick = async () => {
    const file = await cardFile(), link = document.createElement("a");
    link.href = URL.createObjectURL(file); link.download = file.name; link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 10000);
    $("said").textContent = "Image saved.";
  };
  const probe = new File([""], "a.png", { type: "image/png" });
  if (navigator.canShare && navigator.canShare({ files: [probe] })) {
    $("share").hidden = false;
    $("share").onclick = async () => {
      try { await navigator.share({ files: [await cardFile()], text: "My " + recap.year + " on the clock. https://" + SITE }); }
      catch (e) { if (e.name !== "AbortError") $("said").textContent = "Sharing did not work. Save the image instead."; }
    };
  }
}

// ---- navigation
function show(index) {
  const backward = index < at;
  at = Math.max(0, Math.min(cards.length - 1, index));
  const card = cards[at], last = at === cards.length - 1;
  document.documentElement.style.setProperty("--bg", card.bg);
  wash(card.bg);
  document.documentElement.style.setProperty("--ink", card.ink);
  document.querySelector("meta[name=theme-color]").content = card.bg;
  document.documentElement.style.setProperty("--rise", backward ? ".2s" : ".35s");
  $("stage").classList.toggle("reveal", !!card.reveal);
  $("text").innerHTML = card.text;
  $("progress").innerHTML = cards.map((_, i) => "<i" + (i <= at ? " class='on'" : "") + "></i>").join("");
  $("count").textContent = (at + 1) + " of " + cards.length;
  $("prev").style.visibility = at ? "visible" : "hidden";
  $("next").textContent = last ? "Replay" : "Next";
  $("dial").hidden = last; $("card").hidden = !last;
  if ($("play")) $("play").onclick = () => { sound.toggle(true); forward(); $("next").focus({ preventScroll: true }); };
  sound.cue(card, backward);
  if (last) { cancelAnimationFrame(frame); frame = 0; drawCard(); wireShare(); } else morph(card.dial, backward ? 320 : card.pace);
  scrollTo(0, 0);
}
const forward = () => { if (at < cards.length - 1) show(at + 1); };
const back = () => { if (at > 0) show(at - 1); };
$("sound").onclick = () => sound.toggle();
$("next").onclick = () => show(at === cards.length - 1 ? 0 : at + 1);
$("prev").onclick = () => { back(); if (!at) $("next").focus(); };
document.addEventListener("keydown", (e) => {
  if (!cards.length || e.altKey || e.ctrlKey || e.metaKey) return;
  if (e.key === "ArrowRight") forward(); else if (e.key === "ArrowLeft") back();
});
$("stage").addEventListener("click", (e) => {
  if (!cards.length || e.target.closest("button,a,label,input") || String(getSelection())) return;
  if (e.clientX < innerWidth * .3) back(); else forward();
});
addEventListener("resize", () => { if (!$("dial").hidden && !frame) paint(); });

function message(title, detail, action) {
  $("text").innerHTML = head(title) + sub(detail) + "<p>" + action + "</p>";
  shown = shape([{ from: 0, to: 1, r0: .9, r1: .92 }], { hands: { hour: 10.15 / 12, minute: 9 / 60, alpha: 1 } });
  paint();
}
async function start() {
  const home = "<a class='button solid' href='/'>Open timesheets</a>";
  try {
    const year = new URLSearchParams(location.search).get("year");
    const [response] = await Promise.all([
      fetch("/api/year" + (year ? "?year=" + encodeURIComponent(year) : "")),
      document.fonts.load('700 40px "Space Grotesk"'), document.fonts.load('500 40px "Space Grotesk"'),
    ]);
    if (response.status === 401 || response.status === 403) return message("Sign in to see your year", "Your recap is private, so it needs your account.", "<a class='button solid' href='/'>Sign in</a>");
    if (response.status === 400) return message("There is no recap for that year", "Try a year you have already recorded time in.", "<a class='button solid' href='/year'>See the latest year</a>");
    if (!response.ok) throw new Error("status " + response.status);
    recap = await response.json();
    document.title = "Your " + recap.year + " on the clock | clocked";
    if (!recap.ready) return message("Not enough of " + recap.year + " to look back on", recap.activeDays ? "clocked recorded " + some(recap.activeDays, "day") + " that year. A recap needs at least five." : "clocked has no recorded time for that year.", home);
    cards = build(recap);
    $("controls").hidden = false;
    $("sound").hidden = !window.AudioContext;
    show(0);
  } catch (error) {
    console.error(error);
    message("Your year did not load", "Check your connection and try again.", "<a class='button solid' href=''>Try again</a>");
  }
}
start();
</script>
</body>
</html>`;

const respond = htmlResponder(HTML);

export function yearPageResponse(req?: Request): Response {
  return respond(req);
}
