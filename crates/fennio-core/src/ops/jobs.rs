use crate::{
    Context, Error, Render, Result,
    contract::{
        JobListRequest, JobListResponse, JobLogsRequest, JobLogsResponse, JobStopRequest,
        JobStopResponse, JobWaitRequest, JobWaitResponse, Truncation,
    },
};

pub fn list(_ctx: &Context, _request: &JobListRequest) -> Result<JobListResponse> {
    Err(Error::not_built("jobs list"))
}

pub fn logs(_ctx: &Context, _request: &JobLogsRequest) -> Result<JobLogsResponse> {
    Err(Error::not_built("jobs logs"))
}

pub fn wait(_ctx: &Context, _request: &JobWaitRequest) -> Result<JobWaitResponse> {
    Err(Error::not_built("jobs wait"))
}

pub fn stop(_ctx: &Context, _request: &JobStopRequest) -> Result<JobStopResponse> {
    Err(Error::not_built("jobs stop"))
}

impl Render for JobListResponse {
    fn render(&self) -> String {
        String::new()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}

impl Render for JobLogsResponse {
    fn render(&self) -> String {
        String::new()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}

impl Render for JobWaitResponse {
    fn render(&self) -> String {
        String::new()
    }
}

impl Render for JobStopResponse {
    fn render(&self) -> String {
        String::new()
    }
}
