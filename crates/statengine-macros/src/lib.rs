//! Proc macros for statengine.

use std::collections::HashSet;

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{ToTokens, format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Expr, Fields, Ident, Token, Type, braced, token};

/// Declares a state machine chart and expands it into a compiled model.
///
/// ```ignore
/// let model = statemachine! {
///     context: Ctx,
///     state: State,
///     event: Ev,
///     initial: State::Idle,
///     states: {
///         State::Idle => {
///             on Key::Start => State::Running {
///                 action: |cx, _| { cx.starts += 1; Ok(()) },
///             },
///         },
///         State::Running => {
///             on Key::Stop => State::Idle,
///         },
///     },
/// };
/// ```
///
/// The macro performs structural validation at compile time and then expands
/// to the regular builder API. Hierarchies, regions, pseudostates, and timers
/// remain available through the builder.
#[proc_macro]
pub fn statemachine(input: TokenStream) -> TokenStream {
    let chart = syn::parse_macro_input!(input as MachineInput);
    match chart.expand() {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Derives `statengine_core::Event` for an enum.
///
/// The macro generates a sibling key enum named `<EventName>Key` with unit
/// variants matching the event variants.
#[proc_macro_derive(Event)]
pub fn derive_event(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);
    match expand_event(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand_event(input: DeriveInput) -> syn::Result<TokenStream2> {
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input,
            "Event can only be derived for enums",
        ));
    };

    let ident = &input.ident;
    let key_ident = format_ident!("{}Key", ident);
    let visibility = &input.vis;

    let key_variants = data.variants.iter().map(|variant| {
        let variant_ident = &variant.ident;
        quote!(#variant_ident)
    });

    let match_arms = data
        .variants
        .iter()
        .map(|variant| {
            let variant_ident = &variant.ident;
            let pattern = match &variant.fields {
                Fields::Named(_) => quote!(Self::#variant_ident { .. }),
                Fields::Unnamed(_) => quote!(Self::#variant_ident ( .. )),
                Fields::Unit => quote!(Self::#variant_ident),
            };
            quote!(#pattern => #key_ident::#variant_ident)
        })
        .collect::<Vec<_>>();

    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    let key_body = if match_arms.is_empty() {
        quote!(match *self {})
    } else {
        quote!(match self { #(#match_arms),* })
    };

    let core = core_path();
    Ok(quote! {
        #[allow(dead_code)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #visibility enum #key_ident {
            #(#key_variants),*
        }

        impl #impl_generics #core::Event for #ident #type_generics #where_clause {
            type Key = #key_ident;

            fn key(&self) -> #key_ident {
                #key_body
            }
        }
    })
}

/// Resolves the path to `statengine-core`.
///
/// The macros prefer a direct `statengine-core` dependency and fall back to the
/// `statengine` facade's `core` re-export, so charts and derives work when the
/// facade is the only dependency.
fn core_path() -> TokenStream2 {
    if let Ok(found) = crate_name("statengine-core") {
        return match found {
            FoundCrate::Itself => quote!(crate),
            FoundCrate::Name(name) => {
                let ident = Ident::new(&name, Span::call_site());
                quote!(::#ident)
            }
        };
    }
    if let Ok(found) = crate_name("statengine") {
        return match found {
            FoundCrate::Itself => quote!(crate::core),
            FoundCrate::Name(name) => {
                let ident = Ident::new(&name, Span::call_site());
                quote!(::#ident::core)
            }
        };
    }
    quote!(::statengine_core)
}

struct MachineInput {
    context: Type,
    state: Type,
    event: Type,
    initial: Expr,
    initial_action: Option<Expr>,
    states: Vec<StateDecl>,
}

struct StateDecl {
    id: Expr,
    entry: Option<Expr>,
    exit: Option<Expr>,
    defer: Vec<Expr>,
    transitions: Vec<TransitionDecl>,
}

struct TransitionDecl {
    key: Expr,
    guard: Option<Expr>,
    target: Target,
    action: Option<Expr>,
    on_error: Option<Expr>,
}

enum Target {
    State(Expr),
    Internal,
}

impl Parse for MachineInput {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut context: Option<Type> = None;
        let mut state: Option<Type> = None;
        let mut event: Option<Type> = None;
        let mut initial: Option<Expr> = None;
        let mut initial_action: Option<Expr> = None;
        let mut states: Option<Vec<StateDecl>> = None;

        while !input.is_empty() {
            let field: Ident = input.parse()?;
            match field.to_string().as_str() {
                "context" => {
                    input.parse::<Token![:]>()?;
                    let value: Type = input.parse()?;
                    if context.replace(value).is_some() {
                        return Err(syn::Error::new(field.span(), "duplicate `context` field"));
                    }
                }
                "state" => {
                    input.parse::<Token![:]>()?;
                    let value: Type = input.parse()?;
                    if state.replace(value).is_some() {
                        return Err(syn::Error::new(field.span(), "duplicate `state` field"));
                    }
                }
                "event" => {
                    input.parse::<Token![:]>()?;
                    let value: Type = input.parse()?;
                    if event.replace(value).is_some() {
                        return Err(syn::Error::new(field.span(), "duplicate `event` field"));
                    }
                }
                "initial" => {
                    input.parse::<Token![:]>()?;
                    let value: Expr = input.parse()?;
                    if initial.replace(value).is_some() {
                        return Err(syn::Error::new(field.span(), "duplicate `initial` field"));
                    }
                }
                "initial_action" => {
                    input.parse::<Token![:]>()?;
                    let value: Expr = input.parse()?;
                    if initial_action.replace(value).is_some() {
                        return Err(syn::Error::new(
                            field.span(),
                            "duplicate `initial_action` field",
                        ));
                    }
                }
                "states" => {
                    input.parse::<Token![:]>()?;
                    let content;
                    braced!(content in input);
                    let mut decls = Vec::new();
                    while !content.is_empty() {
                        decls.push(content.parse::<StateDecl>()?);
                        let _: Option<Token![,]> = content.parse()?;
                    }
                    if states.replace(decls).is_some() {
                        return Err(syn::Error::new(field.span(), "duplicate `states` block"));
                    }
                }
                other => {
                    return Err(syn::Error::new(
                        field.span(),
                        format!("unknown chart field `{other}`"),
                    ));
                }
            }

            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            } else if input.peek(Token![;]) {
                input.parse::<Token![;]>()?;
            } else if !input.is_empty() {
                return Err(input.error("expected `,` between chart items"));
            }
        }

        let context = context.ok_or_else(|| missing_field("context"))?;
        let state = state.ok_or_else(|| missing_field("state"))?;
        let event = event.ok_or_else(|| missing_field("event"))?;
        let initial = initial.ok_or_else(|| missing_field("initial"))?;
        let states = states.ok_or_else(|| missing_field("states"))?;

        Ok(Self {
            context,
            state,
            event,
            initial,
            initial_action,
            states,
        })
    }
}

impl Parse for StateDecl {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let id: Expr = input.parse()?;
        input.parse::<Token![=>]>()?;

        let content;
        braced!(content in input);

        let mut entry = None;
        let mut exit = None;
        let mut defer = Vec::new();
        let mut transitions = Vec::new();

        while !content.is_empty() {
            let field: Ident = content.parse()?;
            match field.to_string().as_str() {
                "entry" => {
                    content.parse::<Token![:]>()?;
                    let value: Expr = content.parse()?;
                    if entry.replace(value).is_some() {
                        return Err(syn::Error::new(
                            field.span(),
                            "duplicate `entry` action for state",
                        ));
                    }
                }
                "exit" => {
                    content.parse::<Token![:]>()?;
                    let value: Expr = content.parse()?;
                    if exit.replace(value).is_some() {
                        return Err(syn::Error::new(
                            field.span(),
                            "duplicate `exit` action for state",
                        ));
                    }
                }
                "defer" => {
                    content.parse::<Token![:]>()?;
                    let value: Expr = content.parse()?;
                    defer.push(value);
                }
                "on" => transitions.push(parse_transition(&content)?),
                other => {
                    return Err(syn::Error::new(
                        field.span(),
                        format!("unknown state field `{other}`"),
                    ));
                }
            }

            let _: Option<Token![,]> = content.parse()?;
        }

        Ok(Self {
            id,
            entry,
            exit,
            defer,
            transitions,
        })
    }
}

fn parse_transition(input: ParseStream) -> syn::Result<TransitionDecl> {
    let key: Expr = input.parse()?;

    let guard = if input.peek(Token![if]) {
        input.parse::<Token![if]>()?;
        Some(input.parse::<Expr>()?)
    } else {
        None
    };

    input.parse::<Token![=>]>()?;
    let target = parse_target(input)?;

    let mut action = None;
    let mut on_error = None;

    if input.peek(token::Brace) {
        let content;
        braced!(content in input);
        while !content.is_empty() {
            let field: Ident = content.parse()?;
            match field.to_string().as_str() {
                "action" => {
                    content.parse::<Token![:]>()?;
                    let value: Expr = content.parse()?;
                    if action.replace(value).is_some() {
                        return Err(syn::Error::new(
                            field.span(),
                            "duplicate `action` for transition",
                        ));
                    }
                }
                "on_error" => {
                    content.parse::<Token![:]>()?;
                    let value: Expr = content.parse()?;
                    if on_error.replace(value).is_some() {
                        return Err(syn::Error::new(
                            field.span(),
                            "duplicate `on_error` for transition",
                        ));
                    }
                }
                other => {
                    return Err(syn::Error::new(
                        field.span(),
                        format!("unknown transition field `{other}`"),
                    ));
                }
            }
            let _: Option<Token![,]> = content.parse()?;
        }
    }

    Ok(TransitionDecl {
        key,
        guard,
        target,
        action,
        on_error,
    })
}

fn parse_target(input: ParseStream) -> syn::Result<Target> {
    if input.peek(Ident) {
        let fork = input.fork();
        let ident: Ident = fork.parse()?;
        if ident == "internal" && !fork.peek(Token![::]) {
            input.parse::<Ident>()?;
            return Ok(Target::Internal);
        }
    }
    let target: Expr = input.call(Expr::parse_without_eager_brace)?;
    Ok(Target::State(target))
}

fn missing_field(name: &str) -> syn::Error {
    syn::Error::new(
        Span::call_site(),
        format!("chart requires a `{name}` field"),
    )
}

fn token_key(expr: &Expr) -> String {
    expr.to_token_stream().to_string()
}

impl MachineInput {
    fn expand(&self) -> syn::Result<TokenStream2> {
        if self.states.is_empty() {
            return Err(syn::Error::new(
                Span::call_site(),
                "chart must declare at least one state",
            ));
        }

        let mut declared = HashSet::new();
        for state in &self.states {
            let key = token_key(&state.id);
            if !declared.insert(key.clone()) {
                return Err(syn::Error::new(
                    state.id.span(),
                    format!("state `{key}` is declared more than once"),
                ));
            }
        }

        let initial_key = token_key(&self.initial);
        if !declared.contains(&initial_key) {
            return Err(syn::Error::new(
                self.initial.span(),
                format!("initial state `{initial_key}` is not declared in this chart"),
            ));
        }

        for state in &self.states {
            for transition in &state.transitions {
                if let Target::State(target) = &transition.target {
                    let target_key = token_key(target);
                    if !declared.contains(&target_key) {
                        return Err(syn::Error::new(
                            target.span(),
                            format!(
                                "transition target `{target_key}` is not declared in this chart"
                            ),
                        ));
                    }
                }
            }
        }

        Ok(self.quote_model())
    }

    fn quote_model(&self) -> TokenStream2 {
        let context = &self.context;
        let state = &self.state;
        let event = &self.event;
        let initial = &self.initial;
        let initial_action = self
            .initial_action
            .as_ref()
            .map(|action| quote!(.initial_action(#action)));

        let states = self.states.iter().map(|decl| {
            let id = &decl.id;
            let mut body = Vec::new();

            if let Some(entry) = &decl.entry {
                body.push(quote!(s.entry(#entry);));
            }
            if let Some(exit) = &decl.exit {
                body.push(quote!(s.exit(#exit);));
            }
            for defer in &decl.defer {
                body.push(quote!(s.defer(#defer);));
            }
            for transition in &decl.transitions {
                let key = &transition.key;
                let guard = transition
                    .guard
                    .as_ref()
                    .map(|guard| quote!(.guard(#guard)));
                let action = transition
                    .action
                    .as_ref()
                    .map(|action| quote!(.action(#action)));
                let on_error = transition
                    .on_error
                    .as_ref()
                    .map(|on_error| quote!(.on_error(#on_error)));

                match &transition.target {
                    Target::State(target) => {
                        body.push(quote!(s.on(#key).to(#target) #guard #action #on_error;));
                    }
                    Target::Internal => {
                        body.push(quote!(s.on(#key).internal() #guard #action #on_error;));
                    }
                }
            }

            let configure = if body.is_empty() {
                quote!(|_| {})
            } else {
                quote!(|s| { #(#body)* })
            };

            quote!(.state(#id, #configure))
        });

        let core = core_path();
        quote! {
            #core::CompiledModel::<#context, #state, #event>::builder()
                .initial(#initial)
                #initial_action
                #(#states)*
                .build()
                .expect("statemachine! chart failed validation")
        }
    }
}
