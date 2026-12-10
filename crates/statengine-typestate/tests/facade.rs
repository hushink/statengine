use statengine_core::{CompiledModel, Event, SendError};
use statengine_typestate::{FacadeError, TypedMachine, state_tag};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OrderState {
    Draft,
    Paid,
    Shipped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum OrderEv {
    Pay,
    Ship,
    Note,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OrderKey {
    Pay,
    Ship,
    Note,
}

impl Event for OrderEv {
    type Key = OrderKey;

    fn key(&self) -> OrderKey {
        match self {
            OrderEv::Pay => OrderKey::Pay,
            OrderEv::Ship => OrderKey::Ship,
            OrderEv::Note => OrderKey::Note,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx {
    notes: usize,
}

state_tag!(Draft => OrderState, Draft);
state_tag!(Paid => OrderState, Paid);
state_tag!(Shipped => OrderState, Shipped);

fn model() -> CompiledModel<Ctx, OrderState, OrderEv> {
    CompiledModel::<Ctx, OrderState, OrderEv>::builder()
        .initial(OrderState::Draft)
        .state(OrderState::Draft, |s| {
            s.on(OrderKey::Pay).to(OrderState::Paid);
            s.on(OrderKey::Note).internal().action(|ctx: &mut Ctx, _| {
                ctx.notes += 1;
                Ok(())
            });
        })
        .state(OrderState::Paid, |s| {
            s.on(OrderKey::Ship).to(OrderState::Shipped);
        })
        .state(OrderState::Shipped, |_| {})
        .build()
        .expect("model is valid")
}

type DraftMachine = TypedMachine<Ctx, OrderState, OrderEv, Draft>;

#[test]
fn typed_machine_tracks_the_initial_state() {
    let machine = DraftMachine::started(model(), Ctx::default()).expect("starts in Draft");
    assert_eq!(machine.state(), Some(&OrderState::Draft));

    let inner = machine.into_inner();
    assert_eq!(inner.current_state(), Some(&OrderState::Draft));
}

#[test]
fn fire_retags_the_machine() {
    let machine = DraftMachine::started(model(), Ctx::default()).expect("starts");

    let (machine, report) = machine.fire::<Paid>(OrderEv::Pay).expect("pay succeeds");
    assert!(report.ensure_ok().is_ok());
    assert_eq!(machine.state(), Some(&OrderState::Paid));

    let (machine, _) = machine
        .fire::<Shipped>(OrderEv::Ship)
        .expect("ship succeeds");
    assert_eq!(machine.state(), Some(&OrderState::Shipped));
}

#[test]
fn fire_rejects_an_unexpected_target_and_returns_the_machine() {
    let machine = DraftMachine::started(model(), Ctx::default()).expect("starts");

    let error = match machine.fire::<Shipped>(OrderEv::Pay) {
        Ok(_) => panic!("expected a state mismatch"),
        Err(error) => error,
    };
    let FacadeError::StateMismatch {
        expected,
        actual,
        machine,
        ..
    } = error
    else {
        panic!("unexpected error variant");
    };
    assert_eq!(expected, OrderState::Shipped);
    assert_eq!(actual, Some(OrderState::Paid));

    let machine = TypedMachine::<Ctx, OrderState, OrderEv, Paid>::from_machine(*machine)
        .expect("runtime state is Paid");
    assert_eq!(machine.state(), Some(&OrderState::Paid));
}

#[test]
fn send_keeps_the_tag_for_internal_transitions() {
    let machine = DraftMachine::started(model(), Ctx::default()).expect("starts");

    let (machine, report) = machine.send(OrderEv::Note).expect("internal note");
    assert!(report.ensure_ok().is_ok());
    assert_eq!(machine.state(), Some(&OrderState::Draft));
    assert_eq!(machine.machine().ctx().notes, 1);
}

#[test]
fn send_reports_a_state_change_instead_of_retagging() {
    let machine = DraftMachine::started(model(), Ctx::default()).expect("starts");

    let error = match machine.send(OrderEv::Pay) {
        Ok(_) => panic!("state changed under the same tag"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        FacadeError::StateMismatch {
            expected: OrderState::Draft,
            actual: Some(OrderState::Paid),
            ..
        }
    ));
}

#[test]
fn tag_mismatch_on_construction_returns_the_machine() {
    let error =
        match TypedMachine::<Ctx, OrderState, OrderEv, Paid>::started(model(), Ctx::default()) {
            Ok(_) => panic!("expected a state mismatch"),
            Err(error) => error,
        };
    assert!(matches!(
        error,
        FacadeError::StateMismatch {
            expected: OrderState::Paid,
            actual: Some(OrderState::Draft),
            ..
        }
    ));
}

#[test]
fn fatal_send_errors_return_the_machine() {
    let mut machine = DraftMachine::started(model(), Ctx::default()).expect("starts");
    machine.machine_mut().stop();

    let error = match machine.fire::<Paid>(OrderEv::Pay) {
        Ok(_) => panic!("stopped machine should reject events"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        FacadeError::Send {
            error: SendError::NotRunning,
            ..
        }
    ));
}
