use statengine_core::{
    ActionError, CompiledModel, Event, LifecycleState, SendError, StartError, StateMachine,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Back,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Go,
    Back,
    Stop,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Go => EvKey::Go,
            Ev::Back => EvKey::Back,
            Ev::Stop => EvKey::Stop,
        }
    }
}

#[derive(Default, Debug)]
struct Ctx {
    count: usize,
    log: Vec<&'static str>,
}

fn simple_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B);
        })
        .state(State::B, |s| {
            s.on(EvKey::Back).to(State::A);
        })
        .build()
        .expect("simple model is valid")
}

#[test]
fn uninitialized_machine_rejects_events_until_start() {
    let mut machine = StateMachine::uninitialized(simple_model(), Ctx::default());

    assert_eq!(machine.lifecycle(), LifecycleState::Uninitialized);
    assert_eq!(machine.current_state(), None);
    assert!(matches!(machine.send(Ev::Go), Err(SendError::NotRunning)));

    machine.start().expect("start succeeds");

    assert!(machine.is_running());
    assert_eq!(machine.current_state(), Some(&State::A));
    machine.send(Ev::Go).expect("send succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn start_runs_initial_and_entry_actions_in_order() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .initial_action(|cx, _| {
            cx.log.push("root.initial");
            Ok(())
        })
        .composite(State::C, |c| {
            c.entry(|cx, _| {
                cx.log.push("C.entry");
                Ok(())
            });
            c.region("r", |r| {
                r.initial(State::A);
                r.initial_action(|cx, _| {
                    cx.log.push("r.initial");
                    Ok(())
                });
                r.state(State::A, |s| {
                    s.entry(|cx, _| {
                        cx.log.push("A.entry");
                        Ok(())
                    });
                });
            });
        })
        .build()
        .expect("initial action model is valid");
    let mut machine = StateMachine::uninitialized(model, Ctx::default());

    machine.start().expect("start succeeds");

    assert_eq!(
        machine.ctx().log,
        vec!["root.initial", "C.entry", "r.initial", "A.entry"]
    );
}

#[test]
fn start_from_stopped_resumes_without_initial_actions() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .initial_action(|cx, _| {
            cx.count += 1;
            Ok(())
        })
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B);
        })
        .state(State::B, |s| {
            s.on(EvKey::Back).to(State::A);
        })
        .build()
        .expect("resume model is valid");
    let mut machine = StateMachine::uninitialized(model, Ctx::default());

    machine.start().expect("start succeeds");
    assert_eq!(machine.ctx().count, 1);
    machine.send(Ev::Go).expect("go succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));

    machine.stop();
    assert!(machine.is_stopped());
    assert_eq!(machine.current_state(), Some(&State::B));

    machine.start().expect("resume succeeds");
    assert_eq!(machine.ctx().count, 1);
    assert_eq!(machine.current_state(), Some(&State::B));
    machine.send(Ev::Back).expect("back succeeds");
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn stop_rejects_events_and_timer_polling() {
    let mut machine = StateMachine::uninitialized(simple_model(), Ctx::default());
    machine.start().expect("start succeeds");
    machine.stop();

    assert!(matches!(machine.send(Ev::Go), Err(SendError::NotRunning)));
    assert!(matches!(machine.poll_timers(), Err(SendError::NotRunning)));

    machine.start().expect("resume succeeds");
    machine.send(Ev::Go).expect("send succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn reset_returns_to_uninitialized_and_clears_configuration() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .initial_action(|cx, _| {
            cx.count += 1;
            Ok(())
        })
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("reset model is valid");
    let mut machine = StateMachine::uninitialized(model, Ctx::default());

    machine.start().expect("start succeeds");
    machine.send(Ev::Go).expect("send succeeds");
    machine.reset();

    assert_eq!(machine.lifecycle(), LifecycleState::Uninitialized);
    assert_eq!(machine.current_state(), None);
    assert!(matches!(machine.send(Ev::Go), Err(SendError::NotRunning)));

    machine.start().expect("restart succeeds");
    assert_eq!(machine.ctx().count, 2);
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn terminate_lifecycle_can_be_reset() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Stop).to(State::End);
        })
        .terminate(State::End)
        .build()
        .expect("terminate lifecycle model is valid");
    let mut machine = StateMachine::uninitialized(model, Ctx::default());

    machine.start().expect("start succeeds");
    machine.send(Ev::Stop).expect("stop succeeds");

    assert!(machine.is_terminated());
    assert_eq!(machine.lifecycle(), LifecycleState::Terminated);
    assert!(matches!(machine.send(Ev::Go), Err(SendError::Terminated)));

    machine.reset();
    assert_eq!(machine.lifecycle(), LifecycleState::Uninitialized);
    machine.start().expect("restart succeeds");
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn initial_action_failure_leaves_machine_uninitialized() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .initial_action(|_, _| Err(ActionError::new("boom")))
        .state(State::A, |_| {})
        .build()
        .expect("failing initial action model is valid");
    let mut machine = StateMachine::uninitialized(model, Ctx::default());

    let error = machine.start().expect_err("start must fail");

    assert!(matches!(error, StartError::Action(_)));
    assert_eq!(machine.lifecycle(), LifecycleState::Uninitialized);
    assert_eq!(machine.current_state(), None);
    assert!(matches!(machine.send(Ev::Go), Err(SendError::NotRunning)));
}
