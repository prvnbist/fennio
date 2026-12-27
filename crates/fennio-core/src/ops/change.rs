//! Shared by every operation that changes files.

use crate::{
    Render,
    contract::{ChangeResponse, Truncation},
};

impl Render for ChangeResponse {
    fn render(&self) -> String {
        String::new()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }

    /// A `replace` that matched nothing.
    fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}
