//! Users / sessions / workspaces / memberships schema and store.
//!
//! Engine decision: rusqlite (bundled, same major as yaak-database) with
//! embedded migration strings applied via `PRAGMA user_version`. The yaak
//! server crates (yaak-web, pharago-server) deliberately open no database,
//! and yaak-database is app-tier (wasm-aware, sea-query, include_dir); an
//! embedded-strings rusqlite store is the smallest consistent choice here.

use crate::error::AuthError;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

pub const MIGRATIONS: &[&str] = &[r#"
CREATE TABLE users (
  id TEXT PRIMARY KEY,
  sub TEXT NOT NULL UNIQUE,
  email TEXT,
  name TEXT,
  role TEXT NOT NULL DEFAULT 'viewer' CHECK (role IN ('admin','editor','runner','viewer'))
);
CREATE TABLE sessions (
  token_hash TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  expires_at INTEGER NOT NULL
);
CREATE TABLE workspaces (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL
);
CREATE TABLE memberships (
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  role TEXT NOT NULL CHECK (role IN ('admin','editor','runner','viewer')),
  PRIMARY KEY (user_id, workspace_id)
);
"#];

/// Apply all pending embedded migrations, tracked via `PRAGMA user_version`.
pub fn run_migrations(conn: &mut Connection) -> Result<(), AuthError> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Editor,
    Runner,
    Viewer,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Editor => "editor",
            Role::Runner => "runner",
            Role::Viewer => "viewer",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "admin" => Some(Role::Admin),
            "editor" => Some(Role::Editor),
            "runner" => Some(Role::Runner),
            "viewer" => Some(Role::Viewer),
            _ => None,
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub sub: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
}

/// Workspace plus the caller's membership role (for `GET /workspaces`).
#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceWithRole {
    #[serde(flatten)]
    pub workspace: Workspace,
    pub role: Role,
}

/// User plus their role in a workspace (for `GET /workspaces/:id/members`).
#[derive(Debug, Clone, Serialize)]
pub struct UserWithRole {
    #[serde(flatten)]
    pub user: User,
    pub role: Role,
}

/// The auth database: a mutex-guarded SQLite connection (Connection is not
/// Sync on its own; this makes the store shareable, e.g. from axum later).
pub struct AuthDb {
    pub(crate) conn: Mutex<Connection>,
}

fn read_user(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    let role: String = row.get("role")?;
    Ok(User {
        id: row.get("id")?,
        sub: row.get("sub")?,
        email: row.get("email")?,
        name: row.get("name")?,
        role: Role::parse(&role).unwrap_or(Role::Viewer),
    })
}

impl AuthDb {
    pub fn open_sqlite(path: &str) -> Result<Self, AuthError> {
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        run_migrations(&mut conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    pub fn open_in_memory() -> Result<Self, AuthError> {
        let mut conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        run_migrations(&mut conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Insert or update a user keyed by the OIDC `sub` claim.
    pub fn upsert_user_by_sub(
        &self,
        sub: &str,
        email: Option<&str>,
        name: Option<&str>,
        default_role: Role,
    ) -> Result<User, AuthError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO users (id, sub, email, name, role) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(sub) DO UPDATE SET email = excluded.email, name = excluded.name",
            rusqlite::params![
                uuid::Uuid::new_v4().to_string(),
                sub,
                email,
                name,
                default_role.as_str()
            ],
        )?;
        Ok(conn.query_row("SELECT * FROM users WHERE sub = ?1", [sub], read_user)?)
    }

    pub fn get_user_by_sub(&self, sub: &str) -> Result<Option<User>, AuthError> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT * FROM users WHERE sub = ?1", [sub], read_user).optional()?)
    }

    pub fn set_user_role(&self, user_id: &str, role: Role) -> Result<(), AuthError> {
        self.conn.lock().unwrap().execute(
            "UPDATE users SET role = ?2 WHERE id = ?1",
            rusqlite::params![user_id, role.as_str()],
        )?;
        Ok(())
    }

    pub fn list_users(&self) -> Result<Vec<User>, AuthError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT * FROM users ORDER BY email")?;
        let users = stmt.query_map([], read_user)?.collect::<Result<Vec<_>, _>>()?;
        Ok(users)
    }

    pub fn get_user(&self, user_id: &str) -> Result<Option<User>, AuthError> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT * FROM users WHERE id = ?1", [user_id], read_user).optional()?)
    }

    pub fn get_user_by_email(&self, email: &str) -> Result<Option<User>, AuthError> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT * FROM users WHERE email = ?1", [email], read_user).optional()?)
    }

    /// Number of users with the system-admin role (for the last-admin guard).
    pub fn count_admins(&self) -> Result<i64, AuthError> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT COUNT(*) FROM users WHERE role = 'admin'", [], |r| r.get(0))?)
    }

    /// Number of workspace admins in a workspace (for the last-workspace-admin
    /// guard on member removal).
    pub fn count_ws_admins(&self, workspace_id: &str) -> Result<i64, AuthError> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM memberships WHERE workspace_id = ?1 AND role = 'admin'",
            [workspace_id],
            |r| r.get(0),
        )?)
    }

    /// Remove a user; their sessions and memberships cascade (FK ON DELETE
    /// CASCADE). Returns false when the user did not exist.
    pub fn delete_user(&self, user_id: &str) -> Result<bool, AuthError> {
        let n = self.conn.lock().unwrap().execute("DELETE FROM users WHERE id = ?1", [user_id])?;
        Ok(n > 0)
    }

    pub fn create_workspace(&self, name: &str) -> Result<Workspace, AuthError> {
        let ws = Workspace { id: uuid::Uuid::new_v4().to_string(), name: name.to_string() };
        self.conn.lock().unwrap().execute(
            "INSERT INTO workspaces (id, name) VALUES (?1, ?2)",
            rusqlite::params![ws.id, ws.name],
        )?;
        Ok(ws)
    }

    pub fn get_workspace(&self, workspace_id: &str) -> Result<Option<Workspace>, AuthError> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row("SELECT id, name FROM workspaces WHERE id = ?1", [workspace_id], |r| {
                Ok(Workspace { id: r.get(0)?, name: r.get(1)? })
            })
            .optional()?)
    }

    /// Workspaces the user is a member of, with their role in each.
    pub fn workspaces_for_user(&self, user_id: &str) -> Result<Vec<WorkspaceWithRole>, AuthError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT w.id, w.name, m.role FROM workspaces w
             JOIN memberships m ON m.workspace_id = w.id
             WHERE m.user_id = ?1 ORDER BY w.name",
        )?;
        let rows = stmt
            .query_map([user_id], |r| {
                let role: String = r.get(2)?;
                Ok(WorkspaceWithRole {
                    workspace: Workspace { id: r.get(0)?, name: r.get(1)? },
                    role: Role::parse(&role).unwrap_or(Role::Viewer),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Members of a workspace with their workspace role.
    pub fn workspace_members(&self, workspace_id: &str) -> Result<Vec<UserWithRole>, AuthError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT u.*, m.role AS ws_role FROM users u
             JOIN memberships m ON m.user_id = u.id
             WHERE m.workspace_id = ?1 ORDER BY u.email",
        )?;
        let rows = stmt
            .query_map([workspace_id], |r| {
                let role: String = r.get("ws_role")?;
                Ok(UserWithRole {
                    user: read_user(r)?,
                    role: Role::parse(&role).unwrap_or(Role::Viewer),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_membership(
        &self,
        user_id: &str,
        workspace_id: &str,
        role: Role,
    ) -> Result<(), AuthError> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO memberships (user_id, workspace_id, role) VALUES (?1, ?2, ?3)
             ON CONFLICT(user_id, workspace_id) DO UPDATE SET role = excluded.role",
            rusqlite::params![user_id, workspace_id, role.as_str()],
        )?;
        Ok(())
    }

    pub fn get_membership(
        &self,
        user_id: &str,
        workspace_id: &str,
    ) -> Result<Option<Role>, AuthError> {
        let conn = self.conn.lock().unwrap();
        let role: Option<String> = conn
            .query_row(
                "SELECT role FROM memberships WHERE user_id = ?1 AND workspace_id = ?2",
                [user_id, workspace_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(role.as_deref().and_then(Role::parse))
    }

    /// Remove a membership; returns false when it did not exist.
    pub fn delete_membership(&self, user_id: &str, workspace_id: &str) -> Result<bool, AuthError> {
        let n = self.conn.lock().unwrap().execute(
            "DELETE FROM memberships WHERE user_id = ?1 AND workspace_id = ?2",
            rusqlite::params![user_id, workspace_id],
        )?;
        Ok(n > 0)
    }
}

use rusqlite::OptionalExtension;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::create_session;

    #[test]
    fn migrations_are_idempotent_and_schema_works() {
        let db = AuthDb::open_in_memory().unwrap();
        let user =
            db.upsert_user_by_sub("sub-1", Some("a@b.c"), Some("Alice"), Role::Viewer).unwrap();
        assert_eq!(user.role, Role::Viewer);
        // Upsert updates profile but keeps id/role.
        let again = db.upsert_user_by_sub("sub-1", Some("new@b.c"), None, Role::Admin).unwrap();
        assert_eq!(again.id, user.id);
        assert_eq!(again.role, Role::Viewer);
        assert_eq!(again.email.as_deref(), Some("new@b.c"));

        let ws = db.create_workspace("main").unwrap();
        db.upsert_membership(&user.id, &ws.id, Role::Editor).unwrap();
        db.upsert_membership(&user.id, &ws.id, Role::Admin).unwrap();
        assert_eq!(db.get_membership(&user.id, &ws.id).unwrap(), Some(Role::Admin));
        assert_eq!(db.get_membership(&user.id, "missing").unwrap(), None);

        db.set_user_role(&user.id, Role::Runner).unwrap();
        assert_eq!(db.get_user_by_sub("sub-1").unwrap().unwrap().role, Role::Runner);
    }

    #[test]
    fn user_and_workspace_listing_and_cascades() {
        let db = AuthDb::open_in_memory().unwrap();
        let admin = db.upsert_user_by_sub("a", Some("a@x.c"), None, Role::Admin).unwrap();
        let runner = db.upsert_user_by_sub("r", Some("r@x.c"), None, Role::Runner).unwrap();
        assert_eq!(db.count_admins().unwrap(), 1);
        assert_eq!(db.list_users().unwrap().len(), 2);
        assert_eq!(db.get_user_by_email("r@x.c").unwrap().unwrap().id, runner.id);
        assert!(db.get_user("nope").unwrap().is_none());

        let ws = db.create_workspace("main").unwrap();
        db.upsert_membership(&admin.id, &ws.id, Role::Admin).unwrap();
        db.upsert_membership(&runner.id, &ws.id, Role::Runner).unwrap();
        assert!(db.get_workspace(&ws.id).unwrap().is_some());
        let mine = db.workspaces_for_user(&runner.id).unwrap();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].role, Role::Runner);
        assert_eq!(db.workspace_members(&ws.id).unwrap().len(), 2);

        // Deleting a member cascades the membership, keeps the workspace.
        assert!(db.delete_membership(&runner.id, &ws.id).unwrap());
        assert!(!db.delete_membership(&runner.id, &ws.id).unwrap());
        assert_eq!(db.workspace_members(&ws.id).unwrap().len(), 1);

        // Deleting a user cascades sessions and memberships.
        create_session(&db, &runner.id, 60).unwrap();
        assert!(db.delete_user(&runner.id).unwrap());
        assert!(!db.delete_user(&runner.id).unwrap());
        assert_eq!(db.list_users().unwrap().len(), 1);
        assert_eq!(db.workspace_members(&ws.id).unwrap().len(), 1);
    }

    #[test]
    fn role_roundtrip() {
        for r in [Role::Admin, Role::Editor, Role::Runner, Role::Viewer] {
            assert_eq!(Role::parse(r.as_str()), Some(r));
        }
        assert_eq!(Role::parse("boss"), None);
        assert_eq!(serde_json::to_value(Role::Admin).unwrap(), serde_json::json!("admin"));
    }

    #[test]
    fn fresh_database_is_at_latest_migration_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
        // Running again is a no-op.
        run_migrations(&mut conn).unwrap();
        let v2: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v2, v);
    }
}
