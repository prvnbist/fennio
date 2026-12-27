use crate::{
    Context, Error, Result,
    contract::{ChangeResponse, CopyRequest, MkdirRequest, MoveRequest, RemoveRequest},
};

pub fn mkdir(_ctx: &Context, _request: &MkdirRequest) -> Result<ChangeResponse> {
    Err(Error::not_built("mkdir"))
}

pub fn copy(_ctx: &Context, _request: &CopyRequest) -> Result<ChangeResponse> {
    Err(Error::not_built("cp"))
}

pub fn rename(_ctx: &Context, _request: &MoveRequest) -> Result<ChangeResponse> {
    Err(Error::not_built("mv"))
}

pub fn remove(_ctx: &Context, _request: &RemoveRequest) -> Result<ChangeResponse> {
    Err(Error::not_built("rm"))
}
