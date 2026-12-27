use crate::{
    Context, Error, Render, Result,
    contract::{Truncation, ViewRequest, ViewResponse},
};

pub fn view(_ctx: &Context, _request: &ViewRequest) -> Result<ViewResponse> {
    Err(Error::not_built("view"))
}

impl Render for ViewResponse {
    fn render(&self) -> String {
        String::new()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}
