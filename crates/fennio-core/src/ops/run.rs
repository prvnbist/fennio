use crate::{
    Context, Error, Render, Result,
    contract::{RunRequest, RunResponse},
};

/// Background jobs outlive the caller, so they are watched by a separate
/// process: [`Context::helper`] started with
/// `supervise JOB_ID [--timeout SECS]`, which calls [`supervise`].
pub fn run(_ctx: &Context, _request: &RunRequest) -> Result<RunResponse> {
    Err(Error::not_built("run"))
}

/// Runs the command recorded for a job and records how it ended.
pub fn supervise(_ctx: &Context, _id: i64, _timeout_secs: Option<u64>) -> Result<()> {
    Err(Error::not_built("supervise"))
}

impl Render for RunResponse {
    fn render(&self) -> String {
        String::new()
    }
}
