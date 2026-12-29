// Runs in the dashboard's shared script scope.
export const PROJECT_SCRIPT = String.raw`
let projectState, projectVersion = 0;
const projectScope = id => projectState?.scopes.find(s => s.scope === id);
async function projectRequest(path, body, method = "POST") {
  const response = await api("/api/" + path, body ? {method,body:JSON.stringify(body)} : {});
  const data = await response.json();
  if (!response.ok) throw new Error(data.error || "Could not update projects.");
  return data;
}
function projectOptions(scope, selected) {
  return "<option value=''>No project</option>" + scope.projects.filter(p => !p.archivedAt || p.id === selected).map(p =>
    "<option value='" + wsEsc(p.id) + "'" + (p.id === selected ? " selected" : "") + (p.archivedAt ? " disabled" : "") + ">" + wsEsc(p.name) + "</option>").join("");
}
async function projectSave(path, body, method) {
  try {
    await projectRequest(path,body,method);
    await loadProjects();
    ws.months.clear();
    await wsLoadPage();
  } catch (e) { alert(e.message); await loadProjects(); }
}
function projectSettings(root, scope, settings) {
  const check = (key,label,on) => "<label class='check'><input type='checkbox' data-setting='" + key + "'" + (on ? " checked" : "") + "> " + label + "</label>";
  const row = p => "<form class='project-controls' data-id='" + wsEsc(p.id) + "'><input aria-label='Project color' name='color' type='color' value='" + wsEsc(p.color) + "'><input name='title' aria-label='Project name' required maxlength='128' placeholder='New project' value='" + wsEsc(p.name) + "'><button class='btn' type='submit'>" + (p.id ? "Save" : "Add") + "</button>" +
    (p.id ? "<button class='text-button' type='button' data-archive='" + !p.archivedAt + "'>" + (p.archivedAt ? "Reopen" : "Archive") + "</button>" : "") + "</form>";
  const archived = scope.projects.filter(p => p.archivedAt);
  root.innerHTML = (settings ?
    check("membersCanCreateProjects","Allow members to add projects",settings.membersCanCreateProjects) +
    check("includeProjectsInReports","Include projects in emailed reports",settings.includeProjectsInReports) :
    check("enabled","Enable projects",projectState.enabled)) +
    row({color:"#f2a950"}) + scope.projects.filter(p => !p.archivedAt).map(row).join("") +
    (archived.length ? "<h4>Archived</h4>" + archived.map(row).join("") : "");
  root.onchange = e => {
    const key = e.target.dataset.setting;
    if (key) projectSave(settings ? "team/projects-settings?organizationId=" + encodeURIComponent(scope.scope) : "projects/enabled", {[key]:e.target.checked});
  };
  root.onsubmit = e => {
    e.preventDefault();
    const form = e.target, id = form.dataset.id;
    projectSave(id ? "projects/" + id : "projects", {scope:scope.scope,name:form.elements.title.value,color:form.elements.color.value,activate:false},id ? "PATCH" : "POST");
  };
  root.onclick = e => {
    if (e.target.dataset.archive) projectSave("projects/" + e.target.form.dataset.id,{archived:e.target.dataset.archive === "true"},"PATCH");
  };
}
async function loadProjects() {
  const version = ++projectVersion;
  $("teamProjectPanel").hidden = true;
  try {
    const state = await projectRequest("projects?includeArchived=1");
    if (version !== projectVersion) return;
    projectState = state;
    const scope = projectScope(state.activeScope), bar = $("projectSwitch"), work = ws.me.work;
    const visible = scope && (state.enabled || scope.projects.some(p => !p.archivedAt));
    wsShow("workBar",!!visible || (work.teams.length && (work.teams.length > 1 || !work.active || work.mixed)));
    $("workActive").textContent = scope?.name || "Personal";
    $("workOpen").hidden = !work.teams.length;
    $("workFilterLabel").hidden = wsIsTeam() || !work.teams.length;
    bar.innerHTML = visible ? "<select aria-label='Active project'>" + projectOptions(scope,scope.activeProjectId) + "</select>" + (scope.canCreate ? "<button type='button' class='text-button'>+ New</button>" : "") : "";
    bar.onchange = e => projectSave("projects/switch",{scope:scope.scope,projectId:e.target.value || null});
    bar.onclick = e => {
      if (e.target.tagName !== "BUTTON") return;
      const name = prompt("New project name");
      if (name?.trim()) projectSave("projects",{scope:scope.scope,name});
    };
    projectSettings($("personalProjects"),projectScope(""));
    wsRefreshDay();
    const team = orgId && projectScope(orgId);
    if (team?.canArchive) {
      const settings = await projectRequest("team/projects-settings?organizationId=" + encodeURIComponent(orgId));
      if (version !== projectVersion) return;
      projectSettings($("teamProjects"),team,settings);
      $("teamProjectPanel").hidden = false;
    }
  } catch (e) { if (version === projectVersion) $("personalProjects").textContent = e.message; }
}
function projectDay(data) {
  const spans = data.projectSpans || [], date = ws.day.date;
  const day = spans.filter(s => s.date === date);
  if (!day.length) return "";
  let html = "<section class='project-day'><strong>By project</strong><div class='project-band'>" + day.map(s =>
    "<i title='" + wsEsc(s.projectName + " " + s.start + " - " + s.end) + "' style='background:" + s.color + ";left:" + s.startMin/14.4 + "%;width:" + Math.max(0,s.endMin-s.startMin)/14.4 + "%'></i>").join("") + "</div>";
  const unassigned = new Set();
  for (const s of day) {
    const scope = projectScope(s.scope), index = spans.indexOf(s);
    const options = scope && projectOptions(scope,s.projectId);
    html += "<div class='project-controls' style='border-color:" + s.color + "'><span>" + (scope && ws.workFilter == null && !ws.day.userId && projectState.scopes.length > 1 ? wsEsc(scope.name) + " " : "") + s.start + " - " + s.end + "</span>" +
      (options ? "<select aria-label='Project at " + s.start + "' data-relabel='" + index + "'>" + options + "</select><button class='text-button' type='button' data-split='" + index + "'>Split</button>" : wsEsc(s.projectName)) + "</div>";
    if (scope && !s.projectId && scope.projects.some(p => !p.archivedAt)) unassigned.add(scope);
  }
  for (const scope of unassigned) html += "<div class='project-controls'><select aria-label='Assign unassigned in " + wsEsc(scope.name) + "'>" + projectOptions(scope,null).replace("<option value=''>No project</option>","") + "</select><button type='button' class='btn' data-assign='" + wsEsc(scope.scope) + "'>Assign unassigned" + (unassigned.size > 1 ? " (" + wsEsc(scope.name) + ")" : "") + "</button></div>";
  return html + "</section>";
}
async function relabelProjects(spans, projectId) {
  const day = ws.day, targetUserId = day.userId || undefined;
  try {
    for (const {scope,startMs,endMs} of spans) await projectRequest("projects/override",{scope,startMs,endMs,projectId,targetUserId});
    if (ws.day !== day) return;
    ws.months.clear();
    const period = day.date.slice(0,7);
    if (targetUserId) await memberView.load(wsMemberTarget(targetUserId,period));
    else await personalView.load({key:ws.me.user.id + ":" + period, period, label:ws.me.user.email,
      hoursUrl:"/api/hours?period=" + period + workQuery("&"),editUrl:"/api/manual-session" + workQuery("?")});
  } catch (e) { wsFeedback("dayMsg",e.message,"err"); }
}
$("dlgDayBody").addEventListener("change", e => {
  const i = e.target.dataset.relabel;
  if (i !== undefined) relabelProjects([wsDayData().projectSpans[i]],e.target.value || null);
});
$("dlgDayBody").addEventListener("click", e => {
  const {split,assign} = e.target.dataset;
  if (assign !== undefined) return relabelProjects(wsDayData().projectSpans.filter(s => s.scope === assign && s.date === ws.day.date && !s.projectId),e.target.previousElementSibling.value);
  if (split === undefined) return;
  const s = wsDayData().projectSpans[split], row = e.target.parentElement;
  const form = document.createElement("form");
  form.className = "project-controls";
  form.innerHTML = "<label>From <input type='time' name='at' required></label><select name='project' aria-label='Project after split'>" + projectOptions(projectScope(s.scope),s.projectId) + "</select><button class='btn'>Save split</button><button type='button' class='text-button'>Cancel</button>";
  row.after(form); e.target.disabled = true;
  form.lastElementChild.onclick = () => { form.remove(); e.target.disabled = false; };
  form.onsubmit = event => {
    event.preventDefault();
    const fmt = new Intl.DateTimeFormat("en-GB",{timeZone:s.timezone,hour:"2-digit",minute:"2-digit",hourCycle:"h23"});
    let startMs = Math.floor(s.startMs/60000)*60000 + 60000;
    while (startMs < s.endMs && fmt.format(startMs) !== form.elements.at.value) startMs += 60000;
    if (startMs >= s.endMs) return wsFeedback("dayMsg","Choose a time inside this span.","err");
    const id = form.elements.project.value || null;
    if (id === s.projectId) return wsFeedback("dayMsg","Choose a different project for the second part.","err");
    relabelProjects([{...s,startMs}],id);
  };
});
`;
