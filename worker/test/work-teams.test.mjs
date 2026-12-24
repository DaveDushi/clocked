import {test} from "node:test";
import assert from "node:assert/strict";
import {testDatabase} from "./helpers/database.mjs";
import {handleWork,workState} from "../.tmp-test/work-teams.js";
import {changesFor,workScope,scopedRows,sessionInScope,getTeamSessionScope} from "../.tmp-test/team-scope.js";
import {buildTimesheet} from "../.tmp-test/report.js";
import {buildTeamOverview} from "../.tmp-test/team-overview.js";

function fixture(t) {
  const {sqlite,DB}=testDatabase();
  t.after(()=>sqlite.close());
  sqlite.exec(`INSERT INTO user(id,name,email,emailVerified,createdAt,updatedAt) VALUES ('u','User','u@example.test',1,1,1);
    INSERT INTO organization(id,name,slug,metadata,createdAt) VALUES
    ('a','A','a','{"plan":"team"}',1),('b','B','b','{"plan":"team"}',1),('c','C','c','{"plan":"team"}',1);
    INSERT INTO member(id,userId,organizationId,role,createdAt) VALUES
    ('ma','u','a','member',1),('mb','u','b','member',2),('mc','u','c','owner',3);`);
  const env={DB,REPORT_TZ:"UTC"};
  const send=(body,desktop=false)=>handleWork(new Request("https://clocked.test/api/work",{
    method:"POST",headers:{"content-type":"application/json"},body:JSON.stringify(body)
  }),env,"u",desktop);
  return {env,sqlite,send};
}

test("joining keeps memberships, desktop switches split late sync and protect whole-session edits",async t=>{
  const {env,send}=fixture(t);
  assert.equal((await workState(env,"u")).active,"a");
  assert.equal((await send({action:"switch",to:"unknown"})).status,403);
  assert.equal((await send({action:"switch",to:"b"},true)).status,200);
  assert.equal((await send({action:"switch",to:"c",expected:"a"},true)).status,409);
  const changes=await changesFor(env,"u");
  const at=changes.at(-1).at_ms;
  const iso=n=>new Date(at+n).toISOString();
  const rows=[{start_utc:iso(-60000),end_utc:iso(60000)}];
  const a=workScope(changes,"a"),b=workScope(changes,"b");
  assert.equal(scopedRows(rows,a)[0].end_utc,iso(0));
  assert.equal(scopedRows(rows,b)[0].start_utc,iso(0));
  assert.equal(sessionInScope(iso(-60000),a,iso(60000)),false);
  assert.equal(scopedRows(rows,workScope(changes,"c")).length,0);
  assert.equal((await workState(env,"u")).teams.length,3);
});

test("a recording in progress at first enrollment stays personal until an explicit switch",()=>{
  const hour=n=>Date.UTC(2025,0,1,n);
  const changes=[{org:"a",at_ms:hour(9),initial:1},{org:"b",at_ms:hour(10),initial:0}];
  const rows=[{start_utc:new Date(hour(8)).toISOString(),end_utc:new Date(hour(11)).toISOString()}];
  const minutes=org=>scopedRows(rows,workScope(changes,org))
    .reduce((sum,row)=>sum+(Date.parse(row.end_utc)-Date.parse(row.start_utc))/60000,0);
  assert.equal(minutes(null),120);
  assert.equal(minutes("a"),0);
  assert.equal(minutes("b"),60);
});

test("local midnight, overlapping devices and a switch between review and confirmation",async t=>{
  const {sqlite,send,env}=fixture(t);
  sqlite.exec(`INSERT INTO sessions(id,user_id,start_utc,end_utc) VALUES
    ('one','u','2025-01-01T21:00:00Z','2025-01-01T23:30:00Z'),
    ('two','u','2025-01-01T22:30:00Z','2025-01-01T23:00:00Z');`);
  const move={from:"a",to:"b",date:"2025-01-02",zone:"Asia/Jerusalem",leave:false};
  const preview=await (await send({...move,action:"preview"})).json();
  assert.equal(preview.minutes,90);
  assert.equal(preview.active,"b");
  await send({action:"switch",to:"c"},true);
  assert.equal((await send({...move,action:"apply",revision:preview.revision})).status,409);
  const refreshed=await (await send({...move,action:"preview"})).json();
  assert.equal(refreshed.active,"c");
  assert.equal((await send({...move,action:"apply",revision:refreshed.revision})).status,200);
  assert.equal((await workState(env,"u")).active,"c");
});

test("backdated move preserves another client and all hours, validates preview, archives former team",async t=>{
  const {env,sqlite,send}=fixture(t);
  sqlite.exec(`INSERT INTO sessions(id,user_id,start_utc,end_utc,timezone) VALUES
    ('s','u','2025-01-01T20:00:00Z','2025-01-02T04:00:00Z','UTC');
    INSERT INTO work_change(user_id,at_ms,org) VALUES
    ('u',unixepoch('2025-01-02 01:00')*1000,'c'),('u',unixepoch('2025-01-02 02:00')*1000,'a');`);
  const move={action:"preview",from:"a",to:"b",date:"2025-01-02",zone:"UTC",leave:true};
  const {revision,minutes}=await (await send(move)).json();
  assert.equal(minutes,180);
  assert.equal((await send({...move,action:"apply",revision:"wrong"})).status,409);
  assert.equal((await send({...move,from:"c"})).status,403);
  assert.equal((await send({...move,action:"apply",revision})).status,200);
  assert.equal(await getTeamSessionScope(env,"u","a"),null);
  assert.equal(sqlite.prepare("SELECT org FROM former_worker").get().org,"a");
  const changes=await changesFor(env,"u");
  for (const [org,total] of [["a",240],["b",180],["c",60],[null,480]]) {
    const scope=org?workScope(changes,org):{kind:"personal"};
    const sheet=await buildTimesheet({env,userId:"u",period:"2025-01",scope});
    assert.equal(sheet.report.totalMinutes,total);
  }
  const overview=await buildTeamOverview(env,"b","2025-01","UTC");
  assert.equal(overview.members[0].stats.workedMinutes,180);
});
