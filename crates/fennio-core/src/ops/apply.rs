use super::{
    change::Plan,
    edit::plan_edit,
    files::{plan_copy, plan_mkdir, plan_move, plan_remove},
    write::plan_write,
};
use crate::{
    Context, Error, Result,
    contract::{ApplyRequest, ChangeResponse, Step},
    limits::DEFAULT_MAX_REMOVE,
};

/// Works out every step before making any change. Each step sees the results of
/// the ones before it.
pub fn apply(ctx: &Context, request: &ApplyRequest) -> Result<ChangeResponse> {
    if request.steps.is_empty() {
        return Err(Error::invalid("the plan has no steps"));
    }
    let mut plan = Plan::new(ctx, request.dry_run)?;
    let mut may_remove = DEFAULT_MAX_REMOVE;
    for (index, step) in request.steps.iter().enumerate() {
        plan_step(&mut plan, step, &mut may_remove).map_err(|e| Error {
            message: format!("step {} ({}): {}", index + 1, name(step), e.message),
            ..e
        })?;
    }
    let summary = plan.summary("apply");
    plan.finish("apply", summary, None)
}

fn plan_step(plan: &mut Plan<'_>, step: &Step, may_remove: &mut usize) -> Result<()> {
    match step {
        Step::Edit {
            path,
            edits,
            expect_hash,
        } => plan_edit(plan, path, edits, expect_hash.as_deref()),
        Step::Write {
            path,
            content,
            overwrite,
            parents,
        } => plan_write(plan, path, content, *overwrite, *parents, None),
        Step::Mkdir { path, parents } => plan_mkdir(plan, path, *parents),
        Step::Copy {
            from,
            to,
            overwrite,
        } => plan_copy(plan, from, to, *overwrite),
        Step::Move {
            from,
            to,
            overwrite,
        } => plan_move(plan, from, to, *overwrite),
        Step::Remove { path } => {
            let removed =
                plan_remove(plan, std::slice::from_ref(path), *may_remove).map_err(|e| {
                    if e.code == crate::ErrorCode::TooManyItems {
                        e.hint("A plan may remove 100 in total. Use `rm --max-items` for more.")
                    } else {
                        e
                    }
                })?;
            *may_remove -= removed;
            Ok(())
        }
    }
}

fn name(step: &Step) -> &'static str {
    match step {
        Step::Edit { .. } => "edit",
        Step::Write { .. } => "write",
        Step::Mkdir { .. } => "mkdir",
        Step::Copy { .. } => "copy",
        Step::Move { .. } => "move",
        Step::Remove { .. } => "remove",
    }
}
