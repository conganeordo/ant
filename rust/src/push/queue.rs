use super::{LatestOutcome, Lease, PushError, Shared, verify};
use crate::Frame;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

pub(crate) struct Queued {
    pub(super) state: Arc<Shared>,
    pub(super) lease: Arc<Lease>,
    pub(crate) frame: Frame,
    pub(crate) receipt: oneshot::Sender<Result<LatestOutcome, PushError>>,
}

pub(crate) struct ReplaceSlot {
    pub(super) opcode: u16,
    pub(super) lease: Arc<Lease>,
    pub(super) pending: Mutex<Option<Queued>>,
}
pub(crate) enum Entry {
    Reliable(Queued),
    Latest(Arc<ReplaceSlot>),
}
impl Entry {
    pub(crate) fn take(self) -> Option<Queued> {
        match self {
            Self::Reliable(queued) => Some(queued),
            Self::Latest(slot) => slot.pending.lock().ok()?.take(),
        }
    }
}

impl Queued {
    pub(crate) fn authorize(&self) -> Result<(), PushError> {
        verify(&self.state, &self.lease, self.frame.opcode)
    }
}
