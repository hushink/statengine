use std::time::Duration;

use statengine_core::{CompiledModel, Event, EventOutcome, LifecycleState, MachineId};
use statengine_test::{PlanError, PlanStep, TestHarness, TestPlan};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Ping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Ping,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Ping => Key::Ping,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx {
    sends: usize,
}

fn simple_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B).action(|cx, _| {
                cx.sends += 1;
                Ok(())
            });
        })
        .state(State::B, |_| {})
        .build()
        .expect("simple model is valid")
}

fn timer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_secs(10))
                .to(State::B)
                .action(|_, ctx| {
                    ctx.enqueue(Ev::Ping);
                    Ok(())
                });
        })
        .state(State::B, |s| {
            s.on(Key::Ping).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("timer model is valid")
}

#[test]
fn harness_runs_transitions_and_asserts_state() {
    let mut harness = TestHarness::new(simple_model(), Ctx::default());

    harness.assert_state(&State::A);
    harness.assert_active(&State::A);
    harness.assert_lifecycle(LifecycleState::Running);

    let report = harness.send(Ev::Go).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    harness.assert_state(&State::B);
    harness.assert_active(&State::B);
    harness.assert_inactive(&State::A);
    assert_eq!(harness.ctx().sends, 1);
}

#[test]
fn harness_advance_fires_timers_and_drains_follow_ups() {
    let mut harness = TestHarness::new(timer_model(), Ctx::default());

    let report = harness.advance(Duration::from_secs(10)).expect("advance");

    assert!(matches!(
        report.timers().outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert!(matches!(
        report.follow_ups().follow_ups()[0].outcome,
        EventOutcome::Accepted { .. }
    ));
    harness.assert_state(&State::C);
    assert_eq!(harness.next_deadline(), None);
}

#[test]
fn harness_snapshot_assertion_sees_runtime_state() {
    let mut harness = TestHarness::uninitialized(simple_model(), Ctx::default());
    harness.start().expect("start succeeds");

    let mut seen = false;
    harness.assert_snapshot(MachineId::new("harness-1"), |snapshot| {
        assert_eq!(snapshot.lifecycle(), LifecycleState::Running);
        assert_eq!(snapshot.configuration().current_state(), Some(&State::A));
        assert_eq!(snapshot.revision(), 0);
        seen = true;
    });

    assert!(seen);
}

#[test]
fn test_plan_runs_steps_across_multiple_machines() {
    let mut plan = TestPlan::new();
    plan.add("a", simple_model(), Ctx::default());
    plan.add("b", simple_model(), Ctx::default());

    let report = plan
        .run([PlanStep::send("a", Ev::Go), PlanStep::send("b", Ev::Go)])
        .expect("plan runs");

    assert_eq!(report.steps().len(), 2);
    assert_eq!(report.steps()[0].machine(), Some("a"));
    assert_eq!(report.steps()[1].machine(), Some("b"));
    plan.harness("a").expect("a exists").assert_state(&State::B);
    plan.harness("b").expect("b exists").assert_state(&State::B);
}

#[test]
fn test_plan_advance_uses_one_shared_clock() {
    let mut plan = TestPlan::new();
    plan.add("a", timer_model(), Ctx::default());
    plan.add("b", timer_model(), Ctx::default());

    let report = plan
        .run([PlanStep::advance(Duration::from_secs(10))])
        .expect("plan runs");

    assert_eq!(report.steps().len(), 1);
    assert_eq!(report.steps()[0].advance_reports().len(), 2);
    plan.harness("a").expect("a exists").assert_state(&State::C);
    plan.harness("b").expect("b exists").assert_state(&State::C);
}

#[test]
fn test_plan_reports_unknown_machine() {
    let mut plan = TestPlan::new();
    plan.add("a", simple_model(), Ctx::default());

    match plan.run([PlanStep::send("missing", Ev::Go)]) {
        Err(PlanError::UnknownMachine(name)) => assert_eq!(name, "missing"),
        _ => panic!("expected unknown machine"),
    }
}
