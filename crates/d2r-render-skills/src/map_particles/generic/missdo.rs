//! pCltDoFunc 1, 19, 5, 8, 20, 50, 6, 9, 4, 11, 52; filled by p3-gen-missdo.
use super::{MissDo, Registry};

pub(crate) fn register() -> Registry<dyn MissDo> {
    &[]
}
