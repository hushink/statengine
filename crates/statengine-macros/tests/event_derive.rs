use statengine_core::{CompiledModel, Event, StateMachine};
use statengine_macros::Event as EventDerive;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, EventDerive)]
enum OrderEvent {
    Pay { amount: u64 },
    Ship,
}

#[derive(Clone, Debug, EventDerive)]
enum GenericEvent<T>
where
    T: Clone + core::fmt::Debug + Send + Sync + 'static,
{
    Value(T),
    Clear,
}

#[test]
fn derive_generates_key_enum_and_impl() {
    let pay = OrderEvent::Pay { amount: 5 };
    let OrderEvent::Pay { amount } = &pay else {
        panic!("expected pay variant");
    };
    assert_eq!(*amount, 5);
    assert_eq!(pay.key(), OrderEventKey::Pay);
    assert_eq!(OrderEvent::Ship.key(), OrderEventKey::Ship);
}

#[test]
fn derived_event_works_in_a_model() {
    let model = CompiledModel::<(), State, OrderEvent>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(OrderEventKey::Ship).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid");

    let mut machine = StateMachine::new(model, ());
    machine.send(OrderEvent::Ship).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn derive_supports_generic_events() {
    assert_eq!(GenericEvent::Value(7_u32).key(), GenericEventKey::Value);
    assert_eq!(GenericEvent::<u32>::Clear.key(), GenericEventKey::Clear);
}
