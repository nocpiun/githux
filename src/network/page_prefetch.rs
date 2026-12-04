//! A bounded window of speculative replies, separate from a list's visited pages.
use std::{collections::BTreeMap, sync::mpsc::Receiver};

/// Inspect a completed read before replacing its owner. Preserve deliveries for the normal drain.
pub(crate) fn queued_denial<T, E>(
    receiver: Option<&Receiver<Result<T, E>>>,
    delivered: &mut Option<Result<T, E>>,
    denied: impl FnOnce(&E) -> bool,
) -> Option<E> {
    if delivered.is_none() {
        *delivered = receiver.and_then(|receiver| receiver.try_recv().ok());
    }
    if delivered
        .as_ref()
        .is_some_and(|result| result.as_ref().is_err_and(denied))
    {
        return delivered.take().and_then(Result::err);
    }
    None
}

const MAX_CACHED_PAGES: usize = 6;

pub(crate) struct PagePrefetch<T> {
    ready: BTreeMap<usize, T>,
    wanted: Vec<usize>,
    observed_end: Option<usize>,
    current: usize,
}

impl<T> Default for PagePrefetch<T> {
    fn default() -> Self {
        Self {
            ready: BTreeMap::new(),
            wanted: Vec::new(),
            observed_end: None,
            current: 0,
        }
    }
}

impl<T> PagePrefetch<T> {
    /// Only opening the list or changing its active page starts a new window.
    pub(crate) fn plan(&mut self, current: usize, last: Option<usize>) {
        self.current = current;
        let last = last.into_iter().chain(self.observed_end).min();
        let offsets: &[isize] = match current {
            0 => &[],
            1 => &[1, 2, 3],
            page if last == Some(page) => &[-1, -2, -3],
            _ => &[-2, -1, 1, 2],
        };
        self.wanted = offsets
            .iter()
            .filter_map(|delta| current.checked_add_signed(*delta))
            .filter(|page| *page > 0 && last.is_none_or(|last| *page <= last))
            .collect();
    }

    pub(crate) fn next<C>(
        &mut self,
        mut cursor: impl FnMut(&Self, usize) -> Option<C>,
    ) -> Option<(usize, C)> {
        let (index, cursor) = self
            .wanted
            .iter()
            .enumerate()
            .filter(|(_, page)| !self.ready.contains_key(page))
            .find_map(|(index, &page)| cursor(self, page).map(|cursor| (index, cursor)))?;
        Some((self.wanted.remove(index), cursor))
    }

    pub(crate) fn wants(&self, page: usize) -> bool {
        self.wanted.contains(&page)
    }

    pub(crate) fn get(&self, page: usize) -> Option<&T> {
        self.ready.get(&page)
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &T> {
        self.ready.values()
    }

    pub(crate) fn take(&mut self, page: usize) -> Option<T> {
        self.ready.remove(&page)
    }

    pub(crate) fn insert(&mut self, page: usize, value: T) {
        // A retained in-flight request can also complete after a cached navigation replans.
        self.wanted.retain(|wanted| *wanted != page);
        self.ready.insert(page, value);
        if self.ready.len() > MAX_CACHED_PAGES
            && let Some(farthest) = self
                .ready
                .keys()
                .copied()
                .max_by_key(|page| page.abs_diff(self.current))
        {
            self.ready.remove(&farthest);
        }
    }

    /// Remember a confirmed end without changing the visible pager's metadata.
    pub(crate) fn observe(&mut self, page: usize, has_next: bool) {
        if !has_next {
            self.set_end(Some(page));
        } else if self.observed_end.is_some_and(|end| page >= end) {
            self.set_end(None);
        }
    }

    pub(crate) fn set_end(&mut self, end: Option<usize>) {
        self.observed_end = end;
        if let Some(page) = end {
            self.wanted.retain(|target| *target <= page);
            self.ready.retain(|target, _| *target <= page);
        }
    }

    pub(crate) fn stop(&mut self) {
        self.wanted.clear();
    }
}
