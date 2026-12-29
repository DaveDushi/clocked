import { test } from "node:test";
import assert from "node:assert/strict";
import { testDatabase } from "./helpers/database.mjs";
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
  assert.match(preview.note,/No project/);
  assert.equal((await call("api/work",{...move,action:"apply",revision:preview.revision})).status,200);
  assert.deepEqual((await sheet("")).projects.map(p=>[p.name,p.minutes]),[["No project",90]]);
  assert.deepEqual((await sheet("team")).projects,[]);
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
