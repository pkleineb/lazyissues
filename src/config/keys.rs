use std::{collections::HashMap, str::FromStr};

use indexset::BTreeMap;
use kdl::KdlNode;
use miette::{Diagnostic, NamedSource, SourceSpan};
use proc_display::Display;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use thiserror::Error;

use crate::{get_entries_as_string_vec, get_first_entry_as_string};

const BIND_KEY: &str = "bind";

#[derive(Debug, Clone, Display)]
pub enum KeyConfigWarningKind {
    /// Parsing KeyAction was malformed and written as Action(... so closing ')' is missing
    #[display("{self.name} error: missing \")\" in action: \"{action}\"")]
    KeyActionArgumentMalformed { action: String },
    /// A KeyAction was read that takes no arguments
    #[display("{self.name} error: action \"{action}\" takes no arguments")]
    KeyActionTakesNoArguments { action: String },
    /// A KeyAction was read that takes no arguments
    #[display("{self.name} error: action \"{action}\" takes arguments but none supplied")]
    KeyActionTakesArguments { action: String },
    #[display(
        "{self.name} error: action \"{action}\" can't parse argument at index: {argument_num}.\n{parsing_error}"
    )]
    KeyActionArgumentIncorrectType {
        action: String,
        argument_num: usize,
        parsing_error: String,
    },
    #[display("{self.name} error: action: \"{action}\" got too few arguments. Needed: {num_needed_arguments}, Supplied: {num_arguments_supplied}")]
    KeyActionMissesArguments {
        action: String,
        num_arguments_supplied: usize,
        num_needed_arguments: usize,
    },
    #[display("{self.name} error: action: \"{action}\" got too many arguments. Needed: {num_needed_arguments}, Supplied: {num_arguments_supplied}")]
    KeyActionGotTooManyArguments {
        action: String,
        num_arguments_supplied: usize,
        num_needed_arguments: usize,
    },
    #[display(
        "{self.name} error: couldn't parse key: \"{key_specification}\" because of:\n{error}"
    )]
    KeyParsing {
        key_specification: String,
        error: String,
    },
    #[display("{self.name} error: no key combination supplied for instruction")]
    KeyCombinationMissing,
    #[display("{self.name} error: instruction \"{instruction_name}\" is not a valid config instruction.\nValid instructions are:\n - bind")]
    InvalidKeyInstruction { instruction_name: String },
}

#[derive(Error, Debug, Diagnostic)]
#[error("{kind}")]
struct KeyConfigError {
    #[source_code]
    src: NamedSource<String>,

    #[label("here")]
    error_location: Option<SourceSpan>,

    kind: KeyConfigWarningKind,
}

pub trait KeyAction: Clone + Send + Sync + Into<String> + 'static {
    const COMPONENT: &'static str;

    fn parse(name: &str, arguments: Vec<String>) -> Result<Self, KeyConfigWarningKind>;
    fn defaults() -> &'static [(Vec<KeyEvent>, Self)];
}

pub fn parse_key_code(raw: &str, shift: bool) -> Result<KeyCode, KeyConfigWarningKind> {
    let code = match raw {
        char if char.len() == 1 => {
            let mut char = char.chars().next().unwrap();
            if shift {
                char = char.to_ascii_uppercase();
            }
            KeyCode::Char(char)
        }
        "esc" => KeyCode::Esc,
        "enter" => KeyCode::Enter,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "backtab" => KeyCode::BackTab,
        "backspace" => KeyCode::Backspace,
        "del" => KeyCode::Delete,
        "delete" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "ins" => KeyCode::Insert,
        "space" => KeyCode::Char(' '),
        "hyphen" => KeyCode::Char('-'),
        "minus" => KeyCode::Char('-'),
        "tab" => KeyCode::Tab,
        _ => raw
            .strip_prefix('f')
            .and_then(|number| number.parse().ok())
            .map(KeyCode::F)
            .ok_or_else(|| KeyConfigWarningKind::KeyParsing {
                key_specification: raw.to_string(),
                error: "Key specification is not recognised as parseable".to_string(),
            })?,
    };

    Ok(code)
}

fn parse_key_event(raw: &str) -> Result<KeyEvent, KeyConfigWarningKind> {
    let mut modifiers = KeyModifiers::empty();
    let raw = raw.to_ascii_lowercase();
    let mut raw: &str = raw.as_ref();
    loop {
        if let Some(end) = raw.strip_prefix("ctrl-") {
            raw = end;
            modifiers.insert(KeyModifiers::CONTROL);
        } else if let Some(end) = raw.strip_prefix("cmd-") {
            raw = end;
            modifiers.insert(KeyModifiers::SUPER);
        } else if let Some(end) = raw.strip_prefix("alt-") {
            raw = end;
            modifiers.insert(KeyModifiers::ALT);
        } else if let Some(end) = raw.strip_prefix("shift-") {
            raw = end;
            modifiers.insert(KeyModifiers::SHIFT);
        } else {
            break;
        }
    }

    let code = parse_key_code(raw, modifiers.contains(KeyModifiers::SHIFT))?;
    if code == KeyCode::BackTab {
        modifiers.insert(KeyModifiers::SHIFT);
    }

    Ok(KeyEvent {
        code,
        modifiers,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    })
}

fn parse_key_sequence(keys: &str) -> Result<Vec<KeyEvent>, Vec<KeyConfigWarningKind>> {
    let mut sequence: Vec<KeyEvent> = vec![];
    let mut errors = vec![];

    for key in keys.split_whitespace() {
        match parse_key_event(key) {
            Ok(key) => sequence.push(key),
            Err(error) => errors.push(error),
        }
    }

    if errors.is_empty() {
        Ok(sequence)
    } else {
        Err(errors)
    }
}

fn parse_action<A: KeyAction>(
    action_node: &KdlNode,
    src: NamedSource<String>,
) -> Result<A, KeyConfigError> {
    let action = action_node.name().to_string().as_str();
    let arguments = get_entries_as_string_vec!(action_node);

    A::parse(action, arguments).map_err(|error| KeyConfigError {
        src: src.clone(),
        error_location: Some((action_node.span().offset(), action_node.span().len()).into()),
        kind: error,
    })
}

#[doc(hidden)]
pub fn no_argument<A: KeyAction>(
    value: A,
    arguments: Option<&str>,
) -> Result<A, KeyConfigWarningKind> {
    match arguments {
        None => Ok(value),
        Some(_) => Err(KeyConfigWarningKind::KeyActionTakesNoArguments {
            action: value.into(),
        }),
    }
}

macro_rules! parse_arguments {
    ($fn_name:ident<$($T:ident),+ $(,)?>) => {
        #[doc(hidden)]
        pub fn $fn_name<A, $($T),+>(
            value: A,
            arguments: Option<&str>,
        ) -> Result<($($T,)+), KeyConfigWarningKind>
        where
            A: KeyAction,
            $($T: FromStr),+,
            $($T::Err: std::fmt::Display),+
        {
            let Some(arguments) = arguments else {
                return Err(KeyConfigWarningKind::KeyActionTakesNoArguments {
                    action: value.into(),
                });
            };

            let num_needed_arguments = [$(stringify!($T)),+].len();
            let num_arguments_supplied = arguments.split(',').count();
            let mut arguments = arguments.split(',').map(str::trim).enumerate();

            let parsed = ($(
                match arguments.next() {
                    Some((argument_num, argument)) => match argument.parse::<$T>() {
                        Ok(parsed_argument) => parsed_argument,
                        Err(error) => {
                            return Err(KeyConfigWarningKind::KeyActionArgumentIncorrectType {
                                action: value.into(),
                                argument_num,
                                parsing_error: error.to_string(),
                            })
                        }
                    },
                    None => {
                        return Err(KeyConfigWarningKind::KeyActionMissesArguments {
                            action: value.into(),
                            num_arguments_supplied,
                            num_needed_arguments,
                        })
                    }
                },
            )+);

            if arguments.next().is_some() {
                return Err(KeyConfigWarningKind::KeyActionGotTooManyArguments { action: value.into(),
                    num_arguments_supplied,
                    num_needed_arguments,
                });
            }

            Ok(parsed)
        }
    };
}

parse_arguments!(parse_one_argument<T>);
parse_arguments!(parse_two_argument<T, B>);

pub struct Bindings<A> {
    map: HashMap<Vec<KeyEvent>, A>,
}

impl<A: KeyAction> Bindings<A> {
    fn build(
        keys_config: HashMap<String, &KdlNode>,
        errors: &mut Vec<KeyConfigError>,
        src: NamedSource<String>,
    ) -> Self {
        let this_section = A::COMPONENT;
        let mut bindings = Self {
            map: HashMap::from_iter(A::defaults().into_iter().cloned()),
        };

        let Some(component_node) = keys_config.get(this_section) else {
            return bindings;
        };

        for child in component_node.iter_children() {
            match child.name().to_string().as_str() {
                BIND_KEY => bindings.bind_key(child, errors, src.clone()),
                name => errors.push(KeyConfigError {
                    src: src.clone(),
                    error_location: Some((child.span().offset(), child.span().len()).into()),
                    kind: KeyConfigWarningKind::InvalidKeyInstruction {
                        instruction_name: name.to_string(),
                    },
                }),
            }
        }

        bindings
    }

    fn bind_key(
        &mut self,
        bind_node: &KdlNode,
        errors: &mut Vec<KeyConfigError>,
        src: NamedSource<String>,
    ) {
        let Some(keys) = get_first_entry_as_string!(bind_node).map(parse_key_sequence) else {
            errors.push(KeyConfigError {
                src: src.clone(),
                error_location: Some((bind_node.span().offset(), bind_node.span().len()).into()),
                kind: KeyConfigWarningKind::KeyCombinationMissing,
            });
            return;
        };

        let keys = match keys {
            Ok(keys) => keys,
            Err(key_errors) => {
                for error in key_errors {
                    errors.push(KeyConfigError {
                        src: src.clone(),
                        error_location: Some(
                            (bind_node.span().offset(), bind_node.span().len()).into(),
                        ),
                        kind: error,
                    });
                }
                return;
            }
        };

        let mut actions = vec![];
        for action_node in bind_node.iter_children() {}
    }
}
