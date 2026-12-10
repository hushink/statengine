use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use statengine_core::{CompiledModel, Event, StateMachine};
use statengine_tokio::{StateActivities, TokioMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        Key::Go
    }
}

fn model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

#[tokio::test(start_paused = true)]
async fn state_do_starts_on_entry_and_cancels_on_exit() {
    let ticks = Arc::new(AtomicUsize::new(0));
    let activity_ticks = ticks.clone();
    let mut activities = StateActivities::new();
    activities.state_do(State::A, move |token| {
        let ticks = activity_ticks.clone();
        async move {
            loop {
                tokio::select! {
                    _ = token.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {
                        ticks.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        }
    });

    let mut machine = StateMachine::uninitialized(model(), ()).with_listener(activities);
    machine.start().expect("start succeeds");
    let driver = TokioMachine::spawn(machine);

    tokio::time::sleep(Duration::from_millis(55)).await;
    let before = ticks.load(Ordering::SeqCst);
    assert!(before > 0, "activity should have ticked");

    driver.send(Ev::Go).await.expect("go succeeds");

    tokio::time::sleep(Duration::from_millis(55)).await;
    let after = ticks.load(Ordering::SeqCst);

    assert_eq!(
        before, after,
        "activity must stop after the state is exited"
    );

    let machine = driver.shutdown().await.expect("shutdown succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[tokio::test(start_paused = true)]
async fn state_do_events_drive_the_machine() {
    let (events, receiver) = tokio::sync::mpsc::channel(8);
    let mut activities = StateActivities::new();
    activities.state_do(State::A, move |_token| {
        let events = events.clone();
        async move {
            let _ = events.send(Ev::Go).await;
        }
    });

    let mut machine = StateMachine::uninitialized(model(), ()).with_listener(activities);
    machine.start().expect("start succeeds");
    let driver = TokioMachine::spawn_with_events(machine, receiver);

    tokio::time::sleep(Duration::from_millis(20)).await;

    let machine = driver.shutdown().await.expect("shutdown succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[tokio::test(start_paused = true)]
async fn state_do_cancels_on_stop() {
    let ticks = Arc::new(AtomicUsize::new(0));
    let activity_ticks = ticks.clone();
    let mut activities = StateActivities::new();
    activities.state_do(State::A, move |token| {
        let ticks = activity_ticks.clone();
        async move {
            loop {
                tokio::select! {
                    _ = token.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {
                        ticks.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        }
    });

    let mut machine = StateMachine::uninitialized(model(), ()).with_listener(activities);
    machine.start().expect("start succeeds");

    tokio::time::sleep(Duration::from_millis(25)).await;
    assert!(ticks.load(Ordering::SeqCst) > 0);

    machine.stop();

    let stopped = ticks.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(40)).await;

    assert_eq!(
        stopped,
        ticks.load(Ordering::SeqCst),
        "activity must stop when the machine stops"
    );
}
