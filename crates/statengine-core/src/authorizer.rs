use crate::context::TransitionMeta;
use crate::event::Event;

/// Authorization hook applied before events and selected transitions run.
///
/// The default implementation allows everything. Denials are reported as
/// [`crate::DeniedReason::AuthorizationDenied`].
pub trait Authorizer<Ctx, S, E: Event>: Send + Sync + 'static {
    /// Decides whether an incoming event may be processed.
    fn authorize_event(&self, _cx: &Ctx, _event: &E) -> bool {
        true
    }

    /// Decides whether the selected transition may run.
    fn authorize_transition(&self, _cx: &Ctx, _meta: &TransitionMeta<'_, S, E>) -> bool {
        true
    }
}
