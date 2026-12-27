use crate::{
    Context, Error, Result,
    contract::{ApplyRequest, ChangeResponse},
};

pub fn apply(_ctx: &Context, _request: &ApplyRequest) -> Result<ChangeResponse> {
    Err(Error::not_built("apply"))
}
