use core::fmt::Debug;
use core::future::Future;
use core::hash::Hash;
use core::marker::PhantomData;
use core::pin::Pin;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use statengine_core::{Event, Listener, ListenerCtx};
use tokio_util::sync::CancellationToken;

type ActivityFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
type ActivityFactory = Arc<dyn Fn(CancellationToken) -> ActivityFuture + Send + Sync + 'static>;

/// State-scoped async activities ("stateDo").
///
/// An activity is spawned when its state is entered and cancelled when the
/// state exits, the machine stops, resets, or terminates. Activities run on the
/// ambient tokio runtime, so start/stop the machine from within a runtime.
///
/// To feed events back into the machine, capture a `tokio::sync::mpsc::Sender`
/// in the activity closure and start the driver with
/// [`crate::TokioMachine::spawn_with_events`].
pub struct StateActivities<S, E: Event> {
    factories: HashMap<S, Vec<ActivityFactory>>,
    active: Mutex<HashMap<S, Vec<CancellationToken>>>,
    marker: PhantomData<fn() -> E>,
}

impl<S, E: Event> Default for StateActivities<S, E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S, E: Event> StateActivities<S, E> {
    pub fn new() -> Self {
        Self {
            factories: HashMap::new(),
            active: Mutex::new(HashMap::new()),
            marker: PhantomData,
        }
    }

    fn cancel_all(&self) {
        if let Ok(mut active) = self.active.lock() {
            for (_, tokens) in active.drain() {
                for token in tokens {
                    token.cancel();
                }
            }
        }
    }
}

impl<S, E: Event> StateActivities<S, E>
where
    S: Clone + Eq + Hash,
{
    /// Registers an activity that runs while `state` is active.
    pub fn state_do<F, Fut>(&mut self, state: S, activity: F) -> &mut Self
    where
        F: Fn(CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let factory: ActivityFactory = Arc::new(move |token| Box::pin(activity(token)));
        self.factories.entry(state).or_default().push(factory);
        self
    }

    fn cancel_state(&self, state: &S) {
        if let Ok(mut active) = self.active.lock()
            && let Some(tokens) = active.remove(state)
        {
            for token in tokens {
                token.cancel();
            }
        }
    }
}

impl<S, E: Event> Drop for StateActivities<S, E> {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

impl<Ctx, S, E> Listener<Ctx, S, E> for StateActivities<S, E>
where
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    fn state_entered(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>, state: &S) {
        let Some(factories) = self.factories.get(state) else {
            return;
        };
        let Ok(mut active) = self.active.lock() else {
            return;
        };
        let tokens = active.entry(state.clone()).or_default();

        for factory in factories {
            let token = CancellationToken::new();
            let future = factory(token.clone());
            tokens.push(token.clone());
            tokio::spawn(async move {
                tokio::select! {
                    _ = token.cancelled() => {}
                    _ = future => {}
                }
            });
        }
    }

    fn state_exited(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>, state: &S) {
        self.cancel_state(state);
    }

    fn machine_stopped(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {
        self.cancel_all();
    }

    fn machine_reset(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {
        self.cancel_all();
    }

    fn machine_terminated(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {
        self.cancel_all();
    }
}
