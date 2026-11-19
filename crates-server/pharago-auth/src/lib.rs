//! pharago auth foundation: OIDC login (Authorization Code + PKCE), ID-token
//! validation, opaque sessions, roles, and the users/sessions/workspaces/
//! memberships SQLite schema. Standalone and testable; pharago-server wires
//! this in later.

mod db;
mod discovery;
mod error;
mod idtoken;
mod oidc;
mod pkce;
mod session;

pub use db::{AuthDb, Role, User, Workspace, WorkspaceWithRole, UserWithRole, run_migrations};
pub use discovery::{DiscoveryDoc, fetch_discovery};
pub use error::AuthError;
pub use idtoken::{Audience, IdClaims, Jwk, JwksCache, TokenExpectations, validate_id_token};
pub use oidc::{OidcClient, OidcClientConfig, TokenResponse};
pub use pkce::{challenge_s256, generate_verifier};
pub use session::{
    Session, create_session, delete_session, find_valid_session, generate_opaque_token, hash_token,
    purge_expired,
};
