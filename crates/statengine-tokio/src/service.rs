use std::sync::Arc;

use statengine_core::{
    Event, EventEnvelope, MachineId, MachineLease, SendError, SendReport, ServiceError,
    StateMachine, StateMachineService,
};
use tokio::sync::Mutex;

/// Async facade over a [`MachineLease`].
pub struct AsyncMachineLease<Ctx: 'static, S: 'static, E: Event> {
    inner: MachineLease<Ctx, S, E>,
}

impl<Ctx: 'static, S: 'static, E: Event> AsyncMachineLease<Ctx, S, E> {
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
        S: Clone + Eq + core::hash::Hash + core::fmt::Debug + Send + Sync + 'static,
    {
        self.inner.send(event)
    }

    fn into_inner(self) -> MachineLease<Ctx, S, E> {
        self.inner
    }
}

/// Async facade over [`StateMachineService`].
///
/// Operations are serialized with a tokio mutex. The underlying engine stays
/// synchronous, so actions should not block the runtime for long periods.
pub struct AsyncStateMachineService<Ctx: 'static, S: 'static, E: Event> {
    inner: Arc<Mutex<StateMachineService<Ctx, S, E>>>,
}

impl<Ctx, S, E> AsyncStateMachineService<Ctx, S, E>
where
    Ctx: Clone + Send + 'static,
    S: Clone + Eq + core::hash::Hash + core::fmt::Debug + Send + Sync + 'static,
    E: Event,
{
    pub fn new(service: StateMachineService<Ctx, S, E>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(service)),
        }
    }

    pub async fn create(
        &self,
        id: MachineId,
        ctx: Ctx,
    ) -> Result<AsyncMachineLease<Ctx, S, E>, ServiceError> {
        let lease = self.inner.lock().await.create(id, ctx)?;
        Ok(AsyncMachineLease { inner: lease })
    }

    pub async fn acquire(
        &self,
        id: MachineId,
    ) -> Result<AsyncMachineLease<Ctx, S, E>, ServiceError> {
        let lease = self.inner.lock().await.acquire(id)?;
        Ok(AsyncMachineLease { inner: lease })
    }

    pub async fn release(
        &self,
        lease: AsyncMachineLease<Ctx, S, E>,
        save: bool,
    ) -> Result<(), ServiceError> {
        self.inner.lock().await.release(lease.into_inner(), save)
    }

    pub async fn delete(&self, id: &MachineId) -> Result<(), ServiceError> {
        self.inner.lock().await.delete(id)
    }
}
