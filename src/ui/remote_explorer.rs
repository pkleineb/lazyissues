use std::time::{Duration, Instant};

use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::{Color, Style},
    widgets::{Block, Borders, Clear, List, ListState},
    Frame,
};

use crate::{
    config::{self, git::get_git_remote_url_for_name},
    ui::{self, KeyInputOutcome, PanelElement},
};

/// Widget for selecting the remote we want to fetch data from in a repo
#[derive(Debug, Clone)]
pub struct RemoteExplorer {
    remote_mask: String,
    items: Vec<String>,
    should_refresh: bool,
    state: ListState,

    cursor_flicker_delay: Duration,
    last_cursor_flicker: Instant,
    cursor_rendered_last_flicker: bool,

    selected_remote: Option<String>,

    quit: bool,
}

impl RemoteExplorer {
    /// creates a new instance of `RemoteExplorer`.
    /// This might error if we can't readout the git repo
    pub fn new() -> Result<Self, git2::Error> {
        let mut explorer = Self {
            remote_mask: String::from(""),
            items: Vec::new(),
            should_refresh: false,
            state: ListState::default(),

            cursor_flicker_delay: Duration::from_millis(300),
            last_cursor_flicker: Instant::now(),
            cursor_rendered_last_flicker: false,

            selected_remote: None,

            quit: false,
        };
        explorer.update_items()?;
        Ok(explorer)
    }

    /// sets the items for the `RemoteExplorer` (name of remotes)
    fn update_items(&mut self) -> Result<(), git2::Error> {
        self.items = config::git::get_remote_names()?
            .into_iter()
            .filter(|remote_name| self.compare_entry_to_mask(remote_name))
            .collect();

        self.items.sort();
        self.state.select(Some(0));
        Ok(())
    }

    /// selects the next entry from all items of the `RemoteExplorer`, wrapping on the edges
    fn next_entry(&mut self) {
        let entry_index = match self.state.selected() {
            Some(index) => {
                if index >= self.items.len() - 1 {
                    0
                } else {
                    index.saturating_add(1)
                }
            }
            None => 0,
        };
        self.state.select(Some(entry_index));
    }

    /// selects the previous entry from all items of the `RemoteExplorer`, wrapping on the edges
    fn previous_entry(&mut self) {
        let entry_index = match self.state.selected() {
            Some(index) => {
                if index == 0 {
                    self.items.len().saturating_sub(1)
                } else {
                    index.saturating_sub(1)
                }
            }
            None => self.items.len().saturating_sub(1),
        };
        self.state.select(Some(entry_index));
    }

    /// filters entry if it contains the internal mask
    fn compare_entry_to_mask(&self, entry: &str) -> bool {
        if entry.contains(&self.remote_mask) {
            return true;
        }

        false
    }

    /// adds a character to the internal mask
    fn add_to_mask(&mut self, char: char) -> Result<(), Box<dyn std::error::Error>> {
        self.remote_mask += &char.to_string();
        self.update_items()?;
        Ok(())
    }

    /// removes the last character from the internal mask
    fn remove_from_mask(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if self.remote_mask.is_empty() {
            return Ok(());
        }

        self.remote_mask.remove(self.remote_mask.len() - 1);

        self.update_items()?;
        Ok(())
    }

    /// clears the internal mask
    fn clear_mask(&mut self) {
        self.remote_mask.clear();
    }

    /// returns the character that should be rendered at the place of the cursor
    fn render_cursor(&mut self) -> &str {
        let should_switch_mode =
            Instant::now() - self.last_cursor_flicker > self.cursor_flicker_delay;

        if should_switch_mode {
            self.cursor_rendered_last_flicker = !self.cursor_rendered_last_flicker;
            self.last_cursor_flicker = Instant::now();
        }

        if self.cursor_rendered_last_flicker {
            "_"
        } else {
            " "
        }
    }

    /// selects a remote sending that selection through the provided channel
    fn select_remote(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        match self.state.selected() {
            Some(index) => match self.items.get(index) {
                Some(selected_remote) => {
                    let remote_url = get_git_remote_url_for_name(selected_remote)?;

                    self.selected_remote = Some(remote_url);

                    Ok(())
                }
                None => Err("Selected index of remote is out of bounds.".into()),
            },
            None => Err("Tried to select remote while there was no selection.".into()),
        }
    }

    fn log_error(when: &str, error: Box<dyn std::error::Error>) {
        log::error!("RemoteExplorer: An error occurred while {when}.\n{error}");
    }

    pub fn get_selected_remote(&self) -> Option<&String> {
        self.selected_remote.as_ref()
    }
}

impl PanelElement for RemoteExplorer {
    fn handle_input(&mut self, key_event: KeyEvent) -> KeyInputOutcome {
        match key_event {
            KeyEvent {
                modifiers: KeyModifiers::NONE,
                ..
            } => match key_event.code {
                KeyCode::Tab => self.next_entry(),
                KeyCode::Enter => {
                    if let Err(error) = self.select_remote() {
                        Self::log_error("selecting remote", error);
                    }
                }
                KeyCode::Char(char) => {
                    if let Err(error) = self.add_to_mask(char) {
                        Self::log_error("adding character to mask", error);
                    }
                }
                KeyCode::Backspace => {
                    if let Err(error) = self.remove_from_mask() {
                        Self::log_error("removing character from mask", error);
                    }
                }
                KeyCode::Esc => self.quit = true,
                _ => (),
            },
            KeyEvent {
                modifiers: KeyModifiers::SHIFT,
                ..
            } => match key_event.code {
                KeyCode::BackTab => self.previous_entry(),
                KeyCode::Char(char) => {
                    if let Err(error) = self.add_to_mask(char) {
                        Self::log_error("adding character to mask", error);
                    }
                }
                _ => (),
            },
            _ => (),
        }

        KeyInputOutcome::Handled
    }

    fn render(&mut self, render_frame: &mut Frame, rect: Rect) {
        let remotes = self.items.clone();

        let floating_area = ui::layouts::create_floating_layout(20, 20, rect);
        render_frame.render_widget(Clear, floating_area);

        let display_rect = List::new(remotes)
            .highlight_style(Style::default().bg(Color::DarkGray))
            .block(
                Block::default()
                    .title(format!(
                        " Remotes: {}{} ",
                        self.remote_mask.to_owned(),
                        self.render_cursor()
                    ))
                    .borders(Borders::ALL),
            )
            .style(Style::default().fg(Color::White));

        render_frame.render_stateful_widget(display_rect, floating_area, &mut self.state);
    }

    fn tick(&mut self) {
        if self.should_refresh {
            if let Err(error) = self.update_items() {
                Self::log_error("updating items", Box::new(error));
            }
            self.should_refresh = false;
        }
    }

    fn set_should_refresh(&mut self, should_refresh: bool) {
        self.should_refresh = should_refresh;
    }

    fn wants_to_quit(&self) -> bool {
        self.quit
    }

    fn set_focus(&mut self, _: bool) -> bool {
        false
    }
}
