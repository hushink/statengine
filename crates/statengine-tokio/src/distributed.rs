use core::fmt::Debug;
use core::hash::Hash;
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use statengine_core::{Event, EventEnvelope, MachineId, SendError, SendReport, StateMachine};
use statengine_distributed::{
    DistributedError, DistributedLease, DistributedService, Ensemble, MemberId,
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// Async facade over a [`DistributedLease`].
pub struct AsyncDistributedLease<Ctx: 'static, S: 'static, E: Event> {
    inner: DistributedLease<Ctx, S, E>,
}

impl<Ctx: 'static, S: 'static, E: Event> AsyncDistributedLease<Ctx, S, E> {
    pub fn id(&self) -> &MachineId {
        self.inner.id()
    }

    pub fn with_machine<R>(&self, action: impl FnOnce(&mut StateMachine<Ctx, S, E>) -> R) -> R {
        self.inner.with_machine(action)
    }

    /// Sends one event to the leased machine.
    pub async fn send(&self, event: impl Into<EventEnvelope<E>>) -> Result<SendReport<S>, SendError>
    where
        Ctx: Send + 'static,
        S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    {
        self.inner.send(event)
    }
}

/// Async facade over [`DistributedService`].
///
/// Operations are serialized with a tokio mutex. The underlying engine stays
/// synchronous, so actions should not block the runtime for long periods.
///
/// [`AsyncDistributedService::acquire_with_renewal`] spawns a task that renews
/// the ensemble lease at a fixed interval; releasing the machine cancels it.
pub struct AsyncDistributedService<Ctx: 'static, S: 'static, E: Event, En: Ensemble<Ctx, S, E>> {
    inner: Arc<Mutex<DistributedService<Ctx, S, E, En>>>,
    renewals: Arc<StdMutex<HashMap<MachineId, CancellationToken>>>,
}

impl<Ctx, S, E, En> AsyncDistributedService<Ctx, S, E, En>
where
    Ctx: Clone + Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    En: Ensemble<Ctx, S, E>,
{
    pub fn new(service: DistributedService<Ctx, S, E, En>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(service)),
            renewals: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    pub async fn member(&self) -> Result<MemberId, DistributedError> {
        self.inner.lock().await.member()
    }

    pub async fn acquire(
        &self,
        id: MachineId,
        ctx: Ctx,
    ) -> Result<AsyncDistributedLease<Ctx, S, E>, DistributedError> {
        let lease = self.inner.lock().await.acquire(id, ctx)?;
        Ok(AsyncDistributedLease { inner: lease })
    }

    /// Acquires a machine and spawns a lease renewal task.
    ///
    /// The task renews every `interval` and stops when renewal fails or when
    /// [`AsyncDistributedService::release`] cancels it. Requires a tokio
    /// runtime; `interval` must be non-zero.
    pub async fn acquire_with_renewal(
        &self,
        id: MachineId,
        ctx: Ctx,
        interval: Duration,
    ) -> Result<AsyncDistributedLease<Ctx, S, E>, DistributedError> {
        let lease = self.acquire(id.clone(), ctx).await?;

        let token = CancellationToken::new();
        if let Ok(mut renewals) = self.renewals.lock() {
            renewals.insert(id.clone(), token.clone());
        }

        let service = self.inner.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    _ = tokio::time::sleep(interval) => {
                        let renewed = {
                            let mut service = service.lock().await;
                            service.renew(&id)
                        };
                        if !matches!(renewed, Ok(true)) {
                            break;
                        }
                    }
                }
            }
        });

        Ok(lease)
    }

    pub async fn send(
        &self,
        id: &MachineId,
        event: impl Into<EventEnvelope<E>>,
    ) -> Result<SendReport<S>, DistributedError> {
        self.inner.lock().await.send(id, event)
    }

    pub async fn renew(&self, id: &MachineId) -> Result<bool, DistributedError> {
        self.inner.lock().await.renew(id)
    }

    pub async fn release(&self, id: &MachineId, save: bool) -> Result<(), DistributedError> {
        if let Ok(mut renewals) = self.renewals.lock()
            && let Some(token) = renewals.remove(id)
        {
            token.cancel();
        }
        self.inner.lock().await.release(id, save)
    }

    pub async fn leader(&self, id: &MachineId) -> Result<Option<MemberId>, DistributedError> {
        self.inner.lock().await.leader(id)
    }

    pub async fn broadcast(
        &self,
        id: &MachineId,
        event: impl Into<EventEnvelope<E>>,
    ) -> Result<(), DistributedError> {
        self.inner.lock().await.broadcast(id, event)
    }

    pub async fn receive(&self, id: &MachineId) -> Result<Vec<EventEnvelope<E>>, DistributedError> {
        self.inner.lock().await.receive(id)
    }
}
