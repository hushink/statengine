use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_compose::{HostError, SubmachineHost};
use statengine_core::{ActionCtx, ActionError, Clock, CompiledModel, Event, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ChildState {
    A,
    B,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ChildEv {
    Ping,
    Finish,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ChildKey {
    Ping,
    Finish,
}

impl Event for ChildEv {
    type Key = ChildKey;

    fn key(&self) -> ChildKey {
        match self {
            ChildEv::Ping => ChildKey::Ping,
            ChildEv::Finish => ChildKey::Finish,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct ChildCtx;

struct ParentCtx {
    child: SubmachineHost<ChildCtx, ChildState, ChildEv, ParentEv>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ParentState {
    Outside,
    Running,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ParentEv {
    Enter,
    Forward,
    Finish,
    Leave,
    ChildDone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ParentKey {
    Enter,
    Forward,
    Finish,
    Leave,
    ChildDone,
}

impl Event for ParentEv {
    type Key = ParentKey;

    fn key(&self) -> ParentKey {
        match self {
            ParentEv::Enter => ParentKey::Enter,
            ParentEv::Forward => ParentKey::Forward,
            ParentEv::Finish => ParentKey::Finish,
            ParentEv::Leave => ParentKey::Leave,
            ParentEv::ChildDone => ParentKey::ChildDone,
        }
    }
}

#[derive(Clone)]
struct ManualClock {
    now: Arc<Mutex<Instant>>,
}

impl ManualClock {
    fn new() -> Self {
        Self {
            now: Arc::new(Mutex::new(Instant::now())),
        }
    }

    fn advance(&self, duration: Duration) {
        *self.now.lock().expect("clock mutex") += duration;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().expect("clock mutex")
    }
}

fn child_model() -> CompiledModel<ChildCtx, ChildState, ChildEv> {
    CompiledModel::<ChildCtx, ChildState, ChildEv>::builder()
        .initial(ChildState::A)
        .state(ChildState::A, |s| {
            s.on(ChildKey::Ping).to(ChildState::B);
        })
        .state(ChildState::B, |s| {
            s.on(ChildKey::Finish).to(ChildState::Done);
        })
        .state(ChildState::Done, |_| {})
        .build()
        .expect("child model is valid")
}

fn timer_child_model() -> CompiledModel<ChildCtx, ChildState, ChildEv> {
    CompiledModel::<ChildCtx, ChildState, ChildEv>::builder()
        .initial(ChildState::A)
        .state(ChildState::A, |s| {
            s.after(Duration::from_secs(10)).to(ChildState::B);
        })
        .state(ChildState::B, |_| {})
        .state(ChildState::Done, |_| {})
        .build()
        .expect("timer child model is valid")
}

fn route_event(
    cx: &mut ParentCtx,
    action: &mut ActionCtx<'_, ParentState, ParentEv>,
) -> Result<(), ActionError> {
    let event = action
        .meta
        .event
        .expect("routing actions require an event")
        .clone();
    cx.child
        .forward_parent(&event)
        .map_err(|error| ActionError::new(error.to_string()))?;
    cx.child.flush(action);
    Ok(())
}

fn routed_parent_model(
    child: Arc<CompiledModel<ChildCtx, ChildState, ChildEv>>,
) -> CompiledModel<ParentCtx, ParentState, ParentEv> {
    let entry_child = child;
    CompiledModel::<ParentCtx, ParentState, ParentEv>::builder()
        .initial(ParentState::Outside)
        .state(ParentState::Outside, |s| {
            s.on(ParentKey::Enter).to(ParentState::Running);
        })
        .state(ParentState::Running, |s| {
            s.entry(move |cx, _| {
                cx.child
                    .enter_shared(entry_child.clone(), ChildCtx)
                    .map_err(|error| ActionError::new(error.to_string()))
            });
            s.exit(|cx, _| {
                cx.child.exit();
                Ok(())
            });
            s.on(ParentKey::Forward).internal().action(route_event);
            s.on(ParentKey::Finish).internal().action(route_event);
            s.on(ParentKey::ChildDone).to(ParentState::Done);
            s.on(ParentKey::Leave).to(ParentState::Outside);
        })
        .state(ParentState::Done, |_| {})
        .build()
        .expect("parent model is valid")
}

impl Default for ParentCtx {
    fn default() -> Self {
        let mut child = SubmachineHost::<ChildCtx, ChildState, ChildEv, ParentEv>::new();
        child.entry_point(ParentEv::Forward, ChildEv::Ping);
        child.entry_point(ParentEv::Finish, ChildEv::Finish);
        child.exit_point(ChildState::Done, ParentEv::ChildDone);
        Self { child }
    }
}

#[test]
fn entry_point_routes_parent_events_to_child_events() {
    let mut host = SubmachineHost::<ChildCtx, ChildState, ChildEv, ParentEv>::new();
    host.entry_point(ParentEv::Forward, ChildEv::Ping);
    host.enter(child_model(), ChildCtx).expect("enter succeeds");

    assert!(
        host.forward_parent(&ParentEv::Forward)
            .expect("forward routes")
            .is_some()
    );
    assert_eq!(host.current_state(), Some(&ChildState::B));

    assert!(
        host.forward_parent(&ParentEv::Leave)
            .expect("unrouted parent events are ignored")
            .is_none()
    );
    assert_eq!(host.current_state(), Some(&ChildState::B));

    let mut inactive = SubmachineHost::<ChildCtx, ChildState, ChildEv, ParentEv>::new();
    inactive.entry_point(ParentEv::Forward, ChildEv::Ping);
    assert!(matches!(
        inactive.forward_parent(&ParentEv::Forward),
        Err(HostError::NotActive)
    ));
    assert!(
        inactive
            .forward_parent(&ParentEv::Leave)
            .expect("unrouted parent events are ignored")
            .is_none()
    );
}

#[test]
fn exit_point_routes_child_completion_once() {
    let mut host = SubmachineHost::<ChildCtx, ChildState, ChildEv, ParentEv>::new();
    host.exit_point(ChildState::Done, ParentEv::ChildDone);
    host.enter(child_model(), ChildCtx).expect("enter succeeds");

    host.forward(ChildEv::Ping).expect("ping succeeds");
    assert!(host.take_routed().is_empty());

    host.forward(ChildEv::Finish).expect("finish succeeds");
    assert_eq!(host.take_routed(), vec![ParentEv::ChildDone]);

    host.forward(ChildEv::Ping).expect("ping is denied in Done");
    assert!(
        host.take_routed().is_empty(),
        "staying in an exit state does not re-route"
    );

    host.exit();
    host.enter(child_model(), ChildCtx)
        .expect("re-enter succeeds");
    host.forward(ChildEv::Ping).expect("ping succeeds");
    host.forward(ChildEv::Finish).expect("finish succeeds");
    assert_eq!(host.current_state(), Some(&ChildState::Done));
    host.exit();
    assert!(
        host.take_routed().is_empty(),
        "exiting the submachine clears pending routed events"
    );
}

#[test]
fn poll_timers_routes_exit_point() {
    let clock = ManualClock::new();
    let mut host = SubmachineHost::<ChildCtx, ChildState, ChildEv, ParentEv>::new();
    host.exit_point(ChildState::B, ParentEv::ChildDone);
    host.enter_with_clock(timer_child_model(), ChildCtx, clock.clone())
        .expect("enter succeeds");

    clock.advance(Duration::from_secs(10));
    host.poll_timers().expect("poll succeeds");

    assert_eq!(host.current_state(), Some(&ChildState::B));
    assert_eq!(host.take_routed(), vec![ParentEv::ChildDone]);
}

#[test]
fn parent_machine_automatically_routes_child_completion() {
    let mut machine = StateMachine::uninitialized(
        routed_parent_model(Arc::new(child_model())),
        ParentCtx::default(),
    );
    machine.start().expect("start succeeds");

    machine.send(ParentEv::Enter).expect("enter succeeds");
    assert_eq!(machine.current_state(), Some(&ParentState::Running));
    assert_eq!(machine.ctx().child.current_state(), Some(&ChildState::A));

    machine.send(ParentEv::Forward).expect("forward succeeds");
    assert_eq!(machine.current_state(), Some(&ParentState::Running));
    assert_eq!(machine.ctx().child.current_state(), Some(&ChildState::B));

    machine.send(ParentEv::Finish).expect("finish succeeds");
    assert_eq!(machine.current_state(), Some(&ParentState::Done));
    assert!(!machine.ctx().child.is_active());
}
