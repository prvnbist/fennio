use crate::{
    Context, Error, Result,
    contract::{ChangeResponse, EditRequest},
};

pub fn edit(_ctx: &Context, _request: &EditRequest) -> Result<ChangeResponse> {
    Err(Error::not_built("edit"))
}
