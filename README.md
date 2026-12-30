# clocked

**Automatic desktop time tracking — no timers.**

[Live site](https://clocked.easytomanage.com) · [Download](https://clocked.easytomanage.com/download) · [Press kit](https://clocked.easytomanage.com/press)

A background tray app clocks you in/out from machine **power** and **session**
events, stores sessions locally in SQLite, and syncs them to a Cloudflare Worker
that emails a monthly report — whether or not your laptop is awake at month-end.

| | |
|--|--|
| **Desktop** | Open source (MIT), Windows/macOS/Linux tray, local SQLite source of truth |
| **[iPhone](mobile/README.md)** | Manual sessions, widgets and Live Activities on iOS 18+. Includes Mac build and Simulator instructions. |
| **Cloud** | Optional free hosted account for sync, dashboard, teams, email timesheets |
| **Self-host** | Point the app at your own Worker |

```
Desktop tray app (Rust)                     Cloudflare Worker (TypeScript)
  wake / unlock  -> clock in                  POST /sessions -> D1 (upsert by id)
  sleep / lock   -> clock out                 cron (per-user day, time, timezone)
  local SQLite (source of truth)   --HTTPS--> email provider: monthly timesheet
```

### Year recap

`/year` is a private, card-by-card look back at your own year: hours, busiest month,
usual start, breaks, time off and a working style. Optional music is generated in the
browser from your twelve months. The last card saves as an image, also made in the
browser, and can leave out your total hours. The dashboard links to it in December and
January; `/year?year=2025` opens any earlier year. Managers cannot see anyone else's.

### Why it exists

Most trackers make you babysit a timer. clocked uses what the operating system knows
(unlock, lock, idle, sleep) so freelancers and small teams get honest hours
without screenshots or keylogging. It only tracks **presence** (when you were
working). It doesn't record which apps, window titles or websites you use. It
does check whether a microphone or camera is on, so a call doesn't count as idle.
Updating from a version that could record apps and titles erases them from the
local database.

## Clock rules

These rules describe **Automatic**, the default. **Manual mode**, below, changes
when the clock starts.

- **Clock in:** system resume, session unlock, app start, activity after idle.
- **Clock out:** system suspend, session lock, shutdown, quit, idle timeout.
- **Idle:** after 15 min with no keyboard/mouse input the clock stops
  (`end_reason = idle`), backdated to the last input so the idle stretch isn't
  counted; the next input resumes it (`start_reason = active`). A countdown warns
  you 2 min before. When you come back, clocked asks whether to count the time
  you were away. Tracking is already running again, and ignoring the question
  leaves that time out. On Windows and macOS the question stays until you answer
  it or quit clocked, and several are asked one at a time. Tune with `idle_timeout_secs` in `config.toml` (seconds;
  `0` disables).
- **Manual pause (Automatic only):** the tray **Pause tracking** / **Resume tracking** toggle
  stops the clock (`reason = manual`). The pause holds while you keep working,
  but the next time you open the machine (wake / unlock / app start) it clears
  automatically and tracking resumes — so you never have to remember to unpause
  after closing the laptop. Toggle **Resume tracking** to resume immediately.
- **After-hours prompt (Automatic only):** if you wake/unlock/launch the computer outside your
  configured working hours, clocked asks whether you're working. Nothing is
  tracked until you answer. **Yes** counts from when it asked, **From now** starts
  at your answer, and **Not working** keeps you clocked out for that evening. On
  Windows and macOS the question stays if you lock the computer or leave it idle,
  and time away isn't counted. When your work hours start, tracking begins and
  clocked asks about the earlier stretch separately. On Linux the question closes
  in those cases. Resuming tracking yourself closes it everywhere. Set `work_start` / `work_end` / `work_days`
  in `config.toml` (blank times disable it; overnight windows like
  `22:00`–`06:00` are supported).
- **Manual mode:** for people without set hours. Turn it on with **Settings → Hours →
  Clock in → Manual**, or `clock_in = "manual"` in `config.toml`, where any other
  value means automatic. Restart clocked after editing the file. On Linux the choice
  is in **Settings…**, above the work hours. It applies to that computer only.
  - Nothing is tracked until you click **Clock in** on the tray card or menu.
    **Clock out** stops it. They replace Pause and Resume.
  - Locking, sleep and the idle timeout also stop the clock. With the idle timeout
    off, a computer left awake and unlocked keeps counting until you clock out.
  - A computer that wakes by itself doesn't count as you coming back. You are back
    when you unlock it, or use the keyboard or mouse after it wakes. On Linux this
    needs a desktop with the idle-notify protocol.
  - When you come back after locking, sleep or the idle timeout stopped a running
    clock, what happens depends on how long you were away:
    - Under 3 minutes, the clock resumes and leaves the time away out.
    - From 3 minutes to 4 hours, clocked asks "Are you still working?" and tracks
      nothing until you answer. **Yes, since 1:02 PM** counts from when you got back.
      **Yes, count the 45 min** also counts the time away. **Not working** clocks you
      out. So does closing the dialog on Linux, or on Windows with a screen reader.
    - After more than 4 hours you are clocked out. Click **Clock in** to start again.
  - Clicking **Clock in** while that question is open starts the clock from now and
    closes the question. On Windows and macOS, clocked then asks about the time you
    were away and the time since you got back, for example "Were you working 12:00
    to 12:30 PM?", each with **Count it** or **Leave it out**. A stretch under a
    minute is skipped. Linux leaves that time out.
  - If you use the computer and leave again without answering, the question closes and
    clocked asks a new one when you return, however short the absence. After more
    than 4 hours you are clocked out instead. Windows and macOS also ask "Were you
    working ...?" about the earlier time.
  - If you don't touch the computer, the question closes when the computer locks or
    sleeps, or when the idle timeout runs out. When you return, clocked asks again
    about the whole time away, or clocks you out if that is more than 4 hours.
  - Before you clock in and after you clock out, clocked never asks "Are you still
    working?". On Windows and macOS, "Were you working ...?" questions about earlier
    time stay until you answer them.
  - Work hours are ignored, including hours a manager assigned. A team's inactivity
    limit still applies.
  - Restarting the app or the computer leaves you clocked out and drops unanswered
    questions.
  - Switching to Manual while the clock is running leaves it running.
- On Windows and macOS, questions and warnings slide in at the right edge of the screen
  without taking keyboard focus. They don't appear in screen shares and wait while
  an app is full screen. To put a question off, click the dash in its corner, or
  press Esc with the pointer on it; a small **?** tab brings it back. With a screen
  reader running on Windows, clocked uses standard dialogs instead. Linux uses
  its own dialogs and notifications.
- At most one open session at a time.
- If the app dies with a session open (crash / hard power-off), the next launch
  closes it at the last heartbeat (`end_reason = crash`).

A **session** is one continuous present-span. The monthly report prints **one row
per session**, tab-separated, in your configured timezone:

```
Monday, June 29, 2026	10:00	18:00
```

Sessions crossing local midnight are split so each row stays within one day.

---

## Part 1 — Desktop app

### Build & run

```sh
cargo build --release
# Windows: target/release/clocked.exe (no console window)
# Linux/macOS: target/release/clocked
```

#### Linux (Wayland)

The Linux app uses GTK 3 + Ayatana AppIndicator for its tray, the standard
Wayland `ext-idle-notify-v1` protocol for exact idle time, Secret Service for
the sync token, and logind/desktop integration for lock and suspend handling.
Hyprland on Omarchy is fully supported; other Wayland desktops work when they
provide the idle-notify protocol and update logind's `LockedHint`.

Choose **Settings…** from the tray menu to edit sync, idle, goal, working-hours,
privacy, and startup options in a native GTK panel. Saving applies the changes
to the running tracker immediately. Under **Clock in**, choose **Automatic** or
**Manual**. Manual greys out the work hours and days and keeps their values.

On Arch/Omarchy, install build dependencies if needed and install for the
current user:

```sh
omarchy pkg add base-devel rust gtk3 libayatana-appindicator libsecret wayland wayland-protocols
./packaging/linux/install.sh
~/.local/bin/clocked
```

The installer adds a launcher and enables start-at-login through the standard
XDG autostart directory. No root access is required.

Tagged releases also include a prebuilt
`clocked-linux-x86_64-ubuntu-24.04.tar.gz`. Extract it and run `./install.sh`
from the extracted directory; GTK 3, Ayatana AppIndicator, Wayland, and
`secret-tool` must be installed by the system package manager.

### Deploy a desktop release

After committing your changes, run:

```powershell
.\deploy.ps1
```

The script reads the version from `Cargo.toml`, runs tests, builds the Inno Setup
installer, pushes the current branch, creates/pushes tag `v<version>` if needed,
and creates or updates the matching GitHub Release with the installer asset.
Bump `Cargo.toml` first when you want installed apps to detect a new update.

Run `clocked.exe`. It creates `%APPDATA%\clocked\data\` containing:

- `clocked.db` — sessions
- `config.toml` — sync settings (written as a blank template on first run)
- `clocked.log` — diagnostics

Right-click the tray icon for a short status (tracking / today), **Pause** (**Clock in** or **Clock out** in Manual mode), **Open timesheet**,
**Settings**, **Sign in** until the computer is connected, optional **Sync now**, **Check for updates**, and **Quit**. When a
newer release exists the update line becomes a download link; otherwise it
re-checks GitHub.

In **Settings**, **Hours → Clock in** switches between **Automatic** and **Manual**.
Manual hides the work hours and days, and they come back unchanged when you switch
to Automatic. The window edits `config.toml` (sync, idle, goal, clock-in mode,
working hours) plus:

- **Start at login** — enabled by default by the installer; a per-user
  `HKCU\...\Run` entry runs clocked at each Windows **sign-in** (not on
  lock/unlock).
- **Keep clocked running** — a per-user Scheduled Task (`clocked-keepalive`) that
  relaunches clocked at **logon and on workstation unlock**. Combined with the
  single-instance guard, unlocking after a quit brings it back.

On macOS, click the menu bar icon for the same card as on Windows, and right-click
it for the menu. **Settings** has the same tabs, including **Clock in** under
**Hours**, but no **Keep running**.

If you belong to a team, the card shows who your hours go to in place of the app
name. Click it to switch between your teams and **Personal**.

Signing in with a different account on a computer sets the previous account's
unsent time and projects aside. They are sent when that account signs in there
again.

Local-only mode works with no config — it just won't sync or email.

While signed in, Clocked listens for changes to projects and tracking settings.
It checks projects every 15 minutes while connected and every minute if the live
connection is unavailable. The live socket connects directly. On networks that
require a system proxy, Clocked uses the one-minute HTTP check.

Picking the highlighted project confirms it as your
latest choice, even if another device switched projects while you were offline.

### Enable syncing

Click the tray icon and choose **Sign in** (**Sign in…** on Linux).
Your browser opens the Clocked website. Sign in there, choose **Connect
computer**, and syncing starts. The computer appears by name under **Settings →
Desktop app and devices**, where you can revoke it without disconnecting your
other devices.

To connect by hand instead, add a named device on that page and copy the **sync
token** it shows you (starts with `clk_`). Paste it into **Settings → Account →
Sync token** on Windows and macOS, or **Settings → Advanced settings → Sync token** on
Linux, and click **Save**.

The app defaults to `https://clocked.easytomanage.com`. For self-hosted installs,
change the server in the same place first. These settings are saved
in `%APPDATA%\clocked\data\config.toml`:

```toml
worker_url   = "https://clocked.easytomanage.com"
bearer_token = "<the clk_… token from your account's dashboard>"

# Optional behavior tuning (defaults shown):
idle_timeout_secs = 900   # auto clock-out after 15 min idle; 0 disables
target_hours      = 8     # daily goal shown in the tray; 0 hides it

# "automatic" clocks in when you open the computer. "manual" waits until you
# click Clock in; locking, sleep and inactivity still stop the clock.
clock_in = "automatic"

# Working hours, ignored when clock_in is "manual". Opening the computer outside
# these prompts "Are you working?".
# Blank work_start/work_end (or empty work_days) disables the prompt.
work_start = "09:00"
work_end   = "17:00"
work_days  = ["Mon", "Tue", "Wed", "Thu", "Fri"]
```

The app uploads recorded time every minute, on startup and resume, and via **Sync now**.
While a session is open, uploads update the same session through its latest
heartbeat. Windows and macOS attempt a final upload before sleep. Linux uses
logind's sleep notification and a brief delay inhibitor for the same attempt.
If logind is unavailable, periodic uploads and resume detection remain active.
Failed uploads stay pending for retry. Time that has never uploaded cannot appear
in a cloud report while the computer is offline.

---

## Part 2 — Cloudflare Worker

### One-time setup

```sh
cd worker
npm install

# 1. Create the D1 database, then paste its id into wrangler.jsonc (database_id).
npx wrangler d1 create clocked

# 2. Apply schema to the remote DB.
npx wrangler d1 migrations apply clocked --remote

# 3. Set the better-auth signing secret (any long random string).
#    Per-account clk_ tokens are preferred. A legacy global BEARER_TOKEN is only
#    honored if you also set ALLOW_LEGACY_BEARER_TOKEN=true (not recommended).
npx wrangler secret put BETTER_AUTH_SECRET
# Default email provider. See "Switch email providers" below for alternatives.
# Only needed if you select EMAIL_PROVIDER=resend instead of Cloudflare.
# npx wrangler secret put RESEND_API_KEY

# 4. Edit wrangler.jsonc:
#      REPORT_TZ       -> your IANA timezone, e.g. "America/New_York"
#      BETTER_AUTH_URL -> this Worker's public URL (used for sign-up/session cookies)
#      MAIL_FROM       -> an address on your provider-verified sending domain

npm run deploy
```

### Production deployment

The production Worker and D1 database are in **Edusi@easytomanage.com's Account**.
The site is <https://clocked.easytomanage.com>. Deploy from `worker` with
`npm run deploy`; the root `deploy.ps1` publishes desktop releases separately.
Apply new D1 migrations with `npm run migrate:remote` before you deploy.

To finish outbound email setup, onboard **clocked.easytomanage.com** under
**Compute > Email Service > Email Sending** in edusi. The configured sender is
`timesheet@clocked.easytomanage.com`. The Worker already has its `EMAIL` binding
and `EMAIL_PROVIDER=cloudflare`. Sending remains unavailable until the domain
is verified; ordinary recipients require Workers Paid. Email Sending does not
require moving the apex domain's incoming mail to Cloudflare.

Add this authorized redirect URI to the existing Google OAuth web client:
`https://clocked.easytomanage.com/api/auth/callback/google`. Until it is
registered, Google sign-in returns `redirect_uri_mismatch`. The migrated
credentials remain configured; desktop token login works independently.

The old `clocked.daviddusi.com` Worker forwards API, desktop policy, and sync
requests to production and redirects web pages to the new domain. Its cron
schedule is empty. Keep it running while installed desktop clients use the old
address. To redeploy that compatibility Worker, run
`npx wrangler deploy --config legacy/wrangler.jsonc` from `worker`.

Run `node scripts/verify-deployment.mjs` from `worker` to check both live domains
without sending mail. New desktop builds default to the new domain; existing
release downloads continue to work through the compatibility Worker.

### Switch email providers

All outgoing email uses `worker/src/email-provider.ts`, including verification,
password resets, invitations, account approvals, sales enquiries, and timesheets
with CSV attachments. Set `EMAIL_PROVIDER` in `worker/wrangler.jsonc` to `resend`,
`cloudflare`, or `ses`. If omitted, it defaults to Resend. For local development,
set it in `.dev.vars`. An invalid provider or missing credentials returns an error.

To migrate from Resend to Cloudflare Email Sending:

1. In the Cloudflare account that hosts this Worker, open **Compute > Email
   Service > Email Sending** and onboard the sending domain used by `MAIL_FROM`.
   The domain must use Cloudflare DNS. Wait for the required DNS records to verify.
   Sending to arbitrary recipients requires Workers Paid; recipient verification
   is not required once the sending domain is onboarded.
2. Uncomment `"send_email": [{ "name": "EMAIL" }]` in `worker/wrangler.jsonc`.
   Set `"EMAIL_PROVIDER": "cloudflare"`. Keep `MAIL_FROM` on the verified domain.
   This binding uses the Worker's account and needs no email API key.
3. Run `npm test`, `npm run typecheck`, and `npm run deploy` from `worker`.
4. Use the dashboard to send a test report to an address you control. Check its
   HTML, plain text, and CSV attachment. Test a verification or password-reset
   email and check delivery in Cloudflare's outbound email activity logs.
5. After confirming delivery, remove the unused Resend secret if desired. To
   roll back, restore the secret, set `EMAIL_PROVIDER` to `resend`, and redeploy.

For local Cloudflare sending, `remote: true` on the binding connects to the live
service and sends real emails. Without it, local simulation does not prove inbox
delivery. Check the account's daily quota before a large report run. Cloudflare
currently limits each message to 50 recipients and 5 MiB including attachments.
See [Cloudflare setup](https://developers.cloudflare.com/email-service/get-started/send-emails/)
and [sending limits](https://developers.cloudflare.com/email-service/platform/limits/).

To use Amazon SES, verify the sender domain in the intended AWS region, enable
DKIM, and request production access to send to unverified recipients. Set
`EMAIL_PROVIDER` to `ses` and `SES_REGION` in Wrangler vars, for example
`eu-central-1`. Store credentials as secrets:

```sh
npx wrangler secret put SES_ACCESS_KEY_ID
npx wrangler secret put SES_SECRET_ACCESS_KEY
# Only for temporary credentials; these must be refreshed before expiry:
npx wrangler secret put SES_SESSION_TOKEN
```

Use credentials authorized for `ses:SendEmail` on your verified sending identity.
Deploy and test as above. The adapter signs SES v2 requests with SigV4 using
`aws4fetch`. It supports HTML, text, reply-to, multiple recipients, and attachments.
See [SES production access](https://docs.aws.amazon.com/ses/latest/dg/request-production-access.html).

Providers submit messages once per call. A call is never repeated on its own, and
there is no fallback to another provider. A scheduled report that did not succeed
is tried again 5, 15 and 60 minutes after its scheduled time. An ambiguous timeout
can mean the email was already accepted, so a retry can deliver a second copy.
A retry goes to every recipient, including any who already got the report. The
exception is Cloudflare refusing only some recipients for a reason a retry cannot
fix, such as a suppressed address. That report counts as sent, so the others do
not get it again, and the refusal is logged as a failed report.
A successful result means provider acceptance, not inbox delivery.
Report submissions are recorded in `sent_reports` after success; a crash between
provider acceptance and that database write can still cause a duplicate. Switching
providers does not transfer delivery logs, suppression lists, or bounce handling.
Check delivery monitoring and suppressions with the chosen provider before cutover.

### Invite managers and workers

The landing page's **Request access** form emails `ADMIN_INBOX` with the person's
name, reply-to email, individual or team request, and optional message and team
details. Requests do not create accounts or grant access. Review the email,
then send the appropriate invitation from the operator dashboard.

New accounts require a pending, unexpired invitation for their email address.
This applies to email/password signup and Google account creation. Existing
approved accounts keep access.

Sign in with the verified operator account, `ADMIN_INBOX` in `worker/src/email.ts`.
In **Invite someone**, choose **Team manager**, then enter their email and team name.
Clocked creates a separate team and sends an invitation that expires in seven
days. The invited manager becomes its owner when they verify their email and
open the invitation. The operator does not become a member of that team.
If email delivery fails, copy the saved invitation link from the same form.

Choose **Individual** to invite someone without a team. After verifying their
email and accepting the invitation, they can track time and manage their own
timesheets and delivery settings. No team is created. They can accept a team
invitation later. Only the operator can send these invitations or start new
teams; individuals and workers cannot invite others. Individual invitations
also expire after seven days.

Managers invite workers from **Team** by entering an email and selecting
**Worker**. Select **Manager** to invite another manager into that same team.
Recipients can create an account or sign in with an existing individual account.
Opening the invitation with the matching verified email joins the team and
approves access automatically. Existing accounts retain their recorded time;
their team controls timesheet delivery after they join.

For accounts created before invite-only onboarding, the existing approval links
and command still work. The command does not create an account or send email:

```sh
npm run users:approve -- person@example.com
```

Run `npm run verify:onboarding` in `worker` to check invite-only signup, manager
provisioning, and an existing individual account joining a team against an
isolated local Worker and D1 database. Add `-- --serve` to inspect the fixture.
It has no email credentials and does not send external email.

### Live sync

Changes made on one device or in the dashboard reach the account's other
connected devices in about a second. Each app keeps one WebSocket open to the
Worker, which holds an account's connections in a `LiveAccount` Durable Object.
The Worker only says what changed. Devices then fetch it from the usual
endpoints, so older app versions keep working and nothing depends on the
connection.

To roll it out, apply the migrations first (`npm run migrate:remote`), then
deploy the Worker. The new code reads `live_activity` and `device_push` for
every change it announces, so a Worker deployed without `0034_live_activity.sql`
and `0039_device_push.sql` sends no hints. The deploy creates the Durable Object
class, so `wrangler rollback` cannot go back past it.

A finished computer session is announced the same way, so a phone or a second
computer shows the new day total in about a second. The once-a-minute upload of
a running session is not announced.

An iPhone app that is closed cannot hold the WebSocket. For those phones the
Worker sends a silent background push when something the widgets show changed
on another device: a project switch, a session change from another phone, or a
finished computer session. The push carries no data. It wakes the app, which
fetches the change and redraws its Home Screen widget and controls. Each phone
gets at most one such push every 20 minutes, and iOS may delay or drop them, so
the widget can trail the Lock Screen activity. A phone that was force-quit gets
nothing until the app is opened.

iPhone Lock Screen updates also need an APNs key from the Apple Developer
account. Create a key with **Apple Push Notifications service** enabled for both
sandbox and production, then set:

```sh
npx wrangler secret put APNS_KEY       # the contents of the .p8 file
npx wrangler secret put APNS_KEY_ID    # the key's 10-character ID
npx wrangler secret put APNS_TEAM_ID   # the 10-character team ID
```

Until all three are set, Lock Screen updates and background pushes are skipped and
everything else works.

Run `npm run verify:live` in `worker` to test live sync with real WebSocket
clients against a temporary local Worker and database. It does not contact Apple.

### Manager-assigned working hours

In the dashboard, open **Team > Working hours**. Choose **Team default**, set
the shift start/end and working days, then save. Select a person in **Schedule
for** to give them different hours. **Use team default** removes their override.
For the team default, **Use personal settings** restores each person's desktop
hours. **Turn off the after-hours prompt** is an explicit assignment and can
also be set per person.

Hours use each computer's local timezone. Selected days name the day a shift
starts: Friday 22:00 to 06:00 includes Saturday morning. These settings control
the after-hours prompt; tracking does not stop automatically at shift end.
A computer in Manual mode ignores them, and managers can't set that mode.

Updated desktop apps fetch assignments on their first sync and refresh them every
15 minutes and when the server reports a change. Use **Sync now** to fetch a
change immediately. The next tracking decision or heartbeat applies it without
a restart. Offline computers retain their last assignment. Personal config.toml
hours remain intact and apply again after an assignment ends. If a person belongs
to multiple teams, their earliest membership supplies working hours.

To roll out this feature, apply D1 migration `0019_working_hours.sql`, deploy the
Worker, and distribute the updated desktop app. Existing desktop versions keep
using their personal hours. Run `node scripts/verify-working-hours.mjs` from
`worker` to verify the APIs with isolated local accounts and D1 data.

### User list

List every registered app account, including verification and approval status,
organizations, and roles:

```sh
npm run users:list
npm run users:list -- --local
```

These operator commands use Wrangler's D1 access: they are not available to
regular app users. Anyone with Cloudflare credentials that can execute queries
against the `clocked` D1 database can run them.

### Endpoints

| Method | Path                        | Auth    | Purpose                                          |
|--------|-----------------------------|---------|--------------------------------------------------|
| GET    | `/`                         | –       | landing page + dashboard (single self-contained app) |
| GET    | `/health`                   | –       | health check                                     |
| POST   | `/api/auth/sign-up/email`   | –       | create an account (better-auth)                  |
| POST   | `/api/auth/sign-in/email`   | –       | sign in (better-auth)                            |
| GET    | `/api/token`                | Cookie  | legacy first-token view (created on first read)   |
| GET    | `/api/tokens`               | Cookie  | list this account's named device tokens           |
| POST   | `/api/tokens`               | Cookie  | mint an additional named device token             |
| DELETE | `/api/tokens/:id`           | Cookie  | revoke one device token without affecting others  |
| POST   | `/api/token/regenerate`     | Cookie  | legacy revoke-all + reissue endpoint               |
| GET    | `/api/hours?period=YYYY-MM` | Cookie  | this account's per-day hours (dashboard)         |
| POST   | `/sessions`                 | Bearer  | ingest synced sessions for the token's account (upsert by id) |
| POST   | `/activity`                 | Bearer  | app totals from older desktop versions |
| GET    | `/desktop/live`, `/mobile/live` | Bearer | WebSocket that reports changes (see Live sync) |
| POST, DELETE | `/mobile/activity`    | Bearer  | register or remove a Lock Screen activity's push token |
| POST, DELETE | `/mobile/push`        | Bearer  | register or remove the phone's token for silent background pushes |
| GET    | `/preview?period=YYYY-MM`   | Cookie  | this account's report body (no email)            |
| POST   | `/send-test?period=YYYY-MM` | Cookie  | build **and email** this account's report now (bypasses gate) |

Sign-up is invite-only. Verified accounts that accepted an invitation can mint
named `clk_` Bearer tokens. Each account only sees its own sessions. The desktop app authenticates its sync with that
token; a global `BEARER_TOKEN` secret, if set, still works as a legacy fallback
(those sessions land unattributed to any account).

### Automatic timesheet emails

A cron checks each account's dashboard-configured **day, time, and IANA
timezone**, emailing its **previous full calendar month**. Sends are tracked per
account and team in the `sent_reports` table, so a person in two teams appears in
each team's report. Existing accounts default to the
original 06:00 UTC schedule. Each account's recipient is the address it set in
the dashboard, falling back to its sign-up email. Team managers control the
shared delivery schedule for their members.

Choose a delivery time and timezone. The preview shows the next email and the
dates it covers as you change the schedule.

- **Weekly** sends the previous seven complete days on your chosen weekday.
- **Every 2 weeks** sends the previous 14 complete days. Choose a weekday and
  starting date to select the first delivery and which weeks repeat.
- **Twice a month** sends the 1st–15th on the 16th and the rest of the month
  on the 1st of the next month.
- **Monthly** sends the previous calendar month on your chosen day.

Turn off **Email automatically** to stop scheduled delivery. Apply migrations
through `0038_sent_reports_scope.sql` before deploying the updated Worker. Apply
0038 and deploy back to back, at a time when no team's scheduled send is due.
Otherwise a team report sent between the two steps can go out twice.
Existing weekly and monthly schedules keep their settings.

---

## Testing

### Desktop app
- `cargo test` — session state machine + crash recovery.
- Run `clocked.exe`, lock (Win+L) / unlock, sleep / wake; inspect
  `clocked.db` and `clocked.log`. Force-kill mid-session, relaunch → the open
  session is closed at ~last heartbeat with `end_reason = crash`.

### Worker (locally, no email)
```sh
cd worker
printf 'BEARER_TOKEN="devtoken"\nBETTER_AUTH_SECRET="dev-only-secret-change-me"\nBETTER_AUTH_URL="http://localhost:8787"\n' > .dev.vars
npx wrangler d1 migrations apply clocked --local
npm run dev   # serves the app + APIs on http://localhost:8787 (better-auth needs the vite build)

# in another shell — sign up, grab the account's token, sync a session, read hours:
BASE=http://localhost:8787
curl -s -c cj.txt -X POST $BASE/api/auth/sign-up/email -H 'content-type: application/json' \
  -d '{"email":"you@example.com","password":"supersecret12","name":"You"}'
TOK=$(curl -s -b cj.txt $BASE/api/token | sed -n 's/.*"token":"\(clk_[^"]*\)".*/\1/p')
curl -s -X POST $BASE/sessions -H "Authorization: Bearer $TOK" -H 'content-type: application/json' \
  -d '{"sessions":[{"id":"t1","start_utc":"2026-06-30T02:00:00Z","end_utc":"2026-06-30T05:00:00Z","start_reason":"unlock","end_reason":"suspend"}]}'
curl -s -b cj.txt "$BASE/api/hours?period=2026-06"
```
