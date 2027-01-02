use std::{cell::RefCell, collections::HashMap, fmt::Debug, path::PathBuf, rc::Rc};

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Offset, Rect},
    style::{Color, Style},
    widgets::{Block, Clear, Tabs},
};
use tokio::runtime::Handle;

use crate::{
    config::{Config, State, git::get_git_repo_root},
    graphql_requests::github::{issues_query, projects_query, pull_requests_query},
    ui::{list_view::ListView, remote_explorer::RemoteExplorer},
};

pub mod detail_view;
pub mod layouts;
pub mod list_view;
pub mod remote_explorer;
pub mod ui_stack;

/// trait for handling widget interactions
pub trait PanelElement: Debug {
    /// passes input to the `PanelElement`
    /// returns `true` if event was handled and no further event should be handled else false
    fn handle_input(&mut self, key_event: KeyEvent) -> KeyInputOutcome;
    /// renders the `PanelElement`
    fn render(&mut self, render_frame: &mut Frame, rect: Rect);
    /// ticks the `PanelElement` making room for for example fetching or receiving data
    fn tick(&mut self);
    /// updates the panel element with new data
    /// returns true if the update was successful otherwise false
    fn set_should_refresh(&mut self, should_refresh: bool);
    /// returns true if the panel wants to close. The caller should determine if closing the widget
    /// is enough
    fn wants_to_quit(&self) -> bool;
    /// tells the `PanelElement` that it has focus.
    /// returns true if the panel actually has focus
    fn set_focus(&mut self, state: bool) -> bool;
}

/// enum used to select the currently active menuitem so we can highlight it
#[derive(Debug, Clone, Copy, Default, Hash, PartialEq, Eq)]
pub enum MenuItem {
    #[default]
    Issues,
    PullRequests,
    Projects,
}

impl MenuItem {
    /// returns the main menu points as `&str` in an array
    /// ```no_run
    /// ["Issues", "Pull requests", "Projects"]
    /// ```
    fn main_menu_points_str() -> [&'static str; 3] {
        ["Issues", "Pull requests", "Projects"]
    }

    fn to_menu_position(&self) -> usize {
        match self {
            Self::Issues => 0,
            Self::PullRequests => 1,
            Self::Projects => 2,
        }
    }

    /// returns the main menu points as `MenuItem` in an array
    /// ```no_run
    /// [MenuItem::Issues, MenuItem::PullRequests, MenuItem::Projects]
    /// ```
    fn default_menu() -> Vec<MenuItem> {
        vec![MenuItem::Issues, MenuItem::PullRequests, MenuItem::Projects]
    }

    fn next_menu_item(&mut self) {
        *self = match self {
            Self::Issues => Self::PullRequests,
            Self::PullRequests => Self::Projects,
            Self::Projects => Self::Issues,
        }
    }

    fn previous_menu_item(&mut self) {
        *self = match self {
            Self::Issues => Self::Projects,
            Self::Projects => Self::PullRequests,
            Self::PullRequests => Self::Issues,
        }
    }

    fn create_view(&self, context: UiContext) -> Box<dyn PanelElement> {
        match self {
            Self::Issues => Box::new(ListView::new(
                issues_query::IssuesQueryRepository {
                    issues: issues_query::IssuesQueryRepositoryIssues { nodes: None },
                },
                context,
            )),
            Self::PullRequests => Box::new(ListView::new(
                pull_requests_query::PullRequestsQueryRepository {
                    pull_requests: pull_requests_query::PullRequestsQueryRepositoryPullRequests {
                        nodes: None,
                    },
                },
                context,
            )),
            Self::Projects => Box::new(ListView::new(
                projects_query::ProjectsQueryRepository {
                    projects_v2: projects_query::ProjectsQueryRepositoryProjectsV2 { nodes: None },
                },
                context,
            )),
        }
    }
}

#[derive(Debug)]
pub struct UiContext {
    pub config: Rc<Config>,
    pub state: Rc<RefCell<State>>,
    pub repo_root: PathBuf,
    pub runtime_handle: Handle,
}

impl UiContext {
    pub fn new(config: Config, runtime_handle: Handle) -> Result<Self, git2::Error> {
        let state = match State::read() {
            Ok(state) => Rc::new(RefCell::new(state)),
            Err(error) => {
                log::error!("Error {error} occurred while fetching state. Using default state",);
                Rc::new(RefCell::new(State::default()))
            }
        };

        let repo_root = get_git_repo_root()?;

        Ok(Self {
            config: Rc::new(config),
            state,
            repo_root,
            runtime_handle,
        })
    }

    pub fn clone(other: &Self) -> Self {
        Self {
            config: Rc::clone(&other.config),
            state: Rc::clone(&other.state),
            repo_root: other.repo_root.clone(),
            runtime_handle: other.runtime_handle.clone(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
pub enum KeyInputOutcome {
    Handled,
    /// Start of a longer sequence: wait for more keys.
    Pending,
    #[default]
    Ignored,
}

impl KeyInputOutcome {
    pub fn or_else(self, next: impl FnOnce() -> Self) -> Self {
        if self == Self::Ignored { next() } else { self }
    }
}

/// main widget which manages all other widgets
#[derive(Debug)]
pub struct Ui {
    active_menu_item: MenuItem,
    menu_items: HashMap<MenuItem, Option<Box<dyn PanelElement>>>,

    context: UiContext,

    remote_explorer: Option<RemoteExplorer>,

    quit: bool,
}

impl Ui {
    /// creates a new `Ui`.
    /// This might Error when it can't readout the git repo one is currently in
    pub fn new(config: Config, runtime_handle: Handle) -> Result<Self, git2::Error> {
        let mut ui = Self {
            active_menu_item: MenuItem::default(),
            menu_items: HashMap::from_iter(
                MenuItem::default_menu()
                    .into_iter()
                    .map(|item| (item, None)),
            ),
            context: UiContext::new(config, runtime_handle)?,
            remote_explorer: None,
            quit: false,
        };

        if ui
            .context
            .state
            .borrow()
            .get_repository_data(&ui.context.repo_root)
            .is_none()
        {
            ui.open_remote_explorer()?;
        }

        Ok(ui)
    }

    fn open_remote_explorer(&mut self) -> Result<(), git2::Error> {
        self.remote_explorer = Some(RemoteExplorer::new()?);
        Ok(())
    }

    fn initialise_and_modify_active_menu_item<T>(
        &mut self,
        mut modify_fn: impl FnMut(&mut Box<dyn PanelElement>) -> T,
    ) -> Option<T> {
        if let Some(active_item) = self.menu_items.get_mut(&self.active_menu_item) {
            if active_item.is_none() {
                *active_item = Some(
                    self.active_menu_item
                        .create_view(UiContext::clone(&self.context)),
                );
            }

            let active_item = active_item.as_mut().expect("If view for active menu item was none it should have been initialised in the code above so now it has to be Some");

            return Some(modify_fn(active_item));
        };

        None
    }
}

impl PanelElement for Ui {
    fn handle_input(&mut self, key_event: KeyEvent) -> KeyInputOutcome {
        self.remote_explorer
            .as_mut()
            .map(|remote_explorer| remote_explorer.handle_input(key_event))
            .unwrap_or_default()
            .or_else(|| {
                self.menu_items
                    .get_mut(&self.active_menu_item)
                    .and_then(|item| item.as_mut())
                    .map(|item| item.handle_input(key_event))
                    .unwrap_or_default()
            })
            .or_else(|| {
                match key_event {
                    KeyEvent {
                        modifiers: KeyModifiers::NONE,
                        ..
                    } => match key_event.code {
                        KeyCode::Char('q') => self.quit = true,
                        KeyCode::Tab => self.active_menu_item.next_menu_item(),
                        _ => {
                            return KeyInputOutcome::Ignored;
                        },
                    },
                    KeyEvent {
                        modifiers: KeyModifiers::SHIFT,
                        ..
                    } => match key_event.code {
                        KeyCode::BackTab => self.active_menu_item.previous_menu_item(),
                        KeyCode::Char('I') => self.active_menu_item = MenuItem::Issues,
                        KeyCode::Char('P') => self.active_menu_item = MenuItem::PullRequests,
                        KeyCode::Char('R') => self.active_menu_item = MenuItem::Projects,
                        _ => {
                            return KeyInputOutcome::Ignored;
                        },
                    },
                    KeyEvent {
                        modifiers: KeyModifiers::CONTROL,
                        ..
                    } => {
                        if let KeyCode::Char('n') = key_event.code {
                            if let Err(error) = self.open_remote_explorer() {
                                log::error!("{} occurred while opening remote explorer!", error);
                            }
                        }
                    }
                    _ => {
                        return KeyInputOutcome::Ignored;
                    }
                };
                KeyInputOutcome::Handled
            })
    }

    fn render(&mut self, render_frame: &mut Frame, rect: Rect) {
        render_frame.render_widget(Clear, rect);

        let tabs = Tabs::new(MenuItem::main_menu_points_str())
            .highlight_style(Style::default().fg(Color::LightGreen))
            .select(self.active_menu_item.to_menu_position())
            .divider("-")
            .padding("[", "]");

        let border = Block::bordered();

        self.initialise_and_modify_active_menu_item(|active_item| {
            let content_rect = border.inner(rect);
            active_item.render(render_frame, content_rect);
        });

        render_frame.render_widget(border, rect);
        render_frame.render_widget(tabs, rect.offset(Offset { x: 1, y: 0 }));

        if let Some(remote_explorer) = self.remote_explorer.as_mut() {
            remote_explorer.render(render_frame, rect);
        }

        /*
        let horizontal_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(vec![Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(rect);

        let menu_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![
                Constraint::Percentage(34), // Issues
                Constraint::Percentage(33), // PullRequests
                Constraint::Percentage(33), // Projects
            ])
            .split(horizontal_chunks[0]);

        let mut inner_menu_chunks: Vec<Rect> = vec![];

        let menu_items = MenuItem::to_main_menu_points();
        for (item, chunk) in menu_items.iter().zip(menu_chunks.iter()) {
            let is_highlighted = *item == self.active_menu_item;
            let inner_chunk = Self::display_menu_item(item, render_frame, *chunk, is_highlighted);
            inner_menu_chunks.push(inner_chunk);
        }

        let detail_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![Constraint::Percentage(80), Constraint::Percentage(20)])
            .split(horizontal_chunks[1]);

        let mut inner_detail_chunks: Vec<Rect> = vec![];
        for chunk in detail_chunks.iter() {
            let block = Block::default().borders(Borders::ALL);

            let block_inner = block.inner(*chunk);

            render_frame.render_widget(block, *chunk);
            inner_detail_chunks.push(block_inner);
        }

        let panel_layout = HashMap::from([
            (ISSUES_VIEW_NAME, inner_menu_chunks[ISSUES_LAYOUT_POSITION]), // Issues
            (
                PULL_REQUESTS_VIEW_NAME,
                inner_menu_chunks[PULL_REQUESTS_LAYOUT_POSITION],
            ), // Pull Requests
            (
                PROJECTS_VIEW_NAME,
                inner_menu_chunks[PROJECTS_LAYOUT_POSITION],
            ), // Projects
            (REMOTE_EXPLORER_NAME, rect),
            (
                DETAIL_VIEW_NAME,
                inner_detail_chunks[DETAIL_LAYOUT_POSITION],
            ), // Detail view
            ("", inner_detail_chunks[STATUS_LAYOUT_POSITION]),
        ]);

        for (panel, name) in self.ui_stack.iter() {
            panel.render(render_frame, panel_layout[name.as_str()]);
        }
        */
    }

    fn tick(&mut self) {
        let mut should_refresh = false;
        if let Some(remote_explorer) = self.remote_explorer.as_mut() {
            remote_explorer.tick();

            let active_remote = self
                .context
                .state
                .borrow()
                .get_repository_data(&self.context.repo_root);
            if let Some(selected_remote) = remote_explorer.get_selected_remote()
                && (active_remote.is_none()
                    || active_remote
                        .as_ref()
                        .is_some_and(|active_remote| active_remote != selected_remote))
            {
                if let Err(error) = self
                    .context
                    .state
                    .borrow_mut()
                    .set_repository_data(self.context.repo_root.clone(), selected_remote.clone())
                {
                    log::error!(
                        "Remote Explorer: Couldn't persistently set active repo remote. Because of:\n{error}"
                    );
                }
                should_refresh = true;
            }

            if remote_explorer.wants_to_quit() {
                self.remote_explorer = None;
            }
        }

        if should_refresh {
            for menu_item in self.menu_items.values_mut() {
                if let Some(menu_item) = menu_item {
                    menu_item.set_should_refresh(true);
                }
            }
        }

        self.initialise_and_modify_active_menu_item(|active_item| {
            active_item.tick();
        });
    }

    fn set_should_refresh(&mut self, _: bool) {}

    fn wants_to_quit(&self) -> bool {
        self.quit
    }

    fn set_focus(&mut self, _: bool) -> bool {
        false
    }
}
