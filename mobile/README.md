# Clocked for iPhone

Clocked records only sessions you start. Start and stop require a connection. The server supplies both timestamps and uses the phone’s time zone at clock-in. The timer keeps displaying elapsed time while offline. After a failed tap, pull to refresh to confirm what reached the server.

The **Timesheet** tab shows the same month as the web dashboard, including computer sessions, breaks, overtime, Tzav 8 and vacation days. You can add time or open a day to correct or delete a session, subject to your team’s permissions. If you see a team filter, choose a team or personal time before making changes. Edits require a connection and appear on the web after refreshing. Team management and sending timesheets stay on the web.

## Test with a Mac and Simulator

Use Xcode 16 or newer with an iOS 18 or newer iPhone runtime, Node 24 and XcodeGen. From the repository root, run

```sh
brew install xcodegen
npm ci --prefix worker
bash mobile/check.sh
node mobile/simulator-server.mjs
```

The check runs the Swift session tests, generates the Xcode project and builds the app and extension for Simulator. The server command starts a local Worker on 127.0.0.1 port 8788 with an isolated temporary D1 database. It prints a disposable login and seeds an overdue session. Leave it running and open `mobile/Clocked.xcodeproj` in Xcode. Run the **Clocked** scheme on an iPhone simulator in Debug.

Tap **Sign in to Clocked**, use the simulator email and password printed in Terminal, then choose **Connect iPhone**. Check that the browser closes and the timer appears. Tap the account icon to verify the email and server. Sign out and repeat to check reconnection. Restarting the local server creates a fresh account and invalidates earlier credentials. The **Local simulator** disclosure also accepts the printed test token for isolated UI checks. Never enter production credentials in this test build.

1. Under **Needs review**, shorten the eight-hour session, save and pull to refresh. It should appear in recent sessions.
2. Clock in. Check that the Live Activity shows elapsed time, then clock out from the Lock Screen and verify the completed row.
3. Add the small Home Screen widget and a rectangular or circular Lock Screen widget. Start from one and stop from the other. Check that a second start leaves the original start time intact.
4. Add Clocked in Control Center. On a supported iPhone, assign **Toggle Clock** under Settings → Action Button → Shortcut. Test both with Clocked in the background. Test a locked phone and check the expanded Dynamic Island button on hardware.
5. Disconnect the network before clocking out. Check that the app shows the error and keeps the last confirmed session. Reconnect, refresh, and clock out if still active.
6. Open **Timesheet**. Check that the month total matches the web dashboard, open a day, and step back a month. Add an overnight entry on a past date, edit it from the second day and verify both days on the web. Delete it and verify the original totals return. Repeat with add-only and restricted team permissions to check which actions are available.

## Run on an iPhone

Physical devices use the HTTPS host in `project.yml`. Use a staging Worker for device tests. Apply [migration 0030](../worker/migrations/0030_mobile_sessions.sql) and [migration 0031](../worker/migrations/0031_mobile_breaks.sql) before deploying the updated Worker. Deploy the Worker before shipping the app, because the Timesheet tab needs `/mobile/hours`. Set `CLOCKED_HOST` to the host without a scheme, and choose a unique `CLOCKED_ID` if necessary. Regenerate with `cd mobile && xcodegen generate`. Select your signing team for both targets and provision the same App Group, `group.<CLOCKED_ID>`, for both. Enable Live Activities for Clocked.

Tap **Sign in to Clocked** and use your existing account in the browser. Check the email shown before choosing **Connect iPhone**. Clocked returns to the app with a single-use code that expires in two minutes. The app exchanges it with its private PKCE verifier and saves the resulting device credential in Keychain. Widgets use a shared session cache.

Sign out from the account sheet to revoke this iPhone’s credential and remove its local cache. This requires connectivity. If you lose the phone, revoke its entry under **Settings → Desktop app and devices** on the web. Signing out leaves a running session active until clock-out or the eight-hour cap.

## Session rules

- The phone and laptop run independently. Closed intervals enter the existing timesheet calculation, which counts their union. Corrections preserve the server-timed phone record.
- Add **Pause or Resume** as a separate Lock Screen control alongside **Clocked**. When off the clock it offers Clock In.
- Tap Pause in the app, Live Activity or rectangular Lock Screen widget. The timer freezes until Resume. Clock Out during a break ends work at the pause. Each stretch of work appears separately in history and reports. Breaks do not extend the eight-hour limit.
- The server closes a session at eight hours even if the app never runs again. The existing minute cron or the next phone request applies the exact cutoff. No reminder notifications, Screen Time access or background usage monitoring.
- The app lists the last seven days of completed phone sessions plus every unresolved cap. You can confirm or shorten capped sessions. Ordinary edits respect team permissions.
- App Intents run in the app process so a control can start a Live Activity without opening the UI. iOS controls Live Activity visibility. Disabling or dismissing it leaves tracking active.
