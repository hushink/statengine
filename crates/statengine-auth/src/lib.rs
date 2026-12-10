//! Authorization hooks for `statengine`.
//!
//! The engine denies events and transitions through
//! [`statengine_core::Authorizer`]; this crate provides ready-made policies.

use std::sync::Arc;

use statengine_core::{Event, TransitionMeta};

pub use statengine_core::Authorizer;

type EventPredicate<Ctx, E> = dyn Fn(&Ctx, &E) -> bool + Send + Sync + 'static;
type TransitionPredicate<Ctx, S, E> =
    dyn for<'a> Fn(&Ctx, &TransitionMeta<'a, S, E>) -> bool + Send + Sync + 'static;

/// An authorizer that allows every event and transition.
#[derive(Debug, Clone, Copy, Default)]
pub struct AllowAll;

impl<Ctx, S, E: Event> Authorizer<Ctx, S, E> for AllowAll {}

/// An authorizer backed by optional event and transition predicates.
pub struct FnAuthorizer<Ctx, S, E: Event> {
    event: Option<Arc<EventPredicate<Ctx, E>>>,
    transition: Option<Arc<TransitionPredicate<Ctx, S, E>>>,
}

impl<Ctx: 'static, S: 'static, E: Event> Authorizer<Ctx, S, E> for FnAuthorizer<Ctx, S, E> {
    fn authorize_event(&self, cx: &Ctx, event: &E) -> bool {
        self.event
            .as_ref()
            .is_none_or(|predicate| predicate(cx, event))
    }

    fn authorize_transition(&self, cx: &Ctx, meta: &TransitionMeta<'_, S, E>) -> bool {
        self.transition
            .as_ref()
            .is_none_or(|predicate| predicate(cx, meta))
    }
}

/// Builds a [`FnAuthorizer`]. Omitted predicates allow.
pub struct AuthorizerBuilder<Ctx, S, E: Event> {
    event: Option<Arc<EventPredicate<Ctx, E>>>,
    transition: Option<Arc<TransitionPredicate<Ctx, S, E>>>,
}

impl<Ctx, S, E: Event> Default for AuthorizerBuilder<Ctx, S, E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Ctx, S, E: Event> AuthorizerBuilder<Ctx, S, E> {
    pub fn new() -> Self {
        Self {
            event: None,
            transition: None,
        }
    }

    /// Adds an event predicate. Returning `false` denies the event.
    pub fn event<F>(mut self, predicate: F) -> Self
    where
        F: Fn(&Ctx, &E) -> bool + Send + Sync + 'static,
    {
        self.event = Some(Arc::new(predicate));
        self
    }

    /// Adds a transition predicate. Returning `false` denies the transition.
    pub fn transition<F>(mut self, predicate: F) -> Self
    where
        F: for<'a> Fn(&Ctx, &TransitionMeta<'a, S, E>) -> bool + Send + Sync + 'static,
    {
        self.transition = Some(Arc::new(predicate));
        self
    }

    pub fn build(self) -> FnAuthorizer<Ctx, S, E> {
        FnAuthorizer {
            event: self.event,
            transition: self.transition,
        }
    }
}
