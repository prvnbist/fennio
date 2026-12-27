use crate::{
    Context, Error, Render, Result,
    contract::{InfoRequest, InfoResponse},
};

pub fn info(_ctx: &Context, _request: &InfoRequest) -> Result<InfoResponse> {
    Err(Error::not_built("info"))
}

impl Render for InfoResponse {
    fn render(&self) -> String {
        String::new()
    }
}
