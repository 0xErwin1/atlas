use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Deserialize;

use atlas_acta::actor::Actor;
use atlas_acta::actor::WorkspaceCtx;
use atlas_acta::entities::workspace_core::Folder;
use atlas_acta::entities::workspace_core::NewFolder;
use atlas_acta::ids::FolderId;
use atlas_api::{
    dtos::folders::{
        CopyFolderRequest, CreateFolderRequest, FolderDto, MoveFolderRequest, RenameFolderRequest,
    },
    pagination::{Cursor, Page},
};
use atlas_core::principal::Principal;

use crate::{
    authz::{
        Authorized, EditorMin, FolderRes, FoldersCreate, FoldersDelete, FoldersRead, FoldersUpdate,
        MinRole, ViewerMin, acta_core_action, acta_core_ref, authorize_folder_action,
        authorize_tree_delete, authorized::ProjectRes, can_secondary_see_batch,
        resolve_folder_ancestry, tree,
    },
    config::EnforcementMode,
    error::ApiError,
    persistence::repos::{FolderRepo, PgFolderRepo},
    routes::{documents::copy_document_into, validation::validate_name},
    services::DocumentService,
    state::AppState,
};
use atlas_acta_postgres::repos::boards_tasks::{BoardRepo, PgBoardRepo};
use atlas_acta_postgres::repos::documents::{DocumentRepo, PgDocumentRepo};

/// Maximum folder nesting depth honored by the recursive copy. Mirrors the
/// 32-level bound used by `resolve_folder_ancestry` so a pathological or cyclic
/// tree cannot recurse without limit.
const MAX_COPY_DEPTH: usize = 32;

fn folder_to_dto(f: Folder) -> FolderDto {
    FolderDto {
        id: f.id.0,
        workspace_id: f.workspace_id.0,
        project_id: f.project_id.map(|id| id.0),
        parent_folder_id: f.parent_folder_id.map(|id| id.0),
        name: f.name,
        created_at: f.created_at,
        updated_at: f.updated_at,
    }
}

fn principal_to_actor(principal: &Principal) -> Actor {
    match principal {
        Principal::User(uid) => Actor::User(atlas_acta::actor::UserAttributionId(uid.0)),
        Principal::ApiKey(kid) => Actor::ApiKey(atlas_acta::actor::ApiKeyAttributionId(kid.0)),
        Principal::Group(_) => Actor::User(atlas_acta::actor::UserAttributionId(uuid::Uuid::nil())),
    }
}

// ---------------------------------------------------------------------------
// POST /api/workspaces/{ws}/projects/{project_slug}/folders
// ---------------------------------------------------------------------------

#[utoipa::path(
    post,
    path = "/workspaces/{ws}/projects/{project_slug}/folders",
    tag = "folders",
    security(("bearer_auth" = [])),
    params(
        ("ws" = String, Path, description = "Workspace slug"),
        ("project_slug" = String, Path, description = "Project slug"),
    ),
    request_body = CreateFolderRequest,
    responses(
        (status = 201, description = "Folder created", body = FolderDto),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Insufficient permissions"),
        (status = 422, description = "Validation error"),
    )
)]
pub(crate) async fn create_folder(
    auth: Authorized<ProjectRes, EditorMin, FoldersCreate>,
    State(state): State<AppState>,
    Json(body): Json<CreateFolderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    validate_name("name", &body.name)?;

    let actor = principal_to_actor(&auth.principal);
    let ctx = WorkspaceCtx::new(auth.workspace.id, actor);
    let project_id = auth.resource.0.id;

    if let Some(parent_uuid) = body.parent_folder_id {
        let parent_fid = FolderId(parent_uuid);

        let ancestry = resolve_folder_ancestry(&state.db, auth.workspace.id, parent_fid).await?;

        if ancestry.is_empty() {
            return Err(ApiError::InvalidInput {
                message: "parent folder does not exist in this workspace".into(),
            });
        }

        let folder_project = ancestry.last().and_then(|f| f.project_id);
        if folder_project != Some(project_id) {
            return Err(ApiError::InvalidInput {
                message: "parent folder does not belong to this project".into(),
            });
        }
        if state.enforce_authorize == EnforcementMode::On {
            let action = acta_core_action("folder", "create")?;
            authorize_folder_action(
                &state,
                &auth.principal,
                auth.membership.clone(),
                &auth.workspace,
                parent_fid,
                &action,
                EditorMin::ROLE,
            )
            .await?;
        }
    }

    let repo = PgFolderRepo {
        conn: (*state.db).clone(),
    };

    let folder = repo
        .create(
            &ctx,
            NewFolder {
                project_id: Some(project_id),
                parent_folder_id: body.parent_folder_id.map(FolderId),
                name: body.name.trim().to_string(),
            },
        )
        .await
        .map_err(ApiError::Domain)?;

    Ok((StatusCode::CREATED, Json(folder_to_dto(folder))))
}

// ---------------------------------------------------------------------------
// GET /api/workspaces/{ws}/projects/{project_slug}/folders
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct PaginationQuery {
    cursor: Option<String>,
    limit: Option<u32>,
}

#[utoipa::path(
    get,
    path = "/workspaces/{ws}/projects/{project_slug}/folders",
    tag = "folders",
    security(("bearer_auth" = [])),
    params(
        ("ws" = String, Path, description = "Workspace slug"),
        ("project_slug" = String, Path, description = "Project slug"),
        ("cursor" = Option<String>, Query, description = "Pagination cursor"),
        ("limit" = Option<u32>, Query, description = "Page size (max 200)"),
    ),
    responses(
        (status = 200, description = "Paginated folder list", body = Page<FolderDto>),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Insufficient permissions"),
    )
)]
pub(crate) async fn list_folders(
    auth: Authorized<ProjectRes, ViewerMin, FoldersRead>,
    State(state): State<AppState>,
    Query(q): Query<PaginationQuery>,
) -> Result<Json<Page<FolderDto>>, ApiError> {
    let limit = q.limit.unwrap_or(50).clamp(1, 200) as u64;
    let after_id = q
        .cursor
        .as_deref()
        .and_then(Cursor::decode)
        .map(|c| FolderId(c.0));

    let actor = principal_to_actor(&auth.principal);
    let ctx = WorkspaceCtx::new(auth.workspace.id, actor);
    let project_id = auth.resource.0.id;

    let repo = PgFolderRepo {
        conn: (*state.db).clone(),
    };

    let mut folders = repo
        .list_paginated_by_project(&ctx, project_id, after_id, limit + 1)
        .await
        .map_err(ApiError::Domain)?;

    let has_more = folders.len() > limit as usize;
    if has_more {
        folders.truncate(limit as usize);
    }

    let next_cursor = if has_more {
        folders.last().map(|f| Cursor(f.id.0))
    } else {
        None
    };

    let items: Vec<FolderDto> = folders.into_iter().map(folder_to_dto).collect();

    Ok(Json(Page::new(items, next_cursor, has_more)))
}

// ---------------------------------------------------------------------------
// GET /api/workspaces/{ws}/folders/{folder_id}
// ---------------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/workspaces/{ws}/folders/{folder_id}",
    tag = "folders",
    security(("bearer_auth" = [])),
    params(
        ("ws" = String, Path, description = "Workspace slug"),
        ("folder_id" = uuid::Uuid, Path, description = "Folder ID"),
    ),
    responses(
        (status = 200, description = "Folder", body = FolderDto),
        (status = 401, description = "Unauthenticated"),
        (status = 404, description = "Not found"),
        (status = 422, description = "Invalid UUID"),
    )
)]
pub(crate) async fn get_folder(
    auth: Authorized<FolderRes, ViewerMin, FoldersRead>,
) -> Result<Json<FolderDto>, ApiError> {
    Ok(Json(folder_to_dto(auth.resource.0)))
}

// ---------------------------------------------------------------------------
// PATCH /api/workspaces/{ws}/folders/{folder_id}
// ---------------------------------------------------------------------------

#[utoipa::path(
    patch,
    path = "/workspaces/{ws}/folders/{folder_id}",
    tag = "folders",
    security(("bearer_auth" = [])),
    params(
        ("ws" = String, Path, description = "Workspace slug"),
        ("folder_id" = uuid::Uuid, Path, description = "Folder ID"),
    ),
    request_body = RenameFolderRequest,
    responses(
        (status = 200, description = "Updated folder", body = FolderDto),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Insufficient permissions"),
        (status = 422, description = "Validation error"),
    )
)]
pub(crate) async fn rename_folder(
    auth: Authorized<FolderRes, EditorMin, FoldersUpdate>,
    State(state): State<AppState>,
    Json(body): Json<RenameFolderRequest>,
) -> Result<Json<FolderDto>, ApiError> {
    validate_name("name", &body.name)?;

    let actor = principal_to_actor(&auth.principal);
    let ctx = WorkspaceCtx::new(auth.workspace.id, actor);
    let folder_id = auth.resource.0.id;
    let trimmed = body.name.trim().to_string();

    let repo = PgFolderRepo {
        conn: (*state.db).clone(),
    };

    repo.rename(&ctx, folder_id, trimmed)
        .await
        .map_err(ApiError::Domain)?;

    let updated = repo
        .find(&ctx, folder_id)
        .await
        .map_err(ApiError::Domain)?
        .ok_or(ApiError::NotFound)?;

    Ok(Json(folder_to_dto(updated)))
}

// ---------------------------------------------------------------------------
// PATCH /api/workspaces/{ws}/folders/{folder_id}/move
// ---------------------------------------------------------------------------

#[utoipa::path(
    patch,
    path = "/workspaces/{ws}/folders/{folder_id}/move",
    tag = "folders",
    security(("bearer_auth" = [])),
    params(
        ("ws" = String, Path, description = "Workspace slug"),
        ("folder_id" = uuid::Uuid, Path, description = "Folder ID"),
    ),
    request_body = MoveFolderRequest,
    responses(
        (status = 200, description = "Moved folder", body = FolderDto),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Insufficient permissions"),
        (status = 422, description = "Cycle detected or invalid parent"),
    )
)]
pub(crate) async fn move_folder(
    auth: Authorized<FolderRes, EditorMin, FoldersUpdate>,
    State(state): State<AppState>,
    Json(body): Json<MoveFolderRequest>,
) -> Result<Json<FolderDto>, ApiError> {
    let folder_id = auth.resource.0.id;
    let actor = principal_to_actor(&auth.principal);
    let ctx = WorkspaceCtx::new(auth.workspace.id, actor);

    if let Some(new_parent_uuid) = body.parent_folder_id {
        let new_parent = FolderId(new_parent_uuid);

        if new_parent == folder_id {
            return Err(ApiError::InvalidInput {
                message: "a folder cannot be moved into itself".into(),
            });
        }

        let action = acta_core_action("folder", "move")?;
        authorize_folder_action(
            &state,
            &auth.principal,
            auth.membership.clone(),
            &auth.workspace,
            new_parent,
            &action,
            EditorMin::ROLE,
        )
        .await?;

        let ancestry = resolve_folder_ancestry(&state.db, auth.workspace.id, new_parent).await?;
        let is_descendant = ancestry.iter().any(|f| f.id == folder_id);
        if is_descendant {
            return Err(ApiError::InvalidInput {
                message: "moving a folder into one of its descendants would create a cycle".into(),
            });
        }
    }

    let repo = PgFolderRepo {
        conn: (*state.db).clone(),
    };

    repo.move_to(&ctx, folder_id, body.parent_folder_id.map(FolderId))
        .await
        .map_err(ApiError::Domain)?;

    let updated = repo
        .find(&ctx, folder_id)
        .await
        .map_err(ApiError::Domain)?
        .ok_or(ApiError::NotFound)?;

    Ok(Json(folder_to_dto(updated)))
}

// ---------------------------------------------------------------------------
// POST /api/workspaces/{ws}/folders/{folder_id}/copy
// ---------------------------------------------------------------------------

#[utoipa::path(
    post,
    path = "/workspaces/{ws}/folders/{folder_id}/copy",
    tag = "folders",
    security(("bearer_auth" = [])),
    params(
        ("ws" = String, Path, description = "Workspace slug"),
        ("folder_id" = uuid::Uuid, Path, description = "Source folder ID"),
    ),
    request_body = CopyFolderRequest,
    responses(
        (status = 201, description = "Folder copied", body = FolderDto),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Insufficient permissions"),
        (status = 404, description = "Not found"),
    )
)]
pub(crate) async fn copy_folder(
    auth: Authorized<FolderRes, EditorMin, FoldersCreate>,
    State(state): State<AppState>,
    Json(body): Json<CopyFolderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let source = auth.resource.0;
    let actor = principal_to_actor(&auth.principal);
    let ctx = WorkspaceCtx::new(auth.workspace.id, actor);

    let parent_folder_id = match body.parent_folder_id {
        Some(pid) => Some(FolderId(pid)),
        None => source.parent_folder_id,
    };

    if let Some(pid) = body.parent_folder_id {
        let action = acta_core_action("folder", "create")?;
        authorize_folder_action(
            &state,
            &auth.principal,
            auth.membership.clone(),
            &auth.workspace,
            FolderId(pid),
            &action,
            EditorMin::ROLE,
        )
        .await?;
    }

    let filter = if state.enforce_authorize == EnforcementMode::On {
        let items = tree::folder_tree(&state.db, auth.workspace.id, source.id).await?;
        let mut candidates = Vec::new();
        for item in &items {
            if matches!(item.kind.as_str(), "folder" | "document" | "board") {
                // A copied folder or document is re-created, so it is gated by
                // its own `copy` action besides `read`; a board has no copy
                // action (it is copied structurally), so `read` alone gates it.
                let copy = match item.kind.as_str() {
                    "folder" | "document" => Some(acta_core_action(&item.kind, "copy")?),
                    _ => None,
                };
                candidates.push((
                    item.kind.clone(),
                    item.id,
                    acta_core_action(&item.kind, "read")?,
                    copy,
                    acta_core_ref(&item.kind, item.id)?,
                ));
            }
        }
        let mut questions = Vec::new();
        for (_, _, read, copy, target) in &candidates {
            questions.push((read.clone(), target.clone()));
            if let Some(copy) = copy {
                questions.push((copy.clone(), target.clone()));
            }
        }
        let decisions = can_secondary_see_batch(&state, &auth.principal, &questions).await?;
        let mut allowed = decisions.into_iter();
        let mut filter = CopyFilter::default();
        for (kind, id, _, copy, _) in &candidates {
            let read_allowed = allowed.next().unwrap_or(false);
            let copy_allowed = if copy.is_some() {
                allowed.next().unwrap_or(false)
            } else {
                true
            };
            if !read_allowed || !copy_allowed {
                continue;
            }
            match kind.as_str() {
                "folder" => {
                    filter.folders.insert(*id);
                }
                "document" => {
                    filter.documents.insert(*id);
                }
                "board" => {
                    filter.boards.insert(*id);
                }
                _ => {}
            }
        }
        Some(filter)
    } else {
        None
    };

    let folder_repo = PgFolderRepo {
        conn: (*state.db).clone(),
    };
    let doc_repo = PgDocumentRepo::new((*state.db).clone(), state.anchor_interval);
    let board_repo = PgBoardRepo::new((*state.db).clone());
    let doc_svc = state.document_service();

    let top_name = format!("{} (copy)", source.name);

    let new_top = folder_repo
        .create(
            &ctx,
            NewFolder {
                project_id: source.project_id,
                parent_folder_id,
                name: top_name,
            },
        )
        .await
        .map_err(ApiError::Domain)?;

    let copy_deps = CopyDeps {
        state: &state,
        ctx: &ctx,
        folder_repo: &folder_repo,
        doc_repo: &doc_repo,
        board_repo: &board_repo,
        doc_svc: &doc_svc,
        filter: filter.as_ref(),
    };
    copy_folder_subtree(&copy_deps, &source, &new_top, 0).await?;

    Ok((StatusCode::CREATED, Json(folder_to_dto(new_top))))
}

/// Recursively recreates the documents, boards, and subfolders of `source`
/// underneath the already-created `dest` folder.
///
/// Descendant subfolders, documents, and boards preserve their original names
/// verbatim (only the top-level copy carries the " (copy)" suffix, applied by
/// the caller). Every created entity gets a fresh id and, for documents, a
/// fresh slug and first revision. Boards are copied structurally (board +
/// columns); their tasks are not duplicated, because tasks are identity-bearing
/// entities (readable ids, comments, attachments, references). Bounded by
/// `MAX_COPY_DEPTH` to guard against cyclic trees.
/// Borrowed handles threaded through the recursive folder copy.
#[derive(Default)]
struct CopyFilter {
    folders: std::collections::HashSet<uuid::Uuid>,
    documents: std::collections::HashSet<uuid::Uuid>,
    boards: std::collections::HashSet<uuid::Uuid>,
}

struct CopyDeps<'a> {
    state: &'a AppState,
    ctx: &'a WorkspaceCtx,
    folder_repo: &'a PgFolderRepo,
    doc_repo: &'a PgDocumentRepo,
    board_repo: &'a PgBoardRepo,
    doc_svc: &'a DocumentService,
    filter: Option<&'a CopyFilter>,
}

async fn copy_folder_subtree(
    deps: &CopyDeps<'_>,
    source: &Folder,
    dest: &Folder,
    depth: usize,
) -> Result<(), ApiError> {
    if depth >= MAX_COPY_DEPTH {
        return Err(ApiError::InvalidInput {
            message: "folder nesting is too deep to copy".to_string(),
        });
    }

    let documents = deps
        .doc_repo
        .list_in_folder(deps.ctx, source.id)
        .await
        .map_err(ApiError::Domain)?;

    for doc in &documents {
        if deps
            .filter
            .is_some_and(|filter| !filter.documents.contains(&doc.id.0))
        {
            continue;
        }
        copy_document_into(
            deps.state,
            deps.ctx,
            deps.doc_svc,
            doc,
            Some(dest.id),
            dest.project_id,
        )
        .await?;
    }

    let boards = deps
        .board_repo
        .list_boards_in_folder(deps.ctx, source.id)
        .await
        .map_err(ApiError::Domain)?;

    for board in &boards {
        if deps
            .filter
            .is_some_and(|filter| !filter.boards.contains(&board.id.0))
        {
            continue;
        }
        deps.board_repo
            .copy_board(deps.ctx, board.id, Some(dest.id))
            .await
            .map_err(ApiError::Domain)?;
    }

    let children = deps
        .folder_repo
        .list_children(deps.ctx, Some(source.id))
        .await
        .map_err(ApiError::Domain)?;

    for child in &children {
        if deps
            .filter
            .is_some_and(|filter| !filter.folders.contains(&child.id.0))
        {
            continue;
        }
        let new_child = deps
            .folder_repo
            .create(
                deps.ctx,
                NewFolder {
                    project_id: child.project_id,
                    parent_folder_id: Some(dest.id),
                    name: child.name.clone(),
                },
            )
            .await
            .map_err(ApiError::Domain)?;

        Box::pin(copy_folder_subtree(deps, child, &new_child, depth + 1)).await?;
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// DELETE /api/workspaces/{ws}/folders/{folder_id}
// ---------------------------------------------------------------------------

#[utoipa::path(
    delete,
    path = "/workspaces/{ws}/folders/{folder_id}",
    tag = "folders",
    security(("bearer_auth" = [])),
    params(
        ("ws" = String, Path, description = "Workspace slug"),
        ("folder_id" = uuid::Uuid, Path, description = "Folder ID"),
    ),
    responses(
        (status = 204, description = "Folder deleted"),
        (status = 401, description = "Unauthenticated"),
        (status = 403, description = "Insufficient permissions"),
        (status = 404, description = "Not found"),
    )
)]
pub(crate) async fn delete_folder(
    auth: Authorized<FolderRes, EditorMin, FoldersDelete>,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiError> {
    let actor = principal_to_actor(&auth.principal);
    let ctx = WorkspaceCtx::new(auth.workspace.id, actor);
    let folder_id = auth.resource.0.id;

    if state.enforce_authorize == EnforcementMode::On {
        let items = tree::folder_tree(&state.db, auth.workspace.id, folder_id).await?;
        let questions = tree::delete_questions(&items)?;
        authorize_tree_delete(&state, &auth.principal, &questions).await?;
    }

    let repo = PgFolderRepo {
        conn: (*state.db).clone(),
    };

    repo.soft_delete(&ctx, folder_id)
        .await
        .map_err(ApiError::Domain)?;

    Ok(StatusCode::NO_CONTENT)
}
