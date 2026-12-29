CREATE TABLE projects (
  id TEXT PRIMARY KEY, owner_user_id TEXT, organization_id TEXT,
  name TEXT NOT NULL, color TEXT NOT NULL DEFAULT '#f2a950',
  archived_at INTEGER, created_by TEXT NOT NULL, created_at INTEGER NOT NULL,
  CHECK ((owner_user_id IS NULL) <> (organization_id IS NULL))
);
CREATE INDEX projects_owner ON projects(owner_user_id);
CREATE INDEX projects_org ON projects(organization_id);
CREATE UNIQUE INDEX projects_personal_name ON projects(owner_user_id, name COLLATE NOCASE);
CREATE UNIQUE INDEX projects_team_name ON projects(organization_id, name COLLATE NOCASE);

CREATE TABLE project_change (
  id TEXT PRIMARY KEY, user_id TEXT NOT NULL, organization_id TEXT,
  at_ms INTEGER NOT NULL, project_id TEXT, created_at INTEGER NOT NULL
);
CREATE INDEX project_change_time ON project_change(user_id, organization_id, at_ms);

CREATE TABLE project_override (
  id TEXT PRIMARY KEY, user_id TEXT NOT NULL, organization_id TEXT,
  start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL CHECK(end_ms > start_ms),
  project_id TEXT, created_by TEXT NOT NULL, created_at INTEGER NOT NULL
);
CREATE INDEX project_override_time ON project_override(user_id, organization_id, start_ms, end_ms);

ALTER TABLE user_settings ADD COLUMN projects_enabled INTEGER NOT NULL DEFAULT 0;
ALTER TABLE org_settings ADD COLUMN members_can_create_projects INTEGER NOT NULL DEFAULT 1;
ALTER TABLE org_settings ADD COLUMN include_projects_in_reports INTEGER NOT NULL DEFAULT 0;
