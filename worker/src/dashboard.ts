import { createTimesheetView } from "./timesheet-view.js";
import { LANDING_MARKUP, LANDING_STYLE } from "./landing.js";
import { FONT_HEAD } from "./font-head.js";
import { WORKSPACE_MARKUP } from "./workspace-markup.js";
import { WORKSPACE_SCRIPT } from "./workspace-script.js";
import { WORKSPACE_STYLE } from "./workspace-style.js";

// Self-contained landing page + dashboard (HTML + inline CSS/JS, no build step,
// no assets). Auth is better-auth (cookies, same-origin fetch); data comes from
// /api/hours, /api/settings, and /api/token. Served at GET /.
//
// New accounts require an invitation. Team invitations require explicit consent.
//
// The lifecycle function is serialized below. Handwritten inline JS uses string concatenation.
const HTML = /* html */ `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>clocked: automatic time tracking without a timer</title>
<meta name="description" content="Automatic time tracking for Windows, macOS and Linux. It starts when you unlock your computer and stops when you lock it or step away. Free, open source, no screenshots." />
<meta name="theme-color" content="#0d0d0d" />
<meta name="robots" content="index,follow" />
<link rel="canonical" href="https://clocked.easytomanage.com/" />
<meta property="og:type" content="website" />
<meta property="og:url" content="https://clocked.easytomanage.com/" />
<meta property="og:title" content="clocked: automatic time tracking without a timer" />
<meta property="og:description" content="Automatic time tracking for Windows, macOS and Linux. It starts when you unlock your computer and stops when you lock it or step away. Free, open source, no screenshots." />
<meta property="og:image" content="https://clocked.easytomanage.com/og.jpg" />
<meta property="og:image:width" content="1200" />
<meta property="og:image:height" content="675" />
<meta name="twitter:card" content="summary_large_image" />
<meta name="twitter:title" content="clocked: automatic time tracking without a timer" />
<meta name="twitter:description" content="Automatic time tracking for Windows, macOS and Linux. It starts when you unlock your computer and stops when you lock it or step away. Free, open source, no screenshots." />
<meta name="twitter:image" content="https://clocked.easytomanage.com/og.jpg" />
<script type="application/ld+json">
{"@context":"https://schema.org","@type":"SoftwareApplication","name":"clocked","applicationCategory":"BusinessApplication","operatingSystem":"Windows, macOS, Linux","description":"Automatic time tracking for Windows, macOS and Linux. It starts when you unlock your computer and stops when you lock it or step away. Free, open source, no screenshots.","url":"https://clocked.easytomanage.com/","downloadUrl":"https://clocked.easytomanage.com/download","softwareVersion":"0.1.29","license":"https://opensource.org/licenses/MIT","codeRepository":"https://github.com/DaveDushi/clocked","offers":{"@type":"Offer","price":"0","priceCurrency":"USD"}}
</script>
<link rel="icon" type="image/png" href="/favicon.ico" />
${FONT_HEAD}
<script data-boot>try { if (localStorage.getItem("clocked:signed-in")) document.documentElement.classList.add("was-in"); } catch {}</script>
<style>
  :root {
    color-scheme: dark;
    --bg:#0a0b10; --panel:#151823; --panel2:#10121a; --border:#242938;
    --fg:#e9eaf0; --muted:#8b91a0; --faint:#5b6170;
    --amber:#f2a950; --amber2:#ff8a3d; --ok:#5bd6a2; --err:#ff7070;
    --mono:"IBM Plex Mono",ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;
  }
  * { box-sizing:border-box; }
  html,body { height:100%; }
  body {
    margin:0; color:var(--fg);
    font:15px/1.5 "Space Grotesk",system-ui,-apple-system,Segoe UI,Roboto,sans-serif;
    background:
      radial-gradient(1100px 520px at 75% -10%, rgba(242,169,80,.08), transparent 60%),
      radial-gradient(800px 480px at -10% 110%, rgba(90,120,255,.06), transparent 60%),
      var(--bg);
    background-attachment: fixed;
  }
  /* brand hairline across the very top */
  body::before {
    content:""; position:fixed; top:0; left:0; right:0; height:2px; z-index:10;
    background:linear-gradient(90deg, transparent, var(--amber) 30%, var(--amber2) 70%, transparent);
  }
  .wrap { max-width:800px; margin:0 auto; padding:22px 20px 64px; }
  #appMain { animation:fadein .2s ease; }
  @keyframes fadein { from { opacity:0; transform:translateY(4px); } to { opacity:1; transform:none; } }

  /* ---------- dashboard nav ---------- */
  .dash-nav {
    display:flex; gap:4px; margin:0 0 18px; padding:4px;
    background:#0b0d13; border:1px solid var(--border); border-radius:14px;
    overflow-x:auto; -webkit-overflow-scrolling:touch;
  }
  .dash-nav button {
    flex:1; min-width:0; padding:10px 12px; border-radius:10px; font-weight:500;
    background:transparent; color:var(--muted); box-shadow:none; font-size:13.5px;
  }
  .dash-nav button:hover { color:var(--fg); transform:none; box-shadow:none; }
  .dash-nav button.active {
    background:linear-gradient(180deg, var(--amber), var(--amber2)); color:#221503; font-weight:700;
    box-shadow:0 2px 10px rgba(242,169,80,.25);
  }
  .dash-panel { display:none; }
  .dash-panel.active { display:block; animation:fadein .18s ease; }

  .section-head { display:flex; align-items:baseline; justify-content:space-between; gap:12px; margin-bottom:12px; }
  .section-head h3 { margin:0; font-size:16px; }
  .section-head .hint { margin:0; color:var(--muted); font-size:13px; }
  details.soft {
    border:1px solid var(--border); border-radius:12px; background:#0b0d13; padding:0 14px; margin-top:14px;
  }
  details.soft > summary {
    cursor:pointer; list-style:none; padding:12px 0; font-size:13.5px; font-weight:600; color:var(--fg);
    display:flex; align-items:center; justify-content:space-between; gap:8px;
  }
  details.soft > summary::-webkit-details-marker { display:none; }
  details.soft > summary::after { content:"+"; color:var(--muted); font-family:var(--mono); font-weight:500; }
  details.soft[open] > summary::after { content:"–"; }
  details.soft .soft-body { padding:0 0 14px; }
  .hours-toolbar { display:flex; align-items:flex-end; gap:10px; flex-wrap:wrap; }
  .hours-toolbar .month-field { flex:1; min-width:160px; }
  .inline-actions { display:flex; flex-wrap:wrap; gap:8px; margin-top:12px; }
  .token-help { font-size:12.5px; color:var(--muted); margin:10px 0 0; line-height:1.5; }

  /* ---------- header ---------- */
  .top { display:flex; align-items:center; gap:12px; margin-bottom:4px; }
  .top .spacer { flex:1; }
  .wordmark { font-size:21px; font-weight:700; letter-spacing:.04em; }
  .wordmark small { color:var(--amber); }
  #now {
    font-family:var(--mono); font-size:13px; color:var(--muted);
    padding:5px 10px; border:1px solid var(--border); border-radius:999px;
    background:rgba(255,255,255,.02); font-variant-numeric:tabular-nums;
  }
  #now b { color:var(--amber); font-weight:500; }

  /* animated clock-face logo */
  .logo {
    position:relative; width:34px; height:34px; border-radius:50%; flex:none;
    border:2px solid var(--amber);
    background:
      radial-gradient(circle, var(--amber) 0 1.6px, transparent 1.7px),
      repeating-conic-gradient(rgba(233,234,240,.28) 0 2deg, transparent 2deg 30deg);
    box-shadow:0 0 9px rgba(242,169,80,.14), inset 0 0 6px rgba(0,0,0,.5);
  }
  .logo::before { /* hour hand */
    content:""; position:absolute; left:calc(50% - 1px); bottom:50%; width:2px; height:8px;
    background:var(--fg); border-radius:2px; transform-origin:bottom center; transform:rotate(140deg);
  }
  .logo::after { /* sweeping second hand */
    content:""; position:absolute; left:calc(50% - .5px); bottom:50%; width:1px; height:12px;
    background:var(--amber2); transform-origin:bottom center; animation:sweep 60s linear infinite;
  }
  @keyframes sweep { from { transform:rotate(0turn); } to { transform:rotate(1turn); } }

  /* chronograph ruler under the header */
  .ruler {
    height:12px; margin:10px 0 26px;
    background-image:
      linear-gradient(90deg, rgba(233,234,240,.35) 0 1px, transparent 1px),
      linear-gradient(90deg, rgba(233,234,240,.14) 0 1px, transparent 1px);
    background-size:72px 12px, 12px 6px; /* major tick every 72px, minor every 12px */
    background-position:bottom left, bottom left;
    background-repeat:repeat-x;
    -webkit-mask-image:linear-gradient(90deg, transparent, #000 12%, #000 88%, transparent);
    mask-image:linear-gradient(90deg, transparent, #000 12%, #000 88%, transparent);
  }

  /* ---------- cards ---------- */
  .card {
    background:linear-gradient(180deg, var(--panel), var(--panel2));
    border:1px solid var(--border); border-radius:16px; padding:20px; margin-bottom:16px;
    box-shadow:inset 0 1px 0 rgba(255,255,255,.04), 0 8px 24px rgba(0,0,0,.35);
  }
  .card h3 { margin:0 0 4px; font-size:15px; letter-spacing:.02em; }
  .card .hint { color:var(--muted); font-size:13px; margin:0 0 14px; }

  /* ---------- stat tiles ---------- */
  .stats { display:grid; grid-template-columns:repeat(3,1fr); gap:12px; margin-bottom:16px; }
  .tile {
    background:linear-gradient(180deg, var(--panel), var(--panel2));
    border:1px solid var(--border); border-radius:16px; padding:14px 16px;
    box-shadow:inset 0 1px 0 rgba(255,255,255,.04);
  }
  .tile label { display:block; font-size:11px; letter-spacing:.12em; text-transform:uppercase; color:var(--faint); margin-bottom:4px; }
  .tile b { font-family:var(--mono); font-size:24px; font-weight:600; font-variant-numeric:tabular-nums; }
  .tile.big b { color:var(--amber); text-shadow:0 0 12px rgba(242,169,80,.22); }
  @media (max-width:480px) { .tile b { font-size:19px; } }

  /* ---------- forms ---------- */
  label { display:block; font-size:12px; letter-spacing:.1em; text-transform:uppercase; color:var(--faint); margin-bottom:7px; }
  input, textarea, select {
    width:100%; padding:10px 12px; border-radius:10px; border:1px solid var(--border);
    background:#0b0d13; color:var(--fg); font:inherit; transition:border-color .15s, box-shadow .15s;
  }
  textarea { resize:vertical; min-height:74px; }
  input:focus, textarea:focus, select:focus { outline:none; border-color:var(--amber); box-shadow:0 0 0 3px rgba(242,169,80,.16); }
  select {
    appearance:none; min-height:44px; padding-right:40px; cursor:pointer;
  }
  select:disabled { opacity:.5; cursor:default; }
  input[type=month], input[type=date], input[type=time] { font-family:var(--mono); font-size:14px; }
  ::-webkit-calendar-picker-indicator { filter:invert(.75); cursor:pointer; }
  .row { display:flex; gap:10px; align-items:flex-end; }
  .row > div { flex:1; }
  .recipients { display:flex; flex-direction:column; gap:8px; margin-bottom:10px; }
  .recipient { display:flex; gap:8px; align-items:center; }
  .recipient input { flex:1; }
  .recipient .del { width:42px; padding:10px 0; font-size:18px; line-height:1; }
  .mentries { margin-top:14px; display:flex; flex-direction:column; gap:8px; }
  .mentries:empty { margin-top:0; }
  .mentries-head { font-size:11px; letter-spacing:.12em; text-transform:uppercase; color:var(--faint); }
  .mentries-scroll { display:flex; flex-direction:column; gap:6px; max-height:196px; overflow-y:auto; overscroll-behavior:contain; padding-right:4px; }
  .mentries-scroll::-webkit-scrollbar { width:9px; }
  .mentries-scroll::-webkit-scrollbar-track { background:transparent; }
  .mentries-scroll::-webkit-scrollbar-thumb { background:var(--border); border-radius:9px; }
  .mentries-scroll { scrollbar-width:thin; scrollbar-color:var(--border) transparent; }
  .mentry { display:flex; align-items:center; gap:10px; padding:7px 12px; border:1px solid var(--border); border-radius:9px; background:#0b0d13; }
  .mentry span { flex:1; min-width:0; font-family:var(--mono); font-size:13px; color:var(--fg); font-variant-numeric:tabular-nums; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  .mentry .del { flex:none; width:34px; padding:6px 0; font-size:16px; line-height:1; }
  .schedule { display:flex; flex-direction:column; gap:9px; margin:2px 0 12px; }
  .check { display:flex; align-items:center; gap:9px; margin:0; text-transform:none; letter-spacing:0; font-size:14px; color:var(--fg); cursor:pointer; }
  .check input { width:auto; margin:0; accent-color:var(--amber); }
  .sendday { display:flex; align-items:center; gap:9px; padding-left:26px; color:var(--faint); font-size:14px; flex-wrap:wrap; }
  .sendday.off { opacity:.4; }
  .sendday select, .sendday input {
    width:auto; padding:8px 10px; border-radius:9px; border:1px solid var(--border);
    background:#0b0d13; color:var(--fg); font:inherit; font-family:var(--mono); cursor:pointer;
  }
  .sendday select { padding-right:36px; }
  .sendday input[type=time] { width:126px; }
  .sendday input[list] { width:min(240px, 100%); }
  .sendday select:disabled, .sendday input:disabled { cursor:default; }

  button, a.btn {
    display:inline-flex; align-items:center; justify-content:center; text-decoration:none;
    padding:10px 18px; border:0; border-radius:10px; font:inherit; font-weight:700; cursor:pointer;
    color:#221503; background:linear-gradient(180deg, var(--amber), var(--amber2));
    box-shadow:0 2px 10px rgba(242,169,80,.25);
    transition:transform .12s, box-shadow .12s, opacity .12s; white-space:nowrap;
  }
  button:hover, a.btn:hover { transform:translateY(-1px); box-shadow:0 4px 16px rgba(242,169,80,.35); }
  button:active, a.btn:active { transform:translateY(0); }
  button:disabled { opacity:.5; cursor:default; transform:none; }
  button.ghost, a.btn.ghost {
    background:transparent; border:1px solid var(--border); color:var(--muted);
    font-weight:500; box-shadow:none;
  }
  button.ghost:hover, a.btn.ghost:hover { color:var(--fg); border-color:var(--faint); box-shadow:none; }
  button.nav { width:42px; padding:10px 0; font-family:var(--mono); font-size:16px; line-height:1.2; }
  .downloadCta { margin-top:18px; gap:10px; flex-wrap:wrap; justify-content:center; }
  .downloadCta .hintline { flex-basis:100%; color:var(--muted); font-size:12px; }
  :focus-visible { outline:2px solid var(--amber); outline-offset:2px; }

  /* ---------- hours table ---------- */
  /* Show seven calendar days at a time. Current month auto-scrolls to today,
     leaving the previous week visible and older days available by scrolling up. */
  .tablewrap { margin-top:16px; max-height:318px; overflow-y:auto; overscroll-behavior:contain; }
  .tablewrap::-webkit-scrollbar { width:9px; }
  .tablewrap::-webkit-scrollbar-track { background:transparent; }
  .tablewrap::-webkit-scrollbar-thumb { background:var(--border); border-radius:9px; }
  .tablewrap { scrollbar-width:thin; scrollbar-color:var(--border) transparent; }
  table { width:100%; border-collapse:collapse; }
  thead th { position:sticky; top:0; z-index:1; background:var(--panel2); }
  th,td { text-align:left; padding:9px 6px; border-bottom:1px solid var(--border); }
  tbody tr:last-child td { border-bottom:0; }
  tbody tr { transition:background .12s; }
  tbody tr:hover { background:rgba(255,255,255,.025); }
  th { font-size:11px; color:var(--faint); font-weight:600; text-transform:uppercase; letter-spacing:.12em; }
  td.num, th.num { text-align:right; font-family:var(--mono); font-size:14px; font-variant-numeric:tabular-nums; white-space:nowrap; }
  td.day { white-space:nowrap; width:1%; }
  td.day .dow { display:inline-block; width:3.2em; color:var(--muted); font-size:13px; }
  td.day .dow.wk { color:var(--amber); opacity:.85; }
  td.day b { font-family:var(--mono); font-weight:500; }
  td.barcell { width:99%; padding-right:14px; }
  .track { height:6px; border-radius:3px; background:rgba(255,255,255,.05); overflow:hidden; }
  .bar {
    height:100%; border-radius:3px; min-width:3px;
    background:linear-gradient(90deg, var(--amber), var(--amber2));
    box-shadow:0 0 6px rgba(242,169,80,.22);
    animation:grow .5s cubic-bezier(.2,.7,.2,1) backwards;
  }
  @keyframes grow { from { width:0; } }
  tr.empty td { color:var(--muted); padding:22px 6px; text-align:center; }
  tbody tr.day-row { cursor:pointer; }
  tbody tr.day-row:hover { background:rgba(242,169,80,.06); }
  tbody tr.day-row.selected { background:rgba(242,169,80,.1); }
  tbody tr.day-row.selected td { border-bottom-color:rgba(242,169,80,.25); }

  /* ---------- day timeline ---------- */
  .timeline-panel {
    margin-top:16px; border:1px solid var(--border); border-radius:12px;
    background:#0b0d13; overflow:hidden;
  }
  .timeline-panel.hidden { display:none; }
  .timeline-head {
    display:flex; align-items:center; justify-content:space-between; gap:10px;
    padding:12px 14px; border-bottom:1px solid var(--border);
  }
  .timeline-head b { font-size:13.5px; letter-spacing:.02em; }
  .timeline-head .sub { font-size:12.5px; color:var(--muted); font-weight:400; margin-left:8px; }
  /* 24h clock face: one full turn = midnight→midnight */
  .timeline-body {
    display:grid; grid-template-columns:minmax(200px, 240px) 1fr; gap:0; align-items:stretch;
  }
  @media (max-width:560px) {
    .timeline-body { grid-template-columns:1fr; }
  }
  .timeline-clock-wrap {
    display:flex; flex-direction:column; align-items:center; justify-content:center;
    padding:18px 14px 16px; border-right:1px solid var(--border); gap:10px;
  }
  @media (max-width:560px) {
    .timeline-clock-wrap { border-right:0; border-bottom:1px solid var(--border); padding-bottom:14px; }
  }
  .timeline-clock {
    width:200px; height:200px; display:block;
    filter:drop-shadow(0 0 18px rgba(242,169,80,.12));
  }
  .timeline-clock .face-ring { fill:none; stroke:rgba(255,255,255,.06); stroke-width:14; }
  .timeline-clock .face-rim { fill:none; stroke:var(--border); stroke-width:1.5; }
  .timeline-clock .face-hub {
    fill:var(--bg); stroke:var(--amber); stroke-width:2;
  }
  .timeline-clock .tick { stroke:rgba(233,234,240,.22); stroke-width:1.5; stroke-linecap:round; }
  .timeline-clock .tick.major { stroke:rgba(233,234,240,.45); stroke-width:2; }
  .timeline-clock .hour-label {
    fill:var(--faint); font-family:var(--mono); font-size:9px; text-anchor:middle; dominant-baseline:central;
    letter-spacing:.04em;
  }
  .timeline-clock .arc {
    fill:none; stroke:url(#clockArcGrad); stroke-width:14; stroke-linecap:butt;
  }
  .timeline-clock .arc.manual { stroke:#5aa8e8; }
  .timeline-clock .center-total {
    fill:var(--amber); font-family:var(--mono); font-size:18px; font-weight:600;
    text-anchor:middle; dominant-baseline:central;
  }
  .timeline-clock .center-label {
    fill:var(--faint); font-family:var(--mono); font-size:8px; letter-spacing:.14em;
    text-anchor:middle; dominant-baseline:central; text-transform:uppercase;
  }
  .timeline-clock-legend {
    display:flex; gap:12px; font-size:11px; color:var(--muted); font-family:var(--mono);
  }
  .timeline-clock-legend span { display:inline-flex; align-items:center; gap:5px; }
  .timeline-clock-legend i {
    display:inline-block; width:10px; height:10px; border-radius:50%;
    background:linear-gradient(180deg, var(--amber), var(--amber2));
  }
  .timeline-clock-legend i.manual { background:#5aa8e8; }
  .timeline-list {
    display:flex; flex-direction:column; gap:0; max-height:280px; overflow-y:auto;
    min-height:0;
  }
  .timeline-item {
    display:grid; grid-template-columns:88px 1fr auto; gap:10px; align-items:center;
    padding:10px 14px; border-top:1px solid var(--border); font-size:13px;
  }
  .timeline-item:first-child { border-top:0; }
  .timeline-item .t {
    font-family:var(--mono); font-variant-numeric:tabular-nums; color:var(--fg); font-size:12.5px;
  }
  .timeline-item .reasons { display:flex; flex-wrap:wrap; gap:6px; align-items:center; min-width:0; }
  .reason-pill {
    font-family:var(--mono); font-size:11px; letter-spacing:.04em;
    padding:2px 8px; border-radius:999px; border:1px solid var(--border);
    color:var(--muted); background:rgba(255,255,255,.02); white-space:nowrap;
  }
  .reason-pill.in { color:var(--ok); border-color:rgba(91,214,162,.35); background:rgba(91,214,162,.08); }
  .reason-pill.out { color:var(--amber); border-color:rgba(242,169,80,.35); background:rgba(242,169,80,.08); }
  .timeline-item .dur {
    font-family:var(--mono); font-size:12.5px; color:var(--muted); font-variant-numeric:tabular-nums;
  }
  .timeline-empty { padding:18px 14px; color:var(--muted); font-size:13.5px; text-align:center; }
  .timeline-hint { margin:10px 0 0; font-size:12.5px; color:var(--faint); }

  .total { display:flex; justify-content:space-between; align-items:baseline; margin-top:14px; padding-top:14px; border-top:1px solid var(--border); }
  .total b { font-family:var(--mono); font-size:26px; font-weight:600; color:var(--amber); text-shadow:0 0 12px rgba(242,169,80,.2); font-variant-numeric:tabular-nums; }

  /* ---------- landing / auth ---------- */
  #auth { max-width:400px; margin:0 auto; }
  .tabs { display:flex; gap:6px; margin-bottom:18px; background:#0b0d13; border:1px solid var(--border); border-radius:12px; padding:4px; }
  .tabs button { flex:1; background:transparent; color:var(--muted); box-shadow:none; font-weight:500; padding:9px 0; border-radius:9px; }
  .tabs button.active { background:linear-gradient(180deg, var(--amber), var(--amber2)); color:#221503; font-weight:700; box-shadow:0 2px 10px rgba(242,169,80,.25); }
  .field { margin-bottom:14px; }
  .or { display:flex; align-items:center; gap:10px; color:var(--muted); font-size:12px; margin:14px 0; }
  .or::before, .or::after { content:""; flex:1; height:1px; background:var(--border); }

  /* ---------- token card ---------- */
  .tokenbox { display:flex; gap:10px; align-items:stretch; }
  .token {
    flex:1; min-width:0; font-family:var(--mono); font-size:14px; color:var(--amber);
    background:#0b0d13; border:1px solid var(--border); border-radius:10px;
    padding:11px 12px; overflow-x:auto; white-space:nowrap; user-select:all;
    font-variant-ligatures:none;
  }
  .token.reveal { color:var(--amber); }
  .token-create { display:flex; gap:10px; margin-top:12px; }
  .token-create input { flex:1; min-width:0; }
  .token-list { margin-top:14px; border-top:1px solid var(--border); }
  .token-row { display:flex; align-items:center; gap:10px; padding:11px 0; border-bottom:1px solid var(--border); }
  .token-row-main { flex:1; min-width:0; }
  .token-row-name { font-size:13.5px; font-weight:600; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  .token-row-meta { margin-top:3px; color:var(--muted); font:12px var(--mono); }
  .banner {
    border:1px solid rgba(91,214,162,.4); background:rgba(91,214,162,.08);
    border-radius:12px; padding:12px 14px; margin-bottom:16px; font-size:14px; color:var(--fg);
  }
  .banner b { color:var(--ok); }
  code.inline { font-family:var(--mono); font-size:13px; color:var(--fg); background:#0b0d13; border:1px solid var(--border); border-radius:6px; padding:1px 6px; }
  .steps { margin:12px 0 0; padding-left:18px; color:var(--muted); font-size:13px; line-height:1.6; }
  .steps code { color:var(--fg); }
  .setupbox { display:flex; gap:10px; align-items:center; flex-wrap:wrap; margin-bottom:12px; }
  .setupbox .muted { font-size:13px; flex:1; min-width:220px; }

  /* ---------- auth modal ---------- */
  .modal { position:fixed; inset:0; z-index:50; display:flex; align-items:center; justify-content:center; padding:20px; }
  .modal.hidden { display:none; }
  .modal-backdrop { position:absolute; inset:0; background:rgba(4,5,9,.72); -webkit-backdrop-filter:blur(4px); backdrop-filter:blur(4px); }
  .modal-card { position:relative; z-index:1; width:100%; max-width:400px; margin:0; padding-top:48px; animation:pop .18s cubic-bezier(.2,.7,.2,1); }
  @keyframes pop { from { opacity:0; transform:translateY(8px) scale(.98); } }
  .modal-close { position:absolute; top:12px; right:12px; width:32px; height:32px; padding:0; font-size:18px; line-height:1; }

  /* ---------- request hosted access ---------- */
  .modal .modal-card { max-height:calc(100dvh - 40px); overflow:auto; }
  .sent :is(.field, .hint, #requestTeamFields, #submitAccessRequest, #navSignup) { display:none; }
  #verifyGate, #pairGate { max-width:520px; margin:24px auto; }

  .muted { color:var(--muted); }
  .msg { font-size:13px; margin-top:10px; min-height:18px; }
  .msg.err { color:var(--err); } .msg.ok { color:var(--ok); }
  .hidden { display:none; }

  /* CSV preview panel */
  .preview { margin-top:14px; border:1px solid var(--border); border-radius:12px; background:var(--panel2); overflow:hidden; }
  .pv-head { display:flex; align-items:center; justify-content:space-between; gap:10px; padding:10px 12px; border-bottom:1px solid var(--border); }
  .pv-head b { font-size:13px; letter-spacing:.02em; }
  .pv-head button { padding:5px 12px; font-size:13px; }
  .pv-scroll { max-height:340px; overflow:auto; }
  table.pv { border-collapse:collapse; width:100%; font-family:var(--mono); font-size:12px; }
  table.pv th, table.pv td { text-align:left; padding:6px 12px; border-bottom:1px solid var(--border); white-space:nowrap; }
  table.pv th { position:sticky; top:0; background:var(--panel); color:var(--faint); font-weight:600; text-transform:none; letter-spacing:0; }
  table.pv td { color:var(--fg); }
  table.pv tr.pv-total td { font-weight:700; color:var(--amber); border-bottom:0; }
  table.pv tr.pv-vac td { color:var(--muted); }
  .pv-empty { padding:16px; color:var(--muted); font-size:14px; }

  /* ---------- team / roster ---------- */
  #teamSection { margin-top:18px; padding-top:16px; border-top:1px solid var(--border); }
  #teamSection.hidden { display:none; }
  .roster { display:flex; flex-direction:column; gap:8px; margin-top:14px; }
  .rosterrow { display:flex; align-items:center; gap:10px; padding:8px 10px; border:1px solid var(--border); border-radius:10px; background:var(--panel2); }
  .rosterrow .rname { font-weight:500; }
  .rosterrow .remail { font-size:12px; }
  .rosterrow .rspacer { flex:1; }
  .rosterrow button { padding:6px 10px; font-size:13px; }
  .badge { font-size:10px; letter-spacing:.1em; text-transform:uppercase; padding:3px 8px; border-radius:999px; border:1px solid var(--border); color:var(--muted); }
  .badge.mgr { color:var(--amber); border-color:rgba(242,169,80,.4); }
  .invitelink { display:flex; gap:8px; margin-top:10px; }
  .invitelink.hidden { display:none; }
  .invitelink input { flex:1; font-family:var(--mono); font-size:12px; }

  @media (prefers-reduced-motion: reduce) {
    *, *::before, *::after { animation:none !important; transition:none !important; }
  }
${WORKSPACE_STYLE}
${LANDING_STYLE}
  /* Keep the chevron after workspace background/padding shorthands. */
  :is(select, .ws select, .sendday select, .ws-section-head select) {
    color-scheme:dark; padding-right:40px;
    background-image:url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='16' height='16' viewBox='0 0 16 16'%3E%3Cpath d='m4 6 4 4 4-4' fill='none' stroke='%238b91a0' stroke-width='1.5' stroke-linecap='round' stroke-linejoin='round'/%3E%3C/svg%3E");
    background-repeat:no-repeat; background-position:right 13px center;
  }
  select option, select optgroup { background-color:#1c1c1c; color:var(--fg); }
  .ws select.ws-month { padding-right:40px !important; }

  /* Native semantics and events, with an OS picker fallback in older browsers. */
  @supports (appearance:base-select) and selector(select::picker(select)) {
    :is(select, .ws select):not([multiple]):not([size]) {
      appearance:base-select; align-items:center;
    }
    select:not([multiple]):not([size])::picker-icon { display:none; }
    select:not([multiple]):not([size])::picker(select) {
      appearance:base-select; color-scheme:dark;
      background:#1c1c1c; color:var(--fg); font:inherit; line-height:1.5;
      border:1px solid #3a3a3a; border-radius:10px; padding:5px;
      margin-block:6px; max-height:min(320px, 60vh); overflow:auto;
      box-shadow:0 12px 36px rgba(0,0,0,.45);
      scrollbar-color:#474747 #1c1c1c;
    }
    select:not([multiple]):not([size]) option {
      display:flex; align-items:center; gap:12px; min-height:38px;
      padding:9px 12px; border:0; border-radius:6px;
      background:transparent; color:var(--fg); font:inherit; cursor:pointer;
      white-space:normal; overflow-wrap:anywhere;
    }
    select:not([multiple]):not([size]) option:checked {
      background:rgba(242,169,80,.12); color:var(--amber);
    }
    select:not([multiple]):not([size]) option:not(:disabled):hover {
      background:#2e2e2e;
    }
    select:not([multiple]):not([size]) option:focus-visible {
      outline:2px solid var(--amber); outline-offset:-2px; background:#2e2e2e;
    }
    select:not([multiple]):not([size]) option::checkmark {
      order:1; margin-left:auto; color:var(--amber);
    }
    select:not([multiple]):not([size]) option:disabled { color:var(--muted); cursor:default; }
    :is(select, .ws select):open { border-color:var(--amber); }
  }
</style>
</head>
<body>
<div class="wrap">
  <header class="top bare" id="topbar">
    <div class="logo" aria-hidden="true"></div>
    <div class="wordmark">clocked<small>.</small></div>
    <nav class="lp-nav" aria-label="On this page"><a href="#how">How it works</a><a href="#teams">Teams</a><a href="#privacy">Privacy</a><a href="#faq">Questions</a></nav>
    <div class="spacer"></div>
    <div id="topAuth">
      <button id="navSignin" class="ghost" type="button">Sign in</button>
      <button id="navRequestAccess" class="ghost" type="button">Get access</button>
    </div>
    <button id="signout" class="ghost hidden" type="button">Sign out</button>
  </header>
  <div class="ruler" aria-hidden="true"></div>
  <p id="booting" role="status">Opening your timesheet...</p>

  <!-- Landing (logged out) -->
${LANDING_MARKUP}

  <div id="authModal" class="modal hidden" role="dialog" aria-modal="true" aria-label="Sign in to clocked">
    <div class="modal-backdrop"></div>
    <div id="auth" class="card modal-card">
      <button id="authClose" class="ghost modal-close" type="button" aria-label="Close">&times;</button>
      <div id="authTabs" class="tabs">
        <button id="tabSignin" class="tab" type="button">Sign in</button>
        <button id="tabSignup" class="tab active" type="button">Create account</button>
      </div>
      <div id="recoveryHeading" class="hidden">
        <h3 id="recoveryTitle"></h3>
        <p id="recoveryHint" class="hint"></p>
      </div>
      <div id="nameField" class="field">
        <p class="hint">You need an invitation. Use the email address it was sent to. <button id="authRequestAccess" class="ghost link" type="button">No invitation? Request access</button></p>
        <label for="name">Name <span class="muted">(optional)</span></label>
        <input id="name" type="text" autocomplete="name" />
      </div>
      <div id="emailField" class="field">
        <label for="email">Email</label>
        <input id="email" type="email" autocomplete="username" />
      </div>
      <div id="passwordField" class="field">
        <label for="password">Password <span id="passwordRule" class="muted">(12 characters or more)</span></label>
        <input id="password" type="password" autocomplete="new-password" />
      </div>
      <div id="authMsg" class="msg" role="alert"></div>
      <button id="authBtn" type="button" style="width:100%">Create account</button>
      <button id="forgotPassword" class="ghost link hidden" type="button" style="margin-top:12px">Forgot your password?</button>
      <button id="backToSignin" class="ghost link hidden" type="button" style="margin-top:12px">Back to sign in</button>
      <div id="authOr" class="or"><span>or</span></div>
      <button id="googleBtn" class="ghost" type="button" style="width:100%;gap:10px"><svg width="18" height="18" viewBox="0 0 48 48" aria-hidden="true"><path fill="#FFC107" d="M43.611 20.083H42V20H24v8h11.303c-1.649 4.657-6.08 8-11.303 8-6.627 0-12-5.373-12-12s5.373-12 12-12c3.059 0 5.842 1.154 7.961 3.039l5.657-5.657C34.046 6.053 29.268 4 24 4 12.955 4 4 12.955 4 24s8.955 20 20 20 20-8.955 20-20c0-1.341-.138-2.65-.389-3.917z"/><path fill="#FF3D00" d="M6.306 14.691l6.571 4.819C14.655 15.108 18.961 12 24 12c3.059 0 5.842 1.154 7.961 3.039l5.657-5.657C34.046 6.053 29.268 4 24 4 16.318 4 9.656 8.337 6.306 14.691z"/><path fill="#4CAF50" d="M24 44c5.166 0 9.86-1.977 13.409-5.192l-6.19-5.238C29.211 35.091 26.715 36 24 36c-5.202 0-9.619-3.317-11.283-7.946l-6.522 5.025C9.505 39.556 16.227 44 24 44z"/><path fill="#1976D2" d="M43.611 20.083H42V20H24v8h11.303c-.792 2.237-2.231 4.166-4.087 5.571l6.19 5.238C36.971 39.205 44 34 44 24c0-1.341-.138-2.65-.389-3.917z"/></svg>Continue with Google</button>
    </div>
  </div>

  <!-- Dashboard (logged in) -->
  <div id="app" class="hidden">
    <div id="freshBanner" class="banner hidden">
      <b>Account created.</b> Verify your email to accept your invitation and open Clocked.
    </div>
    <!-- Verify email first (blocking). -->
    <div id="verifyGate" class="card hidden">
      <h3>Verify your email</h3>
      <p class="hint">We sent a link to your inbox. Confirm it to open your dashboard.</p>
      <button id="resendVerifyGate" class="ghost">Resend verification email</button>
      <div id="verifyGateMsg" class="msg" role="status"></div>
    </div>

    <!-- Invitation failures and accounts that have not joined yet. -->
    <div id="approvalGate" class="card hidden">
      <h3>Join with your invitation</h3>
      <p class="hint">Open the invitation sent to your account's email address to get access. If it expired, ask the person who invited you for a new one.</p>
      <div id="teamInvitationDetails" class="hidden">
        <h3>Join <span id="teamInvitationName"></span>?</h3>
        <p>Your role will be <b id="teamInvitationRole"></b>.</p>
        <p class="hint">Joining keeps your other memberships. Earlier sessions stay private unless you move them. Managers can view, edit and email only hours assigned to this team. Choose Working for after joining to switch now or move earlier hours.</p>
        <button id="acceptTeamInvitation" type="button">Accept invitation</button>
      </div>
      <div id="invitationMsg" class="msg" role="status"></div>
      <button id="retryInvitation" class="ghost" type="button">Try again</button>
      <button id="dismissTeamInvitation" class="ghost hidden" type="button">Not now</button>
    </div>

    <!-- Opened by the iPhone or desktop app to sign in. showPairing() fills in the wording. -->
    <div id="pairGate" class="card hidden">
      <h3 id="pairTitle"></h3>
      <p>You're signed in as <b id="pairAccount" style="overflow-wrap:anywhere"></b>.</p>
      <p id="pairHint" class="hint"></p>
      <button id="connectDevice" type="button"></button>
      <div id="pairMsg" class="msg" role="status"></div>
      <a id="pairReturn" class="hidden">Return to the Clocked app</a>
    </div>

    <!-- Product UI — only after email verification. Tabbed to keep the page short. -->
    <div id="appMain" class="hidden">

    <div id="operatorInvites" class="card hidden">
      <h3>Invite someone</h3>
      <p id="operatorInviteHint" class="hint">Individuals manage their own timesheets and email delivery without a team. They can join a team later.</p>
      <div class="row">
        <div><label for="operatorInviteKind">Invite as</label><select id="operatorInviteKind"><option value="individual">Individual</option><option value="manager">Team manager</option></select></div>
        <div id="operatorTeamField" class="hidden"><label for="operatorTeamName">Their team name</label><input id="operatorTeamName" maxlength="80" placeholder="Acme Inc." /></div>
        <div><label for="operatorInviteEmail">Email</label><input id="operatorInviteEmail" type="email" placeholder="person@example.com" /></div>
        <button id="sendOperatorInvite" type="button">Send invitation</button>
      </div>
      <div id="operatorInviteMsg" class="msg" role="status"></div>
      <div id="operatorLinkBox" class="invitelink hidden">
        <input id="operatorInviteLink" readonly aria-label="Invitation link" />
        <button id="copyOperatorInvite" class="ghost" type="button">Copy invite link</button>
      </div>
    </div>

${WORKSPACE_MARKUP}

    </div><!-- /appMain -->
  </div><!-- /app -->

  <!-- Public access request. It notifies the operator and does not grant access. -->
  <div id="accessRequestModal" class="modal hidden" role="dialog" aria-modal="true" aria-labelledby="requestAccessHeading">
    <div class="modal-backdrop"></div>
    <div class="card modal-card">
      <button id="accessRequestClose" class="ghost modal-close" aria-label="Close">&times;</button>
      <h3 id="requestAccessHeading">Request access</h3>
      <p class="hint">Sync, the web timesheet and teams are by invitation. We review each request and reply by email. The desktop app needs no access.</p>
      <div class="field"><label for="requestKind">Access for</label><select id="requestKind"><option value="individual">Just me</option><option value="team">My team</option></select></div>
      <div class="field">
        <label for="requestName">Name</label>
        <input id="requestName" type="text" autocomplete="name" />
      </div>
      <div class="field">
        <label for="requestEmail">Email</label>
        <input id="requestEmail" type="email" autocomplete="email" />
      </div>
      <div id="requestTeamFields" class="row hidden">
        <div>
          <label for="requestCompany">Company (optional)</label>
          <input id="requestCompany" type="text" autocomplete="organization" />
        </div>
        <div>
          <label for="requestTeamSize">Team size (optional)</label>
          <input id="requestTeamSize" type="text" inputmode="numeric" placeholder="e.g. 45" />
        </div>
      </div>
      <div class="field" style="margin-top:14px">
        <label for="requestMessage">Message <span class="muted">(optional)</span></label>
        <textarea id="requestMessage" rows="3"></textarea>
      </div>
      <div id="accessRequestMsg" class="msg" role="alert"></div>
      <button id="submitAccessRequest" type="button" style="width:100%">Send request</button>
      <button id="navSignup" class="ghost" type="button" style="width:100%;margin-top:12px">I already have an invitation</button>
    </div>
  </div>
</div>

<script>
const createTimesheetView = (${createTimesheetView.toString()});
const $ = (id) => document.getElementById(id);
const api = (path, opts={}) => fetch(path, { credentials:"same-origin", headers:{"content-type":"application/json"}, ...opts });
const fmt = (min) => { const h = Math.floor(min/60), m = min%60; return h + ":" + String(m).padStart(2,"0"); };
const pad = (n) => String(n).padStart(2,"0");

const siteTitle = document.title;
function show(loggedIn) {
  $("topbar").classList.toggle("bare", !loggedIn);
  $("landingView").classList.toggle("hidden", loggedIn);
  $("app").classList.toggle("hidden", !loggedIn);
  $("signout").classList.toggle("hidden", !loggedIn);
  if (!loggedIn) document.title = siteTitle;
  $("topAuth").classList.toggle("hidden", loggedIn);
  document.documentElement.classList.remove("was-in");
  try { if (loggedIn) localStorage.setItem("clocked:signed-in", "1"); else localStorage.removeItem("clocked:signed-in"); } catch {}
  if (!loggedIn) {
    if ($("appMain")) $("appMain").classList.add("hidden");
    if ($("verifyGate")) $("verifyGate").classList.add("hidden");
  }
}

// ---- modals outside the workspace keep focus inside and give it back on close ----
let modalOpener = null;
document.addEventListener("keydown", (event) => {
  const modal = document.querySelector(".modal:not(.hidden)");
  if (event.key !== "Tab" || !modal) return;
  const items = Array.from(modal.querySelectorAll("button, input, select, textarea, a[href]")).filter((el) => !el.disabled && el.getClientRects().length);
  const edge = event.shiftKey ? items[0] : items.at(-1);
  if (modal.contains(document.activeElement) && document.activeElement !== edge) return;
  event.preventDefault();
  (event.shiftKey ? items.at(-1) : items[0]).focus();
});
new MutationObserver((changes) => {
  for (const { target, oldValue } of changes) {
    const closed = target.classList.contains("hidden");
    if (!target.classList.contains("modal") || closed === / ?hidden/.test(oldValue || "")) continue;
    document.body.style.overflow = document.querySelector(".modal:not(.hidden)") ? "hidden" : "";
    // Moving from one modal to the other keeps the button that opened the first one.
    if (!closed) { const from = document.activeElement; if (from !== document.body && !from.closest(".modal")) modalOpener = from; }
    else if (modalOpener && modalOpener.isConnected && !document.querySelector(".modal:not(.hidden)")) modalOpener.focus({ preventScroll: true });
  }
}).observe(document.body, { subtree: true, attributes: true, attributeFilter: ["class"], attributeOldValue: true });
/** Offer the installer for the visitor's own computer. Phones get the options instead. */
(() => {
  const ua = navigator.userAgent, button = $("heroDownload");
  const phone = /iPhone|iPad|iPod|Android|CrOS/i.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1);
  const [name, path] = /Macintosh|Mac OS X/i.test(ua) ? ["macOS", "mac"] : /Linux|X11/i.test(ua) ? ["Linux", "linux"] : ["Windows", "win"];
  if (phone) {
    button.textContent = "See how it works"; button.href = "#how";
    $("appDownload").outerHTML = "<p class='lp-small'>Runs on Windows, macOS and Linux. Open this page on your computer to download it.</p>";
    return;
  }
  button.textContent = "Download for " + name; button.href = "/download/" + path;
  document.querySelectorAll(".lp-other [data-os]").forEach((link) => { link.hidden = link.dataset.os === path; });
})();

// ---- auth mode (sign up / sign in) ----
function invitationCallbackURL() { return location.pathname + location.search; }
let mode = "signup";
let resetToken = "";
function setMode(m) {
  mode = m;
  const up = m === "signup";
  const recovery = m === "forgot" || m === "reset";
  $("authTabs").classList.toggle("hidden", recovery);
  $("recoveryHeading").classList.toggle("hidden", !recovery);
  $("recoveryTitle").textContent = m === "reset" ? "Choose a new password" : "Reset your password";
  $("recoveryHint").textContent = m === "reset" ? "Use at least 12 characters." : "Enter your account email and we'll send you a reset link.";
  $("emailField").classList.toggle("hidden", m === "reset");
  $("passwordField").classList.toggle("hidden", m === "forgot");
  $("forgotPassword").classList.toggle("hidden", m !== "signin");
  $("backToSignin").classList.toggle("hidden", !recovery);
  $("authOr").classList.toggle("hidden", recovery);
  $("googleBtn").classList.toggle("hidden", recovery);
  $("tabSignup").classList.toggle("active", up);
  $("tabSignin").classList.toggle("active", m === "signin");
  $("tabSignup").setAttribute("aria-pressed", String(up));
  $("tabSignin").setAttribute("aria-pressed", String(m === "signin"));
  $("nameField").classList.toggle("hidden", !up);
  $("passwordRule").classList.toggle("hidden", m === "signin");
  $("password").setAttribute("autocomplete", up || m === "reset" ? "new-password" : "current-password");
  $("password").value = "";
  $("authBtn").textContent = up ? "Create account" : m === "forgot" ? "Send reset link" : m === "reset" ? "Reset password" : "Sign in";
  $("authMsg").textContent = ""; $("authMsg").className = "msg";
}
$("tabSignup").onclick = () => setMode("signup");
$("tabSignin").onclick = () => setMode("signin");
$("forgotPassword").onclick = () => openAuth("forgot");
$("backToSignin").onclick = () => { clearResetLink(); openAuth("signin"); };

function clearResetLink() {
  resetToken = "";
  const url = new URL(location.href);
  ["reset", "token", "error"].forEach((key) => url.searchParams.delete(key));
  history.replaceState(null, "", url.pathname + url.search);
}

// ---- auth modal (opened from the top-right nav + landing CTAs) ----
function openAuth(m) {
  setMode(m);
  $("authModal").classList.remove("hidden");
  const first = m === "signup" ? "email" : m === "reset" ? "password" : "email";
  setTimeout(() => $(first).focus(), 30);
}
function closeAuth() { $("authModal").classList.add("hidden"); }
$("navSignin").onclick = () => openAuth("signin");
$("authRequestAccess").onclick = () => { closeAuth(); openAccessRequest(); };
$("navSignup").onclick = () => { closeAccessRequest(); openAuth("signup"); };
$("navRequestAccess").onclick = () => openAccessRequest();
$("heroRequestAccess").onclick = () => openAccessRequest();
document.querySelectorAll(".requestAccess").forEach((button) => {
  button.onclick = () => openAccessRequest(button.dataset.kind);
});
$("authClose").onclick = closeAuth;
$("authModal").querySelector(".modal-backdrop").onclick = closeAuth;

// ---- public access requests ----
function openAccessRequest(kind = "individual") {
  $("requestKind").value = kind;
  $("requestKind").onchange();
  $("accessRequestMsg").textContent = "";
  $("accessRequestModal").classList.remove("hidden", "sent");
  setTimeout(() => $("requestName").focus(), 30);
}
function closeAccessRequest() { $("accessRequestModal").classList.add("hidden"); }
$("requestKind").onchange = () => $("requestTeamFields").classList.toggle("hidden", $("requestKind").value !== "team");
$("accessRequestClose").onclick = closeAccessRequest;
$("accessRequestModal").querySelector(".modal-backdrop").onclick = closeAccessRequest;
$("submitAccessRequest").onclick = async () => {
  const name = $("requestName").value.trim();
  const email = $("requestEmail").value.trim();
  const kind = $("requestKind").value;
  const company = $("requestCompany").value.trim();
  const teamSize = $("requestTeamSize").value.trim();
  const message = $("requestMessage").value.trim();
  $("accessRequestMsg").textContent = ""; $("accessRequestMsg").className = "msg";
  if (!name || !email || !$("requestEmail").checkValidity()) { $("accessRequestMsg").textContent = "Enter your name and a valid email address."; $("accessRequestMsg").className = "msg err"; return; }
  $("submitAccessRequest").disabled = true; $("submitAccessRequest").textContent = "Sending...";
  try {
    const body = kind === "team" ? { name, email, kind, company, teamSize, message } : { name, email, kind, message };
    const r = await api("/api/request-access", { method:"POST", body: JSON.stringify(body) });
    const d = await r.json().catch(()=>({}));
    if (r.ok) {
      $("accessRequestMsg").textContent = "Request sent. We'll review it and email you about access.";
      $("accessRequestMsg").className = "msg ok";
      $("accessRequestModal").classList.add("sent");
      $("accessRequestClose").focus();
      $("requestName").value = $("requestEmail").value = $("requestCompany").value = $("requestTeamSize").value = $("requestMessage").value = "";
    } else {
      $("accessRequestMsg").textContent = d.error || "Could not send your request. Please try again.";
      $("accessRequestMsg").className = "msg err";
    }
  } catch {
    $("accessRequestMsg").textContent = "Could not reach Clocked. Check your connection and try again.";
    $("accessRequestMsg").className = "msg err";
  } finally {
    $("submitAccessRequest").disabled = false;
    $("submitAccessRequest").textContent = "Send request";
  }
};

for (const id of ["requestName", "requestEmail", "requestCompany", "requestTeamSize"]) {
  $(id).addEventListener("keydown", (e) => { if (e.key === "Enter") $("submitAccessRequest").click(); });
}
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    closeAuth();
    closeAccessRequest();
  }
});

async function submitAuth() {
  if ($("authBtn").disabled) return;
  if (mode === "forgot" || mode === "reset") return submitPasswordRecovery();
  const email = $("email").value.trim();
  const password = $("password").value;
  $("authMsg").textContent = ""; $("authMsg").className = "msg";
  if (!email || !password) { $("authMsg").textContent = "Enter your email and password."; $("authMsg").className = "msg err"; return; }
  if (mode === "signup" && password.length < 12) { $("authMsg").textContent = "Password must be at least 12 characters."; $("authMsg").className = "msg err"; return; }

  $("authBtn").disabled = true;
  let r;
  try {
    r = mode === "signup"
      ? await api("/api/auth/sign-up/email", { method:"POST", body: JSON.stringify({ email, password, name: ($("name").value.trim() || email), callbackURL: invitationCallbackURL() }) })
      : await api("/api/auth/sign-in/email", { method:"POST", body: JSON.stringify({ email, password, callbackURL: invitationCallbackURL() }) });
  } catch {
    $("authMsg").textContent = "Could not reach clocked. Check your connection and try again.";
    $("authMsg").className = "msg err";
    return;
  } finally { $("authBtn").disabled = false; }

  if (r.ok) {
    $("password").value = "";
    const fresh = mode === "signup";
    closeAuth();
    show(true);
    await afterLogin(fresh);
  } else {
    const e = await r.json().catch(()=>({}));
    $("authMsg").textContent = e.message || (mode === "signup" ? "Sign up failed." : "Sign in failed.");
    $("authMsg").className = "msg err";
  }
}
$("authBtn").onclick = submitAuth;
$("password").addEventListener("keydown", (e) => { if (e.key === "Enter") submitAuth(); });
$("email").addEventListener("keydown", (e) => { if (e.key === "Enter") submitAuth(); });

async function submitPasswordRecovery() {
  const resetting = mode === "reset";
  const email = $("email").value.trim();
  const newPassword = $("password").value;
  $("authMsg").className = "msg err";
  if (!resetting && (!email || !$("email").checkValidity())) {
    $("authMsg").textContent = "Enter a valid email address."; return;
  }
  if (resetting && (newPassword.length < 12 || newPassword.length > 128)) {
    $("authMsg").textContent = "Password must be between 12 and 128 characters."; return;
  }
  const redirectTo = new URL(location.href);
  redirectTo.searchParams.delete("token");
  redirectTo.searchParams.delete("error");
  redirectTo.searchParams.set("reset", "1");
  $("authBtn").disabled = true;
  $("authMsg").textContent = resetting ? "Resetting password..." : "Sending reset link...";
  $("authMsg").className = "msg";
  try {
    const r = await api(resetting ? "/api/auth/reset-password" : "/api/auth/request-password-reset", {
      method: "POST", body: JSON.stringify(resetting ? { token: resetToken, newPassword } : { email, redirectTo: redirectTo.href }),
    });
    if (!r.ok) {
      const data = await r.json().catch(() => ({}));
      if (resetting && data.code === "INVALID_TOKEN") {
        clearResetLink(); openAuth("forgot");
        $("authMsg").textContent = "This reset link is invalid or has expired. Request a new one.";
      } else $("authMsg").textContent = "Could not " + (resetting ? "reset your password" : "send a reset link") + ". Please try again.";
      $("authMsg").className = "msg err";
      return;
    }
    if (resetting) { clearResetLink(); openAuth("signin"); }
    $("authMsg").textContent = resetting ? "Password reset. Sign in with your new password." : "If an account exists for this email, you'll receive a reset link. Check your inbox and spam folder.";
    $("authMsg").className = "msg ok";
  } catch {
    $("authMsg").textContent = "Could not reach Clocked. Check your connection and try again.";
    $("authMsg").className = "msg err";
  } finally { $("authBtn").disabled = false; }
}

// Google OAuth: ask better-auth for the provider URL, then hand off the browser.
$("googleBtn").onclick = async () => {
  $("authMsg").textContent = ""; $("authMsg").className = "msg";
  $("googleBtn").disabled = true;
  const r = await api("/api/auth/sign-in/social", { method:"POST", body: JSON.stringify({ provider:"google", callbackURL:invitationCallbackURL() }) }).catch(() => null);
  const data = r ? await r.json().catch(()=>({})) : { message: "Could not reach clocked. Check your connection and try again." };
  if (r && r.ok && data.url) { window.location.href = data.url; return; }
  $("googleBtn").disabled = false;
  $("authMsg").textContent = data.message || "Google sign-in is unavailable.";
  $("authMsg").className = "msg err";
};

// ---- session bootstrap ----
async function init() {
  const recoveryParams = new URLSearchParams(location.search);
  if (recoveryParams.get("reset") === "1") {
    show(false);
    resetToken = recoveryParams.get("token") || "";
    openAuth(resetToken && !recoveryParams.has("error") ? "reset" : "forgot");
    if (!resetToken || recoveryParams.has("error")) {
      clearResetLink();
      $("authMsg").textContent = "This reset link is invalid or has expired. Request a new one.";
      $("authMsg").className = "msg err";
    }
    return;
  }
  const r = await api("/api/auth/get-session");
  const data = r.ok ? await r.json() : null;
  if (data && data.user) { show(true); await afterLogin(false); }
  else {
    show(false);
    setMode("signin");
    const params = new URLSearchParams(location.search);
    if (params.has("invitation") || params.has("individualInvitation")) openAuth("signup");
    else if (pairClient(params)) openAuth("signin");
  }
}

async function afterLogin(fresh) {
  $("freshBanner").classList.toggle("hidden", !fresh);

  // Verify email, then the product.
  let me = await fetchMe();
  if (!me || !me.user) {
    show(false);
    setMode("signin");
    return;
  }
  if (!me.user.emailVerified) {
    meEmail = me.user.email || "";
    setAccessStage("verify");
    return;
  }
  if (!(await acceptPendingInvite())) {
    setAccessStage("approval");
    return;
  }
  me = await fetchMe();
  if (!me || !me.user) { show(false); return; }
  if (!me.user.approved) {
    setAccessStage("approval");
    return;
  }
  if (showPairing(me.user.email)) return;
  setAccessStage("app");
  $("operatorInvites").classList.toggle("hidden", !me.operator);
  await startWorkspace(me);
}

/** Which post-login shell is visible. */
function setAccessStage(stage) {
  $("verifyGate").classList.toggle("hidden", stage !== "verify");
  $("approvalGate").classList.toggle("hidden", stage !== "approval");
  $("pairGate").classList.toggle("hidden", stage !== "pair");
  $("appMain").classList.toggle("hidden", stage !== "app");
  document.body.classList.toggle("ws-mode", stage === "app");
}

function pairClient(params) {
  if (params.get("desktop") === "1") return {
    path: "/api/desktop/pair", port: Number(params.get("port")), title: "Connect this computer?", button: "Connect computer", device: "this computer",
    hint: "The Clocked app on this computer will sync its recorded time to this account and can open your timesheet signed in. Only continue if you started this from the app. To use another account, sign out first. You can revoke this computer later in Settings.",
  };
  if (params.get("iphone") === "1") return {
    path: "/api/mobile/pair", title: "Connect your iPhone?", button: "Connect iPhone", device: "this iPhone",
    hint: "The Clocked app on this iPhone will be able to clock in and out and see and edit phone sessions for this account. Only continue if you started this from the app. To use another account, sign out first. You can revoke this iPhone later in Settings.",
  };
  return null;
}
function showPairing(email) {
  const params = new URLSearchParams(location.search);
  const client = pairClient(params);
  if (!client) return false;
  const key = /^[A-Za-z0-9_-]{43}$/;
  const valid = key.test(params.get("state") || "") && key.test(params.get("challenge") || "")
    && (client.port === undefined || (Number.isInteger(client.port) && client.port >= 1024 && client.port <= 65535));
  $("pairTitle").textContent = client.title;
  $("pairHint").textContent = client.hint;
  $("connectDevice").textContent = client.button;
  $("pairAccount").textContent = email;
  $("connectDevice").disabled = !valid;
  $("pairMsg").textContent = valid ? "" : "This sign-in link is incomplete. Close this page and try again from the Clocked app.";
  $("pairMsg").className = valid ? "msg" : "msg err";
  $("pairReturn").classList.add("hidden");
  setAccessStage("pair");
  return true;
}
$("connectDevice").onclick = async () => {
  if ($("connectDevice").disabled) return;
  $("connectDevice").disabled = true;
  $("pairMsg").textContent = "Connecting...";
  $("pairMsg").className = "msg";
  const params = new URLSearchParams(location.search);
  const client = pairClient(params);
  let error = "Could not reach Clocked. Check your connection and try again.";
  try {
    const r = await api(client.path, { method: "POST", body: JSON.stringify({ state: params.get("state"), challenge: params.get("challenge"), port: client.port }) });
    const data = await r.json().catch(() => ({}));
    if (r.ok && data.url) {
      $("pairMsg").textContent = "Returning to the Clocked app...";
      $("pairMsg").className = "msg ok";
      $("pairReturn").href = data.url;
      $("pairReturn").classList.remove("hidden");
      location.href = data.url;
      return;
    }
    error = r.status === 409 ? "This account has reached its device limit. Revoke a device in Settings on the Clocked website, then try again."
      : r.status === 429 ? "Too many attempts. Try again in an hour."
      : r.status === 401 ? "Your session ended. Sign out, then sign in again."
      : "Could not connect " + client.device + ". Please try again.";
  } catch {}
  $("pairMsg").textContent = error;
  $("pairMsg").className = "msg err";
  $("connectDevice").disabled = false;
};

async function fetchMe() {
  const r = await api("/api/me");
  if (!r.ok) return null;
  return r.json();
}

if ($("resendVerifyGate")) {
  $("resendVerifyGate").onclick = async () => {
    const email = meEmail || ($("email") && $("email").value) || "";
    if (!email) {
      $("verifyGateMsg").textContent = "Missing account email — sign out and sign in again.";
      $("verifyGateMsg").className = "msg err";
      return;
    }
    // better-auth requires email in the body (optional callbackURL).
    const r = await api("/api/auth/send-verification-email", {
      method: "POST",
      body: JSON.stringify({ email: email, callbackURL: invitationCallbackURL() }),
    });
    const d = await r.json().catch(() => ({}));
    $("verifyGateMsg").textContent = r.ok
      ? "Verification email sent — check your inbox."
      : (d.message || d.error || "Could not send verification email.");
    $("verifyGateMsg").className = r.ok ? "msg ok" : "msg err";
  };
}

// ---- teams / organizations ----------------------------------------------
// A manager (org role owner/admin) sees the Team card: invite members and open
// any member's timesheet. Membership actions hit better-auth's own
// /api/auth/organization/* endpoints; hours reads hit our guarded /api/team/*.
let orgId = "", orgName = "", orgRole = "", meEmail = "", openMemberId = "", openMemberName = "";
let orgCap = 0, orgPlanKey = "", memberCount = 0;
let emailMode = "solo"; // "solo" | "manager" | "member" — who controls timesheet delivery
let canEditTimes = true; // false for team workers (non-managers)

function isManagerRoleC(role) {
  return String(role || "").split(",").some((r) => { const t = r.trim(); return t === "owner" || t === "admin"; });
}
function roleLabel(role) { return isManagerRoleC(role) ? "Manager" : "Worker"; }

let invitedOrganization = "", joinedOrganization = "";
async function acceptPendingInvite(acceptTeam = false) {
  const params = new URLSearchParams(location.search);
  const individual = params.get("individualInvitation");
  const inv = individual || params.get("invitation");
  $("invitationMsg").textContent = "";
  if (!acceptTeam) $("teamInvitationDetails").classList.add("hidden");
  $("dismissTeamInvitation").classList.toggle("hidden", !params.has("invitation"));
  $("retryInvitation").classList.remove("hidden");
  if (!inv) return true;
  let r;
  try {
    if (!individual && !acceptTeam) {
      const details = await api("/api/auth/organization/get-invitation?id=" + encodeURIComponent(inv));
      const invitation = await details.json().catch(() => ({}));
      if (!details.ok || invitation.status !== "pending" || typeof invitation.organizationName !== "string" || typeof invitation.role !== "string") {
        $("invitationMsg").textContent = invitation.message || "Could not load this invitation. Check you are signed in with the invited email address, or ask for a new invitation.";
        $("invitationMsg").className = "msg err";
        return false;
      }
      $("teamInvitationName").textContent = invitation.organizationName;
      invitedOrganization = invitation.organizationId || "";
      $("teamInvitationRole").textContent = roleLabel(invitation.role);
      $("teamInvitationDetails").classList.remove("hidden");
      $("retryInvitation").classList.add("hidden");
      return false;
    }
    r = await api(individual ? "/api/invitations/individual/accept" : "/api/auth/organization/accept-invitation", { method:"POST", body: JSON.stringify({ invitationId: inv }) });
  } catch {
    $("invitationMsg").textContent = "Could not reach clocked. Your invitation is still here. Check your connection and try again.";
    $("invitationMsg").className = "msg err";
    return false;
  }
  if (!r.ok) {
    const d = await r.json().catch(() => ({}));
    $("invitationMsg").textContent = d.message || "Could not accept this invitation. Check you are signed in with the invited email address, or ask for a new invitation.";
    $("invitationMsg").className = "msg err";
    return false;
  }
  const url = new URL(location.href);
  if (!individual) joinedOrganization = invitedOrganization;
  url.searchParams.delete(individual ? "individualInvitation" : "invitation");
  history.replaceState({}, "", url.pathname + url.search);
  return acceptPendingInvite();
}

$("retryInvitation").onclick = () => afterLogin(false);
$("acceptTeamInvitation").onclick = async () => {
  if ($("acceptTeamInvitation").disabled) return;
  $("acceptTeamInvitation").disabled = true;
  $("dismissTeamInvitation").disabled = true;
  try {
    if (await acceptPendingInvite(true)) await afterLogin(false);
  } finally {
    $("acceptTeamInvitation").disabled = false;
    $("dismissTeamInvitation").disabled = false;
  }
};
$("dismissTeamInvitation").onclick = async () => {
  if ($("dismissTeamInvitation").disabled) return;
  const url = new URL(location.href);
  url.searchParams.delete("invitation");
  history.replaceState({}, "", url.pathname + url.search);
  await afterLogin(false);
};
$("operatorInviteKind").onchange = () => {
  const manager = $("operatorInviteKind").value === "manager";
  $("operatorTeamField").classList.toggle("hidden", !manager);
  $("operatorInviteHint").textContent = manager
    ? "Create a separate team for this person. They will own that team and invite their workers. They will not join your team."
    : "Individuals manage their own timesheets and email delivery without a team. They can join a team later.";
  $("operatorLinkBox").classList.add("hidden");
  $("operatorInviteMsg").textContent = "";
};
$("sendOperatorInvite").onclick = async () => {
  const email = $("operatorInviteEmail").value.trim();
  const teamName = $("operatorTeamName").value.trim();
  const kind = $("operatorInviteKind").value;
  $("operatorLinkBox").classList.add("hidden");
  $("operatorInviteMsg").textContent = "";
  if (!email || (kind === "manager" && !teamName)) { $("operatorInviteMsg").textContent = kind === "manager" ? "Enter the manager's email and their team name." : "Enter an email address."; return; }
  $("sendOperatorInvite").disabled = true;
  try {
    const body = kind === "manager" ? { kind, email, teamName } : { kind, email };
    const r = await api("/api/admin/invite", { method: "POST", body: JSON.stringify(body) });
    const d = await r.json().catch(() => ({}));
    if (!r.ok) { $("operatorInviteMsg").textContent = d.error || "Could not create the invitation."; return; }
    $("operatorInviteLink").value = d.url;
    $("operatorLinkBox").classList.remove("hidden");
    $("operatorInviteMsg").textContent = d.emailSent ? "Invitation emailed. You can also copy the link below. It expires in 7 days." : "Invitation created, but the email could not be sent. Copy and share the link below. It expires in 7 days.";
  } catch {
    $("operatorInviteMsg").textContent = "Could not reach clocked. Check your connection before trying again.";
  } finally { $("sendOperatorInvite").disabled = false; }
};
$("copyOperatorInvite").onclick = async () => {
  await navigator.clipboard.writeText($("operatorInviteLink").value);
  $("operatorInviteMsg").textContent = "Invite link copied.";
};

let inactivityLoadVersion = 0;
function inactivityPath() { return "/api/team/inactivity?organizationId=" + encodeURIComponent(orgId); }
function syncInactivityFields() {
  $("inactivityFields").disabled = $("inactivityMode").disabled || $("inactivityMode").value !== "team";
  $("inactivityFields").classList.toggle("hidden", $("inactivityMode").value !== "team");
}
async function loadInactivityEditor() {
  const version = ++inactivityLoadVersion;
  $("inactivityMode").disabled = true; $("saveInactivity").disabled = true;
  syncInactivityFields();
  $("inactivityMsg").textContent = "Loading inactivity policy...";
  $("inactivityMsg").className = "msg";
  try {
    const response = await api(inactivityPath());
    const data = await response.json();
    if (version !== inactivityLoadVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not load inactivity policy.");
    $("inactivityMode").value = data.policy ? "team" : "personal";
    $("inactivityLimit").value = data.policy ? data.policy.timeout_secs / 60 : 15;
    $("inactivityWarning").value = data.policy ? data.policy.warning_secs / 60 : 2;
    $("inactivityMode").disabled = false; $("saveInactivity").disabled = false;
    $("inactivityMsg").textContent = "";
  } catch (error) {
    if (version !== inactivityLoadVersion) return;
    $("inactivityMsg").textContent = error.message || "Could not load inactivity policy.";
    $("inactivityMsg").className = "msg err";
  }
  syncInactivityFields();
}
$("inactivityMode").onchange = syncInactivityFields;
$("saveInactivity").onclick = async () => {
  if ($("saveInactivity").disabled || settingsScope !== "team" || !wsIsTeam() || !isManagerRoleC(orgRole)) return;
  const team = $("inactivityMode").value === "team";
  if (team && (!$("inactivityLimit").reportValidity() || !$("inactivityWarning").reportValidity())) return;
  const policy = team ? { timeout_secs: Number($("inactivityLimit").value) * 60, warning_secs: Number($("inactivityWarning").value) * 60 } : null;
  if (policy && policy.warning_secs >= policy.timeout_secs) {
    $("inactivityMsg").textContent = "The warning must be shorter than the inactivity limit.";
    $("inactivityMsg").className = "msg err"; return;
  }
  const path = inactivityPath();
  const version = inactivityLoadVersion;
  $("saveInactivity").disabled = true; $("inactivityMode").disabled = true; syncInactivityFields();
  $("inactivityMsg").textContent = "Saving...";
  try {
    const response = await api(path, { method: "POST", body: JSON.stringify({ policy }) });
    const data = await response.json();
    if (version !== inactivityLoadVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not save inactivity policy.");
    $("inactivityMsg").textContent = "Saved. Updated desktop apps apply this on their next sync.";
    $("inactivityMsg").className = "msg ok";
  } catch (error) {
    if (version !== inactivityLoadVersion) return;
    $("inactivityMsg").textContent = error.message || "Could not save inactivity policy.";
    $("inactivityMsg").className = "msg err";
  } finally {
    if (version === inactivityLoadVersion) {
      $("saveInactivity").disabled = false; $("inactivityMode").disabled = false; syncInactivityFields();
    }
  }
};

// Working hours have their own controls so report delivery changes cannot overwrite them.
let hoursLoadVersion = 0;
const HOURS_DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
HOURS_DAYS.forEach((day, i) => {
  const label = document.createElement("label"); label.className = "check";
  const input = document.createElement("input"); input.type = "checkbox"; input.value = String(i + 1);
  input.checked = i < 5;
  label.append(input, document.createTextNode(day)); $("hoursDays").appendChild(label);
});
function workingHoursPath() {
  return "/api/team/working-hours?organizationId=" + encodeURIComponent(orgId) +
    ($("hoursTarget").value ? "&userId=" + encodeURIComponent($("hoursTarget").value) : "");
}
function syncWorkingHoursFields() {
  $("hoursFields").disabled = $("hoursMode").disabled || $("hoursMode").value !== "scheduled";
  $("hoursFields").classList.toggle("hidden", $("hoursMode").value !== "scheduled");
}
async function loadWorkingHoursEditor() {
  const version = ++hoursLoadVersion;
  $("hoursMode").disabled = true; $("saveWorkingHours").disabled = true;
  syncWorkingHoursFields();
  $("workingHoursMsg").textContent = "Loading working hours...";
  $("workingHoursMsg").className = "msg";
  $("hoursMode").options[0].textContent = $("hoursTarget").value ? "Use team default" : "Use personal settings";
  try {
    const response = await api(workingHoursPath());
    const data = await response.json();
    if (version !== hoursLoadVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not load working hours.");
    const schedule = data.schedule;
    $("hoursMode").value = schedule ? schedule.mode : "inherit";
    $("hoursStart").value = schedule && schedule.mode === "scheduled" ? schedule.start : "09:00";
    $("hoursEnd").value = schedule && schedule.mode === "scheduled" ? schedule.end : "17:00";
    const days = schedule && schedule.mode === "scheduled" ? schedule.days : [1, 2, 3, 4, 5];
    $("hoursDays").querySelectorAll("input").forEach((input) => { input.checked = days.includes(Number(input.value)); });
    $("hoursTarget").disabled = false;
    $("hoursMode").disabled = false; $("saveWorkingHours").disabled = false;
    $("workingHoursMsg").textContent = "";
  } catch (error) {
    if (version !== hoursLoadVersion) return;
    $("workingHoursMsg").textContent = error.message || "Could not load working hours.";
    $("workingHoursMsg").className = "msg err";
  }
  syncWorkingHoursFields();
}
$("hoursTarget").onchange = loadWorkingHoursEditor;
$("hoursMode").onchange = syncWorkingHoursFields;
$("saveWorkingHours").onclick = async () => {
  if ($("saveWorkingHours").disabled || !wsIsTeam() || !isManagerRoleC(orgRole)) return;
  if (!$("dlgMember").open && (!$("dlgSettings").open || settingsScope !== "team")) return;
  const version = hoursLoadVersion;
  const mode = $("hoursMode").value;
  const schedule = mode === "inherit" ? null : mode === "disabled" ? { mode: "disabled" } : {
    mode: "scheduled", start: $("hoursStart").value, end: $("hoursEnd").value,
    days: Array.from($("hoursDays").querySelectorAll("input:checked"), (input) => Number(input.value))
  };
  const path = workingHoursPath();
  $("saveWorkingHours").disabled = true; $("hoursTarget").disabled = true;
  $("hoursMode").disabled = true; syncWorkingHoursFields();
  $("workingHoursMsg").textContent = "Saving..."; $("workingHoursMsg").className = "msg";
  try {
    const response = await api(path, { method: "POST", body: JSON.stringify({ schedule }) });
    const data = await response.json();
    if (version !== hoursLoadVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not save working hours.");
    $("workingHoursMsg").textContent = "Saved. Updated desktop apps apply this on their next sync, including startup, wake, or Sync now.";
    $("workingHoursMsg").className = "msg ok";
    await loadWorkingHoursSummary();
  } catch (error) {
    if (version !== hoursLoadVersion) return;
    $("workingHoursMsg").textContent = error.message || "Could not save working hours.";
    $("workingHoursMsg").className = "msg err";
  } finally {
    if (version !== hoursLoadVersion) return;
    $("saveWorkingHours").disabled = false; $("hoursTarget").disabled = false;
    $("hoursMode").disabled = false; syncWorkingHoursFields();
  }
};
async function loadWorkingHoursSummary() {
  const summary = $("workingHoursSummary");
  try {
    const response = await api("/api/working-hours");
    if (!response.ok) throw new Error("Could not load your working hours.");
    const data = await response.json();
    if (!data.schedule) {
      summary.textContent = "Your team has not set working hours. The app on your computer uses its own setting.";
    } else {
      const schedule = data.schedule;
      const hours = schedule.mode === "disabled" ? "After-hours prompt turned off" :
        schedule.days.map((day) => HOURS_DAYS[day - 1]).join(", ") + ", " + schedule.start + " to " + schedule.end;
      summary.textContent = "Managed by " + data.organizationName + (data.source === "member" ? " with an individual override. " : ". ") +
        hours + ". Uses your computer's local time. Updated desktop apps apply changes on their next sync. Your personal settings are kept for when this assignment ends.";
    }
  } catch (error) { summary.textContent = "Could not load your working hours. Your desktop keeps its last synced schedule."; }
}

// ---- per-device tokens (full secret is returned only when minted) ----
let fullToken = "", fullTokenId = "";
function setTokenView(d) {
  fullToken = d.token || ""; fullTokenId = fullToken ? d.id || "" : "";
  $("copyToken").disabled = !fullToken;
  if (fullToken) {
    $("token").textContent = fullToken;
    $("token").classList.add("reveal");
  }
  $("tokenReveal").classList.toggle("hidden", !fullToken);
}
function renderTokenList(tokens) {
  const list = $("tokenList");
  list.replaceChildren();
  if (!tokens || !tokens.length) {
    const empty = document.createElement("div");
    empty.className = "muted";
    empty.style.padding = "12px 0";
    empty.style.fontSize = "13px";
    empty.textContent = "No devices yet.";
    list.appendChild(empty);
    return;
  }
  for (const item of tokens) {
    const row = document.createElement("div");
    row.className = "token-row";
    const main = document.createElement("div");
    main.className = "token-row-main";
    const name = document.createElement("div");
    name.className = "token-row-name";
    name.textContent = item.name || "Device";
    const meta = document.createElement("div");
    meta.className = "token-row-meta";
    meta.textContent = (item.connected === false ? "Waiting for its first sync" : item.lastSync ? "Last synced " + new Date(item.lastSync).toLocaleString([], { dateStyle: "medium", timeStyle: "short" }) : "Connected") + ", added " + new Date(item.createdAt).toLocaleDateString();
    const revoke = document.createElement("button");
    revoke.className = "ghost del revoke-token";
    revoke.type = "button";
    revoke.dataset.tokenId = item.id;
    revoke.textContent = "Disconnect";
    revoke.setAttribute("aria-label", "Disconnect " + name.textContent);
    main.append(name, meta);
    row.append(main, revoke);
    list.appendChild(row);
  }
}
async function loadTokenList() {
  const r = await api("/api/tokens");
  if (r.ok) {
    const d = await r.json();
    renderTokenList(d.tokens || []);
  }
}
async function loadToken() {
  setTokenView({});
  const r = await api("/api/tokens");
  if (r.status === 403) {
    $("verifyBanner").classList.remove("hidden");
    return;
  }
  $("verifyBanner").classList.add("hidden");
  if (r.ok) renderTokenList((await r.json()).tokens || []);
}
const resendBtn = $("resendVerify");
if (resendBtn) resendBtn.onclick = async () => {
  const email = meEmail || "";
  if (!email) {
    $("tokenMsg").textContent = "Missing account email — sign out and sign in again.";
    $("tokenMsg").className = "msg err";
    return;
  }
  const r = await api("/api/auth/send-verification-email", {
    method: "POST",
    body: JSON.stringify({ email, callbackURL: invitationCallbackURL() }),
  });
  const d = await r.json().catch(() => ({}));
  $("tokenMsg").textContent = r.ok
    ? "Verification email sent — check your inbox."
    : (d.message || d.error || "Could not send verification email.");
  $("tokenMsg").className = r.ok ? "msg ok" : "msg err";
};
$("copyToken").onclick = async () => {
  if (!fullToken) {
    $("tokenMsg").textContent = "Create a token first.";
    $("tokenMsg").className = "msg";
    return;
  }
  try { await navigator.clipboard.writeText(fullToken); $("tokenMsg").textContent = "Copied to clipboard."; $("tokenMsg").className = "msg ok"; }
  catch { $("tokenMsg").textContent = "Select the token and copy manually."; $("tokenMsg").className = "msg err"; }
};
$("mintToken").onclick = async () => {
  const name = $("tokenName").value.trim();
  if (!name) {
    $("tokenMsg").textContent = "Name the device first.";
    $("tokenMsg").className = "msg err";
    return;
  }
  $("mintToken").disabled = true;
  const r = await api("/api/tokens", { method:"POST", body:JSON.stringify({ name }) });
  $("mintToken").disabled = false;
  const d = await r.json().catch(() => ({}));
  if (!r.ok) {
    $("tokenMsg").textContent = d.error || "Could not create a token.";
    $("tokenMsg").className = "msg err";
    return;
  }
  $("tokenName").value = "";
  setTokenView(d);
  $("tokenMsg").textContent = "Token created. Paste it into that device's settings.";
  $("tokenMsg").className = "msg ok";
  await loadTokenList();
};
let revokeArmedId = "";
$("tokenList").onclick = async (event) => {
  const button = event.target.closest("button.revoke-token");
  if (!button) return;
  const id = button.dataset.tokenId || "";
  if (!id) return;
  if (revokeArmedId !== id) {
    revokeArmedId = id;
    const label = button.getAttribute("aria-label"), note = "This device will stop syncing until it signs in again. Select Confirm to disconnect it.";
    button.textContent = "Confirm";
    button.setAttribute("aria-label", label.replace("Disconnect", "Confirm disconnecting"));
    $("tokenMsg").textContent = note;
    $("tokenMsg").className = "msg";
    setTimeout(() => {
      if (revokeArmedId === id) revokeArmedId = "";
      if (button.isConnected) { button.textContent = "Disconnect"; button.setAttribute("aria-label", label); }
      if ($("tokenMsg").textContent === note) $("tokenMsg").textContent = "";
    }, 6000);
    return;
  }
  revokeArmedId = "";
  button.disabled = true;
  const r = await api("/api/tokens/" + encodeURIComponent(id), { method:"DELETE" });
  const d = await r.json().catch(() => ({}));
  if (!r.ok) {
    button.disabled = false;
    button.textContent = "Disconnect";
    $("tokenMsg").textContent = d.error || "Could not disconnect that device.";
    $("tokenMsg").className = "msg err";
    return;
  }
  if (fullTokenId === id) setTokenView({});
  $("tokenMsg").textContent = "Device disconnected.";
  $("tokenMsg").className = "msg ok";
  await loadTokenList();
};

const exportBtn = $("exportData");
if (exportBtn) exportBtn.onclick = async () => {
  const msg = $("privacyMsg");
  if (msg) { msg.textContent = "Preparing export…"; msg.className = "msg"; }
  const r = await api("/api/export");
  if (!r.ok) {
    const d = await r.json().catch(() => ({}));
    if (msg) { msg.textContent = d.error || "Export failed."; msg.className = "msg err"; }
    return;
  }
  const blob = await r.blob();
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = "clocked-export.json";
  a.click();
  URL.revokeObjectURL(a.href);
  if (msg) { msg.textContent = "Download started."; msg.className = "msg ok"; }
};

let deleteArmed = false;
const deleteBtn = $("deleteData");
if (deleteBtn) deleteBtn.onclick = async () => {
  const msg = $("privacyMsg");
  if (!deleteArmed) {
    deleteArmed = true;
    deleteBtn.textContent = "Confirm delete";
    if (msg) {
      msg.textContent = "This erases your hours, personal projects and project assignments from the cloud and disconnects your devices. Hours stored on your computers stay there. Select Confirm delete to continue.";
      msg.className = "msg";
    }
    setTimeout(() => {
      if (!deleteArmed) return;
      deleteArmed = false;
      deleteBtn.textContent = "Delete cloud data";
      if (msg) msg.textContent = "";
    }, 8000);
    return;
  }
  deleteArmed = false;
  deleteBtn.textContent = "Delete cloud data";
  deleteBtn.disabled = true;
  const r = await api("/api/account/delete", {
    method: "POST",
    body: JSON.stringify({ confirm: "DELETE" }),
  });
  deleteBtn.disabled = false;
  if (r.ok) {
    if (msg) {
      msg.textContent = "Cloud data deleted. Sign in again from the desktop app to sync.";
      msg.className = "msg ok";
    }
    setTokenView({ token: null, prefix: null, exists: false, created: false });
    renderTokenList([]);
    fullToken = "";
  } else {
    const d = await r.json().catch(() => ({}));
    if (msg) { msg.textContent = d.error || "Delete failed."; msg.className = "msg err"; }
  }
};

// ---- recipients ----
function addRecipientRow(value) {
  const row = document.createElement("div");
  row.className = "recipient";
  const input = document.createElement("input");
  input.type = "email"; input.placeholder = "you@example.com"; input.value = value || "";
  input.setAttribute("aria-label", "Timesheet recipient email");
  const del = document.createElement("button");
  del.type = "button"; del.className = "ghost del"; del.textContent = "×"; del.title = "Remove";
  del.onclick = () => { row.remove(); if (!$("recipients").children.length) addRecipientRow(""); };
  row.appendChild(input); row.appendChild(del);
  $("recipients").appendChild(row);
}
function renderRecipients(list) {
  $("recipients").innerHTML = "";
  const arr = (list && list.length) ? list : [""];
  arr.forEach(addRecipientRow);
}
function recipientValues() {
  return [...$("recipients").querySelectorAll("input")].map((i) => i.value.trim()).filter(Boolean);
}
// ---- auto-send schedule ----
function ordinal(n) { const v = n % 100; return n + (["th","st","nd","rd"][(v > 3 && v < 21) ? 0 : (n % 10 < 4 ? n % 10 : 0)]); }
const sendWeekdays = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
function fillSendDays(selected) {
  const frequency = $("sendFrequency").value;
  const weekly = frequency === "weekly" || frequency === "biweekly";
  $("sendDayField").hidden = frequency === "semimonthly";
  $("sendStartField").hidden = frequency !== "biweekly";
  const sel = $("sendDay");
  sel.replaceChildren();
  if (weekly) sendWeekdays.forEach((name, i) => sel.add(new Option(name, String(i + 1))));
  else {
    for (let d = 1; d <= 28; d++) sel.add(new Option(ordinal(d), String(d)));
    sel.add(new Option("last day", "99"));
  }
  sel.value = String(selected || 1);
  $("sendDayLabel").textContent = weekly ? "Day of week" : "Day of month";
  sel.setAttribute("aria-label", weekly ? "Day of week" : "Day of month");
  $("sendPeriodHint").textContent = frequency === "semimonthly"
    ? "On the 16th, get the 1st–15th. On the 1st, get the 16th through the end of the previous month."
    : frequency === "biweekly" ? "Every other " + sendWeekdays[Number(sel.value) - 1] + ", covering the previous 14 days."
    : weekly
    ? "Weekly emails cover the seven completed days before delivery."
    : "Monthly emails cover the previous calendar month.";
}
function updateSendPreview() {
  const preview = $("sendPreview");
  preview.textContent = "";
  const frequency = $("sendFrequency").value;
  const day = Number($("sendDay").value), time = $("sendTime").value;
  const timezone = $("sendTimezone").value.trim(), startDate = $("sendStartDate").value;
  if (!$("autoSend").checked || !time || !timezone || (frequency === "biweekly" && !startDate)) return;
  let now;
  try { now = wsModel.zonedParts(new Date().toISOString(), timezone); }
  catch { preview.textContent = "Choose a valid timezone to preview delivery."; return; }
  const next = wsModel.nextSend({ frequency, day, time, startDate }, now);
  if (!next) return;
  const range = wsModel.deliveryRange(next.date, frequency);
  const dates = new Intl.DateTimeFormat("en-US", { timeZone: "UTC", month: "short", day: "numeric", year: "numeric" });
  preview.textContent = "Next email · " + wsModel.dayLabel(next.date) + ", " + next.date.slice(0,4) + " at " + time + " (" + timezone + ")" +
    String.fromCharCode(10) + "Covers " + dates.formatRange(new Date(range.start), new Date(range.end));
}
function alignSendStart() {
  if ($("sendFrequency").value === "biweekly") {
    let date = $("sendStartDate").value;
    if (!date) {
      try { date = wsModel.zonedParts(new Date().toISOString(), $("sendTimezone").value.trim()).date; }
      catch { date = new Date().toISOString().slice(0, 10); }
    }
    const day = Number($("sendDay").value);
    $("sendStartDate").value = wsModel.addDays(date, (day - new Date(date).getUTCDay() + 7) % 7);
    fillSendDays(day);
  }
  updateSendPreview();
}
$("sendFrequency").onchange = () => {
  const day = Number($("sendDay").value);
  const frequency = $("sendFrequency").value;
  const keepWeekday = $("sendDay").options.length === 7 && (frequency === "weekly" || frequency === "biweekly");
  fillSendDays(keepWeekday ? day : 1);
  alignSendStart();
};
$("sendDay").onchange = alignSendStart;
$("sendStartDate").oninput = () => {
  if ($("sendStartDate").value) fillSendDays(new Date($("sendStartDate").value).getUTCDay() || 7);
  updateSendPreview();
};
$("sendTime").oninput = $("sendTimezone").oninput = updateSendPreview;
setInterval(() => { if ($("sendDayWrap").getClientRects().length) updateSendPreview(); }, 60000);
function fillTimeZones() {
  const list = $("sendTimezones");
  if (list.children.length) return;
  let zones = ["UTC"];
  try {
    if (typeof Intl.supportedValuesOf === "function") zones = zones.concat(Intl.supportedValuesOf("timeZone"));
  } catch (e) {}
  if (zones.length === 1) zones = zones.concat([
    "America/Los_Angeles", "America/Denver", "America/Chicago", "America/New_York",
    "Europe/London", "Europe/Paris", "Asia/Jerusalem", "Asia/Kolkata", "Asia/Tokyo", "Australia/Sydney"
  ]);
  zones.forEach((z) => list.appendChild(new Option(z, z)));
}
function syncSendDayState() {
  const on = $("autoSend").checked;
  $("sendFrequency").disabled = !on;
  $("sendDay").disabled = !on;
  $("sendStartDate").disabled = !on;
  $("sendPeriodHint").hidden = !on;
  updateSendPreview();
  $("sendTime").disabled = !on;
  $("sendTimezone").disabled = !on;
  $("sendDayWrap").classList.toggle("off", !on);
}
$("autoSend").onchange = syncSendDayState;

let emailSettingsContext = null;
let emailLoadVersion = 0;
async function loadEmailSettings(context) {
  const version = ++emailLoadVersion;
  emailSettingsContext = null; $("saveEmail").disabled = true;
  fillSendDays(); fillTimeZones();
  try {
    const response = await api(context.path);
    const data = await response.json();
    if (version !== emailLoadVersion) return;
    if (!response.ok) throw new Error(data.error || "Could not load delivery settings.");
    const editable = context.kind === "team" || !data.managed;
    emailSettingsContext = editable ? context : null;
    $("emailEdit").classList.toggle("hidden", !editable);
    $("emailReadonly").classList.toggle("hidden", editable);
    if (editable) {
      $("teamReportFormatField").hidden = context.kind !== "team" || orgPlanKey === "single";
      $("teamReportFormat").value = data.reportFormat || "per-member";
      renderRecipients(data.recipients.length ? data.recipients : (data.defaultRecipients || []));
      setSchedule(data.sendDay, data.sendTime, data.sendTimezone, data.sendFrequency, data.sendStartDate);
      $("saveEmail").disabled = false;
    } else renderEmailReadonly(data.recipients || [], data.sendDay, data.sendTime, data.sendTimezone, data.sendFrequency);
  } catch (error) {
    if (version !== emailLoadVersion) return;
    $("emailReadonly").textContent = error.message || "Could not load delivery settings.";
  }
}

function setSchedule(day, time, timezone, frequency, startDate) {
  $("sendStartDate").value = startDate || "";
  $("sendFrequency").value = frequency || "monthly";
  day = Number(day);
  fillSendDays(day || (startDate ? new Date(startDate).getUTCDay() || 7 : 1));
  $("autoSend").checked = day !== 0;

  $("sendTime").value = time || "06:00";
  $("sendTimezone").value = timezone || "UTC";
  syncSendDayState();
}

function renderEmailReadonly(recipients, sendDay, sendTime, sendTimezone, frequency) {
  const day = Number(sendDay);
  const when = day === 0
    ? "not emailed automatically"
    : (frequency === "semimonthly" ? "emailed on the 1st and 16th" : frequency === "biweekly" ? "emailed every other " + sendWeekdays[day - 1] : frequency === "weekly" ? "emailed every " + sendWeekdays[day - 1] : day === 99 ? "emailed on the last day of each month" : "emailed on the " + ordinal(day) + " of each month") +
      " at " + pvEsc(sendTime || "06:00") + " (" + pvEsc(sendTimezone || "UTC") + ")";
  const who = (recipients && recipients.length) ? recipients.map(pvEsc).join(", ") : "your manager";
  $("emailReadonly").innerHTML = "<p class='muted' style='font-size:13.5px;margin:0;line-height:1.6'>Your timesheet is " + when + " to <b style='color:var(--fg)'>" + who + "</b> — set by your team manager.</p>";
}

$("signout").onclick = async () => {
  try {
    await api("/api/auth/sign-out", {
      method: "POST",
      body: JSON.stringify({}),
      headers: { "content-type": "application/json" },
    });
  } catch (e) { /* still clear UI */ }
  // Reset client state, then full reload so no cached session UI sticks around.
  show(false);
  setMode("signin");
  orgId = ""; orgName = ""; orgRole = ""; meEmail = "";
  orgPlanKey = ""; canEditTimes = true; emailMode = "solo";
  window.location.assign(invitationCallbackURL());
};
$("addRecipient").onclick = () => { addRecipientRow(""); $("recipients").lastElementChild.querySelector("input").focus(); };

$("saveEmail").onclick = async () => {
  const context = emailSettingsContext, version = emailLoadVersion;
  if (!context || $("saveEmail").disabled) return;
  const recipients = recipientValues();
  $("emailMsg").textContent = ""; $("emailMsg").className = "msg";
  if (!recipients.length) { $("emailMsg").textContent = "Add at least one recipient."; $("emailMsg").className = "msg err"; return; }
  const sendDay = $("autoSend").checked ? Number($("sendDay").value) : 0;
  const sendFrequency = $("sendFrequency").value;
  const sendTime = $("sendTime").value;
  const sendTimezone = $("sendTimezone").value.trim();
  if ($("autoSend").checked && (!sendTime || !sendTimezone)) {
    $("emailMsg").textContent = "Choose a time and timezone."; $("emailMsg").className = "msg err"; return;
  }
  $("saveEmail").disabled = true;
  try {
    const response = await api(context.path, { method:"POST", body: JSON.stringify({ recipients, sendDay, sendTime, sendTimezone, sendFrequency,
      ...(sendFrequency === "biweekly" ? { sendStartDate: $("sendStartDate").value } : {}),
      ...(context.kind === "team" && orgPlanKey !== "single" ? { reportFormat: $("teamReportFormat").value } : {}) }) });
    const data = await response.json();
    if (version !== emailLoadVersion) return;
    if (!response.ok) throw new Error(data.error || "Save failed.");
    $("emailMsg").textContent = "Saved."; $("emailMsg").className = "msg ok";
  } catch (error) {
    if (version !== emailLoadVersion) return;
    $("emailMsg").textContent = error.message || "Save failed."; $("emailMsg").className = "msg err";
  } finally { if (version === emailLoadVersion) $("saveEmail").disabled = false; }
};

// ---- CSV preview ----
function pvParseLine(line) {
  const out = []; let cur = ""; let q = false;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (q) { if (c === '"') { if (line[i+1] === '"') { cur += '"'; i++; } else q = false; } else cur += c; }
    else if (c === '"') q = true;
    else if (c === ",") { out.push(cur); cur = ""; }
    else cur += c;
  }
  out.push(cur);
  return out;
}
function pvEsc(s) { return String(s).replace(/[&<>]/g, (c) => c === "&" ? "&amp;" : c === "<" ? "&lt;" : "&gt;"); }
${WORKSPACE_SCRIPT}

init().catch((error) => {
  console.error(error);
  if (!document.documentElement.classList.contains("was-in") && !$("landingView").classList.contains("hidden")) return;
  // Someone who was signed in gets a way to retry rather than an endless wait.
  document.documentElement.classList.add("was-in");
  $("app").classList.add("hidden");
  $("booting").innerHTML = "Could not reach clocked. Check your connection. <button type='button'>Try again</button>";
  $("booting").querySelector("button").onclick = () => location.reload();
});
</script>
</body>
</html>`;

export function dashboardResponse(): Response {
  return new Response(HTML, {
    status: 200,
    headers: { "content-type": "text/html; charset=utf-8" },
  });
}
