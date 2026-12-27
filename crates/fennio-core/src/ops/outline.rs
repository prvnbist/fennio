use crate::{
    Context, Error, Render, Result,
    contract::{OutlineRequest, OutlineResponse},
};

pub fn outline(_ctx: &Context, _request: &OutlineRequest) -> Result<OutlineResponse> {
    Err(Error::not_built("outline"))
}

impl Render for OutlineResponse {
    fn render(&self) -> String {
        String::new()
    }
}
