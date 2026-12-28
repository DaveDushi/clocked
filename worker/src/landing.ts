// Logged-out landing page. Rendered visible, so it works before (and without) the script.
const DAY = [
  ["08:52", "Unlocked", 8.87, 12.23],
  ["12:14", "Locked", 12.23, 0],
  ["12:51", "Unlocked", 12.85, 15.33],
  ["15:20", "No activity", 15.33, 0],
  ["15:52", "Back", 15.87, 17.6],
  ["17:36", "Lid closed", 17.6, 0],
] as const;
const place = (hour: number) => ((hour - 8) / 10) * 100;
const bar = DAY.filter(([, , , end]) => end)
  .map(([, , start, end]) => `<i style="left:${place(start).toFixed(1)}%;width:${(place(end) - place(start)).toFixed(1)}%"></i>`).join("");
const log = DAY.map(([time, event, , end]) => `<li${end ? ` class="on"` : ""}><span>${time}</span><b>${event}</b><em>${end ? "clock runs" : "clock stops"}</em></li>`).join("");

export const LANDING_MARKUP = /* html */ `
  <main id="landingView">
    <section class="lp-hero" aria-labelledby="landingHeading">
      <div>
        <h1 id="landingHeading">Your hours, recorded while you work.</h1>
        <p class="lp-lead">clocked starts when you unlock your computer and stops when you lock it, close the lid or walk away. Your day adds up on its own, and you never press start.</p>
        <div class="lp-cta">
          <a class="btn" id="heroDownload" href="/download/win">Download for Windows</a>
          <button type="button" class="ghost" id="heroRequestAccess">Get sync and team timesheets</button>
        </div>
        <p class="lp-small">Free and open source. Works offline, no account needed.<br><span class="lp-other">Also for <a data-os="win" href="/download/win">Windows</a> <a data-os="mac" href="/download/mac">macOS</a> <a data-os="linux" href="/download/linux">Linux (Ubuntu 24.04)</a></span></p>
      </div>
      <figure class="lp-day" aria-label="Example of one recorded day: 7 hours 35 minutes worked, 1 hour 9 minutes of breaks">
        <figcaption><span>A Tuesday, recorded by itself</span><strong>7h 35m</strong></figcaption>
        <div class="lp-bar" aria-hidden="true">${bar}</div>
        <div class="lp-hours" aria-hidden="true"><span>08</span><span>10</span><span>12</span><span>14</span><span>16</span><span>18</span></div>
        <ol>${log}</ol>
      </figure>
    </section>

    <section class="lp-section" id="how" aria-labelledby="howHeading">
      <h2 id="howHeading">How it works</h2>
      <ol class="lp-steps">
        <li><h3>Install it</h3><p>A small app sits next to your computer's clock. It starts with sensible defaults, and you can change the idle limit and working hours.</p></li>
        <li><h3>Work as usual</h3><p>Unlocking starts the clock. Locking, sleep and stepping away stop it. Today's total is one click away.</p></li>
        <li><h3>Get your timesheet</h3><p>With an account, your days and months are on the web, and the finished month is emailed to whoever needs it.</p></li>
      </ol>
    </section>

    <section class="lp-section lp-split" id="teams" aria-labelledby="teamsHeading">
      <div>
        <h2 id="teamsHeading">For teams, one page instead of a chase</h2>
        <p>Everyone's hours in one place, for up to 50 people. You see who has stopped recording, which sessions look too long to be real, and who was already sent to payroll.</p>
        <p>People see their own hours only. You decide whether they can correct them.</p>
        <button class="requestAccess" data-kind="team" type="button">Request team access</button>
      </div>
      <figure class="lp-team" aria-label="Example of a team's month">
        <table>
          <thead><tr><th scope="col">Person</th><th scope="col">So far</th></tr></thead>
          <tbody>
            <tr><td>Maya Levin<small class="ok">Recorded today</small></td><td>148h 20m</td></tr>
            <tr><td>Jonas Weber<small class="warn">Check 1 day with a session over 14h</small></td><td>151h 05m</td></tr>
            <tr><td>Priya Nair<small class="warn">Nothing since Thu, Sep 10</small></td><td>62h 40m</td></tr>
          </tbody>
          <tfoot><tr><td>Total</td><td>362h 05m</td></tr></tfoot>
        </table>
        <figcaption>Example data. Sent to payroll on the 1st at 09:00.</figcaption>
      </figure>
    </section>

    <section class="lp-section" id="privacy" aria-labelledby="privacyHeading">
      <h2 id="privacyHeading">What it records, and what it never does</h2>
      <div class="lp-columns">
        <div><h3>Recorded</h3><ul>
          <li>When a session starts and ends, and why: unlock, lock, sleep or no activity</li>
          <li>Time you add or correct yourself</li>
          <li>Only if you turn on project tracking: the app in front, the document or project name from its window title, and the name of the site</li>
        </ul></div>
        <div><h3>Never recorded</h3><ul>
          <li>Screenshots</li>
          <li>What you type</li>
          <li>Full web addresses, or what you read and write on a page</li>
        </ul></div>
      </div>
      <p class="lp-small">Hours stay on your computer. They are synced only after you sign in, and you can export or delete them. The <a href="/privacy">privacy policy</a> has the details, and the <a href="https://github.com/DaveDushi/clocked" target="_blank" rel="noopener">source code</a> is public.</p>
    </section>

    <section class="lp-section" id="access" aria-labelledby="accessHeading">
      <h2 id="accessHeading">Pick how you want to use it</h2>
      <div class="lp-options">
        <div><h3>Just the app</h3><p>Today's hours in the menu, stored on your own computer. No account.</p><a class="btn ghost" id="appDownload" href="/download">Download</a></div>
        <div><h3>For yourself, with sync</h3><p>Several computers, a web timesheet and a monthly email. By invitation.</p><button class="requestAccess ghost" data-kind="individual" type="button">Request access</button></div>
        <div><h3>For your team</h3><p>Shared timesheets, corrections and delivery to payroll. By invitation.</p><button class="requestAccess ghost" data-kind="team" type="button">Request team access</button></div>
      </div>
    </section>

    <section class="lp-section lp-faq" id="faq" aria-labelledby="faqHeading">
      <h2 id="faqHeading">Questions</h2>
      <details><summary>Does time without the mouse count as a break?</summary><p>Only after the idle limit you or your team set, and clocked warns you first. On Windows, a microphone or camera in use counts as a meeting for up to four hours. On Linux only the microphone counts, and on a Mac calls are not detected yet, so set a longer limit there.</p></details>
      <details><summary>What if it gets a day wrong?</summary><p>With an account, open the day on the web, fix the times or add what is missing. In a team, the manager decides whether people do this themselves. Corrected time is marked as edited, and sessions of 14 hours or more are flagged so nobody bills a computer that was left on.</p></details>
      <details><summary>Can my manager watch me live?</summary><p>No. Managers see the hours each day after they sync, including whether anything was recorded today. They do not see your screen, or which apps and sites you used.</p></details>
      <details><summary>How do I get sync or a team?</summary><p>Hosted accounts are free and by invitation. Send a request from this page. We review each one and reply by email. The desktop app needs no invitation.</p></details>
      <details><summary>Can I self-host?</summary><p>Yes. Point the app at your own Cloudflare Worker. The setup instructions are on <a href="https://github.com/DaveDushi/clocked" target="_blank" rel="noopener">GitHub</a>.</p></details>
    </section>

    <footer class="lp-footer">
      <a href="/privacy">Privacy policy</a><a href="/terms">Terms</a><a href="https://github.com/DaveDushi/clocked" target="_blank" rel="noopener">Source</a>
      <a href="/download/extension">Chrome extension</a><a href="/press">Press kit</a><a href="/news">News</a>
    </footer>
  </main>`;

export const LANDING_STYLE = /* css */ `
  body:has(.top.bare) { --bg:#0d0d0d; --panel:#171717; --panel2:#131313; --border:#2b2b2b; --fg:#ededed; --muted:#a8a8a8; --faint:#a8a8a8; background:var(--bg); }
  body:has(.top.bare)::before { display:none; }
  body:has(.top.bare) .wrap { max-width:1080px; padding:16px 24px 48px; }
  html:has(.top.bare) { scroll-behavior:smooth; }
  .was-in #landingView, .was-in #topAuth, .was-in .lp-nav { display:none; }
  #booting { display:none; padding:64px 0; color:var(--muted); }
  .was-in #booting { display:block; }
  .top.bare { margin:0; min-height:44px; }
  .top.bare .logo { box-shadow:none; background:none; width:28px; height:28px; border-width:1.5px; }
  .top.bare + .ruler { display:none; }
  .lp-nav { display:flex; gap:24px; margin-left:24px; font-size:15px; }
  .top:not(.bare) .lp-nav { display:none; }
  .lp-nav a { color:var(--muted); text-decoration:none; padding:8px 0; }
  .lp-nav a:hover { color:var(--fg); }
  #topAuth { display:flex; gap:10px; }
  #topAuth.hidden { display:none; }
  .top.bare button, #landingView button, #landingView a.btn, body:has(.top.bare) .modal button { box-shadow:none; min-height:44px; font-size:15px; font-weight:600; }
  .top.bare button:hover, #landingView button:hover, #landingView a.btn:hover { transform:none; }
  :is(.top.bare,#landingView,.modal) :is(button,a.btn):not(.ghost,.tab) { background:var(--amber); color:#1c1204; }
  :is(.top.bare,#landingView,.modal) :is(button,a.btn):not(.ghost,.tab):hover { background:#ffbd6b; }
  :is(.top.bare,#landingView,.modal) :is(button,a.btn).ghost { color:var(--fg); border-color:#444; font-weight:500; }
  #landingView { font-size:16px; line-height:1.6; }
  #landingView a:not(.btn) { color:var(--fg); text-underline-offset:4px; text-decoration-color:#777; }
  #landingView a:not(.btn):hover { color:var(--amber); }
  #landingView h1, #landingView h2, #landingView h3, #landingView p { margin:0; }
  #landingView h1 { font-size:clamp(36px,5.2vw,58px); line-height:1.06; letter-spacing:-.04em; font-weight:500; text-wrap:balance; }
  #landingView h2 { font-size:clamp(25px,3vw,33px); line-height:1.2; letter-spacing:-.03em; font-weight:500; text-wrap:balance; }
  #landingView h3 { font-size:17px; font-weight:600; }
  #landingView p, #landingView li { color:#bdbdbd; }
  #landingView h3 { color:var(--fg); }
  .lp-other a + a { margin-left:8px; }
  .lp-other a[hidden] { display:none; }
  #booting button { margin-left:12px; }
  .lp-hero { display:grid; grid-template-columns:minmax(0,1.1fr) minmax(0,1fr); gap:64px; align-items:center; padding:72px 0 88px; }
  .lp-lead { font-size:18px; margin-top:22px !important; max-width:34em; }
  .lp-cta { display:flex; flex-wrap:wrap; gap:12px; margin:30px 0 18px; }
  #landingView .lp-cta > * { min-height:48px; }
  #landingView .lp-small { font-size:14px; color:var(--muted); }
  .lp-day { margin:0; padding:26px; border:1px solid var(--border); border-radius:14px; background:var(--panel); }
  .lp-day figcaption { display:flex; justify-content:space-between; align-items:baseline; gap:16px; color:#bdbdbd; font-size:15px; }
  .lp-day strong { color:var(--fg); font:26px var(--mono); letter-spacing:-1px; white-space:nowrap; }
  .lp-bar { position:relative; height:30px; margin-top:20px; background:#262626; border-radius:4px; overflow:hidden; }
  .lp-bar i { position:absolute; inset-block:0; background:var(--amber); }
  .lp-hours { display:flex; justify-content:space-between; margin-top:6px; font:13px var(--mono); color:var(--muted); }
  .lp-day ol { list-style:none; margin:18px 0 0; padding:0; }
  .lp-day li { display:grid; grid-template-columns:62px 1fr auto; padding:9px 0; border-top:1px solid var(--border); font-size:15px; }
  .lp-day li span { font-family:var(--mono); color:var(--muted); }
  .lp-day li b { color:var(--fg); font-weight:500; }
  .lp-day li em { font-style:normal; font-size:14px; color:var(--muted); }
  .lp-day li.on em { color:var(--amber); }
  .lp-section { border-top:1px solid var(--border); padding:60px 0; scroll-margin-top:12px; }
  .lp-steps { list-style:none; counter-reset:step; display:grid; grid-template-columns:repeat(3,minmax(0,1fr)); gap:36px; margin:32px 0 0; padding:0; }
  .lp-steps li { counter-increment:step; }
  .lp-steps li::before { content:counter(step); display:block; font:22px var(--mono); color:var(--amber); margin-bottom:12px; }
  .lp-steps p, .lp-options p { margin-top:6px !important; }
  .lp-split { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:64px; align-items:center; }
  .lp-split p { margin-top:16px !important; }
  .lp-split button { margin-top:26px; }
  .lp-team { margin:0; }
  .lp-team table { width:100%; border-collapse:collapse; }
  .lp-team th { position:static; background:none; padding:0 0 10px; font-size:14px; font-weight:400; color:var(--muted); letter-spacing:0; text-transform:none; text-align:left; }
  .lp-team td { padding:14px 0; border-top:1px solid var(--border); border-bottom:0; font-size:16px; }
  .lp-team tr > :last-child { text-align:right; white-space:nowrap; }
  .lp-team td:last-child { font-family:var(--mono); }
  .lp-team tbody tr:hover { background:none; }
  .lp-team small { display:block; font-size:14px; }
  .lp-team .ok { color:var(--ok); } .lp-team .warn { color:var(--amber); }
  .lp-team figcaption { font-size:14px; color:var(--muted); border-top:1px solid var(--border); padding-top:14px; }
  .lp-columns { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:48px; margin:28px 0; }
  .lp-columns ul { margin:10px 0 0; padding:0; list-style:none; }
  .lp-columns li { padding:11px 0; border-top:1px solid var(--border); }
  .lp-options { display:grid; grid-template-columns:repeat(3,minmax(0,1fr)); margin-top:30px; }
  .lp-options > div { display:flex; flex-direction:column; align-items:flex-start; padding:4px 28px; border-left:1px solid var(--border); }
  .lp-options > div:first-child { padding-left:0; border-left:0; }
  #landingView .lp-options .btn, #landingView .lp-options button { margin-top:auto; }
  .lp-options p { margin-bottom:20px !important; }
  .lp-faq details { border-top:1px solid var(--border); max-width:760px; }
  .lp-faq h2 { margin-bottom:22px !important; }
  .lp-faq summary { cursor:pointer; padding:16px 0; font-weight:500; font-size:17px; }
  .lp-faq details p { padding-bottom:20px; }
  .lp-footer { display:flex; flex-wrap:wrap; gap:8px 26px; border-top:1px solid var(--border); padding:26px 0 0; font-size:15px; }
  #landingView .lp-footer a { color:var(--muted); text-decoration:none; padding:6px 0; }
  @media(max-width:900px) {
    .lp-nav { display:none; }
    .lp-hero, .lp-split { grid-template-columns:minmax(0,1fr); gap:40px; }
    .lp-hero { padding:44px 0 56px; }
    .lp-steps { grid-template-columns:minmax(0,1fr); gap:26px; }
    .lp-options { grid-template-columns:minmax(0,1fr); }
    .lp-options > div, .lp-options > div:first-child { padding:20px 0; border-left:0; border-top:1px solid var(--border); }
  }
  @media(max-width:560px) {
    body:has(.top.bare) .wrap { padding:12px 16px 36px; }
    .top.bare .wordmark { font-size:19px; }
    .top.bare button { padding:8px 13px; }
    .lp-cta > * { flex:1 1 100%; white-space:normal; }
    .lp-lead { font-size:17px; }
    .lp-day { padding:18px 16px; }
    .lp-section { padding:44px 0; }
    .lp-columns { grid-template-columns:minmax(0,1fr); gap:26px; }
  }
  .modal-card label { font-size:14px; letter-spacing:0; text-transform:none; }
  .modal-card .msg:empty { display:none; }
  .modal-card .msg { font-size:14px; margin:0 0 12px; min-height:0; }
  .modal-card .hint { font-size:14px; line-height:1.55; }
  .modal-card input, .modal-card select, .modal-card textarea { min-height:44px; font-size:16px; }
  .modal-card .link { background:none; border:0; min-height:0; padding:4px 0; text-decoration:underline; text-underline-offset:4px; }
  body:has(.top.bare) .modal .modal-close { width:40px; min-height:40px; font-size:22px; border:0; }
  .modal .tabs button { min-height:40px; }
`;
