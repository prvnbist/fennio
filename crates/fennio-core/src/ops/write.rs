use crate::{
    Context, Error, Result,
    contract::{ChangeResponse, WriteRequest},
};

pub fn write(_ctx: &Context, _request: &WriteRequest) -> Result<ChangeResponse> {
    Err(Error::not_built("write"))
}
