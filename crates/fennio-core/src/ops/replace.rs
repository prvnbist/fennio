use crate::{
    Context, Error, Result,
    contract::{ChangeResponse, ReplaceRequest},
};

pub fn replace(_ctx: &Context, _request: &ReplaceRequest) -> Result<ChangeResponse> {
    Err(Error::not_built("replace"))
}
