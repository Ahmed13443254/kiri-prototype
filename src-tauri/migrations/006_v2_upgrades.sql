-- 006: V2 schema upgrades (seq_id tracking, v2 project configs, MCP policies, audit logs, cron worktree/mime).

alter table messages add column seq_id integer;
create index if not exists messages_seq on messages (session_id, seq_id);

create table if not exists v2_project_configs (
  project_id text not null references projects(id) on delete cascade,
  section    text not null check (section in (
    'model_routing',
    'auto_approve_matrix',
    'sandbox_config',
    'guardrails_config'
  )),
  json       text not null default '{}',
  updated_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  primary key (project_id, section)
);

create table if not exists mcp_tool_policies (
  server_id    text not null,
  tool_name    text not null,
  enabled      integer not null default 1,
  always_allow integer not null default 0,
  updated_at   text not null default (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  primary key (server_id, tool_name)
);

create table if not exists audit_logs (
  id         integer primary key autoincrement,
  project_id text references projects(id) on delete set null,
  session_id text,
  event_type text not null,
  actor      text not null default 'engine',
  detail     text not null default '{}',
  created_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
create index if not exists audit_logs_session on audit_logs (session_id, created_at);

alter table cron_jobs add column project_id text references projects(id) on delete cascade;
alter table cron_jobs add column use_worktree integer not null default 0;
