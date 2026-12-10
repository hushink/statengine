use core::fmt;
use core::fmt::Debug;
use core::hash::Hash;
use std::collections::HashMap;
use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event as XmlEvent};
use statengine_core::{
    CompiledModel, CompositeConfig, Event, HistoryKind, MachineBuilder, MultiSourceConfig,
    RegionConfig, TransitionBuilder,
};

/// Why an SCXML document could not be imported.
#[derive(Debug)]
#[non_exhaustive]
pub enum ScxmlError {
    Xml(String),
    Unsupported(String),
    MissingAttribute { element: String, attribute: String },
    MissingInitial(String),
    Build(String),
}

impl fmt::Display for ScxmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Xml(message) => write!(f, "invalid SCXML: {message}"),
            Self::Unsupported(message) => write!(f, "unsupported SCXML: {message}"),
            Self::MissingAttribute { element, attribute } => {
                write!(
                    f,
                    "SCXML <{element}> is missing required attribute `{attribute}`"
                )
            }
            Self::MissingInitial(element) => {
                write!(f, "SCXML <{element}> has no initial state")
            }
            Self::Build(message) => write!(f, "imported chart failed validation: {message}"),
        }
    }
}

impl std::error::Error for ScxmlError {}

/// Imports a practical SCXML subset into a compiled chart.
///
/// Supported: `<state>`, `<parallel>`, `<final>`, `<history>`, `<initial>`,
/// and `<transition>` with `event` / `target` / `type="internal"`. Guards
/// (`cond`), actions, datamodel, scripts, and eventless transitions are
/// rejected. Timer transitions use the `__after_<ms>ms` / `__every_<ms>ms`
/// event tokens emitted by [`crate::to_scxml`].
pub fn from_scxml<Ctx, S, E, SF, EF>(
    xml: &str,
    state: SF,
    event: EF,
) -> Result<CompiledModel<Ctx, S, E>, ScxmlError>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    SF: Fn(&str) -> S,
    EF: Fn(&str) -> E::Key,
{
    let root = parse_tree(xml)?;
    let document = parse_document(&root)?;

    let mut builder = CompiledModel::<Ctx, S, E>::builder().initial(state(&document.initial));
    for node in &document.states {
        builder = declare_root(builder, node, &state);
    }
    builder = add_transitions(builder, &document.states, &state, &event);
    builder
        .build()
        .map_err(|error| ScxmlError::Build(error.to_string()))
}

struct XmlNode {
    name: String,
    attrs: HashMap<String, String>,
    children: Vec<XmlNode>,
}

struct Document {
    initial: String,
    states: Vec<StateNode>,
}

struct StateNode {
    id: String,
    kind: NodeKind,
    initial: Option<String>,
    children: Vec<StateNode>,
    transitions: Vec<TransitionNode>,
    history_kind: Option<HistoryKind>,
    history_default: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeKind {
    State,
    Parallel,
    Final,
    History,
}

struct TransitionNode {
    events: Vec<String>,
    target: Option<String>,
    internal: bool,
}

enum ParsedTimer {
    After(Duration),
    Every(Duration),
}

fn parse_tree(xml: &str) -> Result<XmlNode, ScxmlError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut stack: Vec<XmlNode> = Vec::new();
    let mut roots: Vec<XmlNode> = Vec::new();

    loop {
        let event = reader.read_event().map_err(xml_error)?;
        match event {
            XmlEvent::Start(start) => stack.push(xml_node(&start)?),
            XmlEvent::Empty(start) => {
                let node = xml_node(&start)?;
                attach(&mut stack, &mut roots, node);
            }
            XmlEvent::End(_) => {
                let node = stack
                    .pop()
                    .ok_or_else(|| ScxmlError::Xml("unbalanced end tag".to_string()))?;
                attach(&mut stack, &mut roots, node);
            }
            XmlEvent::Eof => break,
            XmlEvent::DocType(_) => {
                return Err(ScxmlError::Unsupported("DOCTYPE declarations".to_string()));
            }
            XmlEvent::Text(_)
            | XmlEvent::CData(_)
            | XmlEvent::Comment(_)
            | XmlEvent::Decl(_)
            | XmlEvent::PI(_)
            | XmlEvent::GeneralRef(_) => {}
        }
    }

    if !stack.is_empty() {
        return Err(ScxmlError::Xml("unclosed element".to_string()));
    }
    if roots.len() != 1 {
        return Err(ScxmlError::Xml(
            "expected a single <scxml> root".to_string(),
        ));
    }
    Ok(roots.remove(0))
}

fn attach(stack: &mut [XmlNode], roots: &mut Vec<XmlNode>, node: XmlNode) {
    match stack.last_mut() {
        Some(parent) => parent.children.push(node),
        None => roots.push(node),
    }
}

fn xml_node(start: &BytesStart<'_>) -> Result<XmlNode, ScxmlError> {
    let mut attrs = HashMap::new();
    for attribute in start.attributes() {
        let attribute = attribute.map_err(xml_error)?;
        let key = attribute.key.local_name().as_ref().to_string();
        let value = attribute.value.to_string();
        attrs.insert(key, value);
    }
    Ok(XmlNode {
        name: start.local_name().as_ref().to_string(),
        attrs,
        children: Vec::new(),
    })
}

fn parse_document(root: &XmlNode) -> Result<Document, ScxmlError> {
    if root.name != "scxml" {
        return Err(ScxmlError::Unsupported(format!(
            "root element <{}>",
            root.name
        )));
    }
    ensure_attrs(
        root,
        &["initial", "version", "name", "profile", "exmode", "binding"],
    )?;

    let mut initial = None;
    let mut states = Vec::new();
    for child in &root.children {
        match child.name.as_str() {
            "initial" => {
                let target = parse_initial(child)?;
                set_initial(&mut initial, target, "scxml")?;
            }
            "state" | "parallel" | "final" => states.push(parse_state(child)?),
            "history" => {
                return Err(ScxmlError::Unsupported(
                    "history at the scxml root".to_string(),
                ));
            }
            "transition" => {
                return Err(ScxmlError::Unsupported(
                    "transitions on the scxml root".to_string(),
                ));
            }
            other => {
                return Err(ScxmlError::Unsupported(format!("element <{other}>")));
            }
        }
    }

    if initial.is_none() {
        initial = states
            .iter()
            .find(|state| matches!(state.kind, NodeKind::State | NodeKind::Parallel))
            .map(|state| state.id.clone());
    }
    let initial = initial.ok_or_else(|| ScxmlError::MissingInitial("scxml".to_string()))?;

    Ok(Document { initial, states })
}

fn parse_state(node: &XmlNode) -> Result<StateNode, ScxmlError> {
    let id = required_attr(node, "id")?;
    match node.name.as_str() {
        "final" => {
            ensure_attrs(node, &["id"])?;
            if !node.children.is_empty() {
                return Err(ScxmlError::Unsupported("children of <final>".to_string()));
            }
            Ok(StateNode {
                id,
                kind: NodeKind::Final,
                initial: None,
                children: Vec::new(),
                transitions: Vec::new(),
                history_kind: None,
                history_default: None,
            })
        }
        "history" => parse_history(node, id),
        "state" | "parallel" => parse_regular_state(node, id),
        other => Err(ScxmlError::Unsupported(format!("element <{other}>"))),
    }
}

fn parse_regular_state(node: &XmlNode, id: String) -> Result<StateNode, ScxmlError> {
    ensure_attrs(node, &["id", "initial"])?;
    let kind = if node.name == "parallel" {
        NodeKind::Parallel
    } else {
        NodeKind::State
    };
    if kind == NodeKind::Parallel && node.attrs.contains_key("initial") {
        return Err(ScxmlError::Unsupported(
            "initial attribute on <parallel>".to_string(),
        ));
    }

    let mut initial = node.attrs.get("initial").cloned();
    let mut children = Vec::new();
    let mut transitions = Vec::new();

    for child in &node.children {
        match child.name.as_str() {
            "initial" => {
                let target = parse_initial(child)?;
                set_initial(&mut initial, target, &id)?;
            }
            "transition" => transitions.push(parse_transition(child)?),
            "state" | "parallel" | "final" | "history" => children.push(parse_state(child)?),
            other => {
                return Err(ScxmlError::Unsupported(format!(
                    "element <{other}> in state `{id}`"
                )));
            }
        }
    }

    if kind == NodeKind::Parallel {
        if children.is_empty() {
            return Err(ScxmlError::Unsupported(format!(
                "parallel state `{id}` has no regions"
            )));
        }
        for child in &children {
            if !matches!(child.kind, NodeKind::State | NodeKind::Parallel) {
                return Err(ScxmlError::Unsupported(format!(
                    "parallel state `{id}` may only contain <state> or <parallel>"
                )));
            }
        }
        return Ok(StateNode {
            id,
            kind,
            initial: None,
            children,
            transitions,
            history_kind: None,
            history_default: None,
        });
    }

    if children.is_empty() {
        if initial.is_some() {
            return Err(ScxmlError::Unsupported(format!(
                "initial target on simple state `{id}`"
            )));
        }
        return Ok(StateNode {
            id,
            kind,
            initial: None,
            children,
            transitions,
            history_kind: None,
            history_default: None,
        });
    }

    if initial.is_none() {
        initial = children
            .iter()
            .find(|child| matches!(child.kind, NodeKind::State | NodeKind::Parallel))
            .map(|child| child.id.clone());
    }
    if initial.is_none() {
        return Err(ScxmlError::MissingInitial(id));
    }

    Ok(StateNode {
        id,
        kind,
        initial,
        children,
        transitions,
        history_kind: None,
        history_default: None,
    })
}

fn parse_initial(node: &XmlNode) -> Result<String, ScxmlError> {
    ensure_attrs(node, &[])?;
    let transitions: Vec<&XmlNode> = node
        .children
        .iter()
        .filter(|child| child.name == "transition")
        .collect();
    if transitions.len() != 1 {
        return Err(ScxmlError::Unsupported(
            "<initial> must contain exactly one <transition>".to_string(),
        ));
    }
    for child in &node.children {
        if child.name != "transition" {
            return Err(ScxmlError::Unsupported(format!(
                "element <{}> in <initial>",
                child.name
            )));
        }
    }
    let transition = transitions[0];
    ensure_attrs(transition, &["target"])?;
    if !transition.children.is_empty() {
        return Err(ScxmlError::Unsupported(
            "actions in an initial transition".to_string(),
        ));
    }
    required_attr(transition, "target")
}

fn parse_history(node: &XmlNode, id: String) -> Result<StateNode, ScxmlError> {
    ensure_attrs(node, &["id", "type"])?;
    if node.children.len() != 1 || node.children[0].name != "transition" {
        return Err(ScxmlError::Unsupported(format!(
            "history state `{id}` must contain exactly one <transition>"
        )));
    }
    let transition = &node.children[0];
    ensure_attrs(transition, &["target"])?;
    if !transition.children.is_empty() {
        return Err(ScxmlError::Unsupported(
            "actions in a history transition".to_string(),
        ));
    }
    let default = required_attr(transition, "target")?;
    let kind = match node.attrs.get("type").map(String::as_str) {
        None | Some("shallow") => HistoryKind::shallow(),
        Some("deep") => HistoryKind::deep(),
        Some(other) => {
            return Err(ScxmlError::Unsupported(format!("history type `{other}`")));
        }
    };

    Ok(StateNode {
        id,
        kind: NodeKind::History,
        initial: None,
        children: Vec::new(),
        transitions: Vec::new(),
        history_kind: Some(kind),
        history_default: Some(default),
    })
}

fn parse_transition(node: &XmlNode) -> Result<TransitionNode, ScxmlError> {
    ensure_attrs(node, &["event", "target", "type", "cond"])?;
    if node.attrs.contains_key("cond") {
        return Err(ScxmlError::Unsupported(
            "guards (`cond`) are not supported".to_string(),
        ));
    }
    if !node.children.is_empty() {
        return Err(ScxmlError::Unsupported(
            "transition actions are not supported".to_string(),
        ));
    }

    let event_attr = node.attrs.get("event").ok_or_else(|| {
        ScxmlError::Unsupported("eventless transitions are not supported".to_string())
    })?;
    let events: Vec<String> = event_attr.split_whitespace().map(str::to_string).collect();
    if events.is_empty() {
        return Err(ScxmlError::Unsupported(
            "empty transition event".to_string(),
        ));
    }

    let internal = match node.attrs.get("type").map(String::as_str) {
        None | Some("external") => false,
        Some("internal") => true,
        Some(other) => {
            return Err(ScxmlError::Unsupported(format!(
                "transition type `{other}`"
            )));
        }
    };

    Ok(TransitionNode {
        events,
        target: node.attrs.get("target").cloned(),
        internal,
    })
}

fn declare_root<Ctx, S, E, SF>(
    builder: MachineBuilder<Ctx, S, E>,
    node: &StateNode,
    state: &SF,
) -> MachineBuilder<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    SF: Fn(&str) -> S,
{
    let id = state(&node.id);
    match node.kind {
        NodeKind::State | NodeKind::Parallel => {
            if node.children.is_empty() {
                builder.state(id, |_| {})
            } else {
                builder.composite(id, |composite| {
                    declare_composite(composite, node, state);
                })
            }
        }
        NodeKind::Final => builder.terminate(id),
        NodeKind::History => builder,
    }
}

fn declare_composite<Ctx, S, E, SF>(
    composite: &mut CompositeConfig<'_, Ctx, S, E>,
    node: &StateNode,
    state: &SF,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    SF: Fn(&str) -> S,
{
    if node.kind == NodeKind::Parallel {
        for (index, child) in node.children.iter().enumerate() {
            if let Some((region_name, initial)) = exported_region(node, child) {
                composite.region(&region_name, |region| {
                    region.initial(state(&initial));
                    for grandchild in &child.children {
                        declare_state_in_region(region, grandchild, state);
                    }
                });
            } else {
                let region_name = format!("r{index}");
                composite.region(&region_name, |region| {
                    region.initial(state(&child.id));
                    declare_state_in_region(region, child, state);
                });
            }
        }
        return;
    }

    let initial = node
        .initial
        .as_ref()
        .expect("validated composite states have an initial target");
    composite.region("default", |region| {
        region.initial(state(initial));
        for child in &node.children {
            declare_state_in_region(region, child, state);
        }
    });
}

/// Recognizes the synthetic `<state id="Parent__region" initial="...">`
/// wrappers that [`crate::to_scxml`] emits around parallel regions.
///
/// Standard SCXML parallel children without this naming convention remain
/// region-root states with their own nested configuration.
fn exported_region(parallel: &StateNode, child: &StateNode) -> Option<(String, String)> {
    if child.kind != NodeKind::State || child.children.is_empty() {
        return None;
    }
    let initial = child.initial.clone()?;
    let prefix = format!("{}__", parallel.id);
    let region = child.id.strip_prefix(&prefix)?;
    if region.is_empty() {
        return None;
    }
    Some((region.to_string(), initial))
}

fn declare_state_in_region<Ctx, S, E, SF>(
    region: &mut RegionConfig<'_, Ctx, S, E>,
    node: &StateNode,
    state: &SF,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    SF: Fn(&str) -> S,
{
    let id = state(&node.id);
    match node.kind {
        NodeKind::State | NodeKind::Parallel => {
            if node.children.is_empty() {
                region.state(id, |_| {});
            } else {
                region.composite(id, |composite| {
                    declare_composite(composite, node, state);
                });
            }
        }
        NodeKind::Final => region.terminate(id),
        NodeKind::History => {
            let default = node
                .history_default
                .as_ref()
                .expect("validated history states have a default target");
            region.history(
                id,
                node.history_kind.unwrap_or_else(HistoryKind::shallow),
                state(default),
            );
        }
    }
}

fn add_transitions<Ctx, S, E, SF, EF>(
    mut builder: MachineBuilder<Ctx, S, E>,
    states: &[StateNode],
    state: &SF,
    event: &EF,
) -> MachineBuilder<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    SF: Fn(&str) -> S,
    EF: Fn(&str) -> E::Key,
{
    let mut nodes = Vec::new();
    collect_nodes(states, &mut nodes);

    for node in nodes {
        for transition in &node.transitions {
            let source = state(&node.id);
            builder = builder.states([source], |multi| {
                for name in &transition.events {
                    apply_event(multi, name, transition, state, event);
                }
            });
        }
    }

    builder
}

fn collect_nodes<'a>(states: &'a [StateNode], out: &mut Vec<&'a StateNode>) {
    for state in states {
        out.push(state);
        collect_nodes(&state.children, out);
    }
}

fn apply_event<Ctx, S, E, SF, EF>(
    multi: &mut MultiSourceConfig<Ctx, S, E>,
    name: &str,
    transition: &TransitionNode,
    state: &SF,
    event: &EF,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    SF: Fn(&str) -> S,
    EF: Fn(&str) -> E::Key,
{
    if let Some(timer) = parse_timer_token(name) {
        match timer {
            ParsedTimer::After(duration) => {
                let mut timed = multi.after(duration);
                set_target(&mut timed, transition, state);
            }
            ParsedTimer::Every(duration) => {
                let mut timed = multi.every(duration);
                set_target(&mut timed, transition, state);
            }
        }
    } else {
        let key = event(name);
        let mut selected = multi.on(key);
        set_target(&mut selected, transition, state);
    }
}

fn set_target<Ctx, S, E, SF>(
    builder: &mut TransitionBuilder<'_, Ctx, S, E>,
    transition: &TransitionNode,
    state: &SF,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    SF: Fn(&str) -> S,
{
    match (&transition.target, transition.internal) {
        (Some(target), true) => {
            builder.to(state(target));
            builder.local();
        }
        (Some(target), false) => {
            builder.to(state(target));
        }
        (None, _) => {
            builder.internal();
        }
    }
}

fn parse_timer_token(token: &str) -> Option<ParsedTimer> {
    let (rest, every) = if let Some(rest) = token.strip_prefix("__after_") {
        (rest, false)
    } else {
        let rest = token.strip_prefix("__every_")?;
        (rest, true)
    };
    let millis = rest.strip_suffix("ms")?.parse::<u64>().ok()?;
    let duration = Duration::from_millis(millis);
    Some(if every {
        ParsedTimer::Every(duration)
    } else {
        ParsedTimer::After(duration)
    })
}

fn ensure_attrs(node: &XmlNode, allowed: &[&str]) -> Result<(), ScxmlError> {
    for key in node.attrs.keys() {
        if key.starts_with("xmlns") {
            continue;
        }
        if !allowed.contains(&key.as_str()) {
            return Err(ScxmlError::Unsupported(format!(
                "attribute `{key}` on <{}>",
                node.name
            )));
        }
    }
    Ok(())
}

fn required_attr(node: &XmlNode, attribute: &str) -> Result<String, ScxmlError> {
    node.attrs
        .get(attribute)
        .cloned()
        .ok_or_else(|| ScxmlError::MissingAttribute {
            element: node.name.clone(),
            attribute: attribute.to_string(),
        })
}

fn set_initial(slot: &mut Option<String>, target: String, element: &str) -> Result<(), ScxmlError> {
    if slot.replace(target).is_some() {
        return Err(ScxmlError::Unsupported(format!(
            "duplicate initial target in `{element}`"
        )));
    }
    Ok(())
}

fn xml_error(error: impl fmt::Display) -> ScxmlError {
    ScxmlError::Xml(error.to_string())
}
