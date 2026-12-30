# Clocked for iPhone

Clocked records only sessions you start. Start and stop require a connection. The server supplies both timestamps and uses the phone’s time zone at clock-in. The timer keeps displaying elapsed time while offline. After a failed tap, pull to refresh to confirm what reached the server.

The **Timesheet** tab shows the same month as the web dashboard, including computer sessions, breaks, overtime, Tzav 8 and vacation days. You can add time or open a day to correct or delete a session, subject to your team’s permissions. If you see a team filter, choose a team or personal time before making changes. Edits require a connection and appear on the web after refreshing. Team management and sending timesheets stay on the web.

## Live updates

While the app is open it holds a WebSocket to `/mobile/live`. The server sends a hint such as `{"type":"changed","what":["projects"]}` when something changes on another device, and the app then fetches projects and sessions again. An open Timesheet reloads too. The hint never carries data. The phone sends the text `ping` every 60 seconds and reconnects if `pong` does not come back within 15. While disconnected it refreshes every 60 seconds. The socket closes when the app leaves the foreground or you sign out.

With the app closed or the phone locked, the server updates the Live Activity through Apple's push service. The app uploads each activity's push token to `/mobile/activity`. If an upload fails, the next refresh repeats it. Lock Screen buttons draw the server's reply, then fetch its projects and sessions. Until that fetch returns, the Live Activity keeps the project it already shows, or shows none if Clock In just started it, so an old cache cannot bring an earlier project back there. The small Home Screen widget and the Clock tab show the project the phone last saved for that moment. Clock In does not wait for the new activity's push token to upload. That finishes afterwards, while iOS keeps the app running for a few more seconds.

An activity that was already running when you installed a version without push has no push token. It keeps running and its buttons work, but only the app updates it. The next session gets pushes.

## When widgets refresh

The widgets and controls draw what the app last saved on the phone. They never fetch anything themselves. The app fetches, saves and reloads them:

- Each time you open it, and while it is open as soon as something they show has changed.
- When one of its buttons runs.
- When the server sends a background push after a change on another device, such as a project switch or a finished computer session. The push carries no data and only tells the app to refresh. The app uploads its push token to `/mobile/push` at launch and removes it when you sign out. The server sends a phone at most one push every 20 minutes.
- When iOS gives the closed app a background refresh. The app asks for one no sooner than 30 minutes ahead. iOS picks the time, and can wait much longer for an app you rarely open.

Pushes and background refreshes do not run after you force-quit Clocked, until you open it again. A refresh in the background reloads the widgets only if something changed, because WidgetKit limits how often that may happen in a day.

The timer and the day total beside it count up without a reload. The widget has one timeline entry for now and one for each time it will look different, which are the eight-hour limit and midnight. Keep it that short. An earlier version added an entry for every minute, which Apple advises against and which probably caused the grey bars people saw instead of the widget. As a safety net the widget also draws itself again from the saved data, after about 30 minutes while a session runs, when it shows an error or when you are signed out, and after about an hour otherwise.

## Test with a Mac and Simulator

Use Xcode 16 or newer with an iOS 18 or newer iPhone runtime, Node 24 and XcodeGen. From the repository root, run

```sh
brew install xcodegen
npm ci --prefix worker
bash mobile/check.sh
node mobile/simulator-server.mjs
```

The check runs the Swift tests for sessions, projects, the timesheet and live sync, generates the Xcode project and builds the app and extension for Simulator. The server command starts a local Worker on 127.0.0.1 port 8788 with an isolated temporary D1 database. It prints a disposable login and seeds an overdue session. Leave it running and open `mobile/Clocked.xcodeproj` in Xcode. Run the **Clocked** scheme on an iPhone simulator in Debug.

Tap **Sign in to Clocked**, use the simulator email and password printed in Terminal, then choose **Connect iPhone**. Check that the browser closes and the timer appears. Tap the account icon to verify the email and server. Sign out and repeat to check reconnection. Restarting the local server creates a fresh account and invalidates earlier credentials. The **Local simulator** disclosure also accepts the printed test token for isolated UI checks. Never enter production credentials in this test build.

1. Under **Needs review**, shorten the eight-hour session, save and pull to refresh. It should appear in recent sessions.
2. Clock in. Check that the Live Activity shows elapsed time and that the Dynamic Island names the current project, if there is one. Then clock out from the Lock Screen and verify the completed row.
3. Add the small Home Screen widget and a rectangular or circular Lock Screen widget. Start from one and stop from the other. Check that a second start leaves the original start time intact.
4. Add Clocked in Control Center. On a supported iPhone, assign **Toggle Clock** under Settings → Action Button → Shortcut. Test both with Clocked in the background. Test a locked phone and check the expanded Dynamic Island button on hardware.
5. Disconnect the network before clocking out. Check that the app shows the error and keeps the last confirmed session. Reconnect, refresh, and clock out if still active.
6. Open **Timesheet**. Check that the month total matches the web dashboard, open a day, and step back a month. Add an overnight entry on a past date, edit it from the second day and verify both days on the web. Delete it and verify the original totals return. Repeat with add-only and restricted team permissions to check which actions are available.
7. Keep the Clock tab open and sign in to the web dashboard as the same user. Switch projects there. The phone should follow in about a second, without a pull to refresh. Repeat with the Timesheet tab open and add time on the web.
8. Clock in, open another app or lock the simulator, switch projects on the web, then tap Pause and Resume on the Lock Screen. The Live Activity must show the project chosen on the web. Do the same with the swap button.
9. Stop the local server with the app open. Within about a minute the app should say it could not confirm with Clocked, and tapping Pause should report the same error. A restarted server has a new account, so sign in again.
10. With four long project names, check that the chips fade out at the right edge and that the last one scrolls clear of the fade. Scroll the Clock tab to the end and check that the last row sits above the tab bar.

## Run on an iPhone

Physical devices use the HTTPS host in `project.yml`. Use a staging Worker for device tests. Apply [migration 0030](../worker/migrations/0030_mobile_sessions.sql) and [migration 0031](../worker/migrations/0031_mobile_breaks.sql), `0034_live_activity.sql` for Live Activity push tokens and `0039_device_push.sql` for background pushes, before deploying the updated Worker. Deploy the Worker before shipping the app, because the Timesheet tab needs `/mobile/hours`. Set `CLOCKED_HOST` to the host without a scheme, and choose a unique `CLOCKED_ID` if necessary. Regenerate with `cd mobile && xcodegen generate`. Select your signing team for both targets and provision the same App Group, `group.<CLOCKED_ID>`, for both. Enable Live Activities for Clocked.

The app target needs the **Push Notifications** capability on its App ID. The widget extension does not. `Clocked.entitlements` sets `aps-environment` from `APS_ENVIRONMENT` in `project.yml`, which is `development` in Debug and `production` in Release. The app sends the matching environment with each token, so the server knows which Apple host to use. The Worker needs the secrets `APNS_KEY`, `APNS_KEY_ID` and `APNS_TEAM_ID`. Without them everything works except updates to a closed app.

Tap **Sign in to Clocked** and use your existing account in the browser. Check the email shown before choosing **Connect iPhone**. Clocked returns to the app with a single-use code that expires in two minutes. The app exchanges it with its private PKCE verifier and saves the resulting device credential in Keychain. Widgets use a shared session cache.

Sign out from the account sheet to revoke this iPhone’s credential and remove its local cache. This requires connectivity. If you lose the phone, revoke its entry under **Settings → Desktop app and devices** on the web. Signing out leaves a running session active until clock-out or the eight-hour cap.

Check these by hand on a phone, because Simulator cannot prove them:

1. Clock in from the Lock Screen control with Clocked closed. Lock the phone and switch projects on a computer. The Live Activity should change within a few seconds.
2. Clock out from the web or another device. The Live Activity should disappear.
3. Install this version over the previous one during a running session. The activity should stay, and Pause, Resume and Clock Out should work.
4. Swipe the Live Activity away, open Clocked, and check that the new one also receives switches.
5. Turn on Airplane Mode, tap the swap button, then reconnect and open the app. It should show the server's project.
6. Sign out during a session. Later switches must not reach this phone.
7. Repeat the first check with a TestFlight build, which uses the production push environment.
8. With time from a computer today, clock in and look at the small Home Screen widget after an hour. It must show the timer, the project and the day total, not grey bars, and the total must go up each minute.
9. Leave Clocked closed but not force-quit, and switch projects on a computer. The small widget should follow within a few minutes. iOS can delay a background push, and a second switch within 20 minutes waits for the next one.

## Session rules

- The Clock tab and the small and rectangular widgets show the day's total on all your devices whenever it is more than the running session. Time from computers is as of the last refresh, so it can trail a computer that is working now. The Live Activity shows only the phone's session.
- The phone and laptop run independently. Closed intervals enter the existing timesheet calculation, which counts their union. Corrections preserve the server-timed phone record.
- Add **Pause or Resume** as a separate Lock Screen control alongside **Clocked**. When off the clock it offers Clock In.
- Tap Pause in the app, Live Activity, small Home Screen widget or rectangular Lock Screen widget. The circular widget only clocks in and out. The timer freezes until Resume. Pause and Resume show at once and the server's times replace the phone's when they arrive. If the server refuses or cannot be reached, the change is undone and Clocked shows the error. Clock Out during a break ends work at the pause. Each stretch of work appears separately in history and reports. Breaks do not extend the eight-hour limit.
- The server closes a session at eight hours even if the app never runs again. The existing minute cron or the next phone request applies the exact cutoff. No reminder notifications, Screen Time access or background usage monitoring.
- The app lists the last seven days of completed phone sessions plus every unresolved cap. You can confirm or shorten capped sessions. Ordinary edits respect team permissions.
- App Intents run in the app process so a control can start a Live Activity without opening the UI. iOS controls Live Activity visibility. Disabling or dismissing it leaves tracking active.
