use crate::{
    Context, Error, Render, Result,
    contract::{
        Checkpoint, CheckpointCreateRequest, CheckpointDiffRequest, CheckpointDiffResponse,
        CheckpointListRequest, CheckpointListResponse, CheckpointRestoreRequest, Truncation,
    },
};

pub fn create(_ctx: &Context, _request: &CheckpointCreateRequest) -> Result<Checkpoint> {
    Err(Error::not_built("checkpoint create"))
}

pub fn list(_ctx: &Context, _request: &CheckpointListRequest) -> Result<CheckpointListResponse> {
    Err(Error::not_built("checkpoint list"))
}

pub fn diff(_ctx: &Context, _request: &CheckpointDiffRequest) -> Result<CheckpointDiffResponse> {
    Err(Error::not_built("checkpoint diff"))
}

pub fn restore(
    _ctx: &Context,
    _request: &CheckpointRestoreRequest,
) -> Result<CheckpointDiffResponse> {
    Err(Error::not_built("checkpoint restore"))
}

impl Render for Checkpoint {
    fn render(&self) -> String {
        String::new()
    }
}

impl Render for CheckpointListResponse {
    fn render(&self) -> String {
        String::new()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}

impl Render for CheckpointDiffResponse {
    fn render(&self) -> String {
        String::new()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}
