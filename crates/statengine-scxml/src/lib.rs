//! Chart export for `statengine`.
//!
//! The exporters are structural: guards, actions, and arbitrary Rust context
//! cannot be represented and are omitted. SCXML export is intentionally a
//! practical structural subset; Mermaid and DOT include pseudostate shapes.

use core::fmt::Debug;
use core::hash::Hash;
use std::fmt::Write as _;

use statengine_core::{
    CompiledModel, Event, HistoryKind, PseudoStateKind, RegionKey, TimerTrigger, TransitionDef,
    TransitionKind,
};

mod import;

pub use import::{ScxmlError, from_scxml};

/// Exports a chart as a Mermaid state diagram.
pub fn to_mermaid<Ctx, S, E, N, M>(
    model: &CompiledModel<Ctx, S, E>,
    state_name: N,
    event_name: M,
) -> String
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    N: Fn(&S) -> String,
    M: Fn(&E::Key) -> String,
{
    let mut output = String::from("stateDiagram-v2\n");
    let _ = writeln!(
        output,
        "  [*] --> {}",
        mermaid_name(&state_name(model.initial_state()))
    );

    for state in model.states() {
        let regions = model.child_regions(state);
        if regions.is_empty() {
            continue;
        }
        let _ = writeln!(output, "  state {} {{", mermaid_name(&state_name(state)));
        for region in regions {
            let region_name = region_label(region);
            let _ = writeln!(output, "    state {} {{", mermaid_name(&region_name));
            if let Some(definition) = model.region(region) {
                let _ = writeln!(
                    output,
                    "      [*] --> {}",
                    mermaid_name(&state_name(definition.initial()))
                );
            }
            let _ = writeln!(output, "    }}");
        }
        let _ = writeln!(output, "  }}");
    }

    for pseudo in pseudostates(model, &state_name) {
        match pseudo.kind {
            PseudoStateKind::Choice { .. } | PseudoStateKind::Junction { .. } => {
                let _ = writeln!(output, "  state {} <<choice>>", mermaid_name(&pseudo.name));
            }
            PseudoStateKind::Fork { .. } => {
                let _ = writeln!(output, "  state {} <<fork>>", mermaid_name(&pseudo.name));
            }
            PseudoStateKind::Join { .. } => {
                let _ = writeln!(output, "  state {} <<join>>", mermaid_name(&pseudo.name));
            }
            PseudoStateKind::History { .. } | PseudoStateKind::Terminate => {}
            _ => {}
        }
    }

    for transition in model.transitions() {
        let source = mermaid_name(&state_name(transition.source()));
        let target = match transition.target() {
            Some(target) if is_terminate(model, target) => "[*]".to_string(),
            Some(target) => mermaid_name(&state_name(target)),
            None => source.clone(),
        };
        let label = transition_label(transition, &event_name);
        let _ = writeln!(output, "  {source} --> {target} : {label}");
    }

    output
}

/// Exports a chart as a Graphviz DOT digraph.
pub fn to_dot<Ctx, S, E, N, M>(
    model: &CompiledModel<Ctx, S, E>,
    state_name: N,
    event_name: M,
) -> String
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    N: Fn(&S) -> String,
    M: Fn(&E::Key) -> String,
{
    let mut output = String::from("digraph statemachine {\n  rankdir=LR;\n");
    output.push_str("  __start [shape=point];\n");
    let _ = writeln!(
        output,
        "  __start -> \"{}\";",
        dot_escape(&state_name(model.initial_state()))
    );

    for state in model.states() {
        if !model.child_regions(state).is_empty() {
            let _ = writeln!(
                output,
                "  \"{}\" [shape=box];",
                dot_escape(&state_name(state))
            );
        }
    }

    for pseudo in pseudostates(model, &state_name) {
        let shape = match pseudo.kind {
            PseudoStateKind::Choice { .. } | PseudoStateKind::Junction { .. } => "diamond",
            PseudoStateKind::Fork { .. } | PseudoStateKind::Join { .. } => "box",
            PseudoStateKind::History { .. } => "circle",
            PseudoStateKind::Terminate => "doublecircle",
            _ => continue,
        };
        let _ = writeln!(
            output,
            "  \"{}\" [shape={shape}];",
            dot_escape(&pseudo.name)
        );
    }

    for transition in model.transitions() {
        let source = dot_escape(&state_name(transition.source()));
        let target = match transition.target() {
            Some(target) => dot_escape(&state_name(target)),
            None => source.clone(),
        };
        let label = transition_label(transition, &event_name);
        let _ = writeln!(
            output,
            "  \"{source}\" -> \"{target}\" [label=\"{}\"];",
            dot_escape(&label)
        );
    }

    output.push_str("}\n");
    output
}

/// Exports a hierarchical structural SCXML document.
///
/// Composite states with one region nest their children directly. Composite
/// states with multiple regions export as `<parallel>` with one wrapper
/// `<state>` per region. History and final pseudostates are placed in their
/// region; choice/junction/fork/join become placeholder `<state>` elements.
/// Guards, actions, and context are not represented.
pub fn to_scxml<Ctx, S, E, N, M>(
    model: &CompiledModel<Ctx, S, E>,
    state_name: N,
    event_name: M,
) -> String
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    N: Fn(&S) -> String,
    M: Fn(&E::Key) -> String,
{
    let mut output = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        output,
        "<scxml xmlns=\"http://www.w3.org/2005/07/scxml\" version=\"1.0\" initial=\"{}\">",
        xml_escape(&state_name(model.initial_state()))
    );

    emit_container(
        &mut output,
        model,
        &state_name,
        &event_name,
        &RegionKey::Root,
        None,
        1,
    );

    output.push_str("</scxml>\n");
    output
}

#[allow(clippy::too_many_arguments)]
fn emit_container<Ctx, S, E, N, M>(
    output: &mut String,
    model: &CompiledModel<Ctx, S, E>,
    state_name: &N,
    event_name: &M,
    region: &RegionKey<S>,
    parent: Option<&S>,
    indent: usize,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    N: Fn(&S) -> String,
    M: Fn(&E::Key) -> String,
{
    for state in model.states() {
        if model.state_region(state) == Some(region) && model.parent_state(state) == parent {
            emit_state(output, model, state_name, event_name, state, indent);
        }
    }
    for pseudo in pseudostates(model, state_name) {
        if &pseudo.region == region {
            emit_pseudo(output, model, state_name, event_name, &pseudo, indent);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_state<Ctx, S, E, N, M>(
    output: &mut String,
    model: &CompiledModel<Ctx, S, E>,
    state_name: &N,
    event_name: &M,
    state: &S,
    indent: usize,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    N: Fn(&S) -> String,
    M: Fn(&E::Key) -> String,
{
    let pad = "  ".repeat(indent);
    let id = xml_escape(&state_name(state));
    let regions = model.child_regions(state);

    match regions {
        [] => {
            let _ = writeln!(output, "{pad}<state id=\"{id}\">");
            emit_transitions(output, model, state_name, event_name, state, indent + 1);
            let _ = writeln!(output, "{pad}</state>");
        }
        [region] => {
            let initial = model
                .region(region)
                .map(|definition| definition.initial())
                .expect("composite states always have a region initial");
            let _ = writeln!(
                output,
                "{pad}<state id=\"{id}\" initial=\"{}\">",
                xml_escape(&state_name(initial))
            );
            emit_container(
                output,
                model,
                state_name,
                event_name,
                region,
                Some(state),
                indent + 1,
            );
            emit_transitions(output, model, state_name, event_name, state, indent + 1);
            let _ = writeln!(output, "{pad}</state>");
        }
        _ => {
            let _ = writeln!(output, "{pad}<parallel id=\"{id}\">");
            for region in regions {
                let initial = model
                    .region(region)
                    .map(|definition| definition.initial())
                    .expect("parallel regions always have an initial");
                let wrapper = format!("{}__{}", state_name(state), region_label(region));
                let wrapper_id = xml_id(&wrapper);
                let inner_pad = "  ".repeat(indent + 1);
                let _ = writeln!(
                    output,
                    "{inner_pad}<state id=\"{wrapper_id}\" initial=\"{}\">",
                    xml_escape(&state_name(initial))
                );
                emit_container(
                    output,
                    model,
                    state_name,
                    event_name,
                    region,
                    Some(state),
                    indent + 2,
                );
                let _ = writeln!(output, "{inner_pad}</state>");
            }
            emit_transitions(output, model, state_name, event_name, state, indent + 1);
            let _ = writeln!(output, "{pad}</parallel>");
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_pseudo<Ctx, S, E, N, M>(
    output: &mut String,
    model: &CompiledModel<Ctx, S, E>,
    state_name: &N,
    event_name: &M,
    pseudo: &PseudoEntry<S>,
    indent: usize,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    N: Fn(&S) -> String,
    M: Fn(&E::Key) -> String,
{
    let pad = "  ".repeat(indent);
    match &pseudo.kind {
        PseudoStateKind::Terminate => {
            let _ = writeln!(output, "{pad}<final id=\"{}\"/>", xml_escape(&pseudo.name));
        }
        PseudoStateKind::History { kind, default } => {
            let history_type = match kind {
                HistoryKind::Shallow => "shallow",
                HistoryKind::Deep => "deep",
                _ => "shallow",
            };
            let _ = writeln!(
                output,
                "{pad}<history id=\"{}\" type=\"{history_type}\"><transition target=\"{}\"/></history>",
                xml_escape(&pseudo.name),
                xml_escape(&state_name(default))
            );
        }
        _ => {
            let _ = writeln!(output, "{pad}<state id=\"{}\">", xml_escape(&pseudo.name));
            emit_transitions(
                output,
                model,
                state_name,
                event_name,
                &pseudo.id,
                indent + 1,
            );
            let _ = writeln!(output, "{pad}</state>");
        }
    }
}

fn emit_transitions<Ctx, S, E, N, M>(
    output: &mut String,
    model: &CompiledModel<Ctx, S, E>,
    state_name: &N,
    event_name: &M,
    source: &S,
    indent: usize,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    N: Fn(&S) -> String,
    M: Fn(&E::Key) -> String,
{
    for transition in model.transitions() {
        if transition.source() == source {
            write_transition(output, transition, state_name, event_name, indent);
        }
    }
}

struct PseudoEntry<S> {
    id: S,
    name: String,
    kind: PseudoStateKind<S>,
    region: RegionKey<S>,
}

fn pseudostates<Ctx, S, E, N>(
    model: &CompiledModel<Ctx, S, E>,
    state_name: &N,
) -> Vec<PseudoEntry<S>>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    N: Fn(&S) -> String,
{
    let mut entries: Vec<PseudoEntry<S>> = model
        .pseudo_states()
        .filter_map(|state| {
            model.pseudo_state_kind(state).map(|kind| PseudoEntry {
                id: state.clone(),
                name: state_name(state),
                kind,
                region: model
                    .pseudo_state_region(state)
                    .cloned()
                    .unwrap_or(RegionKey::Root),
            })
        })
        .collect();
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    entries
}

fn is_terminate<Ctx, S, E>(model: &CompiledModel<Ctx, S, E>, state: &S) -> bool
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    matches!(
        model.pseudo_state_kind(state),
        Some(PseudoStateKind::Terminate)
    )
}

fn transition_label<S, K, M>(transition: &TransitionDef<S, K>, event_name: &M) -> String
where
    M: Fn(&K) -> String,
{
    match transition.timer_trigger() {
        Some(TimerTrigger::After(duration)) => format!("after {duration:?}"),
        Some(TimerTrigger::Every(duration)) => format!("every {duration:?}"),
        Some(_) => "timer".to_string(),
        None => match transition.event_key() {
            Some(key) => event_name(key),
            None => "internal".to_string(),
        },
    }
}

fn write_transition<S, K, N, M>(
    output: &mut String,
    transition: &TransitionDef<S, K>,
    state_name: &N,
    event_name: &M,
    indent: usize,
) where
    N: Fn(&S) -> String,
    M: Fn(&K) -> String,
{
    let pad = "  ".repeat(indent);
    let _ = write!(output, "{pad}<transition");
    if let Some(key) = transition.event_key() {
        let _ = write!(output, " event=\"{}\"", xml_escape(&event_name(key)));
    } else if let Some(trigger) = transition.timer_trigger() {
        let token = match trigger {
            TimerTrigger::After(duration) => {
                format!("__after_{}ms", duration.as_millis())
            }
            TimerTrigger::Every(duration) => {
                format!("__every_{}ms", duration.as_millis())
            }
            _ => "__timer".to_string(),
        };
        let _ = write!(output, " event=\"{token}\"");
    }
    if transition.kind() == TransitionKind::Internal {
        output.push_str(" type=\"internal\"");
    }
    if let Some(target) = transition.target() {
        let _ = write!(output, " target=\"{}\"", xml_escape(&state_name(target)));
    }
    output.push_str("/>\n");
}

fn mermaid_name(name: &str) -> String {
    name.chars()
        .map(|character| {
            if character.is_whitespace() || matches!(character, ':' | ';' | '{' | '}' | '[' | ']') {
                '_'
            } else {
                character
            }
        })
        .collect()
}

fn region_label<S>(region: &RegionKey<S>) -> String {
    match region {
        RegionKey::Root => "root".to_string(),
        RegionKey::Nested { id, .. } => id.as_str().to_string(),
        _ => "region".to_string(),
    }
}

fn xml_id(value: &str) -> String {
    let mut id: String = value
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '_' | '-' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if id.is_empty() {
        id.push_str("state");
    }
    id
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn dot_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}
