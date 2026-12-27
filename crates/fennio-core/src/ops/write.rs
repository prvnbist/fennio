use std::path::Path;

use super::change::{Last, Plan};
use crate::{
    Context, Error, ErrorCode, Result,
    contract::{ChangeAction, ChangeResponse, EntryKind, WriteRequest},
    fsio,
    store::PathState,
};

pub fn write(ctx: &Context, request: &WriteRequest) -> Result<ChangeResponse> {
    let mut plan = Plan::new(ctx, request.dry_run)?;
    plan_write(
        &mut plan,
        &request.path,
        &request.content,
        request.overwrite,
        request.parents,
        request.expect_hash.as_deref(),
    )?;
    let summary = plan.summary("write");
    plan.finish("write", summary, None)
}

pub(super) fn plan_write(
    plan: &mut Plan<'_>,
    path: &Path,
    content: &str,
    overwrite: bool,
    parents: bool,
    expect_hash: Option<&str>,
) -> Result<()> {
    let real = plan.resolve(path, Last::Follow)?;
    let shown = plan.show(&real);
    let action = match plan.kind(&real)? {
        None => {
            if expect_hash.is_some() {
                return Err(
                    Error::new(ErrorCode::StaleFile, format!("{shown} no longer exists"))
                        .hint("Leave out `--expect-hash` to create it."),
                );
            }
            if parents && let Some(folder) = real.parent() {
                plan.make_dirs(folder)?;
            } else {
                plan.need_parent(&real).map_err(|e| {
                    if e.code == ErrorCode::NotFound {
                        e.hint("Pass `--parents` to create it.")
                    } else {
                        e
                    }
                })?;
            }
            ChangeAction::Created
        }
        Some(EntryKind::File) => {
            if !overwrite {
                return Err(Error::new(
                    ErrorCode::AlreadyExists,
                    format!("{shown} already exists"),
                )
                .hint("Change part of it with `edit`, or pass `--overwrite` to replace it."));
            }
            if let PathState::File { hash, .. } = plan.describe(&real)? {
                fsio::check_hash(path, &hash, expect_hash)?;
                if hash == fsio::hash_bytes(content.as_bytes()) {
                    plan.note(format!("{shown} already has exactly this content."));
                    return Ok(());
                }
            }
            ChangeAction::Modified
        }
        Some(_) => {
            return Err(Error::new(
                ErrorCode::WrongKind,
                format!("{shown} exists and is not a file"),
            ));
        }
    };
    let change = plan.write(&real, content.as_bytes().to_vec(), None, action)?;
    plan.files.push(change);
    Ok(())
}
