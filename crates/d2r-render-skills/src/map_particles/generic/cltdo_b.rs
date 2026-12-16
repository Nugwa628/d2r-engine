//! the remaining cltdofunc ids; filled by p3-gen-cltdo-b.
use super::{CltDo, Registry};

pub(crate) fn register() -> Registry<dyn CltDo> {
    &[]
}
