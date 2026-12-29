// Signed-in workspace: Timesheets and Stats pages, plus its dialogs. Settings keeps
// the existing device, privacy, delivery, working-hours and inactivity controls and
// their element ids, so their established handlers still drive them.
const SETTINGS_ICON = `<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m9.5 3-.5 2a7.5 7.5 0 0 0-1.8 1L5.3 5.5 3 9.5 4.5 11a7.5 7.5 0 0 0 0 2L3 14.5l2.3 4 1.9-.5A7.5 7.5 0 0 0 9 19l.5 2h5l.5-2a7.5 7.5 0 0 0 1.8-1l1.9.5 2.3-4-1.5-1.5a7.5 7.5 0 0 0 0-2L21 9.5l-2.3-4-1.9.5A7.5 7.5 0 0 0 15 5l-.5-2z"/><circle cx="12" cy="12" r="3"/></svg>`;

export const WORKSPACE_MARKUP = /* html */ `
<div id="workspace" class="ws hidden">
  <header class="ws-header">
    <div class="ws-brand">
      <div class="logo" aria-hidden="true"></div>
      <div class="wordmark">clocked<small>.</small></div>
      <span id="wsName" class="ws-name"></span>
    </div>
    <label id="wsTeamSwitch" class="ws-team-switch hidden"><span class="sr-only">Team workspace</span><select id="wsTeam" aria-label="Team workspace"></select></label>
    <div class="ws-actions">
      <button id="wsSettings" class="text-button" type="button" aria-haspopup="dialog">${SETTINGS_ICON}<span class="settings-label">Settings</span></button>
      <button id="wsAccount" class="ws-avatar" type="button" aria-haspopup="dialog" aria-label="Your account"></button>
    </div>
  </header>
  <nav class="ws-nav" aria-label="Workspace pages">
    <button type="button" id="wsGoTeam" class="hidden" data-action="go-team">Team</button>
    <button type="button" id="wsHome" data-page="timesheets">Timesheets</button>
    <button type="button" id="wsGoMine" class="hidden" data-action="go-mine">My timesheet</button>
    <button type="button" data-page="stats">Stats</button>
    <a id="wsYear" class="ws-year-link hidden" href="/year"></a>
  </nav>
  <div id="workBar" class="ws-toolbar hidden">
    <p>New time goes to <strong id="workActive"></strong> <button id="workOpen" class="text-button" type="button" aria-haspopup="dialog">Switch or move hours</button></p>
    <div id="projectSwitch" class="project-controls"></div>
    <label id="workFilterLabel">Show <select id="workFilter"></select></label>
  </div>
  <dialog id="dlgWork" aria-labelledby="workTitle">
    <div class="ws-dialog">
      <div class="ws-dialog-head"><h2 id="workTitle">Working for</h2><button type="button" data-close aria-label="Close">&times;</button></div>
      <label for="workTarget">Active on all devices</label><select id="workTarget"></select>
      <p class="sub">Switching now keeps your past hours and memberships. If you're clocked in, time from this moment goes to the new team.</p>
      <div class="ws-actions-row"><button type="button" class="primary" id="workSwitch">Switch now</button></div>
      <details id="workHistory"><summary>Move past hours or leave a team</summary>
        <form id="workMove">
          <label for="workFrom">From</label><select id="workFrom"></select>
          <label for="workTo">To</label><select id="workTo"></select>
          <label for="workDate">First day with the new team</label><input id="workDate" type="date" required>
          <p class="sub" id="workZone"></p>
          <label><input style="width:auto" type="checkbox" id="workLeave"> Leave the previous team after its last day</label>
          <p id="workLeaveHint" class="sub" hidden>Transfer ownership before leaving this team. You can still move hours.</p>
          <p class="sub">Only hours for the selected source from this date onward move. Earlier records stay with the previous team. Emails already delivered cannot be recalled.</p>
          <div class="ws-actions-row"><button type="submit" id="workReview">Review move</button></div>
        </form>
      </details>
      <div class="ws-feedback" id="workMsg" role="status"></div>
    </div>
  </dialog>
  <main id="wsMain" class="ws-main" tabindex="-1"></main>
  <div id="wsToast" class="ws-toast" role="status"></div>

  <dialog id="dlgDuty" aria-labelledby="dlgDutyTitle">
    <div class="ws-dialog">
      <div class="ws-dialog-head"><h2 id="dlgDutyTitle">Tzav 8 reserve duty</h2><button type="button" class="text-button" data-close aria-label="Close">&times;</button></div>
      <form id="dutyForm">
        <fieldset id="dutyFields">
          <div id="dutyHistory" hidden>
            <select id="dutyPeriod" aria-label="Saved duty period"></select>
            <button type="button" id="dutyNew">+ New period</button>
          </div>
          <div id="dutyDates">
            <label>Start date<input type="date" id="dutyStart" required /></label>
            <label>End date<input type="date" id="dutyEnd" required /></label>
          </div>
          <p id="dutySummary"></p>
          <h3>Documents <span>Optional</span></h3>
          <div id="dutyFiles"></div>
          <input type="file" hidden id="dutyPick" accept=".pdf,.jpg,.jpeg,.png" />
          <p class="duty-hint">PDF, JPG or PNG &middot; Up to 5 MB each <a href="https://www.miluim.idf.il/" target="_blank" rel="noopener noreferrer">IDF reserves portal &#8599;</a></p>
          <div class="duty-share"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" aria-hidden="true"><rect x="4" y="10" width="16" height="12" rx="3"/><path d="M7 10V7a5 5 0 0 1 10 0v3M12 15v3"/></svg><span id="dutySharing"></span></div>
          <div class="duty-footer">
            <button type="button" id="dutyRemove" class="text-button">Delete period</button>
            <button type="button" id="dutyBack" class="text-button">Cancel</button>
            <button class="primary" id="dutySave">Save period</button>
          </div>
        </fieldset>
      </form>
      <div id="dutyMsg" class="ws-feedback" role="status"></div>
    </div>
  </dialog>
  <dialog id="dlgDay" aria-labelledby="dlgDayTitle"><div class="ws-dialog" id="dlgDayBody"></div></dialog>
  <dialog id="dlgEdit" aria-labelledby="dlgEditTitle"><div class="ws-dialog" id="dlgEditBody"></div></dialog>
  <dialog id="dlgSheet" class="ws-sheet" aria-labelledby="dlgSheetTitle"><div class="ws-dialog sheet" id="dlgSheetBody"></div></dialog>
  <dialog id="dlgSend" aria-labelledby="dlgSendTitle"><div class="ws-dialog wide" id="dlgSendBody"></div></dialog>
  <dialog id="dlgPreview" aria-labelledby="dlgPreviewTitle"><div class="ws-dialog extra-wide" id="dlgPreviewBody"></div></dialog>
  <dialog id="dlgAccount" aria-labelledby="dlgAccountTitle"><div class="ws-dialog" id="dlgAccountBody"></div></dialog>
  <dialog id="dlgMember" aria-labelledby="dlgMemberTitle">
    <div class="ws-dialog ws-settings">
      <div class="ws-dialog-head"><h2 id="dlgMemberTitle">Member</h2><button type="button" class="text-button" data-close aria-label="Close">&times;</button></div>
      <p id="memberSettingsSub" class="sub"></p>
      <details open><summary><span>Expected working hours<small id="memberHoursSummary">Team default unless you set hours for this person</small></span></summary><div class="body" id="memberHoursSlot"></div></details>
      <details id="memberRemoveSection"><summary><span>Remove from team<small>They keep their account and recorded time</small></span></summary>
        <div class="body"><p class="hint">Removing someone stops their timesheets from appearing here and in team delivery.</p>
          <button type="button" id="memberRemove" class="danger">Remove from team</button><div id="memberRemoveMsg" class="ws-feedback" role="status"></div></div></details>
    </div>
  </dialog>
  <dialog id="dlgInvite" aria-labelledby="dlgInviteTitle">
    <div class="ws-dialog">
      <div class="ws-dialog-head"><h2 id="dlgInviteTitle">Invite member</h2><button type="button" class="text-button" data-close aria-label="Close">&times;</button></div>
      <form id="inviteForm">
        <label for="inviteEmail">Email</label>
        <input id="inviteEmail" type="email" placeholder="name@company.com" required autocomplete="off" />
        <label for="inviteRole">Role</label>
        <select id="inviteRole"><option value="member">Worker</option><option value="admin">Manager</option></select>
        <p class="sub" style="margin-top:10px">Workers see only their own hours. Managers see and correct everyone's, and do not have to record their own.</p>
        <div id="inviteMsg" class="ws-feedback" role="status"></div>
        <div id="inviteLinkBox" class="invitelink hidden">
          <input id="inviteLink" type="text" readonly aria-label="Invite link" />
          <button id="copyInvite" type="button">Copy link</button>
        </div>
        <div class="ws-actions-row"><button type="button" data-close>Close</button><button id="inviteBtn" class="primary" type="submit">Send invitation</button></div>
      </form>
      <h3 style="margin-top:24px">Pending invitations</h3>
      <div id="pendingInvites" class="ws-pending"></div>
    </div>
  </dialog>

  <dialog id="dlgSettings" aria-labelledby="dlgSettingsTitle">
    <div class="ws-dialog wide ws-settings">
      <div class="ws-dialog-head"><h2 id="dlgSettingsTitle">Settings</h2><button type="button" class="text-button" data-close aria-label="Close">&times;</button></div>

      <div class="ws-settings-tabs" role="tablist" aria-label="Settings scope">
        <button id="settingsPersonalTab" type="button" role="tab" aria-controls="settingsPersonalPanel" aria-selected="true">My settings</button>
        <button id="settingsTeamTab" class="hidden" hidden type="button" role="tab" aria-controls="settingsTeamPanel" aria-selected="false" tabindex="-1">Team settings</button>
      </div>
      <div id="settingsPersonalPanel" role="tabpanel" aria-labelledby="settingsPersonalTab"><div id="personalDeliverySlot"></div><details><summary>Projects</summary><div class="body" id="personalProjects"></div></details></div>
      <div id="settingsTeamPanel" role="tabpanel" aria-labelledby="settingsTeamTab" hidden><div id="teamDeliverySlot"></div><details id="teamProjectPanel" hidden><summary>Projects</summary><div class="body" id="teamProjects"></div></details></div>
      <section id="managerTracking" hidden>
        <h3>My time tracking</h3>
        <p id="trackingStatus" role="status"></p>
        <label class="check"><input type="checkbox" id="trackMyTime"> Sync my recorded time</label>
        <p class="hint">Turn this off if you only manage the team. Your computer keeps its own record, and anything waiting syncs when you turn this back on.</p>
        <p id="trackingMsg" role="status" class="hint"></p>
      </section>
      <details id="setDelivery">
        <summary><span><span id="emailTitle">Timesheet delivery</span><small>Who gets the timesheets, and when</small></span></summary>
        <div class="body">
          <p class="hint ws-settings-explainer" id="emailHint"></p>
          <div id="emailReadonly" class="hidden"></div>
          <div id="emailEdit">
            <div id="recipients" class="recipients"></div>
            <div id="teamReportFormatField" class="ws-settings-field" hidden>
              <label for="teamReportFormat">Team email attachments</label>
              <select id="teamReportFormat"><option value="per-member">Separate CSV for each member</option><option value="workbook">One Excel workbook: summary + employee tabs</option></select>
              <p class="hint">Both options send one email per recipient. Applies to manual and automatic team delivery.</p>
            </div>
            <div class="schedule">
              <label class="check"><input type="checkbox" id="autoSend"> Email automatically</label>
              <div id="sendDayWrap" class="sendday">
                <div class="ws-settings-field"><label for="sendFrequency">Frequency</label><select id="sendFrequency"><option value="weekly">Weekly</option><option value="biweekly">Every 2 weeks</option><option value="semimonthly">Twice a month</option><option value="monthly" selected>Monthly</option></select></div>
                <div id="sendDayField" class="ws-settings-field"><label id="sendDayLabel" for="sendDay">Day of month</label><select id="sendDay" aria-label="Day of month"></select></div>
                <div id="sendStartField" class="ws-settings-field" hidden><label for="sendStartDate">Starting on</label><input id="sendStartDate" type="date" /></div>
                <div class="ws-settings-field"><label for="sendTime">Delivery time</label><input id="sendTime" type="time" step="60" aria-label="Delivery time" /></div>
                <div class="ws-settings-field"><label for="sendTimezone">Timezone</label><input id="sendTimezone" type="text" list="sendTimezones" maxlength="100" placeholder="Timezone" aria-label="Delivery timezone" autocomplete="off" /></div>
                <datalist id="sendTimezones"></datalist>
              </div>
            </div>
            <p id="sendPeriodHint" class="hint">Monthly emails cover the previous calendar month.</p>
            <p id="sendPreview" role="status" class="hint"></p>
            <div class="ws-actions-row split">
              <button id="addRecipient" type="button">+ Recipient</button>
              <button id="saveEmail" class="primary" type="button">Save delivery</button>
            </div>
          </div>
          <div id="emailMsg" class="msg" role="status"></div>
        </div>
      </details>

      <details id="setWorkingHours" class="hidden">
        <summary><span>Working hours<small>When people are expected to work, and when clocked asks before recording</small></span></summary>
        <div class="body" id="teamHoursSlot">
          <div id="workingHoursEditor">
            <div id="hoursTargetField"><label for="hoursTarget">Schedule for</label>
            <select id="hoursTarget"><option value="">Team default</option></select></div>
            <div class="ws-settings-field"><div class="ws-settings-label"><label for="hoursMode">Working-hours policy</label><span class="ws-settings-help"><button type="button" aria-label="About working hours" aria-describedby="hoursHelp">?</button><span id="hoursHelp" role="tooltip">Uses each computer's local time. Overnight shifts belong to the day they start.</span></span></div>
            <select id="hoursMode" disabled>
              <option value="inherit">Use personal settings</option>
              <option value="scheduled">Set working hours</option>
              <option value="disabled">Turn off the after-hours prompt</option>
            </select></div>
            <fieldset id="hoursFields" disabled>
              <div class="row">
                <div><label for="hoursStart">Shift starts</label><input id="hoursStart" type="time" step="60" value="09:00" /></div>
                <div><label for="hoursEnd">Shift ends</label><input id="hoursEnd" type="time" step="60" value="17:00" /></div>
              </div>
              <div id="hoursDays" class="ws-settings-days" role="group" aria-label="Shift start days"></div>
            </fieldset>
            <button id="saveWorkingHours" class="primary" type="button" disabled>Save working hours</button>
            <div id="workingHoursMsg" class="msg" role="status"></div>
          </div>
        </div>
      </details>

      <details id="setWorkerPermissions" class="hidden">
        <summary><span>What workers can change<small>Adding, editing and deleting their own time</small></span></summary>
        <form class="body" id="workerPermissionsForm">
          <fieldset id="workerPermissionsFields" disabled>
            <div class="ws-settings-field"><label for="workerEditPermission">Workers can change their own sessions</label>
              <select id="workerEditPermission" aria-describedby="workerPermissionsHelp">
                <option value="full">Complete control: add, edit and delete</option>
                <option value="add_only">Partial: add only</option>
                <option value="none">None: no changes</option>
              </select>
              <p id="workerPermissionsHelp" class="hint">Applies to all workers in this team. Managers keep full access. Automatic time tracking continues with every option.</p>
            </div>
            <div class="ws-settings-field">
              <label><input id="teamDutyEnabled" type="checkbox" /> Enable Tzav 8 reserve duty</label>
              <p class="hint">Workers can record reserve duty and upload documents. Managers can download them. Matching documents go to all timesheet recipients, including on scheduled sends. Turning this off hides saved entries and stops including them in reports.</p>
            </div>
          </fieldset>
          <button id="saveWorkerPermissions" class="primary" type="submit" disabled>Save worker permissions</button>
          <div id="workerPermissionsMsg" class="msg" role="status"></div>
        </form>
      </details>

      <details id="setTimePolicy" class="hidden">
        <summary><span>Lunch, breaks and overtime<small>How worked time is added up</small></span></summary>
        <form class="body" id="timePolicyForm">
          <fieldset id="timePolicyFields" disabled>
            <div class="ws-settings-field"><label for="paidLunchMinutes">Paid lunch allowance, minutes per day</label>
              <input id="paidLunchMinutes" type="number" min="0" max="180" step="1" value="0" required aria-describedby="paidLunchHelp" />
              <p id="paidLunchHelp" class="hint">One continuous lunch break counts as worked time up to this allowance. Use 0 for unpaid lunch. Small breaks are never combined.</p>
            </div>
            <div class="row">
              <div><label for="lunchMinMinutes">Lunch minimum, minutes</label><input id="lunchMinMinutes" type="number" min="2" max="180" step="1" value="20" required /></div>
              <div><label for="lunchMaxMinutes">Lunch maximum, minutes</label><input id="lunchMaxMinutes" type="number" min="2" max="240" step="1" value="90" required /></div>
            </div>
            <p class="hint">The longest break within this range is treated as lunch when paid lunch is enabled. Lunch is inferred from the recorded gap, not confirmed by the worker.</p>
            <div class="ws-settings-field"><label for="longBreakMinutes">Flag other breaks longer than, minutes</label>
              <input id="longBreakMinutes" type="number" min="0" max="1440" step="1" value="0" required />
              <p class="hint">Flags appear in team timesheets for awareness. Lunch is excluded. Use 0 to turn flags off.</p>
            </div>
            <div class="ws-settings-field"><label for="overtimeMode">Overtime rule</label>
              <select id="overtimeMode"><option value="disabled">Do not track overtime</option><option value="daily">Daily overtime</option><option value="weekly">Weekly overtime</option></select>
            </div>
            <div class="ws-settings-field" id="overtimeThresholdField" hidden><label for="overtimeThreshold">Overtime starts after worked hours per day</label>
              <input id="overtimeThreshold" type="number" min="0.25" max="24" step="0.25" value="8" required disabled />
            </div>
            <p class="hint">Worked hours include paid lunch. Overtime is part of total worked hours. Weeks run Monday to Sunday. </p>
            <p class="ws-notice">Saving recalculates every team timesheet, including past months that were already sent.</p>
          </fieldset>
          <button id="saveTimePolicy" class="primary" type="submit" disabled>Save lunch and overtime</button>
          <div id="timePolicyMsg" class="msg" role="status"></div>
        </form>
      </details>

      <details id="setInactivity" class="hidden">
        <summary><span>Inactivity limit<small id="inactivitySummary">Loading team policy</small></span></summary>
        <div class="body">
          <div class="ws-settings-field"><label for="inactivityMode">Team inactivity policy</label>
          <select id="inactivityMode" disabled>
            <option value="personal">Use personal desktop settings</option>
            <option value="team">Set team limit and warning</option>
          </select></div>
          <fieldset id="inactivityFields" disabled>
            <div class="row">
              <div><label for="inactivityLimit">Clock out after idle minutes</label><input id="inactivityLimit" type="number" min="1" max="1440" step="1" value="15" required /></div>
              <div><div class="ws-settings-label"><label for="inactivityWarning">Warn minutes before clock-out</label><span class="ws-settings-help"><button type="button" aria-label="About inactivity warnings" aria-describedby="inactivityHelp">?</button><span id="inactivityHelp" role="tooltip">Use 0 for no warning. The warning must be shorter than the idle limit.</span></span></div><input id="inactivityWarning" type="number" min="0" max="1439" step="1" value="2" required /></div>
            </div>
          </fieldset>
          <button id="saveInactivity" class="primary" type="button" disabled>Save inactivity policy</button>
          <div id="inactivityMsg" class="msg" role="status"></div>
        </div>
      </details>

      <details id="setMyHours">
        <summary><span>Working hours</span></summary>
        <div class="body"><p id="workingHoursSummary" class="hint" role="status"></p></div>
      </details>

      <details id="setDesktop">
        <summary><span>App and devices<small>Connect the computers that record your time</small></span></summary>
        <div class="body">
          <div id="verifyBanner" class="msg err hidden" role="status">
            Verify your email to create a sync token.
            <button id="resendVerify" type="button" style="margin-left:8px">Resend</button>
          </div>
          <div id="tokenList" class="token-list" aria-label="Your devices"></div>
          <ol>
            <li>Install clocked on the computer you work on.</li>
            <li>Click its icon near the clock and choose <b>Sign in</b>.</li>
            <li>Come back here. The computer is listed once it is connected.</li>
          </ol>
          <div class="setupbox">
            <a class="btn" href="/download/win">Windows</a>
            <a class="btn" href="/download/mac">macOS</a>
            <a class="btn" href="/download/linux">Linux</a>
          </div>
          <details class="ws-advanced"><summary><span>Connect with a token<small>Only for a computer that cannot sign in</small></span></summary>
            <div class="body">
              <div class="token-create">
                <input id="tokenName" type="text" maxlength="64" placeholder="Device name, e.g. Home laptop" autocomplete="off" aria-label="Device name" />
                <button id="mintToken" type="button">Create token</button>
              </div>
              <div id="tokenReveal" class="hidden">
                <span class="field-label" id="tokenLabel">Copy this token now. It is shown once and gives access to your account.</span>
                <div class="tokenbox"><div id="token" class="token" aria-labelledby="tokenLabel"></div><button id="copyToken" type="button" disabled>Copy</button></div>
              </div>
            </div>
          </details>
          <div id="tokenMsg" class="msg" role="status"></div>
        </div>
      </details>

      <details id="setPrivacy">
        <summary><span>Your data<small>Export or delete it</small></span></summary>
        <div class="body">
          <p class="hint">Deleting cloud data is permanent.</p>
          <div class="inline-actions">
            <button id="exportData" type="button">Export my data</button>
            <button id="deleteData" class="danger" type="button">Delete cloud data</button>
          </div>
          <div id="privacyMsg" class="msg" role="status"></div>
        </div>
      </details>

      <details id="setTeamCreate" class="hidden">
        <summary><span>Start a team</span></summary>
        <div class="body">
          <p class="hint">Up to 50 members, free.</p>
          <div class="ws-settings-field"><label for="teamCreateName">Team name</label>
          <input id="teamCreateName" type="text" placeholder="Acme Inc." autocomplete="organization" maxlength="80" /></div>
          <div class="ws-actions-row"><button type="button" id="teamCreateBtn" class="primary">Create team</button></div>
          <div id="teamCreateMsg" class="msg" role="status"></div>
        </div>
      </details>

      <details id="setOperator" class="hidden">
        <summary><span>Invitations</span></summary>
        <div class="body" id="operatorSlot"></div>
      </details>

      <div id="setPlan" class="ws-plan hidden"><span>Team plan</span><small id="planSummary"></small></div>
    </div>
  </dialog>
</div>`;
