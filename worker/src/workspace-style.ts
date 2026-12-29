// Signed-in workspace styles, scoped under .ws so the landing page keeps its own look.
export const WORKSPACE_STYLE = /* css */ `
  html:has(body.ws-mode), body.ws-mode, .ws, .ws * { scrollbar-width:thin; scrollbar-color:#474747 transparent; }
  body.ws-mode { --bg:#0d0d0d; --panel:#171717; --panel2:#131313; --border:#2b2b2b; --fg:#ededed; --muted:#a8a8a8; background:var(--bg); color-scheme:dark; }
  body.ws-mode::before { display:none; }
  body.ws-mode #topbar, body.ws-mode .ruler { display:none; }
  body.ws-mode .wrap { max-width:none; padding:0; }
  .ws { --wsmuted:#a8a8a8; position:relative; border:0; background:var(--bg); font-size:15px; line-height:1.45; min-height:100dvh; }
  .ws::before { display:none; }
  .ws.hidden, .ws .hidden { display:none !important; }
  .ws h1, .ws h2, .ws h3, .ws p { margin:0; }
  .ws h1 { font-size:26px; font-weight:500; letter-spacing:-.8px; }
  .ws h2 { font-size:19px; font-weight:500; letter-spacing:-.4px; }
  .ws h3 { font-size:15px; font-weight:500; }
  .ws small { font-size:13px; color:var(--wsmuted); }
  .ws a { color:var(--amber); text-underline-offset:3px; }
  .ws .mono { font-family:var(--mono); font-variant-numeric:tabular-nums; }
  .ws .ok { color:var(--ok); font-weight:500; }
  .ws .count, .ws .of { color:var(--wsmuted); font-size:15px; font-weight:400; letter-spacing:0; }
  .ws .count { margin-left:10px; }
  .ws label { display:block; text-transform:none; letter-spacing:0; font-size:13px; color:var(--wsmuted); margin:0; }
  .ws button, .ws a.btn { display:inline-flex; align-items:center; justify-content:center; gap:8px; min-height:40px; border:1px solid #3a3a3a; background:transparent;
    color:var(--fg); border-radius:8px; padding:8px 14px; font:inherit; font-weight:500; font-size:14px; box-shadow:none; transform:none; cursor:pointer; white-space:nowrap; text-decoration:none; }
  .ws button:hover, .ws a.btn:hover { background:rgba(255,255,255,.05); border-color:#5a5a5a; transform:none; box-shadow:none; }
  .ws button:disabled { cursor:default; opacity:.4; background:none; }
  .ws button[hidden] { display:none; }
  .ws button.primary, .ws a.btn.primary { background:var(--fg); color:var(--bg); border-color:transparent; font-weight:600; }
  .ws button.primary:hover, .ws a.btn.primary:hover { background:#fff; }
  .ws button.danger { color:var(--err); border-color:rgba(255,112,112,.35); }
  .ws .text-button { border:0; min-height:32px; padding:4px 0; color:var(--fg); font-size:14px; background:none; text-decoration:underline; text-decoration-color:#666; text-underline-offset:4px; }
  .ws .text-button:hover { background:none; color:var(--amber); text-decoration-color:currentColor; }
  .ws input, .ws select, .ws textarea { border:1px solid #3a3a3a; border-radius:8px; background-color:var(--panel); color:var(--fg); padding:9px 12px; min-height:40px; font:inherit; font-size:14px; min-width:0; color-scheme:dark; }
  .ws select { cursor:pointer; width:auto; max-width:100%; }
  .ws input:focus, .ws select:focus { outline:none; border-color:var(--amber); box-shadow:0 0 0 3px rgba(242,169,80,.16); }
  .ws :focus-visible { outline:2px solid var(--amber); outline-offset:2px; }
  .ws-main:focus-visible, #wsRosterBody:focus-visible, #wsUntracked:focus-visible { outline:none; }
  .ws .sr-only { position:absolute; width:1px; height:1px; overflow:hidden; clip:rect(0,0,0,0); white-space:nowrap; }
  .ws .icon { width:18px; height:18px; flex:none; }

  .ws-header, .ws-nav, #workBar, .ws-main { width:100%; max-width:1080px; margin-inline:auto; padding-inline:24px; }
  .ws-header { display:flex; align-items:center; gap:18px; padding-block:14px; }
  .ws-brand { display:flex; align-items:center; gap:10px; min-width:0; }
  .ws-brand .logo { width:27px; height:27px; border-width:1.5px; background:none; box-shadow:none; flex:none; }
  .ws-brand .logo::after { animation:none; transform:rotate(35deg); height:9px; }
  .ws-brand .logo::before { height:6px; }
  .ws-brand .wordmark { font-size:20px; }
  .ws-name { color:var(--wsmuted); font-size:14px; padding-left:16px; margin-left:6px; border-left:1px solid var(--border); white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }
  .ws-team-switch { min-width:0; max-width:280px; }
  .ws .ws-team-switch select { width:100%; text-overflow:ellipsis; }
  .ws-actions { display:flex; align-items:center; gap:16px; margin-left:auto; }
  .ws-actions .text-button { gap:7px; text-decoration:none; color:var(--wsmuted); }
  .ws .ws-avatar { width:38px; height:38px; min-height:38px; padding:0; border-radius:50%; font:13px var(--mono); color:var(--amber); background:rgba(242,169,80,.06); }
  .ws-nav { display:flex; gap:26px; position:relative; }
  .ws-nav::after { content:""; position:absolute; bottom:0; left:50%; width:100vw; margin-left:-50vw; border-bottom:1px solid var(--border); }
  .ws { overflow-x:clip; }
  .ws .ws-nav button { border:0; border-radius:0; padding:12px 0; min-height:46px; background:none; color:var(--wsmuted); font-size:15px; }
  .ws .ws-nav button:hover { background:none; color:var(--fg); }
  .ws .ws-nav button[aria-current=page] { color:var(--fg); box-shadow:inset 0 -2px var(--amber); }
  .ws .ws-year-link { margin-left:auto; display:flex; align-items:center; min-height:46px; font-size:15px; font-weight:500; text-decoration:none; white-space:nowrap; }
  .ws .ws-year-link:hover { text-decoration:underline; }
  .ws-main { padding-block:30px 64px; min-height:360px; }
  #workBar { display:flex; justify-content:space-between; align-items:center; gap:8px 20px; flex-wrap:wrap; padding-block:12px 0; font-size:14px; color:var(--wsmuted); }
  #workBar strong { color:var(--fg); font-weight:500; }
  #workBar .text-button { margin-left:8px; }
  #workBar label { display:flex; align-items:center; gap:10px; }
  #workFilterLabel[hidden] { display:none; }
  #workBar select { max-width:220px; }
  #workHistory { border-top:1px solid var(--border); margin-top:18px; padding-top:16px; }
  #workHistory summary { cursor:pointer; font-weight:500; }
  #dlgWork .sub, #workMove label { margin-top:12px; line-height:1.5; }

  .ws-title { display:flex; align-items:center; justify-content:space-between; gap:12px 16px; margin-bottom:18px; flex-wrap:wrap; }
  .ws-title-actions, .ws-actions-end { display:flex; gap:10px; flex-wrap:wrap; align-items:center; }
  .ws-toolbar { display:flex; align-items:center; gap:12px 16px; margin-bottom:22px; flex-wrap:wrap; }
  .ws-toolbar > .ws-search, .ws-toolbar > [data-action=duty] { margin-left:auto; }
  .ws-search { width:220px; }
  .ws-monthnav { display:flex; align-items:center; gap:6px; min-width:0; }
  .ws-monthnav > button:not(.text-button), .ws .ws-step { width:40px; padding:0; }
  .ws-monthnav .text-button { margin-left:10px; }
  .ws-month { font-weight:500; }

  .ws-figures { display:grid; grid-template-columns:repeat(auto-fit,minmax(150px,1fr)); border-block:1px solid var(--border); margin-bottom:18px; }
  .ws-figure { padding:18px 20px; border-left:1px solid var(--border); min-width:0; }
  .ws-figure:first-child { border-left:0; padding-left:0; }
  .ws-figure > span:first-child { display:block; font-size:14px; color:var(--wsmuted); }
  .ws-figure strong { display:block; font-size:27px; font-weight:400; letter-spacing:-1px; margin:4px 0 3px; white-space:nowrap; }
  .ws-figure.warn strong { color:var(--amber); }
  .ws .ws-figure strong .text-button { min-height:0; padding:0; margin-left:14px; font-family:"Space Grotesk",sans-serif; letter-spacing:0; vertical-align:3px; }
  .ws-line { display:flex; align-items:baseline; justify-content:space-between; gap:4px 20px; flex-wrap:wrap; margin-bottom:24px; font-size:14px; color:var(--wsmuted); }
  .ws-line p { max-width:75ch; overflow-wrap:anywhere; }
  .ws-line b:not(.ok) { color:var(--fg); font-weight:500; }
  .ws-setup { border:1px solid var(--border); border-radius:12px; padding:24px; margin-bottom:24px; background:var(--panel); }
  .ws-setup > p { color:var(--wsmuted); margin-top:6px; max-width:60ch; }
  .ws-setup ol { list-style:none; counter-reset:step; margin:14px 0 0; padding:0; }
  .ws-setup li { counter-increment:step; display:flex; align-items:center; gap:16px; padding:16px 0; border-top:1px solid var(--border); }
  .ws-setup li::before { content:counter(step); flex:none; width:28px; height:28px; display:grid; place-items:center; border:1px solid #4a4a4a; border-radius:50%; font:14px var(--mono); color:var(--wsmuted); }
  .ws-setup li.done::before { content:"\\2713"; border-color:var(--ok); color:var(--ok); }
  .ws-setup li.done strong { color:var(--wsmuted); font-weight:400; }
  .ws-setup li > div { flex:1; min-width:0; }
  .ws-setup li p { color:var(--wsmuted); font-size:14px; margin-top:2px; }
  .ws-setup strong { font-weight:500; }

  .ws-week { border-top:1px solid var(--border); }
  .ws-week:last-child { border-bottom:1px solid var(--border); }
  .ws-week > summary { list-style:none; display:flex; align-items:center; justify-content:space-between; gap:12px; min-height:52px; cursor:pointer; font-weight:500; }
  .ws-week > summary::-webkit-details-marker { display:none; }
  .ws-week > summary small { margin-left:12px; font-weight:400; }
  .ws-week > summary > .mono { white-space:nowrap; display:flex; align-items:center; gap:10px; font-weight:400; font-size:16px; }
  .ws-week-chevron { display:inline-flex; color:var(--wsmuted); }
  .ws-week[open] .ws-week-chevron { transform:rotate(90deg); }
  .ws-week-days { padding-bottom:12px; }
  .ws button.ws-ledger-day { display:grid; grid-template-columns:96px 124px minmax(60px,1fr) minmax(0,190px) 74px; justify-content:stretch; gap:16px; min-height:44px; padding:6px 10px; margin:0 -10px; width:calc(100% + 20px); border:0; border-radius:8px; text-align:left; font-weight:400; font-size:14px; background:none; white-space:normal; }
  .ws button.ws-ledger-day:hover { background:rgba(255,255,255,.05); }
  .ws button.ws-ledger-day:focus-visible { outline-offset:-2px; }
  .ws-date-stamp { color:var(--wsmuted); white-space:nowrap; }
  .ws-date-stamp b { color:var(--fg); font-weight:500; display:inline-block; min-width:34px; }
  .ws-day-span { font-size:14px; white-space:nowrap; }
  .ws-session-track { position:relative; height:8px; background:#242424; border-radius:2px; overflow:hidden; }
  .ws-session-mark { position:absolute; height:100%; background:#c99a50; border-radius:1px; }
  .ws-day-breaks { font-size:13px; color:var(--wsmuted); text-align:right; }
  .ws-day-breaks.warn { color:var(--amber); }
  .ws-day-amount { text-align:right; font-size:15px; white-space:nowrap; }
  .ws-ledger-day.blank, .ws .blank .ws-date-stamp b { color:var(--wsmuted); }
  .ws-blank { grid-column:2 / -1; color:var(--wsmuted); }
  .ws .has-duty button.ws-ledger-day { grid-template-columns:96px 56px 124px minmax(60px,1fr) minmax(0,190px) 74px; }
  .has-duty .ws-day-span { grid-column:3; }
  .has-duty .ws-blank { grid-column:3 / -1; }
  .ws-duty-tag { justify-self:start; padding:1px 7px; border:1px solid #4a4a4a; border-radius:5px; color:var(--wsmuted); font-size:12px; line-height:18px; white-space:nowrap; }
  .ws-blank small { margin-left:12px; }

  .ws-person-ledger { border-top:1px solid var(--border); }
  .ws-person-ledger:last-child { border-bottom:1px solid var(--border); }
  .ws button.ws-person-toggle { display:flex; justify-content:flex-start; gap:16px; width:calc(100% + 20px); margin:0 -10px; min-height:68px; border:0; padding:10px; text-align:left; background:none; white-space:normal; font-weight:400; }
  .ws button.ws-person-toggle:hover { background:rgba(255,255,255,.04); }
  .ws button.ws-person-toggle:focus-visible { outline-offset:-2px; }
  .ws-person-toggle > .icon { color:var(--wsmuted); }
  .ws-person-toggle[aria-expanded=true] > .icon { transform:rotate(90deg); }
  .ws-person-initials { width:38px; height:38px; border:1px solid #414141; border-radius:50%; display:grid; place-items:center; font:13px var(--mono); color:var(--wsmuted); flex:none; }
  .ws-person-name { flex:1; min-width:0; font-size:15px; font-weight:500; overflow-wrap:anywhere; }
  .ws-person-name small { display:block; font-weight:400; margin-top:2px; }
  .ws-person-status { flex:0 1 190px; font-size:13px; color:var(--wsmuted); }
  .ws-person-status.warn { color:var(--amber); }
  .ws-person-status.ok::before { content:""; display:inline-block; width:7px; height:7px; border-radius:50%; background:var(--ok); margin-right:8px; vertical-align:1px; }
  .ws-person-pulse { display:flex; gap:2px; align-items:center; }
  .ws-person-pulse i { display:block; width:4px; height:18px; border-radius:1px; }
  .ws-person-time, .ws-person-overtime { flex:0 0 84px; text-align:right; font-size:16px; white-space:nowrap; }
  .ws-person-overtime small, .ws-total-hours small { display:block; font:13px "Space Grotesk",sans-serif; }
  .ws-total-hours { display:flex; gap:24px; text-align:right; padding-right:34px; }
  .ws-total-hours strong { font-size:17px; font-weight:500; }
  .ws-ledger-team-total { display:flex; justify-content:space-between; align-items:center; padding:16px 0; }
  .ws-ledger-team-total:empty { display:none; }
  .ws-member-ledger { padding:4px 0 22px 54px; }
  .ws-detail-actions { display:flex; gap:10px; flex-wrap:wrap; margin-bottom:16px; }
  .ws-roster-section-head { display:flex; align-items:center; justify-content:space-between; gap:12px; flex-wrap:wrap; }
  .ws .ws-roster-heading { font-size:17px; margin:0 0 10px; }
  .ws .ws-roster-heading span { color:var(--wsmuted); margin-left:6px; }
  .ws-roster-pager { display:flex; justify-content:space-between; align-items:center; gap:12px; padding:12px 0; color:var(--wsmuted); font-size:14px; flex-wrap:wrap; }
  .ws-roster-pager > div { display:flex; gap:8px; }
  .ws-untracked { margin-top:34px; }
  .ws-person-ledgers:empty ~ .ws-untracked { margin-top:0; }
  .ws-untracked-list { border-top:1px solid var(--border); }
  .ws-untracked-person { display:flex; align-items:center; gap:16px; padding:12px 0; border-bottom:1px solid var(--border); }
  .ws-row-actions { display:flex; align-items:center; gap:18px; flex-wrap:wrap; }
  .ws a.text-button { display:inline-flex; align-items:center; font-weight:500; }

  .ws-bottom { margin-top:18px; }
  .ws-empty, .ws-state { padding:48px 0; color:var(--wsmuted); text-align:center; }
  .ws-state .err { color:var(--err); display:block; margin-bottom:12px; }
  .ws-note { font-size:14px; color:var(--wsmuted); margin:0 0 14px; max-width:75ch; }
  .ws-setup .ws-note { margin:14px 0 0; }
  .ws-note .text-button { min-height:0; padding:0; font-size:inherit; }
  .ws-more { margin-top:20px; font-size:14px; color:var(--wsmuted); }
  .ws-more summary { cursor:pointer; width:fit-content; padding:6px 0; }
  .ws-more summary:hover { color:var(--fg); }
  .ws-more p { margin-top:6px; line-height:1.6; max-width:75ch; }
  .ws-more ul { padding-left:20px; line-height:1.8; }
  .project-controls { display:flex; align-items:center; flex-wrap:wrap; gap:8px; margin:8px 0; }
  .project-controls select, .project-controls input:not([type=checkbox]) { min-width:0; width:auto; flex:1 1 120px; max-width:100%; }
  .project-controls input[type=color] { flex:0 0 34px; height:34px; padding:3px; }
  .project-controls button { white-space:nowrap; }
  .project-controls span { font:13px var(--mono); }
  #projectSwitch { max-width:100%; }
  .project-band { position:relative; height:12px; background:var(--border); border-radius:4px; overflow:hidden; margin:14px 0; }
  .project-band i { position:absolute; height:100%; min-width:1px; }
  .project-day { border-top:1px solid var(--border); padding:16px 0; }
  .project-day summary { cursor:pointer; }
  .project-day .project-controls { border-left:4px solid var(--border); padding-left:8px; }
  .ws-projects { margin-top:32px; }
  .ws-projects h2 { font-size:17px; margin-bottom:12px; }
  .ws-projects .ws-note { margin-top:12px; }
  .ws-project { display:grid; grid-template-columns:minmax(0,180px) 1fr 70px; gap:12px; align-items:center; font-size:14px; margin:8px 0; }
  .ws-project span:first-child { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  .ws-project i { display:block; height:5px; border-radius:2px; background:#c99a50; }

  .ws table { width:100%; border-collapse:collapse; text-align:left; }
  .ws th { position:static; background:none; padding:10px 0; color:var(--wsmuted); font-size:13px; font-weight:400; text-transform:none; letter-spacing:0; border-bottom:1px solid var(--border); }
  .ws td { border-bottom:1px solid var(--border); padding:0; font-size:14px; }
  .ws tbody tr:hover { background:none; }
  .ws th.num, .ws td.num { text-align:right; }
  .ws td.num { font-family:var(--mono); font-variant-numeric:tabular-nums; white-space:nowrap; }
  .ws-stats-filters { display:flex; align-items:end; gap:12px; flex-wrap:wrap; margin-bottom:22px; }
  .ws-stats-filters label { display:grid; gap:5px; }
  .ws-section { padding-top:34px; }
  .ws-section-head { display:flex; justify-content:space-between; align-items:center; gap:12px; margin-bottom:14px; flex-wrap:wrap; }
  .ws-section-head h2 { font-size:17px; }
  .ws-section-head label { display:flex; align-items:center; gap:10px; }
  .ws-compare th, .ws-compare td { padding:12px 0 12px 16px; }
  .ws-compare th:first-child, .ws-compare td:first-child { padding-left:0; }
  .ws-compare td small { display:block; }
  .ws-compare .text-button { min-height:0; padding:0; text-align:left; white-space:normal; }
  .ws-bar { position:relative; }
  .ws-bar i { position:absolute; height:3px; bottom:4px; right:0; background:#c99a50; opacity:.65; max-width:calc(100% - 16px); border-radius:2px; }
  .ws-contributions { padding-top:10px; }
  .ws-chart-scroll { overflow-x:auto; min-width:0; flex:1; padding:4px 2px 8px; overscroll-behavior-x:contain; }
  .ws-chart-footer { display:flex; justify-content:space-between; gap:12px; flex-wrap:wrap; margin-top:10px; font-size:13px; color:var(--wsmuted); }
  .ws-legend { display:flex; gap:4px; align-items:center; }
  .ws-legend i { width:12px; height:12px; border:1px solid rgba(255,255,255,.07); border-radius:2px; }
  .ws-legend .none-key { background:#242424; }
  .ws-cal, .ws-cal-months { display:grid; grid-template-columns:34px repeat(var(--weeks),minmax(13px,1fr)); gap:3px; min-width:calc(34px + var(--weeks) * 16px); max-width:calc(34px + var(--weeks) * 24px); align-items:center; user-select:none; }
  .ws-cal .brushed { outline:2px solid var(--fg); outline-offset:0; }
  .ws-cal-months { margin-bottom:8px; font-size:13px; color:var(--wsmuted); }
  .ws-cal-months span { grid-row:1; white-space:nowrap; }
  .ws-cal-months span:first-child { position:sticky; left:0; z-index:2; align-self:stretch; background:var(--bg); box-shadow:-4px 0 var(--bg); }
  .ws-cal-day { position:sticky; left:0; z-index:2; align-self:stretch; display:flex; align-items:center; margin-block:-2px; background:var(--bg); box-shadow:-4px 0 var(--bg),3px 0 var(--bg); font-size:13px; color:var(--wsmuted); line-height:1; }
  .ws .ws-cal-cell { width:100%; aspect-ratio:1; height:auto; min-height:0; padding:0; border-radius:2px; border:1px solid rgba(255,255,255,.06); background:var(--shade); }
  .ws .ws-cal-cell.none { background:#242424; border-color:#303030; }
  .ws .ws-cal-cell:hover { outline:1px solid var(--amber); outline-offset:1px; }
  .ws-cal-cell.outside { visibility:hidden; }
  .ws-range-frame { display:flex; gap:12px; }
  .ws-range-axis { display:flex; flex-direction:column; justify-content:space-between; height:200px; margin-top:-4px; flex:none; font:13px var(--mono); color:var(--wsmuted); text-align:right; }
  .ws-range-bars { height:184px; margin:4px 0 30px; position:relative; display:flex; align-items:stretch; }
  .ws .ws-range-point { flex:1; min-width:0; height:100%; min-height:0; display:flex; align-items:end; justify-content:stretch; position:relative; z-index:1; padding:0 1.5px; border:0; border-radius:0; background:none; }
  .ws-range-point i { width:100%; min-height:2px; background:#3a3a3a; border-radius:2px 2px 0 0; }
  .ws-range-point.recorded i { background:#c99a50; }
  .ws .ws-range-point:hover { background:rgba(255,255,255,.06); }
  .ws-range-point:hover i { background:var(--amber); }
  .ws-range-point:focus-visible { outline-offset:0; }
  .ws-range-label { position:absolute; top:calc(100% + 8px); left:0; font-size:13px; font-weight:400; color:var(--wsmuted); white-space:nowrap; }
  .ws-range-rule { position:absolute; left:0; right:0; height:1px; background:var(--border); }
  .ws-range-rule.top { top:0; } .ws-range-rule.middle { top:50%; } .ws-range-rule.bottom { bottom:0; }
  .ws-recent-days button { width:100%; display:flex; justify-content:space-between; border:0; border-bottom:1px solid var(--border); border-radius:0; padding:12px 0; font-weight:400; }

  .ws-toast { position:fixed; z-index:20; left:50%; bottom:24px; transform:translateX(-50%); max-width:calc(100vw - 32px); padding:12px 18px; border-radius:10px; background:#ededed; color:#111; font-weight:500; font-size:14px; box-shadow:0 10px 40px rgba(0,0,0,.5); visibility:hidden; }
  .ws-toast.on { visibility:visible; }
  .ws dialog { padding:0; border:0; background:transparent; color:var(--fg); max-width:calc(100vw - 32px); max-height:calc(100dvh - 32px); overflow:visible; }
  .ws dialog::backdrop { background:rgba(0,0,0,.68); }
  .ws-dialog { background:var(--panel); border:1px solid #3a3a3a; border-radius:14px; box-shadow:0 24px 80px rgba(0,0,0,.55); width:500px; max-width:100%; max-height:calc(100dvh - 40px); overflow:auto; padding:0 24px 24px; }
  .ws-dialog.wide { width:660px; }
  .ws-dialog.extra-wide { width:920px; }
  .ws-dialog.sheet { width:680px; height:calc(100dvh - 40px); }
  .ws dialog.ws-sheet { margin:20px 20px 20px auto; max-height:none; }
  .ws-dialog input, .ws-dialog select { background-color:var(--bg); }
  .ws-dialog-head { position:sticky; top:0; z-index:4; background:var(--panel); display:flex; justify-content:space-between; align-items:center; gap:15px; padding:18px 0 12px; }
  .ws-dialog-head [data-close] { font-size:24px; font-weight:400; width:40px; min-height:40px; padding:0; margin-right:-10px; text-decoration:none; border:0; color:var(--wsmuted); }
  .ws-day-head { display:flex; align-items:center; gap:6px; }
  .ws-day-head h2 { margin-left:8px; }
  .ws-dialog > p, .ws-dialog .sub { font-size:14px; color:var(--wsmuted); margin:0 0 14px; }
  .ws-dialog form label, .ws-dialog .field-label { margin:14px 0 7px; }
  .ws-dialog form input:not([type=checkbox]), .ws-dialog form select { width:100%; }
  #dlgDuty .ws-dialog { width:520px; border-color:#383838; }
  #dlgDuty [hidden] { display:none!important; }
  #dlgDuty .ws-dialog-head { padding:22px 0 18px; }
  #dlgDuty h2 { font-size:20px; letter-spacing:-.5px; }
  #dutyFields { min-width:0; border:0; margin:0; padding:0; }
  #dutyDates, #dutyHistory { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:12px; }
  #dutyHistory { grid-template-columns:minmax(0,1fr) auto; gap:8px; }
  #dutyDates label { margin:0; font-weight:500; font-size:13px; }
  #dutyDates input, #dutyHistory select { height:42px; background-color:var(--bg); color-scheme:dark; border-color:#414141; }
  #dutyDates input::-webkit-calendar-picker-indicator { filter:none; }
  #dutyHistory select { padding-right:32px; }
  #dutyDates input { margin-top:6px; display:block; }
  #dutySummary, .duty-hint, .duty-share, #dutyFiles small { color:var(--wsmuted); font-size:13px; line-height:1.5; }
  #dutySummary { margin:9px 0 19px; }
  #dutySummary strong { color:var(--amber); font-weight:500; }
  #dutyMsg { overflow-wrap:anywhere; }
  #dlgDuty h3 { display:flex; gap:8px; align-items:baseline; font-size:15px; font-weight:600; margin:0 0 8px; }
  #dlgDuty h3 span { font-size:13px; font-weight:400; color:var(--wsmuted); }
  #dutyFiles { border-block:1px solid var(--border); }
  #dlgDuty .duty-hint { display:flex; flex-wrap:wrap; justify-content:space-between; gap:5px; }
  #dlgDuty .duty-hint a { color:var(--amber); }
  .duty-label { display:flex; align-items:center; gap:3px; }
  #dutyFiles .duty-info { width:30px; height:30px; min-height:30px; padding:0; margin:-4px 0; border:0; border-radius:50%; color:var(--wsmuted); cursor:help; }
  #dutyFiles .duty-info:hover, #dutyFiles .duty-info:focus-visible, #dutyFiles .duty-info:has(+ .duty-tip:not([hidden])) { color:var(--amber); background:#30281c; }
  .duty-tip { position:absolute; z-index:6; bottom:calc(100% - 5px); width:min(292px,100%); background:#292929; color:#f4f4f4; padding:12px 14px; border:1px solid #494949; border-radius:10px; box-shadow:0 6px 20px #0006; font-size:13px; font-weight:400; line-height:1.55; }
  .duty-tip::after { content:""; position:absolute; left:var(--pointer); bottom:-6px; width:10px; height:10px; transform:translateX(-50%) rotate(45deg); background:inherit; border-right:inherit; border-bottom:inherit; }
  .duty-tip.below { top:calc(100% - 5px); bottom:auto; }
  .duty-tip.below::after { top:-6px; bottom:auto; transform:translateX(-50%) rotate(225deg); }
  #dlgDuty .duty-footer { position:sticky; bottom:0; padding:10px 0; background:var(--panel); }
  .duty-row, .duty-file, .duty-footer, .ws-duty-files > div { display:flex; align-items:center; gap:12px; justify-content:space-between; }
  .duty-row { position:relative; padding:13px 0; font-size:14px; font-weight:500; }
  .duty-row:not(:first-child) { border-top:1px solid var(--border); }
  #dutyFiles small { display:block; margin-top:2px; font-weight:400; }
  #dutyFiles button { flex-shrink:0; min-height:36px; }
  .duty-file { font-size:13px; padding-bottom:8px; overflow-wrap:anywhere; }
  .duty-file a, .ws-duty-files a { color:var(--amber); text-decoration:underline; text-underline-offset:3px; }
  .ws-duty-files { margin:14px 0; font-size:13px; overflow-wrap:anywhere; }
  .ws-duty-files > div { margin-top:8px; }
  #dlgDuty .duty-hint { margin:9px 0 17px; }
  .duty-share { display:flex; gap:9px; align-items:flex-start; padding:12px; border-radius:8px; background:var(--bg); color:#c2c2c2; }
  .duty-share svg { width:16px; flex:none; margin-top:1px; }
  .duty-footer { margin-top:20px; justify-content:flex-end; }
  #dutyRemove { margin-right:auto; color:var(--wsmuted); }
  #dutyRemove:hover { color:var(--err); }
  #dutySave { min-height:40px; padding-inline:20px; }
  #dutyMsg:empty { display:none; }
  @media(max-width:480px) {
    #dlgDuty .ws-dialog-head { padding:14px 0 12px; }
    #dutySummary { margin:7px 0 12px; }
    #dlgDuty .duty-hint { margin:7px 0 12px; }
    #dlgDuty .duty-footer { margin-top:12px; }
    #dlgDuty .duty-share { padding:9px; }
    #dutyDates { gap:8px; }
    #dutyDates input, #dutyHistory select { padding:6px; font-size:13px; }
    #dutyHistory { grid-template-columns:minmax(0,1fr) auto; }
    #dutyHistory select { padding-right:26px; background-position:right 6px center; }
    #dutyNew { padding:6px 8px; }
    .duty-row { padding-block:8px; }
    #dlgDuty .ws-dialog { padding-inline:16px; }
    #dutyFiles button { min-height:40px; }
  }
  .ws-actions-row { display:flex; justify-content:flex-end; gap:10px; margin-top:20px; flex-wrap:wrap; }
  .ws-actions-row.split { justify-content:space-between; }
  .ws-feedback { font-size:14px; margin-top:14px; }
  .ws-feedback:empty { display:none; }
  .ws-feedback.ok { color:var(--ok); } .ws-feedback.err { color:var(--err); }
  .ws-day-summary, .ws-sheet-summary { display:flex; gap:12px 32px; padding:4px 0 16px; border-bottom:1px solid var(--border); margin-bottom:14px; font-size:14px; color:var(--wsmuted); flex-wrap:wrap; }
  #dlgDayBody .ws-day-summary { margin-bottom:0; }
  .ws-day-summary strong, .ws-sheet-summary strong { display:block; color:var(--fg); font:20px var(--mono); margin-top:3px; font-weight:400; }
  .ws-timeline { display:grid; grid-template-columns:112px minmax(0,1fr) auto auto; align-items:center; gap:6px 14px; padding:12px 0; border-bottom:1px solid var(--border); font-size:14px; }
  .ws-timeline .time, .ws-timeline .dur { font:14px var(--mono); white-space:nowrap; }
  .ws-timeline > span:last-child:empty { display:none; }
  .ws-timeline .what { font-weight:500; }
  #dlgDayBody .ws-ask { margin:14px 0 0; }
  .ws-timeline.gap, .ws-timeline.gap .what { color:var(--wsmuted); font-weight:400; }
  .ws-timeline .source { display:block; margin-top:1px; }
  .ws-timeline.edited .source { color:var(--amber); }
  .ws-timeline.long { border-bottom:0; padding-bottom:4px; }
  .ws .ws-long-note { padding:0 0 14px; border-bottom:1px solid var(--border); color:var(--amber); font-size:14px; }
  .ws-timeline button { justify-self:end; min-height:36px; padding:5px 10px; font-size:13px; }
  .ws-time-fields { display:grid; grid-template-columns:1fr 1fr; gap:12px; }
  .ws-check { display:flex !important; align-items:center; gap:10px; margin:14px 0 0 !important; font-size:14px !important; color:var(--fg) !important; }
  .ws input[type=checkbox] { width:18px; height:18px; min-height:0; flex:none; accent-color:var(--amber); margin:0; }
  .ws .ws-notice { display:flex; justify-content:space-between; align-items:center; gap:6px 20px; flex-wrap:wrap; padding:12px 14px; border:1px solid rgba(242,169,80,.3); border-radius:8px; color:#f3c078; background:rgba(242,169,80,.05); font-size:14px; margin:0 0 16px; }
  .ws-notice p { flex:1 1 300px; }
  .ws .ws-fact { color:#f3c078; font-size:14px; margin:0 0 10px; }
  .ws-recipients { font-size:14px; padding:10px 0; border-block:1px solid var(--border); display:flex; align-items:center; gap:4px 14px; flex-wrap:wrap; }
  .ws-recipients span { color:var(--wsmuted); }
  .ws-recipients strong { flex:1; font-weight:500; overflow-wrap:anywhere; }
  .ws-select-head { display:flex; align-items:center; justify-content:space-between; font-size:14px; color:var(--wsmuted); gap:12px; padding:14px 0 10px; }
  .ws-send-list { border-block:1px solid var(--border); }
  .ws-send-row { display:flex; align-items:flex-start; gap:16px; border-bottom:1px solid var(--border); }
  .ws-send-row:last-child { border-bottom:0; }
  .ws-send-row > button { flex-shrink:0; margin-top:6px; }
  .ws-send-member { display:grid !important; flex:1; min-width:0; grid-template-columns:18px minmax(0,1fr) auto; align-items:start; gap:12px; padding:12px 0; margin:0 !important; cursor:pointer; }
  .ws-send-member input { margin-top:2px !important; }
  .ws-send-member strong { font-size:14px; font-weight:500; color:var(--fg); }
  .ws-send-member small { display:block; margin-top:2px; }
  .ws-send-member strong + small { display:inline; margin-left:8px; }
  .ws-send-member .fact { color:#f3c078; }
  .ws-send-member .mono { font-size:14px; color:var(--fg); }
  .ws-send-total { display:flex; justify-content:space-between; font-size:14px; color:var(--wsmuted); margin:14px 0; }
  .ws-send-total strong { color:var(--fg); font:15px var(--mono); }
  .ws-send-footer { position:sticky; bottom:-24px; background:var(--panel); padding:2px 0 24px; margin-bottom:-24px; border-top:1px solid var(--border); }
  .ws-results { font-size:14px; margin-top:8px; color:var(--err); }
  .ws-results:empty { display:none; }
  .ws-sheet-tabs { display:flex; gap:8px; overflow-x:auto; padding:8px 0; }
  .ws-sheet-tabs [aria-selected='true'] { border-color:var(--amber); }
  .ws .pv-scroll { overflow:auto; max-height:none; }
  .ws .pv th, .ws .pv td { padding:7px 14px 7px 0; font-size:13px; }
  .ws .pv .wrap { white-space:normal; min-width:180px; max-width:320px; }
  #dlgPreview [hidden] { display:none !important; }
  .ws-settings [hidden] { display:none !important; }
  .ws-settings-tabs { display:flex; gap:10px; margin-bottom:20px; border-bottom:1px solid var(--border); }
  .ws-settings-tabs [role=tab] { background:none; border:0; border-radius:0; padding:12px 8px; color:var(--wsmuted); }
  .ws-settings-tabs [aria-selected=true] { color:var(--fg); box-shadow:inset 0 -2px var(--amber); }
  .ws-settings { --settings-button-gap:10px; }
  .ws-settings .ws-dialog-head { padding-bottom:20px; }
  .ws-settings details { border-top:1px solid var(--border); padding:0; }
  .ws-settings details > summary { cursor:pointer; display:flex; align-items:center; justify-content:space-between; gap:16px; padding:16px 0; list-style:none; font-size:15px; font-weight:500; line-height:1.5; }
  .ws-settings details > summary::-webkit-details-marker { display:none; }
  .ws-settings details > summary::after { content:"+"; color:var(--wsmuted); font-family:var(--mono); flex:none; }
  .ws-settings details[open] > summary::after { content:"-"; }
  .ws-settings summary small { display:block; font-weight:400; margin-top:4px; font-size:13px; line-height:1.5; }
  .ws-settings details[open] > summary { padding-bottom:0; }
  .ws-settings .body { display:grid; gap:16px; padding:16px 0 24px; }
  .ws-settings .body > *, .ws-settings .row > div { min-width:0; }
  .ws-settings .body .hint, .ws-settings .token-help { font-size:13px; color:var(--wsmuted); margin:0; line-height:1.6; }
  .ws-settings .body .hint:empty, .ws-settings .msg:empty, .ws-settings .ws-feedback:empty { display:none; }
  .ws-settings #emailEdit, .ws-settings #workingHoursEditor { display:grid; gap:16px; min-width:0; }
  .ws-settings label, .ws-settings .field-label { display:block; margin:0 0 6px; line-height:1.5; }
  .ws-settings fieldset { border:0; padding:0; margin:0; min-width:0; display:grid; gap:10px; }
  .ws-settings .row { gap:16px; flex-wrap:wrap; align-items:flex-end; }
  .ws-settings .row > div { flex:1 1 200px; }
  .ws-settings input:not([type=checkbox]):not([type=radio]), .ws-settings select { width:100%; max-width:100%; }
  .ws-settings .check, .ws-settings fieldset label.check { display:flex; align-items:flex-start; gap:8px; margin:0; font-size:13px; line-height:1.6; }
  .ws-settings input[type=checkbox], .ws-settings input[type=radio] { flex:none; width:16px; height:16px; margin:2px 0 0; padding:0; accent-color:var(--amber); }
  .ws-settings .ws-settings-days { display:flex; flex-wrap:wrap; gap:10px 16px; }
  .ws-settings .recipients { gap:10px; margin:0; }
  .ws-settings .recipient, .ws-settings .mentry { gap:var(--settings-button-gap); min-width:0; }
  .ws-settings .recipient input { min-width:0; }
  .ws-settings .recipient .del, .ws-settings .mentry .del { flex:none; width:38px; padding:8px 0; }
  .ws-settings .schedule { gap:12px; margin:0; }
  .ws-settings .sendday { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); align-items:end; gap:12px; padding:0 0 0 24px; }
  .ws-settings .sendday > div { min-width:0; }
  .ws-settings .sendday > [hidden] { display:none; }
  .ws-settings #sendStartField, .ws-settings .sendday:has(#sendDayField[hidden]) > div:first-child { grid-column:1 / -1; }
  .ws-settings #sendPreview { color:var(--fg); line-height:1.55; white-space:pre-line; overflow-wrap:anywhere; }
  .ws-settings #sendPreview:empty { display:none; }
  @media (max-width:480px) { .ws-settings .sendday { grid-template-columns:minmax(0,1fr); } }
  .ws-settings .sendday input, .ws-settings .sendday select { width:100%; min-height:40px; }
  .ws-settings .ws-actions-row, .ws-settings .inline-actions, .ws-settings .setupbox,
  .ws-settings .tokenbox, .ws-settings .token-create, .ws-settings .token-row,
  .ws-settings .invitelink { gap:var(--settings-button-gap); margin:0; }
  .ws-settings .ws-actions-row.split { justify-content:flex-start; }
  .ws-settings .body > button, .ws-settings #workingHoursEditor > button { justify-self:start; }
  .ws-settings .setupbox { display:flex; flex-wrap:wrap; }
  .ws-settings .tokenbox .token { font-size:13px; }
  .ws-settings .token-create { flex-wrap:wrap; }
  .ws-settings .token-create input { flex:1 1 200px; }
  .ws-settings .token-list { margin:0; }
  .ws-settings .token-list:empty { display:none; }
  .ws-settings .card { background:none; border:0; box-shadow:none; padding:0; margin:0; }
  .ws-settings .msg, .ws-settings .ws-feedback { font-size:13px; margin:0; line-height:1.6; overflow-wrap:anywhere; }
  .ws-settings .hidden, .ws-settings #emailEdit.hidden, .ws-settings #workingHoursEditor.hidden,
  .ws-settings .ws-settings-explainer { display:none; }
  .ws-settings .ws-settings-label { display:flex; align-items:center; justify-content:space-between; gap:var(--settings-button-gap); margin-bottom:6px; min-height:24px; }
  .ws-settings .ws-settings-label label, .ws-settings .ws-settings-label .field-label { margin:0; }
  .ws-settings .ws-settings-help { position:relative; flex:none; display:inline-flex; }
  .ws-settings .ws-settings-help > button { width:24px; height:24px; padding:0; border-radius:50%; color:var(--wsmuted); font-size:13px; }
  .ws-settings .ws-settings-help [role=tooltip] { position:absolute; z-index:5; right:0; top:calc(100% + 6px); width:240px; max-width:calc(100vw - 72px); padding:10px 12px; border:1px solid #4a4a4a; border-radius:8px; background:#242424; color:var(--fg); box-shadow:0 8px 24px rgba(0,0,0,.35); font-size:13px; line-height:1.6; visibility:hidden; opacity:0; pointer-events:none; }
  .ws-settings .ws-settings-help:hover [role=tooltip], .ws-settings .ws-settings-help:focus-within [role=tooltip] { visibility:visible; opacity:1; }
  @media (max-width:540px) {
    .ws-settings .setupbox > .btn { flex:1 1 180px; }
    .ws-settings .token-row { flex-wrap:wrap; }
    .ws-settings .token-row-main { flex-basis:100%; }
    .ws-settings .token-row-meta { overflow-wrap:anywhere; }
    .ws-settings button, .ws-settings a.btn { white-space:normal; }
  }
  .ws #managerTracking { border-top:1px solid var(--border); padding:16px 0; display:grid; gap:8px; }
  .ws #managerTracking .hint, .ws #managerTracking #trackingStatus { color:var(--wsmuted); font-size:13px; margin:0; }
  .ws #managerTracking [role=status]:empty { display:none; }
  .ws-settings .ws-notice { margin:0; }
  .ws-settings ol { margin:0; padding-left:22px; font-size:14px; line-height:1.7; }
  .ws-plan { border-top:1px solid var(--border); padding:14px 0; font-size:14px; }
  .ws-plan small { display:block; margin-top:4px; }
  .ws-invite-row { display:flex; align-items:center; justify-content:space-between; gap:15px; padding:10px 0; border-top:1px solid var(--border); font-size:14px; overflow-wrap:anywhere; }
  .ws-invite-row small { display:block; }

  @media (max-width:860px) {
    .ws-person-pulse { display:none; }
    .ws button.ws-ledger-day { grid-template-columns:92px 118px minmax(60px,1fr) 74px; row-gap:0; }
    .ws-day-breaks { grid-column:2 / 4; grid-row:2; text-align:left; }
    .ws-day-amount { grid-column:4; grid-row:1; }
    .ws .has-duty button.ws-ledger-day { grid-template-columns:92px 56px 118px minmax(60px,1fr) 74px; }
    .has-duty .ws-day-breaks { grid-column:3 / 5; }
    .has-duty .ws-day-amount { grid-column:5; }
  }
  @media (max-width:640px) {
    .ws-header, .ws-nav, #workBar, .ws-main { padding-inline:16px; }
    .ws-main { padding-block:22px 48px; }
    .ws-header:has(.ws-team-switch:not(.hidden)) { flex-wrap:wrap; }
    .ws-team-switch { order:3; flex-basis:100%; max-width:none; }
    .ws-name { padding-left:12px; margin-left:2px; }
    .ws-actions .settings-label { display:none; }
    .ws-actions .text-button { width:40px; min-height:40px; }
    .ws-toolbar > * { flex:1 1 100%; margin-left:0 !important; }
    .ws-monthnav { flex-wrap:wrap; }
    .ws-monthnav select { flex:1; }
    .ws button, .ws a.btn { min-height:44px; }
    .ws input, .ws select { min-height:44px; font-size:16px; }
    .ws input[type=checkbox] { min-height:0; }
    .ws-figures { grid-template-columns:1fr 1fr; }
    .ws-figure, .ws-figure:first-child { padding:14px 12px 14px 0; border-left:0; }
    .ws-figure:nth-child(even) { padding-left:14px; border-left:1px solid var(--border); }
    .ws-figure:nth-child(n+3) { border-top:1px solid var(--border); }
    .ws-figure:last-child:nth-child(odd) { grid-column:1 / -1; }
    .ws-figure strong { font-size:23px; }
    .ws-setup { padding:18px 16px; }
    .ws-setup li { display:grid; grid-template-columns:28px minmax(0,1fr); gap:12px 14px; align-items:start; }
    .ws-setup li > button, .ws-setup li > a { grid-column:2; justify-self:start; }
    .ws button.ws-ledger-day { grid-template-columns:86px minmax(0,1fr) 70px; gap:0 12px; padding-block:8px; min-height:52px; }
    .ws-session-track { grid-column:2 / 4; grid-row:2; margin:6px 0 2px; height:6px; }
    .ws-day-breaks { grid-column:2 / 4; grid-row:3; }
    .ws-day-amount { grid-column:3; }
    .ws .has-duty button.ws-ledger-day { grid-template-columns:86px minmax(0,1fr) 70px; }
    .has-duty .ws-duty-tag { grid-column:1; grid-row:2; }
    .has-duty .ws-day-span { grid-column:2; grid-row:1; }
    .has-duty .ws-blank { grid-column:2 / -1; grid-row:1; }
    .has-duty .ws-day-breaks { grid-column:2 / 4; }
    .has-duty .ws-day-amount { grid-column:3; }
    .ws-blank small { display:block; margin:0; }
    .ws-week > summary { padding-block:8px; }
    .ws-week > summary > span > small:last-child { display:block; margin:0; }
    .ws button.ws-person-toggle { gap:2px 12px; flex-wrap:wrap; }
    .ws-person-initials { display:none; }
    .ws-person-toggle .ws-person-name { flex:1 1 40%; }
    .ws-person-time, .ws-person-overtime { flex-basis:auto; }
    .ws-person-status { order:5; flex:1 1 100%; }
    .ws-member-ledger { padding-left:0; }
    .ws-untracked-person { flex-wrap:wrap; gap:4px 12px; }
    .ws-untracked-person .ws-person-name { flex-basis:100%; }
    .ws-stats-filters label { flex:1 1 140px; }
    .ws-settings-field:has(#sendTimezone) { grid-column:1 / -1; }
    .ws .wide-only { display:none; }
    .ws-compare th, .ws-compare td { padding-left:8px; }
    .ws-compare th { white-space:normal; vertical-align:bottom; }
    .ws-compare td.num { letter-spacing:-.5px; }
    .ws dialog { max-width:calc(100vw - 16px); }
    .ws dialog.ws-sheet { margin:0; max-width:100vw; width:100vw; }
    .ws-dialog.sheet { width:100vw; height:100dvh; max-height:100dvh; border-radius:0; border:0; }
    .ws-dialog { padding:0 16px 18px; }
    .ws-dialog h2 { font-size:18px; }
    .ws-send-footer { bottom:-18px; margin-bottom:-18px; padding-bottom:18px; }
    .ws-timeline { grid-template-columns:minmax(0,1fr) auto; }
    .ws-timeline .time { grid-row:1; } .ws-timeline .dur { grid-row:1; grid-column:2; }
    .ws-timeline > div { grid-row:2; grid-column:1; } .ws-timeline > button { grid-row:2; grid-column:2; }
    .ws-timeline > span:last-child { display:none; }
  }
`;
