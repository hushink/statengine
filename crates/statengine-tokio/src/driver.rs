use core::fmt::{self, Debug};
use core::hash::Hash;

use statengine_core::{Event, EventEnvelope, SendError, SendReport, StateMachine};
use tokio::sync::{mpsc, oneshot};

const COMMAND_BUFFER: usize = 64;

enum Command<Ctx: 'static, S: 'static, E: Event> {
    Send {
        event: EventEnvelope<E>,
        reply: oneshot::Sender<Result<SendReport<S>, SendError>>,
    },
    PollTimers {
        reply: oneshot::Sender<Result<SendReport<S>, SendError>>,
    },
    Shutdown {
        reply: oneshot::Sender<StateMachine<Ctx, S, E>>,
    },
}

enum CommandOutcome<Ctx: 'static, S: 'static, E: Event> {
    Continue,
    Stop,
    Shutdown(oneshot::Sender<StateMachine<Ctx, S, E>>),
}

/// A driver-side failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DriverError {
    /// The driver task is no longer running.
    Disconnected,
    /// The machine itself rejected the operation.
    Machine(SendError),
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disconnected => f.write_str("tokio machine driver is disconnected"),
            Self::Machine(error) => write!(f, "state machine error: {error}"),
        }
    }
}

impl std::error::Error for DriverError {}

/// Async handle to a state machine owned by a tokio task.
///
/// The driver sleeps until the machine's next timer deadline, polls timers,
/// and drains events enqueued by timer actions. Commands are serialized with
/// timer firing, so the machine never processes two things concurrently.
pub struct TokioMachine<Ctx: 'static, S: 'static, E: Event> {
    commands: mpsc::Sender<Command<Ctx, S, E>>,
}

impl<Ctx, S, E> TokioMachine<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    /// Moves a machine onto the current tokio runtime.
    pub fn spawn(machine: StateMachine<Ctx, S, E>) -> Self {
        Self::spawn_inner(machine, None)
    }

    /// Moves a machine onto the runtime and forwards activity events into it.
    pub fn spawn_with_events(machine: StateMachine<Ctx, S, E>, events: mpsc::Receiver<E>) -> Self {
        Self::spawn_inner(machine, Some(events))
    }

    fn spawn_inner(
        machine: StateMachine<Ctx, S, E>,
        activity_events: Option<mpsc::Receiver<E>>,
    ) -> Self {
        let (commands, receiver) = mpsc::channel(COMMAND_BUFFER);
        tokio::spawn(run(machine, receiver, activity_events));
        Self { commands }
    }

    /// Sends one event through the driver.
    pub async fn send(
        &self,
        event: impl Into<EventEnvelope<E>>,
    ) -> Result<SendReport<S>, DriverError> {
        let (reply, receiver) = oneshot::channel();
        let command = Command::Send {
            event: event.into(),
            reply,
        };
        self.commands
            .send(command)
            .await
            .map_err(|_| DriverError::Disconnected)?;
        receiver
            .await
            .map_err(|_| DriverError::Disconnected)?
            .map_err(DriverError::Machine)
    }

    /// Polls due timers through the driver.
    pub async fn poll_timers(&self) -> Result<SendReport<S>, DriverError> {
        let (reply, receiver) = oneshot::channel();
        self.commands
            .send(Command::PollTimers { reply })
            .await
            .map_err(|_| DriverError::Disconnected)?;
        receiver
            .await
            .map_err(|_| DriverError::Disconnected)?
            .map_err(DriverError::Machine)
    }

    /// Stops the driver task and returns the machine.
    pub async fn shutdown(self) -> Result<StateMachine<Ctx, S, E>, DriverError> {
        let (reply, receiver) = oneshot::channel();
        self.commands
            .send(Command::Shutdown { reply })
            .await
            .map_err(|_| DriverError::Disconnected)?;
        receiver.await.map_err(|_| DriverError::Disconnected)
    }
}

async fn run<Ctx, S, E>(
    mut machine: StateMachine<Ctx, S, E>,
    mut commands: mpsc::Receiver<Command<Ctx, S, E>>,
    mut activity_events: Option<mpsc::Receiver<E>>,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    loop {
        let deadline = machine.next_deadline().map(tokio::time::Instant::from_std);
        match deadline {
            Some(deadline) => {
                tokio::select! {
                    command = commands.recv() => {
                        match process_command(command, &mut machine) {
                            CommandOutcome::Continue => {}
                            CommandOutcome::Stop => return,
                            CommandOutcome::Shutdown(reply) => {
                                let _ = reply.send(machine);
                                return;
                            }
                        }
                    }
                    event = next_activity_event(&mut activity_events) => {
                        let _ = machine.send(event);
                    }
                    _ = tokio::time::sleep_until(deadline) => {
                        let _ = machine.poll_timers();
                        let _ = machine.drain();
                    }
                }
            }
            None => {
                tokio::select! {
                    command = commands.recv() => {
                        match process_command(command, &mut machine) {
                            CommandOutcome::Continue => {}
                            CommandOutcome::Stop => return,
                            CommandOutcome::Shutdown(reply) => {
                                let _ = reply.send(machine);
                                return;
                            }
                        }
                    }
                    event = next_activity_event(&mut activity_events) => {
                        let _ = machine.send(event);
                    }
                }
            }
        }
    }
}

async fn next_activity_event<E>(events: &mut Option<mpsc::Receiver<E>>) -> E {
    match events {
        Some(receiver) => match receiver.recv().await {
            Some(event) => event,
            None => core::future::pending().await,
        },
        None => core::future::pending().await,
    }
}

fn process_command<Ctx, S, E>(
    command: Option<Command<Ctx, S, E>>,
    machine: &mut StateMachine<Ctx, S, E>,
) -> CommandOutcome<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    match command {
        None => CommandOutcome::Stop,
        Some(Command::Send { event, reply }) => {
            let _ = reply.send(machine.send(event));
            CommandOutcome::Continue
        }
        Some(Command::PollTimers { reply }) => {
            let _ = reply.send(machine.poll_timers());
            CommandOutcome::Continue
        }
        Some(Command::Shutdown { reply }) => CommandOutcome::Shutdown(reply),
    }
}
