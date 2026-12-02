//! Global Issues / Pull Requests rows, rendered by the row presentation shared with Home.
use super::{RepositoryNavigation, WorkItemNavigation, WorkItemsView};
use crate::domain::work_item::*;
use crate::ui::work_item_row::{
    self, Glyph, RepositoryLink, Row, RowAction, Selectors, TitleAction,
};
use gpui::{AnyElement, Context, Window};
use std::rc::Rc;

/// The height every global list reserves in its virtual list state; it is the shared row height.
pub(super) const ROW_HEIGHT: f32 = work_item_row::WORK_ITEM_ROW_HEIGHT;

/// Main-row text: relative age only, never a redundant "Updated" prefix.
#[cfg(test)]
pub(super) fn time_label(value: &str, now: std::time::SystemTime) -> String {
    super::time::relative(Some(value), now)
}

/// Exact RFC3339 value for the tooltip and accessible name only.
#[cfg(test)]
pub(super) fn exact_time(value: &str) -> String {
    value.to_string()
}

pub(super) fn row(
    item: &WorkItem,
    view: &WorkItemsView,
    cx: &mut Context<WorkItemsView>,
) -> AnyElement {
    let kind = view.kind();
    let context = view.controller.context();
    let id = item.id;
    let weak = cx.entity().downgrade();
    let repository = item.repository.clone();
    let label = repository.full_name();
    // An unconnected preview can still select rows. A connected list opens only its own kind.
    let on_author = item
        .metadata
        .author_login()
        .and_then(|login| -> Option<RowAction> {
            let context = context.clone();
            view.on_author.as_ref()?;
            let login = login.to_string();
            let weak = weak.clone();
            Some(Rc::new(move |window, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.navigate_author(&context, &login, window, cx)
                });
            }))
        });
    let open_detail: Option<TitleAction> =
        (view.on_open.is_some() && item.kind == kind).then(|| {
            let weak = cx.entity().downgrade();
            let repository = item.repository.clone();
            let number = item.number;
            let context = context.clone();
            Rc::new(
                move |pointer: bool, window: &mut Window, cx: &mut gpui::App| {
                    let _ = weak.update(cx, |view, cx| {
                        if pointer {
                            view.selected = Some(id);
                            view.focus.focus(window, cx);
                            cx.notify();
                        }
                        view.navigate_open(
                            WorkItemNavigation {
                                context: context.clone(),
                                repository: repository.clone(),
                                number,
                            },
                            window,
                            cx,
                        );
                    });
                },
            ) as TitleAction
        });
    let context = context.clone();
    let open_repository: RowAction = Rc::new(move |window, cx| {
        let _ = weak.update(cx, |view, cx| {
            view.navigate(
                RepositoryNavigation {
                    context: context.clone(),
                    repository: repository.clone(),
                },
                window,
                cx,
            )
        });
    });
    let select: RowAction = {
        let weak = cx.entity().downgrade();
        Rc::new(move |window, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.selected = Some(id);
                view.focus.focus(window, cx);
                cx.notify();
            });
        })
    };
    let glyph = match item.kind {
        WorkItemKind::Issue => Glyph::Issue,
        WorkItemKind::PullRequest => Glyph::PullRequest,
    };
    let status = glyph.status(item.state.label(), item.draft, item.state_reason.as_deref());
    let merged = item
        .merged_at
        .as_deref()
        .filter(|_| item.state == ItemState::Merged);
    let (updated_label, updated_tooltip) = work_item_row::time(&item.updated_at, merged, view.now);
    work_item_row::render(
        Row {
            selectors: Selectors {
                row: format!("work-item-{id}"),
                title_line: None,
                icon: Some(format!("work-icon-{id}")),
                title: format!("work-title-{id}"),
                metadata: Some(format!("work-metadata-{id}")),
                number: Some(format!("work-number-{id}")),
                repository: Some(format!("work-repo-{id}")),
                owner: None,
                updated: Some(format!("work-updated-{id}")),
            },
            state_metadata: work_item_row::StateMetadata::Label,
            status: status.clone(),
            metadata: &item.metadata,
            on_author,
            number: item.number,
            title: item.title.clone(),
            title_tooltip: item.title.clone(),
            repository: RepositoryLink::Whole {
                label,
                action: open_repository,
            },
            updated_label,
            aria: format!(
                "{} {} #{}, {}",
                glyph.label(),
                item.title.trim(),
                item.number,
                status.label
            ),
            updated_tooltip,
            selected: view.selected == Some(id),
            on_row_click: Some(select),
            on_title_click: open_detail,
        },
        cx,
    )
}
