use std::{cmp::max, rc::Rc, sync::mpsc};

use graphql_client::GraphQLQuery;
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span, Text},
    widgets::{Clear, List, ListState},
    Frame,
};
use reqwest::Client;

use crate::{
    config::Config,
    graphql_requests::{github::types::DateTime, send_request, VariableStore},
    ui::{KeyInputOutcome, PanelElement, UiContext},
};

#[derive(Debug, Clone)]
pub struct ItemLabel {
    pub name: String,
    pub color: Color,
}

impl ItemLabel {
    pub fn render(&self, config: &Rc<Config>) -> (Span<'static>, usize) {
        let label_fmt = format!("[{}]", self.name);
        let label_length = label_fmt.len();
        let label_style = if let Some(color) = config.get_tag_color(&self.name) {
            color
        } else {
            self.color
        };

        (Span::styled(label_fmt, label_style), label_length)
    }
}

/// trait for items to be displayed in a `ListView`
pub trait ListItem: std::fmt::Debug {
    /// returns the title of that item
    fn get_title(&self) -> &str;
    /// returns the number of that item
    fn get_number(&self) -> i64;
    /// check whether or not the item is closed
    fn is_closed(&self) -> bool;
    /// returns the author login(username) of that item
    fn get_author_login(&self) -> Option<&str>;
    /// returns the timestamp of creation of that item
    fn get_created_at(&self) -> &DateTime;
    /// returns all labels of that item
    fn get_labels(&self) -> Vec<ItemLabel>;
}

/// trait for remote data to be used as a collection of `ListItem`s
pub trait ListCollection: std::fmt::Debug {
    type Query: GraphQLQuery;

    fn request(
        client: Client,
        variables: VariableStore,
    ) -> impl Future<Output = Result<reqwest::Response, Box<dyn std::error::Error + Send + Sync>>> + Send
    where
        Self: Sized;
    /// returns all items of the `ListCollection`
    fn get_items(&self) -> Vec<Box<dyn ListItem>>;

    /// returns the number of items in this collection
    fn len(&self) -> usize;
}

/// displays `ListItem`s
#[derive(Debug)]
pub struct ListView<T: ListCollection> {
    collection: T,
    state: ListState,

    context: UiContext,
    data_sender_cloner: mpsc::Sender<Option<T>>,
    data_receiver: mpsc::Receiver<Option<T>>,

    should_refresh: bool,
}

impl<T: ListCollection> ListView<T> {
    /// creates a new `ListView<T>` based on the ListCollection given
    pub fn new(collection: T, context: UiContext) -> Self {
        let (data_sender_cloner, data_receiver) = mpsc::channel();

        Self {
            collection,
            state: ListState::default(),

            context,
            data_sender_cloner,
            data_receiver,

            should_refresh: true,
        }
    }

    /// displays a singular item on it's assigned area
    fn display_item(&self, item: &dyn ListItem, area: Rect) -> Text<'static> {
        let title = self.generate_top_info_line(item);
        let lower_info = self.generate_bottom_info_line(item);

        let left_length = max(title.len(), lower_info.len()) + 2;
        let right_length = (area.width as usize).saturating_sub(left_length);

        let (upper_main_info, lower_main_info) =
            self.render_main_info(title, lower_info, item.is_closed(), left_length);
        let (mut upper_line, mut lower_line) = self.render_tags(item, right_length);

        upper_line.insert(0, upper_main_info);
        lower_line.insert(0, lower_main_info);

        let mut text = Text::default();
        text.push_line(Line::from(upper_line));
        text.push_line(Line::from(lower_line));

        text
    }

    /// generates the first line for generale info on an item
    fn generate_top_info_line(&self, item: &dyn ListItem) -> String {
        let status = if item.is_closed() { "✓" } else { "○" };
        let item_number = item.get_number();
        let item_title = item.get_title();

        format!("[{status}] #{item_number} - {item_title}")
    }

    /// generates the second line for more detailed info on an item
    fn generate_bottom_info_line(&self, item: &dyn ListItem) -> String {
        let created_at = item
            .get_created_at()
            .to_str(self.context.config.get_datetime_fmt());
        let author_name = item.get_author_login().unwrap_or("");

        format!("{author_name} @ {created_at}")
    }

    /// renders the main info chunk of an item
    fn render_main_info(
        &self,
        title: String,
        lower_info: String,
        is_closed: bool,
        length: usize,
    ) -> (Span<'static>, Span<'static>) {
        let status_style = if is_closed {
            Style::default().fg(Color::Red)
        } else {
            Style::default().fg(Color::Green)
        };

        (
            Span::styled(format!("{:<length$}", title), status_style),
            Span::styled(format!("{:<length$}", lower_info), Style::default()),
        )
    }

    /// renders tags on an item
    fn render_tags(
        &self,
        item: &dyn ListItem,
        width: usize,
    ) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
        let labels = item.get_labels();
        let mut top_spans = vec![];
        let mut bottom_spans = vec![];

        let mut top_full = false;
        let mut used_size = 0usize;

        for label in labels {
            let (label, label_length) = label.render(&self.context.config);

            if used_size + label_length <= width && !top_full {
                top_spans.push(label);
                top_spans.push(Span::raw(" "));

                used_size = used_size.saturating_add(label_length + 1);
            } else {
                top_full = true;
                bottom_spans.push(label);
                bottom_spans.push(Span::raw(" "));
            }
        }

        (top_spans, bottom_spans)
    }

    /// selects the next entry from all items of the `RemoteExplorer`, wrapping on the edges
    fn next_entry(&mut self) {
        let entry_index = match self.state.selected() {
            Some(index) => {
                if index >= self.collection.len() - 1 {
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
                    self.collection.len().saturating_sub(1)
                } else {
                    index.saturating_sub(1)
                }
            }
            None => self.collection.len().saturating_sub(1),
        };
        self.state.select(Some(entry_index));
    }
}

impl<T: ListCollection + Send + 'static> ListView<T>
where
    Option<T>: From<<<T as ListCollection>::Query as GraphQLQuery>::ResponseData>,
{
    fn fetch_data(&mut self) {
        let Some(access_token) = self.context.config.github_token.clone() else {
            log::warn!("Github token not set.");
            return;
        };

        let Some(active_remote) = self
            .context
            .state
            .borrow()
            .get_repository_data(&self.context.repo_root)
            .clone()
        else {
            log::warn!("No active remote set for repository.");
            return;
        };

        let sender = self.data_sender_cloner.clone();

        self.context.runtime_handle.spawn(async move {
            if let Err(error) = sender.send(
                send_request::<T, T::Query, _, _>(access_token, active_remote, T::request)
                    .await
                    .ok()
                    .flatten(),
            ) {
                log::error!("ListView: Sender couldn't send data over channel.\n{error}");
            }
        });
    }
}

impl<T: ListCollection + Send + 'static> PanelElement for ListView<T>
where
    Option<T>: From<<<T as ListCollection>::Query as GraphQLQuery>::ResponseData>,
{
    fn handle_input(&mut self, key_event: KeyEvent) -> KeyInputOutcome {
        match key_event {
            KeyEvent {
                modifiers: KeyModifiers::NONE,
                ..
            } => match key_event.code {
                KeyCode::Char('j') => {
                    self.next_entry();
                    KeyInputOutcome::Handled
                }
                KeyCode::Char('k') => {
                    self.previous_entry();
                    KeyInputOutcome::Handled
                }
                _ => KeyInputOutcome::Ignored,
            },
            _ => KeyInputOutcome::Ignored,
        }
    }

    fn tick(&mut self) {
        if self.should_refresh {
            self.fetch_data();
            self.should_refresh = false;
        }

        if let Ok(data) = self.data_receiver.try_recv() {
            match data {
                Some(value) => {
                    let num_items = value.len();
                    self.collection = value;
                    match self.state.selected() {
                        _ if num_items == 0 => *self.state.selected_mut() = None,
                        Some(index) if index > num_items - 1 => {
                            *self.state.selected_mut() = Some(num_items - 1)
                        }
                        None => *self.state.selected_mut() = Some(0),
                        _ => (),
                    }
                }
                None => (), // implement error management
            }
        }
        // implement error management
    }

    fn render(&mut self, render_frame: &mut Frame, rect: Rect) {
        render_frame.render_widget(Clear, rect);

        let items = self.collection.get_items();

        if items.is_empty() {
            return;
        }

        let list = List::new(
            items
                .iter()
                .map(|item| self.display_item(item.as_ref(), rect)),
        )
        .highlight_style(Style::default().bg(Color::Rgb(120, 120, 120)));

        render_frame.render_stateful_widget(list, rect, &mut self.state);
    }

    fn set_should_refresh(&mut self, should_refresh: bool) {
        self.should_refresh = should_refresh;
    }

    // since this panel should never close we always return false
    fn wants_to_quit(&self) -> bool {
        false
    }

    fn set_focus(&mut self, _: bool) -> bool {
        false
    }
}
