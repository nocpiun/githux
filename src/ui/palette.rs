//! Local commands and category-scoped GitHub search from the title bar.
//!
//! Keys are handled by a keystroke interceptor the shell registers while the palette is open
//! (`Shell::open_palette`). That runs before key bindings are matched, which matters for two
//! reasons: the query field's own `Enter` binding emits a submit action and stops the event, so a
//! bubble-phase card listener never sees it; and an input-method composition must be able to claim
//! `Enter` for its candidate list. The interceptor therefore refuses `Enter` while the query field
//! reports a marked (composing) range through GPUI's public `EntityInputHandler` interface.

use std::rc::Rc;

use ely_core::{
    buttons::Button,
    forms::TextInput,
    motion::Spinner,
    primitives::{Backdrop, FocusScope, Icon, IconName},
    theme::{ActiveTheme, ControlSize, Elevation, IconSize, Radius, TextSize},
};
use gpui::{
    AnyElement, App, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, ScrollHandle, StatefulInteractiveElement, Styled, Window, div, prelude::*,
    px,
};

use crate::app::accounts::AccountServices;
use crate::domain::repository::RepositoryLocator;
use crate::domain::{AccountSummary, RepoSummary};
use crate::github::search::{Category, Target, repository_locator};
use crate::workspace::Route;

use super::scroll;

mod search;

pub(super) type Run = Rc<dyn Fn(&mut Window, &mut App) + 'static>;
pub(super) type Move = Rc<dyn Fn(isize, &mut Window, &mut App) + 'static>;
pub(super) type Pick = Rc<dyn Fn(usize, &Action, &mut Window, &mut App) + 'static>;
pub(super) type SelectCategory = Rc<dyn Fn(Option<Category>, &mut Window, &mut App) + 'static>;
type Hover = Rc<dyn Fn(bool, &mut App)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Local(String),
    Open(Target),
}

pub(super) enum Destination {
    Native(Route),
    Browser(reqwest::Url),
}

pub(super) fn destination(target: Target, account: Option<&AccountSummary>) -> Destination {
    let repo_route = |repo: &RepositoryLocator| (repo.owner().to_owned(), repo.name().to_owned());
    let route = match target {
        Target::Repository(repo) => {
            let (namespace, name) = repo_route(&repo);
            Route::Repository { namespace, name }
        }
        Target::User(login) => Route::profile(login, account),
        Target::Issue(repo, number) => {
            let (namespace, name) = repo_route(&repo);
            Route::Issue {
                namespace,
                name,
                number,
            }
        }
        Target::PullRequest(repo, number) => {
            let (namespace, name) = repo_route(&repo);
            Route::PullRequest {
                namespace,
                name,
                number,
            }
        }
        Target::Organization(url) | Target::Code(url) | Target::Commit(url) => {
            return Destination::Browser(url);
        }
    };
    Destination::Native(route)
}

fn category_label(category: Category) -> &'static str {
    match category {
        Category::Repositories => "Repositories",
        Category::People => "Users & orgs",
        Category::Issues => "Issues",
        Category::PullRequests => "Pull requests",
        Category::Code => "Code",
        Category::Commits => "Commits",
    }
}

/// One palette result.
#[derive(Clone)]
pub(super) struct Command {
    pub action: Action,
    pub label: String,
    pub group: &'static str,
    pub icon: IconName,
}

impl Command {
    fn local_value(&self) -> &str {
        match &self.action {
            Action::Local(value) => value,
            _ => "",
        }
    }
}

/// One Issue or pull-request session that is already open in the current account's workspace, as
/// the palette offers it to switch back to. `known_title` is the title the page has already read;
/// the palette reuses it as match text and display detail.
#[derive(Clone)]
pub(super) struct OpenTab {
    pub route: Route,
    pub known_title: Option<String>,
}

/// The value that makes a palette row target an already-open session rather than open a new tab.
/// The kind, repository and number are all encoded so the same number in another repository or as
/// another item kind stays a distinct target.
pub(super) fn open_value(route: &Route) -> Option<String> {
    match route {
        Route::Issue {
            namespace,
            name,
            number,
        } => Some(format!("open:issue:{namespace}/{name}#{number}")),
        Route::PullRequest {
            namespace,
            name,
            number,
        } => Some(format!("open:pull-request:{namespace}/{name}#{number}")),
        _ => None,
    }
}

/// Resolves an `open:` command value back to its route. Unknown or malformed values are ignored
/// rather than guessed, so the palette can never invent a target.
pub(super) fn open_route(value: &str) -> Option<Route> {
    let (kind, target) = value.strip_prefix("open:")?.split_once(':')?;
    let (repository, number) = target.rsplit_once('#')?;
    let number = number.parse().ok()?;
    let (namespace, name) = repository.split_once('/')?;
    if namespace.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    let (namespace, name) = (namespace.to_string(), name.to_string());
    match kind {
        "issue" => Some(Route::Issue {
            namespace,
            name,
            number,
        }),
        "pull-request" => Some(Route::PullRequest {
            namespace,
            name,
            number,
        }),
        _ => None,
    }
}

/// An open Issue/pull-request row's visible text: the item number first, so a narrow row never
/// loses it, then the repository and finally the known title when there is one.
fn open_label(
    route: &Route,
    known_title: Option<&str>,
) -> Option<(String, &'static str, IconName)> {
    let (kind, group, number, namespace, name, icon) = match route {
        Route::Issue {
            namespace,
            name,
            number,
        } => (
            "Issue",
            "Open issues",
            *number,
            namespace,
            name,
            IconName::CircleDot,
        ),
        Route::PullRequest {
            namespace,
            name,
            number,
        } => (
            "Pull request",
            "Open pull requests",
            *number,
            namespace,
            name,
            IconName::GitPullRequest,
        ),
        _ => return None,
    };
    let mut label = format!("{kind} #{number} {namespace}/{name}");
    if let Some(title) = known_title.map(str::trim).filter(|title| !title.is_empty()) {
        label.push_str(" · ");
        label.push_str(title);
    }
    Some((label, group, icon))
}

/// Local rows for the current shell, workspace and account repository list.
pub(super) fn commands(repositories: &[RepoSummary], open: &[OpenTab]) -> Vec<Command> {
    let pages = [
        ("nav:home", "Go to Home", IconName::House),
        ("nav:settings", "Go to Settings", IconName::Settings),
        ("nav:profile", "Go to Profile", IconName::User),
        ("nav:notifications", "Go to Notifications", IconName::Bell),
        ("nav:issues", "Go to Issues", IconName::CircleDot),
        (
            "nav:pull-requests",
            "Go to Pull requests",
            IconName::GitPullRequest,
        ),
    ];
    let mut all: Vec<Command> = pages
        .into_iter()
        .map(|(value, label, icon)| Command {
            action: Action::Local(value.to_string()),
            label: label.to_string(),
            group: "Pages",
            icon,
        })
        .collect();
    // One row per open session. The workspace already keeps one session per resource, and the
    // value repeats that identity, so a repeated or malformed entry can never claim another tab.
    let mut seen: Vec<String> = Vec::new();
    for tab in open {
        let Some(value) = open_value(&tab.route) else {
            continue;
        };
        if seen.contains(&value) {
            continue;
        }
        let Some((label, group, icon)) = open_label(&tab.route, tab.known_title.as_deref()) else {
            continue;
        };
        seen.push(value.clone());
        all.push(Command {
            action: Action::Local(value),
            label,
            group,
            icon,
        });
    }
    all.extend(repositories.iter().map(|repo| Command {
        action: Action::Local(format!("repo:{}", repo.full_name)),
        label: repo.full_name.clone(),
        group: "Repositories",
        icon: IconName::Folder,
    }));
    all
}

/// Case-insensitive subsequence score: earlier, tighter matches rank higher; `None` when the query
/// does not fit at all. An empty query fits everything with score 0.
fn score(query: &str, text: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let mut score = 0;
    let mut from = 0;
    let mut previous: Option<usize> = None;
    for needle in query.chars().flat_map(char::to_lowercase) {
        if needle.is_whitespace() {
            continue;
        }
        let found = hay[from..].iter().position(|ch| *ch == needle)?;
        let at = from + found;
        // A match at a word start, and a match that continues the previous one, score higher;
        // distance between consecutive matches costs.
        let word_start = at == 0 || hay[at - 1] == ' ' || hay[at - 1] == '/' || hay[at - 1] == '-';
        score += if word_start { 10 } else { 4 };
        if let Some(previous) = previous {
            let gap = at.saturating_sub(previous + 1) as i32;
            score -= gap.min(6);
        }
        previous = Some(at);
        from = at + 1;
    }
    Some(score)
}

/// One group's hits: its name, its best score and `(score, command index)` rows.
type RankedGroup = (&'static str, i32, Vec<(i32, usize)>);

/// Result indices for `query`, best first, capped so the list stays short.
///
/// Groups stay contiguous: each group is ranked on its own, groups are ordered by their best hit,
/// and rows keep their group order. Without that, a strong single match would split a group and
/// the headings would repeat.
pub(super) fn results(commands: &[Command], query: &str) -> Vec<usize> {
    const SHOWN: usize = 50;
    let query = query.trim();
    let mut groups: Vec<RankedGroup> = Vec::new();
    for (index, command) in commands.iter().enumerate() {
        let Some(mut hit) = score(query, &command.label) else {
            continue;
        };
        if command.group == "Repositories" && query.eq_ignore_ascii_case(&command.label) {
            hit = i32::MAX;
        }
        match groups
            .iter()
            .position(|(name, _, _)| *name == command.group)
        {
            Some(at) => {
                let (_, best, rows) = &mut groups[at];
                *best = (*best).max(hit);
                rows.push((hit, index));
            }
            None => groups.push((command.group, hit, vec![(hit, index)])),
        }
    }
    groups.sort_by(|(a_name, a_best, a_rows), (b_name, b_best, b_rows)| {
        b_best
            .cmp(a_best)
            .then_with(|| a_rows[0].1.cmp(&b_rows[0].1))
            .then_with(|| a_name.cmp(b_name))
    });
    let mut shown = Vec::with_capacity(SHOWN);
    for (_, _, mut rows) in groups {
        rows.sort_by(|(a_score, a), (b_score, b)| {
            b_score
                .cmp(a_score)
                .then_with(|| commands[*a].label.len().cmp(&commands[*b].label.len()))
                .then_with(|| a.cmp(b))
        });
        for (_, index) in rows {
            if shown.len() == SHOWN {
                return shown;
            }
            shown.push(index);
        }
    }
    shown
}

/// One child of the palette's scroll list: a group heading or a result row.
///
/// The list's scroll handle counts *children*, headings included, while the highlight counts
/// results. Keeping both in one layout prevents the two indexes from drifting apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    Heading(&'static str),
    Command(usize),
}

/// Every child the card draws for `commands` under `query`, headings in place.
#[cfg(test)]
fn layout(commands: &[Command], query: &str) -> Vec<Entry> {
    ordered_layout(commands, results(commands, query))
}

pub(super) fn ordered_layout(
    commands: &[Command],
    indices: impl IntoIterator<Item = usize>,
) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut group: Option<&'static str> = None;
    for index in indices {
        let name = commands[index].group;
        if group != Some(name) {
            group = Some(name);
            if !name.is_empty() {
                entries.push(Entry::Heading(name));
            }
        }
        entries.push(Entry::Command(index));
    }
    entries
}

/// The child index to scroll to for the `cursor`th result in `entries`.
pub(super) fn child_index(entries: &[Entry], cursor: usize) -> usize {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| matches!(entry, Entry::Command(_)))
        .nth(cursor)
        .map_or(0, |(child, _)| child)
}

/// The palette's live state while it is open.
pub(super) struct Session {
    pub input: Entity<TextInput>,
    pub focus: FocusHandle,
    pub coverage_focus: FocusHandle,
    pub scroll: ScrollHandle,
    pub smooth: scroll::Motion<ScrollHandle>,
    pub bars: scroll::Bars,
    pub cursor: usize,
    pub commands: Vec<Command>,
    /// The open tabs the local rows were built from, so the repository rows can be rebuilt when the
    /// authorized list changes under an open palette.
    open: Vec<OpenTab>,
    /// The actions the last drawn frame listed, in order, and the highlight it resolved for them
    /// (the stored cursor clamped to that count). Enter resolves its row here, not in the live
    /// results, so a change between the frame and the keypress cannot run a different row than the
    /// one the user saw highlighted.
    pub rendered: Vec<Action>,
    pub rendered_cursor: usize,
    pub search: search::Search,
    /// The query the highlight was last reset for.
    pub last_query: String,
    /// The query field's change subscription, which drives the shell's redraw.
    pub changed: Option<gpui::Subscription>,
    /// The keystroke interceptor that owns Up, Down, Enter and Escape while the palette is open.
    pub keys: Option<gpui::Subscription>,
}

impl Session {
    pub(super) fn new(
        window: &mut Window,
        cx: &mut App,
        repositories: &[RepoSummary],
        open: &[OpenTab],
        services: Option<AccountServices>,
    ) -> Self {
        let input =
            cx.new(|cx| TextInput::new(window, cx).placeholder("Search commands or GitHub"));
        let focus = cx.focus_handle();
        let field = input.read(cx).focus_handle(cx);
        window.focus(&field, cx);
        let scroll = ScrollHandle::new();
        let smooth = scroll::Motion::new(scroll.clone());
        Self {
            input,
            focus,
            coverage_focus: cx.focus_handle(),
            scroll,
            smooth,
            bars: scroll::Bars::new(),
            cursor: 0,
            commands: commands(repositories, open),
            open: open.to_vec(),
            rendered: Vec::new(),
            rendered_cursor: 0,
            search: search::Search::new(services),
            last_query: String::new(),
            changed: None,
            keys: None,
        }
    }

    /// Rebuilds the copied local rows against the authorized repository list after it changed.
    ///
    /// The palette copies its rows when it opens. A credential rejection retires the sidebar rows,
    /// so without this the open palette would keep drawing private repository names it can no
    /// longer open. Page and open-tab rows are rebuilt unchanged. The highlight is left alone:
    /// render and pick clamp it to the rows they draw, and a GitHub category's hits are unaffected
    /// by the repository list, so its selection must not move.
    pub(super) fn sync_repositories(&mut self, repositories: &[RepoSummary]) {
        self.commands = commands(repositories, &self.open);
    }

    pub(super) fn query(&self, cx: &App) -> String {
        self.input.read(cx).committed().to_string()
    }

    /// True while an input method composes text: `Enter` then belongs to its candidate list.
    pub(super) fn composing(&self, window: &mut Window, cx: &mut App) -> bool {
        self.input.update(cx, |input, cx| {
            gpui::EntityInputHandler::marked_text_range(input, window, cx).is_some()
        })
    }

    /// The rows in their displayed order. GitHub's best-match order is preserved.
    pub(super) fn shown(&self, cx: &App) -> Vec<Command> {
        let query = self.query(cx);
        if self.search.category.is_some() {
            if !self.search.authorized() || query.trim() != self.last_query.trim() {
                return Vec::new();
            }
            return self
                .search
                .hits
                .iter()
                .map(|hit| {
                    let icon = match &hit.target {
                        Target::Repository(_) => IconName::Folder,
                        Target::User(_) | Target::Organization(_) => IconName::User,
                        Target::Issue(..) => IconName::CircleDot,
                        Target::PullRequest(..) => IconName::GitPullRequest,
                        Target::Code(_) => IconName::Code,
                        Target::Commit(_) => IconName::GitCommitHorizontal,
                    };
                    Command {
                        action: Action::Open(hit.target.clone()),
                        label: hit.label.clone(),
                        group: "",
                        icon,
                    }
                })
                .collect();
        }
        let mut rows: Vec<_> = results(&self.commands, &query)
            .into_iter()
            .map(|index| self.commands[index].clone())
            .collect();
        if let Some(repo) = repository_locator(&query)
            && self.search.can_offer_repository()
        {
            let name = format!("{}/{}", repo.owner(), repo.name());
            if !rows
                .iter()
                .any(|row| row.group == "Repositories" && row.label.eq_ignore_ascii_case(&name))
            {
                rows.insert(
                    0,
                    Command {
                        action: Action::Open(Target::Repository(repo)),
                        label: name,
                        group: "Open repository",
                        icon: IconName::Folder,
                    },
                );
            }
        }
        rows
    }

    pub(super) fn sync(&mut self, cx: &mut gpui::Context<super::Shell>) {
        let query = self.query(cx);
        if query.trim() != self.last_query.trim() {
            self.reset_cursor();
            self.search.reset();
            self.search.start(&query, 1, true, cx);
        }
        self.last_query = query;
    }

    pub(super) fn reset_cursor(&mut self) {
        self.cursor = 0;
        self.smooth.set_offset(gpui::Point::default());
    }

    /// Wraps the highlight by `by` inside `count` and keeps it in view.
    ///
    /// `count` is the number of results; the scroll handle wants the child index in the list that
    /// also holds the group headings, so the caller passes the layout it is drawing.
    pub(super) fn move_cursor(&mut self, by: isize, count: usize, entries: &[Entry]) {
        if count == 0 {
            return;
        }
        let at = self.cursor.min(count - 1) as isize;
        self.cursor = (at + by).rem_euclid(count as isize) as usize;
        let child = child_index(entries, self.cursor);
        // A keyboard move wins over any in-flight wheel easing.
        self.smooth.cancel();
        self.scroll.scroll_to_item(child);
    }
}

/// The row a drawn action still names in the results that are offered now.
///
/// A click or Enter names the action the user saw. A refresh between the frame and the input can
/// remove it; then nothing may run, or the row that moved into its position would run instead.
pub(super) fn still_offered<'a>(expected: &Action, rows: &'a [Command]) -> Option<&'a Action> {
    rows.iter()
        .find(|row| &row.action == expected)
        .map(|row| &row.action)
}

/// One frame's card.
pub(super) struct View {
    pub input: Entity<TextInput>,
    pub focus: FocusHandle,
    pub coverage_focus: FocusHandle,
    pub scroll: ScrollHandle,
    pub smooth: scroll::Motion<ScrollHandle>,
    pub cursor: usize,
    pub commands: Vec<Command>,
    pub category: Option<Category>,
    pub status: Option<String>,
    pub coverage: Option<&'static str>,
    pub searching: bool,
    pub appending: bool,
    pub bar: AnyElement,
    pub on_hover: Hover,
    pub on_continue: Option<Run>,
    pub on_retry: Option<Run>,
    pub on_category: SelectCategory,
    pub open_states: std::collections::HashMap<String, super::work_item_visuals::StateChipSpec>,
    pub on_close: Run,
    pub on_move: Move,
    pub on_pick: Pick,
}

/// Draws the card over a scrim. Tab stays inside it; a click on the scrim closes it.
pub(super) fn render(view: View, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let (surface, border, fg, subtle, hover, active) = (
        colors.overlay,
        colors.border,
        colors.fg,
        colors.fg_subtle,
        colors.hover,
        colors.active,
    );
    let (radius, text, tiny, row_height) = (
        theme.radius(Radius::Xl),
        theme.text_size(TextSize::Sm),
        theme.text_size(TextSize::Xs),
        theme.control_height(ControlSize::Lg),
    );
    let entries = ordered_layout(&view.commands, 0..view.commands.len());
    let count = entries
        .iter()
        .filter(|entry| matches!(entry, Entry::Command(_)))
        .count();
    let cursor = view.cursor.min(count.saturating_sub(1));
    // Scrolling belongs to the user: the highlight is brought into view when the cursor moves
    // (`Session::move_cursor`), not on every render, or a wheel position would snap back.

    let mut rows: Vec<AnyElement> = Vec::with_capacity(entries.len() + 1);
    let mut position = 0;
    for entry in &entries {
        match entry {
            Entry::Heading(group) => rows.push(
                div()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .text_size(tiny)
                    .text_color(subtle)
                    .child(*group)
                    .into_any_element(),
            ),
            Entry::Command(index) => {
                let command = &view.commands[*index];
                let status = view.open_states.get(command.local_value());
                let action = command.action.clone();
                let external = matches!(
                    action,
                    Action::Open(Target::Code(_) | Target::Commit(_) | Target::Organization(_))
                );
                let icon = status.map_or_else(
                    || {
                        Icon::new(command.icon)
                            .size(IconSize::Sm)
                            .color(subtle)
                            .into_any_element()
                    },
                    |status| status.glyph(IconSize::Sm, colors),
                );
                let selected = position == cursor;
                let on_pick = view.on_pick.clone();
                let on_move = view.on_move.clone();
                rows.push(
                    div()
                        .id(("palette-row", position))
                        .role(Role::ListBoxOption)
                        .aria_selected(selected)
                        .aria_label(command.label.clone())
                        .when_some(status, |row, status| {
                            row.aria_description(status.aria_label.clone())
                        })
                        .when(external, |row| row.aria_description("Opens on GitHub"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .h(row_height)
                        .px_2()
                        .rounded(theme.radius(Radius::Md))
                        .when(selected, |row| row.bg(active))
                        .when(!selected, move |row| {
                            row.hover(move |style| style.bg(hover))
                        })
                        .cursor_pointer()
                        .on_mouse_move(move |_, window, cx| {
                            if position != cursor {
                                on_move(position as isize - cursor as isize, window, cx);
                            }
                        })
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.prevent_default();
                        })
                        .on_click(move |_, window, cx| on_pick(position, &action, window, cx))
                        .child(icon)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_color(fg)
                                .child(command.label.clone()),
                        )
                        .when(external, |row| row.child("GitHub ↗"))
                        .into_any_element(),
                );
                position += 1;
            }
        }
    }
    let status = view
        .status
        .or_else(|| (count == 0 && view.category.is_none()).then(|| "No matching commands".into()));
    let status = status.map(|message| {
        div()
            .id("palette-status")
            .role(Role::Status)
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_4()
            .py_1()
            .text_color(subtle)
            .child(div().min_w_0().flex_1().child(message))
            .when_some(view.on_retry, |status, retry| {
                status.child(
                    div()
                        .debug_selector(|| "palette-search-retry".to_string())
                        .child(
                            Button::new("palette-search-retry", "Retry GitHub search")
                                .size(ControlSize::Sm)
                                .on_click(move |_, window, cx| retry(window, cx)),
                        ),
                )
            })
    });
    let continuation = view.on_continue.map(|read_more| {
        let scroll = view.scroll.clone();
        scroll::on_viewport_end(
            move |bottom| scroll::last_scroll_row_visible(&scroll, count, bottom),
            move |window, cx| read_more(window, cx),
        )
    });

    let close_click = view.on_close.clone();
    let card = div()
        .id("palette-card")
        .debug_selector(|| "palette-card".to_string())
        .flex()
        .flex_col()
        .w(px(620.0))
        .h(px(420.0))
        .rounded(radius)
        .border_1()
        .border_color(border)
        .bg(surface)
        .shadow(theme.elevation(Elevation::Modal))
        .text_size(text)
        .text_color(fg)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .h(theme.control_height(ControlSize::Sm))
                        .flex_none()
                        .flex()
                        .items_center()
                        .child(Icon::new(IconName::Search).size(IconSize::Sm).color(subtle)),
                )
                .child(div().flex_1().min_w_0().child(view.input.clone()))
                .when(view.searching, |header| {
                    header.child(crate::ui::compact_status::loading(
                        "palette-searching",
                        "Searching GitHub",
                        cx,
                    ))
                })
                .children(view.coverage.map(|reason| {
                    crate::ui::compact_status::explanation(
                        ("palette-coverage", view.input.entity_id()),
                        "palette-coverage",
                        "Search coverage",
                        reason,
                        Some(&view.coverage_focus),
                    )
                }))
                .child(
                    div()
                        .flex_none()
                        .rounded(theme.radius(Radius::Sm))
                        .border_1()
                        .border_color(border)
                        .px_1()
                        .text_size(tiny)
                        .text_color(subtle)
                        .child("Esc"),
                ),
        )
        .child(
            div()
                .id("palette-categories")
                .role(Role::TabList)
                .flex()
                .flex_none()
                .flex_wrap()
                .gap_1()
                .px_4()
                .py_1()
                .border_b_1()
                .border_color(border)
                .children(
                    std::iter::once(None)
                        .chain(Category::ALL.map(Some))
                        .enumerate()
                        .map(|(index, category)| {
                            let change = view.on_category.clone();
                            let selected = view.category == category;
                            let label = category.map_or("Local", category_label);
                            div()
                                .id(("palette-category", index))
                                .role(Role::Tab)
                                .aria_label(label)
                                .aria_selected(selected)
                                .px_2()
                                .py_1()
                                .text_size(tiny)
                                .whitespace_nowrap()
                                .rounded(theme.radius(Radius::Md))
                                .cursor_pointer()
                                .when(selected, |tab| tab.bg(active))
                                .when(!selected, |tab| {
                                    tab.text_color(subtle).hover(move |style| style.bg(hover))
                                })
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.prevent_default()
                                })
                                .on_click(move |_, window, cx| change(category, window, cx))
                                .child(label)
                        }),
                ),
        )
        .children(status)
        .child(
            div()
                .id("palette-list-region")
                .debug_selector(|| "palette-list-region".to_string())
                .on_hover(move |hovered, _, cx| (view.on_hover)(*hovered, cx))
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("palette-list")
                        .role(Role::ListBox)
                        .aria_label("Search results")
                        .debug_selector(|| "palette-list".to_string())
                        .flex()
                        .flex_col()
                        .size_full()
                        .p_2()
                        .gap_0p5()
                        .overflow_y_scroll()
                        .track_scroll(&view.scroll)
                        .children(rows),
                )
                .children(continuation)
                .child(scroll::wheel_overlay(
                    "palette",
                    gpui::Axis::Vertical,
                    view.smooth.clone(),
                ))
                .child(view.bar),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_4()
                .py_2()
                .border_t_1()
                .border_color(border)
                .text_size(tiny)
                .text_color(subtle)
                // The footer is the shortcut legend only: it starts at the card's own padding,
                // with no decorative marker or second separator in front of it.
                .child(
                    div()
                        .debug_selector(|| "palette-footer-hint".to_string())
                        .flex_1()
                        .whitespace_nowrap()
                        .child("↑ ↓ move · Enter selects · Alt+1–7 changes category · Esc closes"),
                )
                .when(view.appending, |footer| {
                    footer.child(
                        div()
                            .id("palette-append-status")
                            .role(Role::Status)
                            .aria_label("Loading search results")
                            .child(Spinner::new("palette-append-loading").size(IconSize::Xs)),
                    )
                }),
        );

    let scope = view.focus;
    Backdrop::new("palette-scrim")
        .on_dismiss(move |window, cx| close_click(window, cx))
        .child(FocusScope::new(&scope).trap().child(card))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_repositories() -> Vec<RepoSummary> {
        let repos = [
            ("alpha", "alpha-tools"),
            ("beta", "beta"),
            ("gamma", "gamma-shell"),
        ];
        repos
            .iter()
            .map(|(owner, name)| RepoSummary {
                id: 1,
                full_name: format!("{owner}/{name}"),
                name: name.to_string(),
                owner: crate::domain::RepoOwner {
                    id: 1,
                    login: owner.to_string(),
                    avatar_url: None,
                    kind: Default::default(),
                },
                visibility: crate::domain::RepoVisibility::Public,
                fork: false,
                archived: false,
                description: None,
                default_branch: Some("main".to_string()),
            })
            .collect()
    }

    #[test]
    fn exact_owner_repo_precedes_open_work_items_in_that_repo() {
        let all = commands(
            &fixture_repositories(),
            &[open_tab("alpha", "alpha-tools", 21, Some("Known issue"))],
        );
        let first = results(&all, "ALPHA/ALPHA-TOOLS")[0];
        assert_eq!(all[first].local_value(), "repo:alpha/alpha-tools");
    }

    fn fixture() -> Vec<Command> {
        commands(&fixture_repositories(), &[])
    }

    fn open_tab(owner: &str, name: &str, number: u64, title: Option<&str>) -> OpenTab {
        OpenTab {
            route: Route::Issue {
                namespace: owner.to_string(),
                name: name.to_string(),
                number,
            },
            known_title: title.map(str::to_string),
        }
    }

    #[test]
    fn the_score_prefers_tighter_earlier_matches_and_folds_case() {
        assert_eq!(score("", "anything"), Some(0));
        assert!(score("zz", "Go to Home").is_none());
        // Case folds in both directions.
        assert_eq!(score("home", "Go to Home"), score("HOME", "gO tO hOmE"));
        // A contiguous run beats the same letters with gaps inside a word.
        assert!(score("home", "home").unwrap() > score("home", "hxomxe").unwrap());
        // CJK labels match by character, not by byte.
        assert!(score("输入", "中文输入法").is_some());
        assert!(score("輸入", "中文输入法").is_none());
    }

    #[test]
    fn groups_stay_contiguous_so_no_heading_repeats() {
        let all = fixture();

        for query in ["", "a", "home", "gamma", "e"] {
            let shown = results(&all, query);
            let groups: Vec<&'static str> = shown.iter().map(|index| all[*index].group).collect();
            let mut seen: Vec<&'static str> = Vec::new();
            for group in groups {
                if seen.last() != Some(&group) {
                    assert!(
                        !seen.contains(&group),
                        "query {query:?} split the {group} group: {seen:?}"
                    );
                    seen.push(group);
                }
            }
        }
    }

    #[test]
    fn the_scroll_child_index_counts_the_headings_in_between() {
        let all = fixture();
        // Headings are inserted above each group, so a result's child index is larger than its
        // position in the result list as soon as a second group starts.
        let entries = layout(&all, "");
        let commands: Vec<usize> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Command(index) => Some(*index),
                Entry::Heading(_) => None,
            })
            .collect();
        assert_eq!(commands, results(&all, ""));
        for cursor in 0..commands.len() {
            let child = child_index(&entries, cursor);
            assert!(child >= cursor, "child {child} before result {cursor}");
            assert!(
                matches!(entries[child], Entry::Command(_)),
                "child {child} must be a row"
            );
        }
        let headings = entries
            .iter()
            .filter(|entry| matches!(entry, Entry::Heading(_)))
            .count();
        let last = child_index(&entries, commands.len() - 1);
        assert_eq!(last, entries.len() - 1);
        assert!(headings >= 2);
    }

    #[test]
    fn an_empty_query_lists_every_command_once() {
        let all = fixture();
        let shown = results(&all, "");
        assert_eq!(shown.len(), all.len());
        let mut unique = shown.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), all.len());
    }

    #[test]
    fn open_items_are_offered_once_with_number_repository_and_known_title() {
        let repositories = fixture_repositories();
        let open = [
            open_tab(
                "northstar",
                "long-name-0000",
                41,
                Some("Fix the flickering row"),
            ),
            // A repeated description of the same session must not add a second row.
            open_tab(
                "northstar",
                "long-name-0000",
                41,
                Some("Fix the flickering row"),
            ),
            // The same number in another repository and as the other kind stays distinct.
            open_tab("studio", "long-name-0000", 41, None),
        ];
        let pull_request = OpenTab {
            route: Route::PullRequest {
                namespace: "northstar".into(),
                name: "long-name-0000".into(),
                number: 41,
            },
            known_title: None,
        };
        let mut open = open.to_vec();
        open.push(pull_request);
        let all = commands(&repositories, &open);

        let open_rows: Vec<&Command> = all
            .iter()
            .filter(|command| command.local_value().starts_with("open:"))
            .collect();
        assert_eq!(open_rows.len(), 3, "one row per distinct open target");

        let issue = open_rows
            .iter()
            .find(|command| command.local_value() == "open:issue:northstar/long-name-0000#41")
            .expect("the titled issue is offered");
        assert_eq!(issue.group, "Open issues");
        assert_eq!(
            issue.label,
            "Issue #41 northstar/long-name-0000 · Fix the flickering row"
        );
        // The row is found by number, by repository and by a word from the known title.
        for query in ["41", "northstar", "flickering"] {
            let shown = results(&all, query);
            assert!(
                shown.iter().any(|index| all[*index].action == issue.action),
                "query {query:?} did not reach the open issue"
            );
        }
        // A PR with the same number and repository is a different target.
        let pull_request = open_rows
            .iter()
            .find(|command| {
                command.local_value() == "open:pull-request:northstar/long-name-0000#41"
            })
            .expect("the pull request is offered");
        assert_eq!(pull_request.group, "Open pull requests");
        assert_ne!(pull_request.action, issue.action);
        // The other repository keeps its own row rather than sharing the number-only identity.
        assert!(
            open_rows
                .iter()
                .any(|command| command.local_value() == "open:issue:studio/long-name-0000#41")
        );
    }

    #[test]
    fn open_values_round_trip_and_reject_unknown_targets() {
        let issue = Route::Issue {
            namespace: "Owner".into(),
            name: "Repo.name".into(),
            number: 7,
        };
        let value = open_value(&issue).expect("an issue has an open value");
        assert_eq!(value, "open:issue:Owner/Repo.name#7");
        assert_eq!(open_route(&value), Some(issue.clone()));

        let pull_request = Route::PullRequest {
            namespace: "Owner".into(),
            name: "Repo.name".into(),
            number: 7,
        };
        let value = open_value(&pull_request).expect("a pull request has an open value");
        assert_eq!(open_route(&value), Some(pull_request));
        assert_eq!(open_value(&Route::Home), None);

        // Anything the palette did not itself encode resolves to nothing.
        for value in [
            "open:issue:no-repository#1",
            "open:issue:owner/repo",
            "open:issue:owner/repo#not-a-number",
            "open:issue:owner/extra/repo#1",
            "open:commit:owner/repo#1",
            "open:",
        ] {
            assert_eq!(
                open_route(value),
                None,
                "accepted malformed value {value:?}"
            );
        }
    }

    /// A frame's highlighted action must not resolve to whatever row moved into its index when the
    /// results changed under it.
    #[test]
    fn a_drawn_action_that_left_the_results_does_not_resolve_to_its_replacement() {
        let typed = Action::Open(Target::Repository(
            repository_locator("lin-dev/outside").expect("a typed repository locator"),
        ));
        let replacement = Command {
            action: Action::Local("repo:lin-dev/outside-tools".into()),
            label: "lin-dev/outside-tools".into(),
            group: "Repositories",
            icon: IconName::Folder,
        };
        assert_eq!(still_offered(&typed, &[replacement]), None);

        // The same action found lower in a changed list still resolves to itself, not to the row
        // that took over its old position.
        let rows = vec![
            Command {
                action: Action::Local("nav:home".into()),
                label: "Go to Home".into(),
                group: "Pages",
                icon: IconName::House,
            },
            Command {
                action: typed.clone(),
                label: "lin-dev/outside".into(),
                group: "Open repository",
                icon: IconName::Folder,
            },
        ];
        assert_eq!(still_offered(&typed, &rows), Some(&typed));
    }
}
