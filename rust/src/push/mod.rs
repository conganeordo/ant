//! Connection-scoped, opt-in push capabilities.
mod queue;
use crate::{Frame, HEADER, MAX_FRAME, PUSH};
pub(crate) use queue::Entry;
use queue::{Queued, ReplaceSlot};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{mpsc, oneshot};

/// At most this many queued pushes, plus one being written.
pub const PUSH_CAPACITY: usize = 16;
type Authorizer = Box<dyn Fn(u16) -> bool + Send + Sync>;
struct Lease {
    principal: Arc<str>,
    allows: Authorizer,
}
struct Shared {
    current: Mutex<Option<Arc<Lease>>>,
    tail: Mutex<Option<Weak<ReplaceSlot>>>,
}

/// Host-side permission binder, never exposed to the wire.
#[derive(Clone)]
pub struct PushBinding {
    state: Arc<Shared>,
    sender: mpsc::Sender<Entry>,
}

/// One exact authenticated connection and its current generation.
#[derive(Clone)]
pub struct PushTarget {
    binding: PushBinding,
    lease: Arc<Lease>,
}

/// Move the receiver into exactly one serving connection.
pub struct PushConnection {
    pub(crate) receiver: mpsc::Receiver<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatestOutcome {
    Written,
    Superseded,
}

/// Receipt for a replaceable snapshot. A newer queued snapshot may supersede it.
pub struct LatestReceipt(oneshot::Receiver<Result<LatestOutcome, PushError>>);
impl LatestReceipt {
    pub async fn written(self) -> Result<LatestOutcome, PushError> {
        self.0.await.unwrap_or(Err(PushError::Closed))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushError {
    Closed,
    Revoked,
    Forbidden,
    QueueFull,
    TooLarge,
}

/// Resolves after the local write, not when the remote application receives it.
pub struct PushReceipt(LatestReceipt);
impl PushReceipt {
    pub async fn written(self) -> Result<(), PushError> {
        self.0.written().await.map(|_| ())
    }
}

impl PushConnection {
    pub fn channel() -> (PushBinding, Self) {
        let (sender, receiver) = mpsc::channel(PUSH_CAPACITY);
        (
            PushBinding {
                state: Arc::new(Shared {
                    current: Mutex::new(None),
                    tail: Mutex::new(None),
                }),
                sender,
            },
            Self { receiver },
        )
    }
}

impl PushBinding {
    /// Call after host verification. A new binding invalidates the previous generation, even
    /// for the same principal. The policy must be fast and consult live expiry/revocation/ACL;
    /// it is evaluated at submission and again just before the first transport write.
    pub fn bind(
        &self,
        principal: impl Into<Arc<str>>,
        allows: impl Fn(u16) -> bool + Send + Sync + 'static,
    ) -> Result<PushTarget, PushError> {
        if self.sender.is_closed() {
            return Err(PushError::Closed);
        }
        let principal = principal.into();
        if principal.is_empty() {
            return Err(PushError::Forbidden);
        }
        let lease = Arc::new(Lease {
            principal,
            allows: Box::new(allows),
        });
        *self.state.current.lock().map_err(|_| PushError::Revoked)? = Some(lease.clone());
        Ok(PushTarget {
            binding: self.clone(),
            lease,
        })
    }

    /// Call before starting a new authentication attempt and on logout.
    pub fn revoke(&self) {
        if let Ok(mut state) = self.state.current.lock() {
            *state = None;
        }
    }
}

fn verify(state: &Shared, lease: &Arc<Lease>, opcode: u16) -> Result<(), PushError> {
    let current = || {
        state.current.lock().ok().is_some_and(|guard| {
            guard
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, lease))
        })
    };
    if !current() {
        return Err(PushError::Revoked);
    }
    if !(lease.allows)(opcode) {
        return Err(PushError::Forbidden);
    }
    if !current() {
        return Err(PushError::Revoked);
    }
    Ok(())
}

impl PushTarget {
    /// Supply the expected principal from an authoritative lookup. No wildcard or broadcast.
    pub fn try_push(
        &self,
        expected_principal: &str,
        opcode: u16,
        payload: Vec<u8>,
    ) -> Result<PushReceipt, PushError> {
        self.queue(expected_principal, opcode, payload, false)
            .map(PushReceipt)
    }

    /// Opt in only for complete snapshots that a newer sample can replace. Reliable events,
    /// other opcodes and generation changes form ordering barriers; only the queue tail
    /// is replaced. An already-dispatched frame is never replaced.
    pub fn try_push_latest(
        &self,
        expected_principal: &str,
        opcode: u16,
        payload: Vec<u8>,
    ) -> Result<LatestReceipt, PushError> {
        self.queue(expected_principal, opcode, payload, true)
    }

    fn queue(
        &self,
        expected_principal: &str,
        opcode: u16,
        payload: Vec<u8>,
        latest: bool,
    ) -> Result<LatestReceipt, PushError> {
        if self.binding.sender.is_closed() {
            return Err(PushError::Closed);
        }
        if self.lease.principal.as_ref() != expected_principal || opcode == 0 {
            return Err(PushError::Forbidden);
        }
        if payload.len() > MAX_FRAME - HEADER {
            return Err(PushError::TooLarge);
        }
        verify(&self.binding.state, &self.lease, opcode)?;
        let mut tail = self
            .binding
            .state
            .tail
            .lock()
            .map_err(|_| PushError::Closed)?;
        let (receipt, reply) = oneshot::channel();
        let queued = Queued {
            state: self.binding.state.clone(),
            lease: self.lease.clone(),
            frame: Frame::new(PUSH, opcode, 0, payload),
            receipt,
        };
        if latest {
            if let Some(slot) = tail.as_ref().and_then(Weak::upgrade)
                && slot.opcode == opcode
                && Arc::ptr_eq(&slot.lease, &self.lease)
            {
                let mut pending = slot.pending.lock().map_err(|_| PushError::Closed)?;
                if pending.is_some() {
                    if let Some(previous) = pending.replace(queued) {
                        let _ = previous.receipt.send(Ok(LatestOutcome::Superseded));
                    }
                    return Ok(LatestReceipt(reply));
                }
            }
            let slot = Arc::new(ReplaceSlot {
                opcode,
                lease: self.lease.clone(),
                pending: Mutex::new(Some(queued)),
            });
            self.send(Entry::Latest(slot.clone()))?;
            *tail = Some(Arc::downgrade(&slot));
        } else {
            self.send(Entry::Reliable(queued))?;
            *tail = None;
        }
        Ok(LatestReceipt(reply))
    }

    fn send(&self, entry: Entry) -> Result<(), PushError> {
        self.binding
            .sender
            .try_send(entry)
            .map_err(|err| match err {
                mpsc::error::TrySendError::Closed(_) => PushError::Closed,
                mpsc::error::TrySendError::Full(_) => PushError::QueueFull,
            })
    }
}
