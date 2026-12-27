use crate::{
    Context, Error, Render, Result,
    contract::{GrepRequest, GrepResponse, Truncation},
};

pub fn grep(_ctx: &Context, _request: &GrepRequest) -> Result<GrepResponse> {
    Err(Error::not_built("grep"))
}

impl Render for GrepResponse {
    fn render(&self) -> String {
        String::new()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }

    fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}
