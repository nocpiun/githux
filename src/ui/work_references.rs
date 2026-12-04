use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context as PollContext, Poll, Waker};
use std::time::Duration;

use ely_core::theme::{ActiveTheme, TextSize};
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Task, Window, div};

use crate::data::RepositoryReadContext;
use crate::domain::{issue_detail::IssueLocator, work_item::WorkItemKind};
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::workspace::{Route, TabId};

use super::{Shell, compact_status};

const CACHE_CAPACITY: usize = 128;

#[derive(Clone, PartialEq, Eq)]
struct Activation {
    tab: TabId,
    context: RepositoryReadContext,
    locator: IssueLocator,
}

struct Pending {
    activation: Activation,
    cancel: CancellationTokenSource,
    _task: Task<()>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
pub(super) struct WorkReferences {
    // The cache stores only a confirmed kind and is cleared with the account context.
    context: Option<RepositoryReadContext>,
    kinds: VecDeque<(IssueLocator, WorkItemKind)>,
    pending: Option<Pending>,
    failure: Option<Activation>,
}

impl WorkReferences {
    pub(super) fn leave_page(&mut self) {
        self.pending = None;
        self.failure = None;
    }

    fn remember(&mut self, locator: IssueLocator, kind: WorkItemKind) {
        if self.kinds.len() == CACHE_CAPACITY {
            self.kinds.pop_front();
        }
        self.kinds.push_back((locator, kind));
    }
}

impl Shell {
    pub(super) fn open_work_reference(
        &mut self,
        tab: TabId,
        context: RepositoryReadContext,
        locator: IssueLocator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if tab != self.workspace.active_id() {
            return;
        }
        let Some(services) = self
            .accounts
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .and_then(|accounts| accounts.read(cx).services())
        else {
            return;
        };
        let Ok(session) = services.repositories().session() else {
            return;
        };
        if session.context() != &context {
            return;
        }
        if self.work_references.context.as_ref() != Some(&context) {
            self.work_references = WorkReferences {
                context: Some(context.clone()),
                ..WorkReferences::default()
            };
        }
        let activation = Activation {
            tab,
            context,
            locator,
        };
        if self
            .work_references
            .pending
            .as_ref()
            .is_some_and(|pending| {
                pending.activation.tab == tab
                    && pending.activation.context == activation.context
                    && same_item(&pending.activation.locator, &activation.locator)
            })
        {
            return;
        }
        self.work_references.leave_page();
        let known_kind = self
            .workspace
            .sessions()
            .iter()
            .find_map(|session| {
                let kind = match session.route() {
                    Route::Issue {
                        namespace,
                        name,
                        number,
                    } if matches_locator(&activation.locator, namespace, name, *number) => {
                        WorkItemKind::Issue
                    }
                    Route::PullRequest {
                        namespace,
                        name,
                        number,
                    } if matches_locator(&activation.locator, namespace, name, *number) => {
                        WorkItemKind::PullRequest
                    }
                    _ => return None,
                };
                self.pages.get(&session.id())?.work_item(cx)?;
                Some(kind)
            })
            .or_else(|| {
                self.work_references
                    .kinds
                    .iter()
                    .find(|(locator, _)| same_item(locator, &activation.locator))
                    .map(|(_, kind)| *kind)
            });
        if let Some(kind) = known_kind {
            self.navigate(route(&activation.locator, kind), window, cx);
            return;
        }
        let (token, cancel) = CancellationToken::new();
        let locator = activation.locator.clone();
        let work = services
            .executor()
            .handle()
            .spawn(async move { session.work_item_kind(&locator, token).await });
        let Ok(mut work) = work else {
            self.work_references.failure = Some(activation);
            cx.notify();
            return;
        };
        let repos = services.repositories();
        let request = activation.clone();
        let timer = cx.background_executor().clone();
        let task = cx.spawn_in(window, async move |shell, cx| {
            // Drive completion checks on GPUI's scheduler. Tokio must never hold its local waker.
            let result = loop {
                match Pin::new(&mut work).poll(&mut PollContext::from_waker(Waker::noop())) {
                    Poll::Ready(result) => break result.ok().and_then(Result::ok),
                    Poll::Pending => timer.timer(Duration::from_millis(15)).await,
                }
            };
            let _ = cx.update(|window, cx| {
                let _ = shell.update(cx, |shell, cx| {
                    if !shell
                        .work_references
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.activation == request)
                    {
                        return;
                    }
                    shell.work_references.pending = None;
                    if shell.workspace.active_id() != request.tab
                        || !repos.is_current(&request.context)
                    {
                        cx.notify();
                        return;
                    }
                    if let Some(response) = result {
                        if !response.no_store {
                            shell
                                .work_references
                                .remember(request.locator.clone(), response.value);
                        }
                        shell.navigate(route(&request.locator, response.value), window, cx);
                    } else {
                        shell.work_references.failure = Some(request);
                        cx.notify();
                    }
                });
            });
        });
        self.work_references.pending = Some(Pending {
            activation,
            cancel,
            _task: task,
        });
        cx.notify();
    }

    pub(super) fn work_reference_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let overlay = div()
            .absolute()
            .right_4()
            .top_4()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.surface)
            .text_size(theme.text_size(TextSize::Sm))
            .flex()
            .items_center()
            .gap_2();
        if let Some(failure) = self.work_references.failure.as_ref() {
            let failure = failure.clone();
            let reference = format!(
                "{}/{}#{}",
                failure.locator.owner(),
                failure.locator.name(),
                failure.locator.number()
            );
            let weak = cx.weak_entity();
            Some(
                overlay
                    .child(format!("Couldn’t open {reference}"))
                    .child(compact_status::failed(
                        "work-reference-retry",
                        format!("Retry opening {reference}"),
                        "GitHub could not resolve this reference",
                        Some(move |window: &mut Window, cx: &mut gpui::App| {
                            let failure = failure.clone();
                            let _ = weak.update(cx, |shell, cx| {
                                shell.open_work_reference(
                                    failure.tab,
                                    failure.context,
                                    failure.locator,
                                    window,
                                    cx,
                                );
                            });
                        }),
                        Some("work-reference-retry"),
                        cx,
                    ))
                    .into_any_element(),
            )
        } else {
            self.work_references.pending.as_ref().map(|_| {
                overlay
                    .child(compact_status::loading(
                        "work-reference-loading",
                        "Opening reference",
                        cx,
                    ))
                    .into_any_element()
            })
        }
    }
}

fn matches_locator(locator: &IssueLocator, owner: &str, repo: &str, number: u64) -> bool {
    locator.number() == number
        && locator.owner().eq_ignore_ascii_case(owner)
        && locator.name().eq_ignore_ascii_case(repo)
}

fn same_item(left: &IssueLocator, right: &IssueLocator) -> bool {
    matches_locator(left, right.owner(), right.name(), right.number())
}

fn route(locator: &IssueLocator, kind: WorkItemKind) -> Route {
    let namespace = locator.owner().to_string();
    let name = locator.name().to_string();
    let number = locator.number();
    match kind {
        WorkItemKind::Issue => Route::Issue {
            namespace,
            name,
            number,
        },
        WorkItemKind::PullRequest => Route::PullRequest {
            namespace,
            name,
            number,
        },
    }
}
