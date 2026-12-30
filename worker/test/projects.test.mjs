import { test } from "node:test";
import assert from "node:assert/strict";
import { queryPlan, recordQueries, testDatabase } from "./helpers/database.mjs";
import { handleProjects } from "../.tmp-test/projects.js";
import { resolveProjectTime } from "../.tmp-test/project-time.js";
import { handleActivityIngest } from "../.tmp-test/activity.js";
import { buildTimesheet } from "../.tmp-test/report.js";
import { buildTeamOverview } from "../.tmp-test/team-overview.js";
import { buildTeamReport } from "../.tmp-test/email.js";
import { handleMobileHours } from "../.tmp-test/hours.js";
import { handleWork } from "../.tmp-test/work-teams.js";
import { changesFor, workScope } from "../.tmp-test/team-scope.js";
import { getSelfEditPermission } from "../.tmp-test/worker-permissions.js";
import { buildYearRecap } from "../.tmp-test/year-recap.js";

const at = Date.parse("2025-01-02T09:00:00Z");
const minute = 60000;
const metadata = new Map(["a","b"].map(id => [id,{name:id,color:"#123456"}]));
const worked = (start,end) => ({date:"2025-01-02",start:at+start,end:at+end,startTimezone:"UTC",endTimezone:"UTC"});
const change = (id,ms,project_id,created_at=1) => ({id,at_ms:at+ms,project_id,created_at});
const override = (id,start,end,project_id,created_at=1) => ({id,start_ms:at+start,end_ms:at+end,project_id,created_at});

test("largest remainders allocate exact worked milliseconds, including unassigned seconds", () => {
  const result = resolveProjectTime([worked(0,120000)], [change("later",80000,"b"),change("first",20000,"a")],[],metadata,2);
  assert.deepEqual(result.projectSpans.map(s => [s.projectId,s.minutes]),[[null,0],["a",1],["b",1]]);
  assert.equal(result.projects.reduce((n,p) => n+p.minutes,0),2);
});

test("backdated switches and explicit null overrides use deterministic half-open precedence", () => {
  const result = resolveProjectTime([worked(0,10*minute)],
    [change("z",4*minute,"b"),change("a",4*minute,null),change("x",-1,"a",4)],
    [override("a",minute,7*minute,"b"),override("b",minute,3*minute,null),override("0",2*minute,5*minute,"a",2)],metadata,10);
  assert.deepEqual(result.projectSpans.map(s => [s.projectId,s.start,s.end]),[
    ["a","09:00","09:01"],[null,"09:01","09:02"],["a","09:02","09:05"],["b","09:05","09:10"]]);
});

function fixture(t) {
  const {sqlite,DB} = testDatabase();
  t.after(() => sqlite.close());
  sqlite.exec(`
    INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES
      ('u','User','u@test.invalid',1,1,1),('boss','Boss','boss@test.invalid',1,1,1);
    INSERT INTO organization(id,name,slug,createdAt) VALUES('team','Team','team',1);
    INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES
      ('m','u','team','member',1),('b','boss','team','owner',1);
    INSERT INTO sessions(id,user_id,start_utc,end_utc,timezone) VALUES
      ('a','u','2025-01-02T09:00:00Z','2025-01-02T10:00:00Z','UTC'),
      ('b','u','2025-01-02T09:30:00Z','2025-01-02T10:00:00Z','UTC'),
      ('c','u','2025-01-02T10:30:00Z','2025-01-02T11:00:00Z','UTC');
    INSERT INTO org_time_policy(organizationId,paid_lunch_minutes) VALUES('team',20);
  `);
  const env = {DB,REPORT_TZ:"UTC"};
  const call = async (path,body,actor="u",method=body?"POST":"GET") => {
    const req = new Request("https://test.invalid/"+path,{method,headers:{"content-type":"application/json"},body:JSON.stringify(body)});
    const res = await (path === "api/work" ? handleWork : handleProjects)(req,env,actor);
    return {status:res.status,...await res.json()};
  };
  const sheet = async org => buildTimesheet({env,userId:"u",period:"2025-01",organizationId:org || undefined,scope:workScope(await changesFor(env,"u"),org || null)});
  return {env,sqlite,call,sheet};
}

test("legacy outbox drains all raw rows even with tracking off and cannot mutate preferences", async t => {
  const {env,sqlite} = fixture(t);
  sqlite.exec("INSERT INTO user_settings(userId,projects_enabled) VALUES('u',1); DROP TABLE activity_day");
  for (const body of [{track_projects:false},{days:[null,{},{}],track_projects:false}]) {
    const res = await handleActivityIngest(new Request("https://test.invalid/activity",{method:"POST",body:JSON.stringify(body)}),env,"u");
    assert.equal(res.status,200);
    assert.deepEqual(await res.json(),{ok:true,accepted:body.days?.length ?? 0,upserted:0});
  }
  assert.equal(sqlite.prepare("SELECT projects_enabled FROM user_settings").get().projects_enabled,1);
});

test("create, archive, reopen, switch retries and cross-scope validation across clients", async t => {
  const {call,sqlite} = fixture(t);
  const {project} = await call("desktop/projects",{scope:"",name:"Home",atMs:at,changeId:"first"});
  const state = await call("mobile/projects");
  assert.equal(state.enabled,true);
  assert.equal(state.activeScope,"team");
  assert.equal(state.scopes[0].activeProjectId,project.id);
  assert.equal((await call("api/projects/switch",{scope:"team",projectId:project.id})).status,400);
  assert.equal((await call("api/projects/"+project.id,{archived:true},"u","PATCH")).activeProjectId,null);
  assert.deepEqual((await call("desktop/projects/switch",{id:"first",scope:"",projectId:project.id,atMs:at})).accepted,["first"]);
  assert.equal((await call("api/projects")).scopes[0].projects.length,0);
  assert.equal((await call("api/projects?includeArchived=1")).scopes[0].projects.length,1);
  const reopened = await call("api/projects",{name:"home",scope:"",activate:false});
  assert.equal(reopened.reopened,true);
  assert.equal(reopened.project.id,project.id);
  const changes = [{scope:"",projectId:project.id,id:"future",atMs:Date.now()+600000}];
  for (let n=0;n<2;n++) assert.deepEqual((await call("mobile/projects/switch",{changes})).accepted,["future"]);
  assert.ok(sqlite.prepare("SELECT at_ms FROM project_change WHERE id='future'").get().at_ms <= Date.now());
  assert.equal(sqlite.prepare("SELECT count(*) n FROM project_change").get().n,3);
});

test("locked worker can split own time, manager can relabel team time, lunch and overlaps stay separate", async t => {
  const {call,sheet,env} = fixture(t);
  const {project} = await call("desktop/projects",{scope:"team",name:"Team work",atMs:at});
  assert.equal(await getSelfEditPermission(env,"u"),"none");
  assert.equal((await call("api/projects/"+project.id,{archived:true},"u","PATCH")).status,403);
  const span = {scope:"team",startMs:at+15*minute,endMs:at+30*minute,projectId:null};
  assert.equal((await call("api/projects/override",span)).status,200);
  assert.equal((await call("api/projects/override",{...span,targetUserId:"boss"})).status,403);
  assert.equal((await call("api/projects/override",{...span,targetUserId:"u",startMs:at+90*minute,endMs:at+120*minute},"boss")).status,200);
  assert.equal((await call("api/projects/override",{...span,endMs:at})).status,400);
  const team = await sheet("team");
  assert.equal(team.report.totalMinutes,110);
  assert.equal(team.report.paidLunchMinutes,20);
  assert.deepEqual(team.projects.map(p=>p.minutes),[45,45]);
  assert.deepEqual(team.projectSpans.map(p=>p.minutes),[15,15,30,30]);
  assert.match(team.csv,/Team work,0:45/);
  const mobile = await (await handleMobileHours(new URL("https://test.invalid/mobile/hours?work=team&period=2025-01"),env,"u")).json();
  const overview = await buildTeamOverview(env,"team","2025-01","UTC");
  assert.deepEqual(overview.members.find(m => m.id === "u").projects,team.projects);
  assert.deepEqual(mobile.projects,team.projects);
  assert.deepEqual(mobile.projectSpans,team.projectSpans);
});

test("the overview applies the last of several switches made at one moment before the period, reading only members' rows", async t => {
  const {env,sqlite,sheet} = fixture(t);
  sqlite.exec(`INSERT INTO projects(id,organization_id,name,created_by,created_at) VALUES('one','team','One','boss',1),('two','team','Two','boss',1);
    UPDATE work_change SET at_ms=0 WHERE user_id='u'`);
  const before = Date.parse("2024-11-01T09:00:00Z");
  const pick = sqlite.prepare("INSERT INTO project_change(id,user_id,organization_id,at_ms,order_ms,project_id,created_at) VALUES(?,?,'team',?,?,?,1)");
  pick.run("z","u",before,before + 1,"two");
  pick.run("a","u",before,before + 2,"one");
  pick.run("old","u",before - 1,before + 9,"two");
  pick.run("stranger","nobody",at,null,"two");
  const queries = recordQueries(t,env.DB);
  const {members} = await buildTeamOverview(env,"team","2025-01","UTC");
  const {projects} = members.find(m => m.id === "u");
  assert.deepEqual(projects.map(p => p.name),["One"]);
  assert.deepEqual(projects,(await sheet("team")).projects);
  const reads = queries.filter(sql => sql.includes("FROM member m JOIN project_"));
  assert.equal(reads.length,2);
  for (const sql of reads) assert.doesNotMatch(queryPlan(sqlite,sql),/SCAN/);
});

test("team creation policy and emailed workbook opt-in are manager controlled", async t => {
  const {call,sqlite,env} = fixture(t);
  const path = "api/team/projects-settings?organizationId=team";
  assert.equal((await call(path,{membersCanCreateProjects:false})).status,403);
  await call(path,{membersCanCreateProjects:false},"boss");
  assert.equal((await call("api/projects",{scope:"team",name:"Locked"})).status,403);
  const {project} = await call("api/projects",{scope:"team",name:"Research"},"boss");
  await call("api/projects/switch",{scope:"team",projectId:project.id,atMs:at});
  sqlite.exec("UPDATE org_settings SET report_format='workbook'");
  const send = () => buildTeamReport(env,"2025-01",{force:true,userIds:["u"],to:[],timezone:"UTC",organizationId:"team"});
  assert.doesNotMatch((await send()).message.text,/Research/);
  await call(path,{includeProjectsInReports:true},"boss");
  const report = await send();
  assert.match(report.message.text,/Research: 1:30/);
  assert.deepEqual(report.previewFiles[0].sheets.find(s=>s.name==="Projects").rows[1],["Research","1:30","1:30"]);
});

test("a move masks destination switches and overrides only for transferred work", async t => {
  const {call,sheet} = fixture(t);
  const {project} = await call("api/projects",{scope:"",name:"Private",atMs:at-1});
  await call("api/projects/override",{scope:"",startMs:at,endMs:at+minute,projectId:project.id});
  await call("api/projects",{scope:"team",name:"Shared",atMs:at});
  assert.equal((await sheet("team")).projects[0].name,"Shared");
  assert.deepEqual((await sheet("")).projects,[]);
  const move = {from:"team",to:"",zone:"UTC",date:"2025-01-02"};
  const preview = await call("api/work",{...move,action:"preview"});
  assert.equal(preview.note,"Projects move with the hours: Shared.");
  assert.equal((await call("api/work",{...move,action:"apply",revision:preview.revision})).status,200);
  assert.deepEqual((await sheet("")).projects.map(p=>[p.name,p.minutes]),[["Shared",90]]);
  assert.deepEqual((await sheet("team")).projects,[]);
});

test("the timesheet, its CSV, the week, the overview and the year agree on a month that starts as the clocks change", async t => {
  const zone = "Australia/Sydney", scope = {kind:"personal"};
  for (const [months,start,end,minutes,monday] of [
    [["2029-03","2029-04"],"2029-03-31T10:00:00Z","2029-03-31T16:00:00Z",[180,180],"2029-03-26"],
    [["2028-09","2028-10"],"2028-09-30T12:00:00Z","2028-09-30T16:00:00Z",[120,120],"2028-09-25"],
  ]) {
    const {env,sqlite} = fixture(t);
    sqlite.exec("DELETE FROM sessions; DELETE FROM org_time_policy; UPDATE work_change SET at_ms=0 WHERE user_id='u'");
    const add = sqlite.prepare("INSERT INTO sessions(id,user_id,start_utc,end_utc,timezone) VALUES(?,'u',?,?,?)");
    add.run("night",start,end,zone);
    for (const [i,month] of months.entries()) {
      const now = new Date(i ? months[1] + "-02T00:00:00Z" : end);
      const sheet = await buildTimesheet({env,userId:"u",period:month,timezone:zone,now,scope,weekOf:monday});
      const visible = sheet.report.days.reduce((sum,day) => sum + day.minutes,0);
      assert.deepEqual([visible,sheet.report.totalMinutes,sheet.weekMinutes],[minutes[i],minutes[i],minutes[0] + minutes[1]],month);
      assert.match(sheet.csv,new RegExp(`Total,${minutes[i] / 60}:00`),month);
      const {members} = await buildTeamOverview(env,"team",month,zone,now);
      assert.deepEqual(members.find(m => m.id === "u").days.map(d => d.minutes),[minutes[i]],month);
    }
    // A recap needs more days than one night, so ordinary ones are added a month earlier.
    for (let day = 1; day <= 28; day++) for (const month of ["01","02"]) {
      const date = months[0].slice(0,5) + month + "-" + String(day).padStart(2,"0");
      add.run(date,date + "T01:00:00Z",date + "T02:00:00Z",zone);
    }
    const year = await buildYearRecap(env,"u",Number(months[0].slice(0,4)),zone,new Date("2030-01-01T00:00:00Z"));
    assert.deepEqual(months.map(month => year.months[Number(month.slice(5)) - 1]),minutes);
  }
});

test("hours moved from a day the clocks change split where that day starts", async t => {
  for (const [zone,date,start,end,before,after] of [
    ["Asia/Jerusalem","2025-10-26","2025-10-25T19:00:00Z","2025-10-26T02:00:00Z",120,300],
    ["Australia/Sydney","2025-10-05","2025-10-04T12:00:00Z","2025-10-04T18:00:00Z",120,240],
  ]) {
    const {call,env,sqlite} = fixture(t);
    sqlite.exec("DELETE FROM sessions; DELETE FROM work_change");
    sqlite.prepare("INSERT INTO sessions(id,user_id,start_utc,end_utc,timezone) VALUES('night','u',?,?,?)").run(start,end,zone);
    const move = {from:"",to:"team",zone,date};
    const preview = await call("api/work",{...move,action:"preview"});
    assert.equal(preview.minutes,after,zone);
    assert.equal((await call("api/work",{...move,action:"apply",revision:preview.revision})).status,200);
    const days = async org => (await buildTimesheet({env,userId:"u",period:"2025-10",timezone:zone,organizationId:org || undefined,
      scope:workScope(await changesFor(env,"u"),org || null)})).recordedDays.map(d => [d.date,d.recordedMinutes ?? d.minutes]);
    assert.deepEqual(await days(""),[[new Date(Date.parse(date) - 86400000).toISOString().slice(0,10),before]],zone);
    assert.deepEqual(await days("team"),[[date,after]],zone);
  }
});

test("moving hours brings their projects along, matched by name", async t => {
  const {call,sheet,sqlite} = fixture(t);
  sqlite.prepare("DELETE FROM work_change").run();
  const scopes = async () => Object.fromEntries((await call("api/projects?includeArchived=1")).scopes.map(s => [s.scope,s]));
  // Worked signed out of the team: everything is personal.
  const site = (await call("api/projects",{scope:"",name:"Site",atMs:at})).project;
  await call("api/projects",{scope:"",name:"Admin",atMs:at+45*minute});
  await call("api/projects/override",{scope:"",startMs:at+90*minute,endMs:at+120*minute,projectId:site.id});
  const idle = (await call("api/projects",{scope:"",name:"Idle",activate:false})).project;
  const theirs = (await call("api/projects",{scope:"team",name:"site",activate:false},"boss")).project;
  assert.deepEqual((await sheet("")).projects.map(p=>[p.name,p.minutes]),[["Site",75],["Admin",15]]);

  const move = {from:"",to:"team",zone:"UTC",date:"2025-01-02"};
  const preview = await call("api/work",{...move,action:"preview"});
  assert.equal(preview.note,"Projects move with the hours: Admin, site.");
  assert.equal((await call("api/work",{...move,action:"apply",revision:preview.revision})).status,200);

  const team = await sheet("team");
  assert.deepEqual(team.projects.map(p=>[p.name,p.minutes]),[["site",75],["Admin",15]]);
  assert.deepEqual(team.projectSpans.map(s=>[s.projectName,s.start,s.end]),
    [["site","09:00","09:45"],["Admin","09:45","10:00"],["site","10:30","11:00"]]);
  assert.equal(team.projects[0].id,theirs.id);
  assert.deepEqual((await sheet("")).projects,[]);
  const after = await scopes();
  // The matching team project is reused, a missing one is added, and one with no time stays behind.
  assert.deepEqual(after.team.projects.map(p=>p.name),["Admin","site"]);
  assert.deepEqual(after[""].projects.map(p=>p.name),["Admin","Idle","Site"]);
  assert.ok(idle.id);
  // New time keeps going to the project that was active.
  assert.equal(after.team.activeProjectId,after.team.projects[0].id);
  // Moving back finds the originals again instead of adding copies.
  const back = {from:"team",to:"",zone:"UTC",date:"2025-01-02"};
  const again = await call("api/work",{...back,action:"preview"});
  assert.equal((await call("api/work",{...back,action:"apply",revision:again.revision})).status,200);
  assert.deepEqual((await scopes())[""].projects.map(p=>p.name),["Admin","Idle","Site"]);
  assert.deepEqual((await sheet("")).projects.map(p=>[p.name,p.minutes]),[["Site",75],["Admin",15]]);
});

test("a project with no synced time yet still moves and stays active", async t => {
  const {call,sheet,sqlite,env} = fixture(t);
  sqlite.prepare("DELETE FROM work_change").run();
  sqlite.prepare("DELETE FROM sessions WHERE id='c'").run();
  const stale = (await call("api/projects",{scope:"team",name:"Stale",atMs:at-minute})).project;
  await call("api/projects",{scope:"",name:"Old",atMs:at});
  await call("api/projects",{scope:"",name:"Fresh",atMs:at+90*minute});
  const move = {from:"",to:"team",zone:"UTC",date:"2025-01-02"};
  const told = [];
  const req = body => new Request("https://test.invalid/api/work",{method:"POST",headers:{"content-type":"application/json"},body:JSON.stringify(body)});
  const preview = await (await handleWork(req({...move,action:"preview"}),env,"u")).json();
  assert.equal(preview.note,"Projects move with the hours: Fresh, Old.");
  await handleWork(req({...move,action:"apply",revision:preview.revision}),env,"u",false,(...args) => told.push(args));
  // Teammates hear about the projects that were added to their team.
  assert.deepEqual(told.map(([who]) => who),[["u"],{team:"team"}]);
  // The session that was still running arrives afterwards.
  sqlite.exec("INSERT INTO sessions(id,user_id,start_utc,end_utc,timezone) VALUES('late','u','2025-01-02T10:30:00Z','2025-01-02T11:00:00Z','UTC')");
  assert.deepEqual((await sheet("team")).projects.map(p=>[p.name,p.minutes]),[["Old",60],["Fresh",30]]);
  const team = (await call("api/projects")).scopes.find(s => s.scope === "team");
  assert.notEqual(team.activeProjectId,stale.id);
  assert.equal(team.projects.find(p => p.id === team.activeProjectId).name,"Fresh");
});

test("a session kept past the first enrollment moves with its whole label", async t => {
  const {call,sheet,sqlite} = fixture(t);
  sqlite.prepare("UPDATE work_change SET at_ms=? WHERE user_id='u'").run(at+15*minute);
  sqlite.prepare("DELETE FROM sessions WHERE id<>'a'").run();
  await call("api/projects",{scope:"",name:"Private",atMs:at});
  assert.deepEqual((await sheet("")).projects.map(p=>[p.name,p.minutes]),[["Private",60]]);
  const move = {from:"",to:"team",zone:"UTC",date:"2025-01-02"};
  const preview = await call("api/work",{...move,action:"preview"});
  await call("api/work",{...move,action:"apply",revision:preview.revision});
  assert.deepEqual((await sheet("team")).projects.map(p=>[p.name,p.minutes]),[["Private",60]]);
});

test("a member who may not add team projects keeps only the matching ones", async t => {
  const {call,sheet,sqlite} = fixture(t);
  sqlite.prepare("DELETE FROM work_change").run();
  await call("api/team/projects-settings?organizationId=team",{membersCanCreateProjects:false},"boss");
  await call("api/projects",{scope:"team",name:"Site",activate:false},"boss");
  await call("api/projects",{scope:"",name:"Site",atMs:at});
  await call("api/projects",{scope:"",name:"Secret",atMs:at+45*minute});
  const move = {from:"",to:"team",zone:"UTC",date:"2025-01-02"};
  const preview = await call("api/work",{...move,action:"preview"});
  assert.equal(preview.note,"Projects move with the hours: Site. Only managers can add projects to Team, so time on Secret arrives as No project.");
  await call("api/work",{...move,action:"apply",revision:preview.revision});
  assert.deepEqual((await sheet("team")).projects.map(p=>[p.name,p.minutes]),[["Site",45],["No project",45]]);
  assert.deepEqual((await call("api/projects")).scopes.find(s=>s.scope==="team").projects.map(p=>p.name),["Site"]);
});

test("all hours retain personal labels across first enrollment until a shared recording starts", async t => {
  const {call,env,sqlite} = fixture(t);
  sqlite.prepare("UPDATE work_change SET at_ms=? WHERE user_id='u'").run(at+15*minute);
  await call("api/projects",{scope:"",name:"Private",atMs:at});
  await call("api/projects",{scope:"team",name:"Shared",atMs:at});
  const all = await buildTimesheet({env,userId:"u",period:"2025-01",scope:{kind:"personal"}});
  assert.deepEqual(all.projectSpans.map(s => [s.projectName,s.minutes]),[["Private",30],["Shared",30],["Shared",30]]);
  assert.equal(all.projects.reduce((n,p) => n+p.minutes,0),90);
});

test("all hours count a personal and a team project with the same name as one", async t => {
  const {call,env,sqlite,sheet} = fixture(t);
  sqlite.prepare("UPDATE work_change SET at_ms=? WHERE user_id='u'").run(at+15*minute);
  const mine = (await call("api/projects",{scope:"",name:"9at",atMs:at})).project;
  const shared = (await call("api/projects",{scope:"team",name:"9AT",atMs:at})).project;
  assert.notEqual(mine.id,shared.id);
  const all = await buildTimesheet({env,userId:"u",period:"2025-01",scope:{kind:"personal"}});
  assert.deepEqual(all.projects.map(p => [p.id,p.name,p.minutes]),[[mine.id,"9at",90]]);
  assert.deepEqual(all.projectSpans.map(s => [s.projectId,s.minutes]),[[mine.id,30],[shared.id,30],[shared.id,30]]);
  assert.deepEqual((await sheet("team")).projects.map(p => [p.id,p.name]),[[shared.id,"9AT"]]);
});

// Each device reads its own clock; the server's is the fake one.
function devices(t, skews) {
  const f = fixture(t);
  const start = Date.parse("2025-01-02T10:00:00Z");
  t.mock.timers.enable({ apis: ["Date"], now: start });
  f.sqlite.exec(`DELETE FROM sessions; DELETE FROM member; DELETE FROM work_change; INSERT INTO projects(id,owner_user_id,name,created_by,created_at) VALUES
    ('A','u','A','u',1),('B','u','B','u',1),('C','u','C','u',1)`);
  const last = {};
  let n = 0;
  return {
    ...f, start,
    go: seconds => t.mock.timers.setTime(start + seconds * 1000),
    pick(device, projectId, { at: moment, stamped = true, afterId = last[device] } = {}) {
      const id = `${device}${++n}`, atMs = moment ?? Date.now() + skews[device] * 1000;
      last[device] = id;
      return { id, scope: "", projectId, atMs, ...(stamped && { afterId }) };
    },
    async send(device, changes, stamped = true) {
      const sent = stamped && { sentAtMs: Date.now() + skews[device] * 1000 };
      const reply = await f.call("desktop/projects/switch", { changes: [changes].flat(), ...sent });
      assert.deepEqual(reply.accepted, [changes].flat().map(c => c.id));
      return reply.activeProjectId;
    },
    row: id => f.sqlite.prepare("SELECT at_ms,order_ms FROM project_change WHERE id=?").get(id),
    async minutes(from, to) {
      t.mock.timers.setTime(to + 7200e3);
      f.sqlite.exec("DELETE FROM sessions");
      f.sqlite.prepare("INSERT INTO sessions(id,user_id,start_utc,end_utc,timezone) VALUES('w','u',?,?,'UTC')")
        .run(new Date(from).toISOString(), new Date(to).toISOString());
      return Object.fromEntries((await f.sheet("")).projects.filter(p => p.minutes).map(p => [p.name, p.minutes]));
    },
  };
}

for (const skew of [-3600, -9, 0, 9, 3600]) test(`the later pick wins with a laptop clock ${skew} s off`, async t => {
  const d = devices(t, { phone: 0, laptop: skew });
  assert.equal(await d.send("phone", d.pick("phone", "A")), "A");
  d.go(3);
  assert.equal(await d.send("laptop", d.pick("laptop", "B")), "B");
  d.go(4);
  assert.equal(await d.send("phone", d.pick("phone", "C")), "C");
  d.go(5);
  assert.equal(await d.send("laptop", d.pick("laptop", null)), null);
  d.go(6);
  assert.equal(await d.send("laptop", d.pick("laptop", "A")), "A");
  // An hour of error still moves the laptop's own minutes. A few seconds must not.
  if (Math.abs(skew) < 60) assert.deepEqual(await d.minutes(d.start, d.start + 3600e3), { A: 60 });
});

for (const skew of [-3600, 3600]) test(`picks made offline with a clock ${skew} s off keep their real age and order`, async t => {
  const d = devices(t, { phone: 0, laptop: skew });
  const offline = [];
  for (const [at, project] of [[0, "A"], [60, "B"], [120, "C"]]) {
    d.go(at);
    offline.push(d.pick("laptop", project));
  }
  d.go(300);
  await d.send("phone", d.pick("phone", "A"));
  d.go(7200);
  assert.equal(await d.send("laptop", offline), "A");
  assert.deepEqual(offline.map(c => (d.row(c.id).order_ms - d.start) / 1000), [0, 60, 120]);
  assert.equal(await d.send("laptop", d.pick("laptop", "B")), "B");
});

test("a slow first upload does not beat the device's next pick", async t => {
  const d = devices(t, { laptop: 0 });
  const [first, second] = [d.pick("laptop", "A"), (d.go(1), d.pick("laptop", "B"))];
  d.go(0);
  const sentAtMs = Date.now();
  d.go(8);
  await d.call("desktop/projects/switch", { changes: [first], sentAtMs });
  assert.equal(await d.send("laptop", second), "B");
  assert.ok(d.row(second.id).order_ms > d.row(first.id).order_ms);
});

test("a repeated upload keeps the first arrival's place", async t => {
  const d = devices(t, { phone: 0, laptop: -9 });
  const pick = d.pick("laptop", "A");
  await d.send("laptop", pick);
  const saved = d.row(pick.id);
  d.go(20);
  await d.send("phone", d.pick("phone", "B"));
  d.go(60);
  assert.equal(await d.send("laptop", pick), "B");
  assert.deepEqual(d.row(pick.id), saved);
});

test("a correction over another device's pick wins, and an older one stays in the past", async t => {
  const d = devices(t, { phone: 0, laptop: -9 });
  await d.send("phone", d.pick("phone", "A"));
  d.go(600);
  const b = d.pick("laptop", "B");
  await d.send("laptop", b);
  d.go(605);
  // The laptop knows the phone's pick by a row of its own, which the server has never seen.
  assert.equal(await d.send("laptop", d.pick("laptop", "B", { at: b.atMs - 5 * 60e3, afterId: "seen-here" })), "B");
  assert.deepEqual(await d.minutes(d.start - 9000, d.start + 1200e3 - 9000), { A: 5, B: 15 });
  d.go(610);
  // Undo, at the moment of the switch it replaces.
  assert.equal(await d.send("laptop", d.pick("laptop", "A", { at: b.atMs })), "A");
});

test("a laptop alone with a wrong clock keeps its minutes on its own clock", async t => {
  const d = devices(t, { laptop: -3600 });
  const clock = d.start - 3600e3;
  await d.send("laptop", d.pick("laptop", "A"));
  d.go(1200);
  await d.send("laptop", d.pick("laptop", "B"));
  assert.deepEqual(await d.minutes(clock, clock + 3600e3), { A: 20, B: 40 });
});

test("picks made offline with a fast clock keep their minutes on that clock", async t => {
  const d = devices(t, { laptop: 3600 });
  const clock = d.start + 3600e3;
  await d.send("laptop", d.pick("laptop", "A"));
  const offline = [600, 1200].map((at, i) => (d.go(at), d.pick("laptop", "BC"[i])));
  d.go(3 * 3600);
  assert.equal(await d.send("laptop", offline), "C");
  assert.deepEqual(await d.minutes(clock, clock + 1800e3), { A: 10, B: 10, C: 10 });
});

test("a correction made with a fast clock keeps its minutes on that clock", async t => {
  const d = devices(t, { laptop: 540 });
  const clock = d.start + 540e3;
  await d.send("laptop", d.pick("laptop", "A"));
  d.go(1800);
  const c = d.pick("laptop", "C");
  await d.send("laptop", c);
  d.go(3000);
  const b = d.pick("laptop", "B");
  await d.send("laptop", b);
  // "Since 30 minutes ago": B takes over from minute 20, including C's switch at minute 30.
  const since = d.pick("laptop", "B", { at: clock + 1200e3, afterId: "laptop1" });
  assert.equal(await d.send("laptop", [since, d.pick("laptop", "B", { at: c.atMs, afterId: c.id })]), "B");
  assert.deepEqual(await d.minutes(clock, clock + 3600e3), { A: 20, B: 40 });
});

test("a clock far in the future cannot hold later picks there", async t => {
  const d = devices(t, { phone: 0, laptop: 365 * 86400 });
  await d.send("laptop", d.pick("laptop", "A"));
  d.go(1200);
  assert.equal(await d.send("phone", d.pick("phone", "B")), "B");
  assert.deepEqual(await d.minutes(d.start + 1200e3, d.start + 1800e3), { B: 10 });
});

test("an undo lands after the switch it replaces when that switch's reply was lost", async t => {
  const d = devices(t, { laptop: 0 });
  await d.send("laptop", d.pick("laptop", "C"));
  d.go(2400);
  const b = d.pick("laptop", "B"), sentAtMs = Date.now();
  d.go(2402.5);
  await d.call("desktop/projects/switch", { changes: [b], sentAtMs });
  d.go(2700);
  const undo = d.pick("laptop", "C", { at: b.atMs });
  assert.equal(await d.send("laptop", [b, undo]), "C");
  assert.deepEqual(await d.minutes(d.start, d.start + 3600e3), { C: 60 });
});

test("an offline correction does not jump over a newer pick from a slow phone", async t => {
  const d = devices(t, { phone: -600, laptop: 0 });
  const a = d.pick("laptop", "A");
  await d.send("laptop", a);
  d.go(300);
  const b = d.pick("laptop", "B");
  const since = d.pick("laptop", "B", { at: a.atMs, afterId: a.id });
  d.go(420);
  await d.send("phone", d.pick("phone", "C"));
  d.go(1200);
  assert.equal(await d.send("laptop", [since, { ...b, afterId: since.id }]), "C");
});

test("an upload time without a pick time is ignored", async t => {
  const d = devices(t, { phone: 0 });
  await d.send("phone", d.pick("phone", "A"));
  d.go(10);
  const sentAtMs = Date.now() + 600e3;
  assert.equal((await d.call("desktop/projects/switch", { projectId: "B", scope: "", sentAtMs })).activeProjectId, "B");
  d.go(20);
  const { project, activeProjectId } = await d.call("desktop/projects", { scope: "", name: "New", sentAtMs });
  assert.equal(activeProjectId, project.id);
});

test("a new project starts with its device's pick", async t => {
  const d = devices(t, { phone: 0, laptop: -9 });
  await d.send("phone", d.pick("phone", "A"));
  d.go(2);
  const body = { scope: "", name: "New", atMs: Date.now() - 9000, sentAtMs: Date.now() - 9000, changeId: "made", afterId: null };
  const { project, activeProjectId } = await d.call("desktop/projects", body);
  assert.equal(activeProjectId, project.id);
  for (const bad of [{ sentAtMs: "1" }, { sentAtMs: -1 }, { afterId: 5 }]) {
    assert.equal((await d.call("desktop/projects", { ...body, name: "Other", changeId: "bad", ...bad })).status, 400);
    assert.equal((await d.call("desktop/projects/switch", { projectId: "A", scope: "", ...bad })).status, 400);
  }
});

test("apps that send no upload time, and rows from an older Worker, are ordered by their own time", async t => {
  const d = devices(t, { phone: 0, laptop: -9 });
  await d.send("phone", d.pick("phone", "A"));
  d.go(3);
  const slow = d.pick("laptop", "B", { stamped: false });
  assert.equal(await d.send("laptop", slow, false), "A");
  assert.deepEqual({ ...d.row(slow.id) }, { at_ms: slow.atMs, order_ms: slow.atMs });
  d.sqlite.prepare("INSERT INTO project_change(id,user_id,at_ms,project_id,created_at) VALUES('older','u',?,'C',1)").run(d.start + 2000);
  assert.equal((await d.call("api/projects")).scopes[0].activeProjectId, "C");
  assert.equal(await d.send("laptop", d.pick("laptop", "B")), "B");
});

test("finding the current project reads one row from the index", t => {
  const { sqlite } = fixture(t);
  const plan = sqlite.prepare("EXPLAIN QUERY PLAN SELECT id FROM project_change c WHERE c.user_id=? AND c.organization_id IS ? ORDER BY coalesce(c.order_ms,c.at_ms) DESC,c.created_at DESC,c.id DESC LIMIT 1").all("u", null);
  assert.match(plan[0].detail, /project_change_order/);
  assert.equal(plan.length, 1);
});
