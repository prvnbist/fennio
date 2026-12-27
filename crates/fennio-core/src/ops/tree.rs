use crate::{
    Context, Error, Render, Result,
    contract::{TreeRequest, TreeResponse},
};

pub fn tree(_ctx: &Context, _request: &TreeRequest) -> Result<TreeResponse> {
    Err(Error::not_built("tree"))
}

impl Render for TreeResponse {
    fn render(&self) -> String {
        String::new()
    }
}
