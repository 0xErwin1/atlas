pub mod authorized;
#[allow(
    dead_code,
    reason = "WU2-C1a establishes the server-only projection boundary before route wiring"
)]
pub(crate) mod batch_authorization;
#[cfg(test)]
mod batch_authorization_db_tests;
#[cfg(test)]
mod batch_authorization_tests;
pub mod extract_scope;
pub mod extractors;
pub mod policy;
pub(crate) mod tree;
pub mod v2_access;
pub(crate) mod v2_caller;
pub mod v2_ceiling;
pub mod v2_enforce;
pub mod v2_reachable_workspaces;
pub mod v2_service;
pub mod v2_shadow;

pub use extract_scope::ExtractScope;

pub use policy::{
    ChainSegment, NewPermissionGrant, PermissionGrant, PermissionGrantId, PermissionGrantRepo,
    ResolutionInput, ResolutionQuery, ResourceChain, ResourceRole, ShareDenied,
    authorize_grant_target, authorize_share, resolve,
};

pub use authorized::{
    AdminMin, AdminMinAgentEditor, ArchivableBoardRes, Authorized, BoardRes, BoardsCreate,
    BoardsDelete, BoardsRead, BoardsUpdate, ConfigCreate, ConfigDelete, ConfigRead, ConfigUpdate,
    DocsCreate, DocsDelete, DocsRead, DocsUpdate, EditorMin, FolderRes, FoldersCreate,
    FoldersDelete, FoldersRead, FoldersUpdate, GrantsRead, MinRole, NoScope, ProjectRes,
    ProjectsCreate, ProjectsDelete, ProjectsRead, ProjectsUpdate, ReadScopeSet, RequiredScope,
    TaskRes, TasksCreate, TasksDelete, TasksRead, TasksUpdate, ViewerMin, WebhooksCreate,
    WebhooksDelete, WebhooksRead, WebhooksUpdate, WorkspaceRes, acta_core_action, acta_core_ref,
    authorize_board_destination, authorize_folder_action, authorize_folder_destination,
    authorize_secondary, authorize_tree_delete, build_board_chain, build_document_chain,
    build_folder_chain, can_secondary_see, can_secondary_see_batch, enforce_api_key_scope,
    may_moderate_comment, resolve_effective_role, resolve_folder_ancestry,
};
pub use extractors::{
    CallerClass, RequireRoot, RequireUserAdmin, WorkspaceAccess, WorkspaceMember,
    WorkspaceOwnerOrAdmin,
};
