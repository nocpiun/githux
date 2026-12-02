//! Page-scoped presentation of GitHub's public inbound dependents.

use super::{RepositoryPage, Work};
use crate::domain::repo::RepoVisibility;
use crate::github::dependents::{DependentOverflow, Dependents, MAX_AVATAR_BYTES};
use gpui::{Context, Image, ImageFormat};
use std::{io::Cursor, sync::Arc};
use tokio::sync::oneshot::{self, error::TryRecvError};

#[derive(Default)]
pub(super) enum Observation {
    #[default]
    Unobserved,
    Unavailable,
    Empty,
    Owners {
        visible: Vec<Owner>,
        overflow: DependentOverflow,
    },
}

pub(super) struct Owner {
    pub owner: String,
    pub repository: String,
    pub avatar: Option<Arc<Image>>,
}

#[derive(Default)]
pub(super) struct State {
    pub value: Observation,
    pending: Option<(Work, oneshot::Receiver<Observation>)>,
}

impl State {
    pub(super) fn cancel(&mut self) {
        if let Some((work, _)) = self.pending.take() {
            work.source.cancel();
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn receive(&mut self) -> Option<Observation> {
        let (_, receiver) = self.pending.as_mut()?;
        let value = match receiver.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Closed) => Observation::Unavailable,
            Err(TryRecvError::Empty) => return None,
        };
        self.pending = None;
        Some(value)
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl RepositoryPage {
    pub(super) fn start_dependents(&mut self, offline_only: bool) {
        self.extras.dependents.cancel();
        let Some(details) = self.details() else {
            return;
        };
        if details.visibility != RepoVisibility::Public {
            self.extras.dependents.value = Observation::Unobserved;
            return;
        }
        if offline_only {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        let locator = details.identity.locator().clone();
        let work = Work::new();
        let cancel = work.token();
        let (sender, receiver) = oneshot::channel();
        let spawned = self.services.executor.handle().spawn(async move {
            let value = match session.public_dependents(&locator, cancel).await {
                Dependents::Unavailable => Observation::Unavailable,
                Dependents::Empty => Observation::Empty,
                Dependents::Owners { visible, overflow } => Observation::Owners {
                    visible: visible
                        .into_iter()
                        .map(|(dependent, bytes)| Owner {
                            owner: dependent.owner,
                            repository: dependent.repository,
                            avatar: bytes.and_then(decode_avatar),
                        })
                        .collect(),
                    overflow,
                },
            };
            let _ = sender.send(value);
        });
        if spawned.is_ok() {
            self.extras.dependents.pending = Some((work, receiver));
        } else {
            self.extras.dependents.value = Observation::Unavailable;
        }
    }

    pub(super) fn drain_dependents(&mut self, cx: &mut Context<Self>) {
        if let Some(value) = self.extras.dependents.receive()
            && self.repository_binding().is_some()
            && self
                .details()
                .is_some_and(|details| details.visibility == RepoVisibility::Public)
        {
            self.extras.dependents.value = value;
            cx.notify();
        }
    }
}

fn decode_avatar(bytes: Vec<u8>) -> Option<Arc<Image>> {
    let mut reader = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(256);
    limits.max_image_height = Some(256);
    limits.max_alloc = Some(4 * MAX_AVATAR_BYTES as u64);
    reader.limits(limits);
    // Publish one bounded static frame, including if the server returns an animation.
    let mut png = Cursor::new(Vec::new());
    reader
        .decode()
        .ok()?
        .write_to(&mut png, image::ImageFormat::Png)
        .ok()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Png,
        png.into_inner(),
    )))
}
