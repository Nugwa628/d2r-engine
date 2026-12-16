//! the remaining pCltDoFunc ids; filled by p3-gen-missdo-tail.
use super::{MissDo, Registry};

pub(crate) fn register() -> Registry<dyn MissDo> {
    &[]
}
