use crate::{
    Context, Error, Render, Result,
    contract::{FindRequest, FindResponse, Truncation},
};

pub fn find(_ctx: &Context, _request: &FindRequest) -> Result<FindResponse> {
    Err(Error::not_built("find"))
}

impl Render for FindResponse {
    fn render(&self) -> String {
        String::new()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
