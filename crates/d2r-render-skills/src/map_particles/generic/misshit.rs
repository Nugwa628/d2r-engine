//! pCltHitFunc 30, 25, 10, 44, 51, 1, 55, 18, 19, 14, 2, 13, 16, 29, 52 and the tail; filled by p3-gen-misshit.
use super::{MissHit, Registry};

pub(crate) fn register() -> Registry<dyn MissHit> {
    &[]
}
