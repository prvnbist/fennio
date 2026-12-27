use crate::{
    Context, Error, Render, Result,
    contract::{
        ChangeResponse, ClearRequest, ClearResponse, HistoryRequest, HistoryResponse, Truncation,
        UndoRequest,
    },
};

pub fn history(_ctx: &Context, _request: &HistoryRequest) -> Result<HistoryResponse> {
    Err(Error::not_built("history"))
}

pub fn undo(_ctx: &Context, _request: &UndoRequest) -> Result<ChangeResponse> {
    Err(Error::not_built("undo"))
}

pub fn clear(_ctx: &Context, _request: &ClearRequest) -> Result<ClearResponse> {
    Err(Error::not_built("history clear"))
}

impl Render for HistoryResponse {
    fn render(&self) -> String {
        String::new()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}

impl Render for ClearResponse {
    fn render(&self) -> String {
        String::new()
    }
}
