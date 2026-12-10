use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_compose::{HostError, SubmachineHost};
use statengine_core::{ActionError, Clock, CompiledModel, Event, StateMachine};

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
    Leave,
    ChildDone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ParentKey {
    Enter,
    Forward,
    Leave,
    ChildDone,
}

impl Event for ParentEv {
    type Key = ParentKey;

    fn key(&self) -> ParentKey {
        match self {
            ParentEv::Enter => ParentKey::Enter,
            ParentEv::Forward => ParentKey::Forward,
            ParentEv::Leave => ParentKey::Leave,
            ParentEv::ChildDone => ParentKey::ChildDone,
        }
    }
}

#[derive(Default)]
struct ParentCtx {
    child: SubmachineHost<ChildCtx, ChildState, ChildEv>,
}

fn parent_model(
    child: Arc<CompiledModel<ChildCtx, ChildState, ChildEv>>,
) -> CompiledModel<ParentCtx, ParentState, ParentEv> {
    let entry_child = child.clone();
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
            s.on(ParentKey::Forward).internal().action(|cx, action| {
                let event = match cx.child.current_state() {
                    Some(ChildState::A) => ChildEv::Ping,
                    Some(ChildState::B) => ChildEv::Finish,
                    _ => ChildEv::Ping,
                };
                cx.child
                    .forward(event)
                    .map_err(|error| ActionError::new(error.to_string()))?;
                if cx.child.current_state() == Some(&ChildState::Done) {
                    action.enqueue(ParentEv::ChildDone);
                }
                Ok(())
            });
            s.on(ParentKey::ChildDone)
                .guard(|cx, _| cx.child.current_state() == Some(&ChildState::Done))
                .to(ParentState::Done);
            s.on(ParentKey::Leave).to(ParentState::Outside);
        })
        .state(ParentState::Done, |_| {})
        .build()
        .expect("parent model is valid")
}

#[test]
fn host_enters_forwards_and_exits() {
    let mut host = SubmachineHost::<ChildCtx, ChildState, ChildEv>::new();

    host.enter(child_model(), ChildCtx).expect("enter succeeds");
    assert!(host.is_active());
    assert_eq!(host.current_state(), Some(&ChildState::A));

    host.forward(ChildEv::Ping).expect("forward succeeds");
    assert_eq!(host.current_state(), Some(&ChildState::B));

    let child = host.exit().expect("child machine exists");
    assert_eq!(child.current_state(), Some(&ChildState::B));
    assert!(!host.is_active());
    assert!(matches!(
        host.forward(ChildEv::Ping),
        Err(HostError::NotActive)
    ));
}

#[test]
fn host_rejects_double_enter() {
    let mut host = SubmachineHost::<ChildCtx, ChildState, ChildEv>::new();
    host.enter(child_model(), ChildCtx).expect("enter succeeds");

    assert!(matches!(
        host.enter(child_model(), ChildCtx),
        Err(HostError::AlreadyActive)
    ));
}

#[test]
fn host_polls_child_timers() {
    let clock = ManualClock::new();
    let mut host = SubmachineHost::<ChildCtx, ChildState, ChildEv>::new();

    host.enter_with_clock(timer_child_model(), ChildCtx, clock.clone())
        .expect("enter succeeds");
    clock.advance(Duration::from_secs(10));
    host.poll_timers().expect("poll succeeds");

    assert_eq!(host.current_state(), Some(&ChildState::B));
}

#[test]
fn parent_manages_child_lifecycle_and_routes_events() {
    let child = Arc::new(child_model());
    let mut machine = StateMachine::uninitialized(parent_model(child), ParentCtx::default());
    machine.start().expect("start succeeds");

    machine.send(ParentEv::Enter).expect("enter succeeds");
    assert_eq!(machine.current_state(), Some(&ParentState::Running));
    assert_eq!(machine.ctx().child.current_state(), Some(&ChildState::A));

    machine.send(ParentEv::Forward).expect("first forward");
    assert_eq!(machine.current_state(), Some(&ParentState::Running));
    assert_eq!(machine.ctx().child.current_state(), Some(&ChildState::B));

    machine.send(ParentEv::Forward).expect("second forward");
    assert_eq!(machine.current_state(), Some(&ParentState::Done));
    assert!(!machine.ctx().child.is_active());
}

#[test]
fn parent_exit_stops_child_and_reentry_starts_fresh() {
    let child = Arc::new(child_model());
    let mut machine = StateMachine::uninitialized(parent_model(child), ParentCtx::default());
    machine.start().expect("start succeeds");

    machine.send(ParentEv::Enter).expect("enter succeeds");
    machine.send(ParentEv::Leave).expect("leave succeeds");

    assert_eq!(machine.current_state(), Some(&ParentState::Outside));
    assert!(!machine.ctx().child.is_active());

    machine.send(ParentEv::Enter).expect("re-enter succeeds");
    assert_eq!(machine.ctx().child.current_state(), Some(&ChildState::A));
}
